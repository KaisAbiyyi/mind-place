//! Transport-neutral, read-only shared-brain tool dispatcher.
//!
//! This crate does not start a listener or mint client credentials. Phase 3B
//! must provide an authorization callback bound to the calling client; Phase
//! 3C adapts this contract to local MCP. Never expose this service directly
//! from a network route without that authorization layer.
#![forbid(unsafe_code)]

use mind_place_archive::ArchiveStore;
use mind_place_index::{ContextRequest, FetchRequest, IndexError, IndexStore, RetrievalRequest};
use mind_place_security::{SecurityError, SecurityGate, UnlockLease};
use mind_place_state::SourceScope;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use thiserror::Error;

pub mod clients;
pub mod cloud_transport;
pub mod curation_gate;
pub mod curation_write;
pub mod funnel;
pub mod mcp;
pub mod oauth;
pub mod output_boundary;
pub mod remote_read;
pub mod secret_shield;
pub mod transport;
pub use clients::{ClientAuthority, IssuedClient, ReadScope, CREDENTIAL_PREFIX};
pub use curation_gate::{
    build_curation_plan, compute_plan_sha256, extract_char_span, ingest_curation_submissions,
    sha256_span_digest, ConflictReason, CurationIngestReceipt, CurationIngestRequest, CurationPlan,
    CurationPlanRequest, CurationShard, CurationSubmission, MergedNodeNotice, PendingConflict,
    RejectedRecord, RejectionReason, ShardSourceSlice,
};

pub use curation_write::{
    register_issued_package_replan, register_issued_plan, write_tool_catalog, WriteToolDefinition,
    WriteToolName, MAX_SUBMIT_RECORDS,
};

/// Shown in place of a cloud search snippet when the message cannot be read
/// back from the archive to cut a masked one (the hit itself is still valid).
const REMOTE_SNIPPET: &str = "[snippet withheld: open the message with memory_fetch]";

/// Where a read's reply goes. `Remote` replies leave for a hosted model.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Disclosure {
    Local,
    Remote,
}

/// Where one batch's source scope comes from.
#[derive(Clone, Copy)]
pub(crate) enum BatchScope<'a> {
    /// Trusted internal caller: no allow-list.
    Owner,
    /// Trusted internal caller with a server-derived allow-list.
    Allow(&'a BTreeSet<String>),
    /// A credentialed client, scope chosen by `clients` (Amendment A).
    Client(&'a ReadScope),
}

impl<'a> BatchScope<'a> {
    fn internal(scope: Option<&'a BTreeSet<String>>) -> Self {
        scope.map_or(Self::Owner, Self::Allow)
    }

    pub(crate) fn source_scope(self) -> SourceScope<'a> {
        match self {
            Self::Owner => SourceScope::All,
            Self::Allow(sources) => SourceScope::Only(sources),
            Self::Client(read) => read.source_scope(),
        }
    }

    /// Under a default-open scope there is no allow-list to hide a forgotten
    /// source behind, so it has to be made to look unknown explicitly.
    fn conceals_hidden_ids(self) -> bool {
        match self {
            Self::Owner | Self::Allow(_) | Self::Client(ReadScope::Sources(_)) => false,
            Self::Client(ReadScope::AllVisible { .. } | ReadScope::AllExceptPrivate { .. }) => true,
        }
    }
}

/// A trusted caller's allow-list as the set a `SourceScope` borrows.
fn allow_set(scope: Option<&[String]>) -> Option<BTreeSet<String>> {
    scope.map(|ids| ids.iter().cloned().collect())
}

/// A canonical source id, the only form redaction authority accepts.
fn is_canonical_source_id(id: &str) -> bool {
    id.strip_prefix("src:v1:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

pub const CONTRACT_VERSION: u32 = 1;
pub const MAX_BATCH_CALLS: usize = 8;
pub const MAX_REQUEST_BYTES: usize = 64 * 1024;
pub const MAX_RESPONSE_BYTES: usize = 512 * 1024;

pub type Result<T> = std::result::Result<T, IntegrationError>;

#[derive(Debug, Error)]
pub enum IntegrationError {
    #[error("Mind Place read access was denied or revoked")]
    AccessDenied,
    #[error("invalid shared-brain request")]
    InvalidRequest,
    #[error("invalid tool arguments")]
    InvalidArguments,
    #[error("shared-brain resource limit exceeded")]
    ResourceLimit,
    #[error("Mind Place is locked or its unlock epoch changed")]
    Locked,
    #[error("index operation failed: {0}")]
    Index(#[from] IndexError),
    #[error("response serialization failed")]
    Serialization,
    #[error("Mind Place client authority is unavailable")]
    Authority(#[from] mind_place_state::StateError),
    #[error("OS credential generation failed")]
    CredentialGeneration,
    #[error("curation run is closed: its generation is no longer staged")]
    CurationRunClosed,
    #[error("curation run changed concurrently; resubmit")]
    CurationBusy,
    #[error("proposed chats are already in this topic; use curation_plan instead")]
    TopicProposalNoChanges,
}

impl IntegrationError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::AccessDenied => "MP_INTEGRATION_DENIED",
            Self::InvalidRequest => "MP_INTEGRATION_INVALID_REQUEST",
            Self::InvalidArguments => "MP_INTEGRATION_INVALID_ARGUMENTS",
            Self::ResourceLimit => "MP_INTEGRATION_LIMIT",
            Self::Locked => "MP_INTEGRATION_LOCKED",
            Self::Index(IndexError::Revoked) => "MP_INTEGRATION_REVOKED",
            Self::Index(_) => "MP_INTEGRATION_INDEX",
            Self::Serialization => "MP_INTEGRATION_SERIALIZATION",
            Self::Authority(_) => "MP_INTEGRATION_AUTHORITY",
            Self::CredentialGeneration => "MP_INTEGRATION_CREDENTIAL_GENERATION",
            Self::CurationRunClosed => "MP_INTEGRATION_RUN_CLOSED",
            Self::CurationBusy => "MP_INTEGRATION_RUN_BUSY",
            Self::TopicProposalNoChanges => "MP_INTEGRATION_PROPOSAL_NO_CHANGES",
        }
    }
}

impl From<SecurityError> for IntegrationError {
    fn from(_: SecurityError) -> Self {
        Self::Locked
    }
}

/// A protocol adapter maps its wire tool names to this closed enumeration.
/// No write, admin, graph, or arbitrary filesystem operations exist in 3A.
#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ToolName {
    MemorySearch,
    MemoryFetch,
    ContextBuild,
    CurationPlan,
    TopicIndex,
    /// MP-R1-WP09: curated layer only (cloud-tier safe).
    CuratedTopics,
    CuratedNode,
    CuratedEdges,
}

impl ToolName {
    /// Tools that read only the accepted curated layer (never raw archive or
    /// index bytes). Their output is a memory claim, not archived evidence.
    pub fn is_curated_read(self) -> bool {
        matches!(
            self,
            Self::TopicIndex | Self::CuratedTopics | Self::CuratedNode | Self::CuratedEdges
        )
    }

    /// Tools the cloud tier may list or call: the curated reads (layer 1) and
    /// the two raw reads `memory_search` / `memory_fetch` (layer 3). The raw
    /// reads are not open: every client read, local or cloud, is default-deny
    /// and limited to the sources the owner granted that client, so a cloud
    /// client with no grant reads nothing, and an ungranted source behaves like
    /// an unknown one. `context_build` (bulk packing) and `curation_plan` stay
    /// local-tier only. Writes never open on the cloud tier.
    pub fn is_cloud_readable(self) -> bool {
        self.is_curated_read() || matches!(self, Self::MemorySearch | Self::MemoryFetch)
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolCall {
    pub name: ToolName,
    pub arguments: Value,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ToolBatch {
    pub calls: Vec<ToolCall>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ToolResponse {
    pub name: ToolName,
    pub result: Value,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ToolBatchResponse {
    pub schema_version: u32,
    pub results: Vec<ToolResponse>,
}

#[derive(Clone, Debug, Serialize)]
pub struct ToolDefinition {
    pub name: ToolName,
    pub description: &'static str,
    pub input_schema: Value,
}

/// Machine-readable discovery contract for MCP and future protocol adapters.
/// Schema advertises supported inputs; serde/backend validation is authoritative.
pub fn tool_catalog() -> Vec<ToolDefinition> {
    let query = json!({
        "oneOf": [
            {"type": "string", "minLength": 1, "maxLength": 1024},
            {
                "type": "object",
                "required": ["text"],
                "additionalProperties": false,
                "properties": {
                    "text": {"type": "string", "minLength": 1, "maxLength": 1024},
                    "weight": {"type": "number", "exclusiveMinimum": 0, "maximum": 10},
                    "mode": {"enum": ["lexical", "exact"]}
                }
            }
        ]
    });
    let filters = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "include_history": {"type": "boolean"},
            "providers": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "models": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "roles": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "kinds": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "source_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "archive_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "conversation_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "message_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
            "captured_from": {"type": ["string", "null"], "format": "date-time"},
            "captured_to": {"type": ["string", "null"], "format": "date-time"}
        }
    });
    let budget = json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "max_bytes": {"type": "integer", "minimum": 4},
            "max_estimated_tokens": {"type": "integer", "minimum": 1},
            "max_latency_ms": {"type": "integer", "minimum": 1}
        }
    });
    vec![
        ToolDefinition {
            name: ToolName::MemorySearch,
            description: "Search indexed evidence with stable source/snapshot/message references and bounded snippets. Lexical ranking is not a confidence estimate.",
            input_schema: json!({
                "type": "object",
                "required": ["queries"],
                "additionalProperties": false,
                "properties": {
                    "queries": {"type": "array", "items": query, "minItems": 1, "maxItems": 8},
                    "filters": filters,
                    "limit": {"type": "integer", "minimum": 1, "maximum": 100}
                }
            }),
        },
        ToolDefinition {
            name: ToolName::MemoryFetch,
            description: "Fetch exact immutable source revision evidence by the stable identifiers from search; supports bounded windows and resumable cursors. message and window reads need the hit's message_id; a hit on the chat title has message_id \"@title\" and opens at the first message.",
            input_schema: json!({
                "type": "object",
                "required": ["source_id", "archive_id", "snapshot_id"],
                "additionalProperties": false,
                "properties": {
                    "source_id": {"type": "string"},
                    "archive_id": {"type": "string"},
                    "snapshot_id": {"type": "string"},
                    "granularity": {"enum": ["message", "window", "revision"]},
                    "message_id": {"type": ["string", "null"]},
                    "before": {"type": "integer", "minimum": 0, "maximum": 20},
                    "after": {"type": "integer", "minimum": 0, "maximum": 20},
                    "budget": budget,
                    "cursor": {
                        "oneOf": [
                            {"type": "null"},
                            {
                                "type": "object",
                                "required": ["message_index", "byte_offset"],
                                "additionalProperties": false,
                                "properties": {
                                    "message_index": {"type": "integer", "minimum": 0},
                                    "byte_offset": {"type": "integer", "minimum": 0}
                                }
                            }
                        ]
                    }
                }
            }),
        },
        ToolDefinition {
            name: ToolName::ContextBuild,
            description: "Build a source-diverse, provenance-backed and byte/token-bounded context pack from search results.",
            input_schema: json!({
                "type": "object",
                "required": ["queries"],
                "additionalProperties": false,
                "properties": {
                    "queries": {"type": "array", "items": query, "minItems": 1, "maxItems": 8},
                    "filters": filters,
                    "preset": {"enum": ["fast", "balanced", "source_first", "challenge", "historical"]},
                    "as_of": {"type": ["string", "null"], "format": "date-time"},
                    "max_sources": {"type": "integer", "minimum": 1, "maximum": 12},
                    "max_excerpts": {"type": "integer", "minimum": 1, "maximum": 40},
                    "max_per_source": {"type": "integer", "minimum": 1, "maximum": 6},
                    "budget": budget
                }
            }),
        },
        ToolDefinition {
            name: ToolName::CurationPlan,
            description: "Plan deterministic sharded curation batches for a topic from visible indexed sources with coverage counts and source provenance.",
            input_schema: json!({
                "type": "object",
                "required": ["topic"],
                "additionalProperties": false,
                "properties": {
                    "topic": {"type": "string"},
                    "source_ids": {"type": "array", "items": {"type": "string"}, "maxItems": 1024},
                    "include_covered": {"type": "boolean"},
                    "profile": {"enum": ["exact", "detailed", "brief"]},
                    "max_msgs_per_shard": {"type": "integer", "minimum": 1, "maximum": 2000},
                    "max_chars_per_shard": {"type": "integer", "minimum": 1, "maximum": 400000},
                    "max_shards": {"type": "integer", "minimum": 1, "maximum": 64},
                    "proposal": {"type": "string"}
                }
            }),
        },
        ToolDefinition {
            name: ToolName::TopicIndex,
            description: "List compact published curated nodes (canonical keys, titles, aliases, current revisions) and per-topic source coverage counts without evidence text.",
            input_schema: json!({
                "type": "object",
                "required": ["topic"],
                "additionalProperties": false,
                "properties": {
                    "topic": {"type": "string"},
                    "include_summaries": {"type": "boolean"},
                    "include_superseded": {"type": "boolean"},
                    "kind": {"enum": ["topic", "entity", "concept", "decision", "fact", "question", "task", "event", "artifact"]},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 500}
                }
            }),
        },
        ToolDefinition {
            name: ToolName::CuratedTopics,
            description: "List the topics that have accepted curated notes you may read, with node and link counts. Curated layer only; no raw chats.",
            input_schema: json!({
                "type": "object",
                "required": [],
                "additionalProperties": false,
                "properties": {
                    "limit": {"type": "integer", "minimum": 1, "maximum": 200}
                }
            }),
        },
        ToolDefinition {
            name: ToolName::CuratedNode,
            description: "Read one accepted curated node (by canonical key or alias) in a topic: title, summary, body, links to other nodes, and the short cited evidence excerpts with their source references. Obvious secrets in text are masked on remote connections.",
            input_schema: json!({
                "type": "object",
                "required": ["topic", "key"],
                "additionalProperties": false,
                "properties": {
                    "topic": {"type": "string", "minLength": 1, "maxLength": 256},
                    "key": {"type": "string", "minLength": 1, "maxLength": 512}
                }
            }),
        },
        ToolDefinition {
            name: ToolName::CuratedEdges,
            description: "List accepted curated links between nodes in a topic (from, relation, to) with their source references.",
            input_schema: json!({
                "type": "object",
                "required": ["topic"],
                "additionalProperties": false,
                "properties": {
                    "topic": {"type": "string", "minLength": 1, "maxLength": 256},
                    "offset": {"type": "integer", "minimum": 0},
                    "limit": {"type": "integer", "minimum": 1, "maximum": 500}
                }
            }),
        },
    ]
}

/// Borrowed archive choice; the vault variant is never permitted to fall back
/// to a legacy on-disk ArchiveStore under any circumstances.
#[derive(Clone, Copy)]
enum ArchiveSource<'a> {
    Legacy(&'a ArchiveStore),
    #[cfg(feature = "vault-mcp")]
    Vault(&'a mind_place_index::vault_archive::VaultCaptureStore),
}

/// This core intentionally borrows existing stores. It neither starts an HTTP
/// server nor owns an implicit always-authorized client identity.
pub struct IntegrationCore<'a> {
    archive: ArchiveSource<'a>,
    index: &'a IndexStore,
    security: &'a SecurityGate,
}

impl<'a> IntegrationCore<'a> {
    pub fn new(
        archive: &'a ArchiveStore,
        index: &'a IndexStore,
        security: &'a SecurityGate,
    ) -> Self {
        Self {
            archive: ArchiveSource::Legacy(archive),
            index,
            security,
        }
    }

    #[cfg(feature = "vault-mcp")]
    pub fn new_vault(
        archive: &'a mind_place_index::vault_archive::VaultCaptureStore,
        index: &'a IndexStore,
        security: &'a SecurityGate,
    ) -> Self {
        Self {
            archive: ArchiveSource::Vault(archive),
            index,
            security,
        }
    }

    /// Authorization MUST be supplied by the trusted Phase 3B caller and
    /// rechecked for every operation, between source reads and before the
    /// complete response is returned. Failure discards the entire batch.
    /// The callback must check the client's current read capability, not a
    /// cached allow decision made at connection establishment.
    pub fn execute_batch(
        &self,
        batch: &ToolBatch,
        authorize_read: impl FnMut() -> Result<()>,
    ) -> Result<ToolBatchResponse> {
        self.execute_batch_visible(batch, authorize_read, &mut |_: &str| Ok(true))
    }

    /// MP-9C: as `execute_batch`, with the caller's current source authority.
    /// `memory_search` drops hidden sources before ranking truncation instead
    /// of failing the batch, so a stale index cannot act as an existence
    /// oracle for redacted content. Context building consults the archive's
    /// own authority (vault) the same way.
    pub fn execute_batch_visible(
        &self,
        batch: &ToolBatch,
        authorize_read: impl FnMut() -> Result<()>,
        visible: &mut (impl mind_place_index::SourceVisibility + ?Sized),
    ) -> Result<ToolBatchResponse> {
        self.execute_batch_scoped(batch, authorize_read, visible, None)
    }

    /// MP-7MCP-02: as `execute_batch_visible`, restricted to a server-derived
    /// allow-list of source ids (a client's read grants, sorted). `None` is the
    /// unscoped owner/internal path; `Some(&[])` denies everything. Search and
    /// context apply the allow-list in SQL before ranking and `LIMIT`; an exact
    /// fetch of an ungranted source fails exactly like an unknown source, so
    /// neither reveals whether it exists. The scope never comes from a request.
    pub fn execute_batch_scoped(
        &self,
        batch: &ToolBatch,
        authorize_read: impl FnMut() -> Result<()>,
        visible: &mut (impl mind_place_index::SourceVisibility + ?Sized),
        scope: Option<&[String]>,
    ) -> Result<ToolBatchResponse> {
        let scope = allow_set(scope);
        self.execute_batch_disclosing(
            Disclosure::Local,
            None,
            batch,
            authorize_read,
            visible,
            BatchScope::internal(scope.as_ref()),
        )
    }

    /// Executes a batch against both archive/index and authoritative state so
    /// read-only topic planning and compact curation indexes enforce grants.
    pub fn execute_batch_with_state(
        &self,
        state: &mind_place_state::StateStore,
        batch: &ToolBatch,
        authorize_read: impl FnMut() -> Result<()>,
        visible: &mut (impl mind_place_index::SourceVisibility + ?Sized),
        scope: Option<&[String]>,
    ) -> Result<ToolBatchResponse> {
        let scope = allow_set(scope);
        self.execute_batch_disclosing(
            Disclosure::Local,
            Some(state),
            batch,
            authorize_read,
            visible,
            BatchScope::internal(scope.as_ref()),
        )
    }

    pub(crate) fn execute_batch_disclosing(
        &self,
        disclosure: Disclosure,
        state: Option<&mind_place_state::StateStore>,
        batch: &ToolBatch,
        mut authorize_read: impl FnMut() -> Result<()>,
        visible: &mut (impl mind_place_index::SourceVisibility + ?Sized),
        batch_scope: BatchScope<'_>,
    ) -> Result<ToolBatchResponse> {
        let scope = batch_scope.source_scope();
        if batch.calls.is_empty() || batch.calls.len() > MAX_BATCH_CALLS {
            return Err(IntegrationError::InvalidRequest);
        }
        let encoded = serde_json::to_vec(batch).map_err(|_| IntegrationError::Serialization)?;
        if encoded.len() > MAX_REQUEST_BYTES {
            return Err(IntegrationError::ResourceLimit);
        }
        // Held until the complete response is returned (re-entrant when the
        // credentialed caller already holds it), so no redaction can commit
        // between a visibility decision and the emitted result.
        let _privacy = self.disclosure_fence()?;
        let lease = self.security.require_unlocked()?;
        self.check(lease, &mut authorize_read)?;
        let mut results = Vec::with_capacity(batch.calls.len());
        for call in &batch.calls {
            self.check(lease, &mut authorize_read)?;
            if !call.arguments.is_object() {
                return Err(IntegrationError::InvalidArguments);
            }
            let result = match call.name {
                ToolName::MemorySearch => {
                    let request: RetrievalRequest = serde_json::from_value(call.arguments.clone())
                        .map_err(|_| IntegrationError::InvalidArguments)?;
                    let mut found = self.index.retrieve_scoped(&request, &mut *visible, scope)?;
                    let mut shielded = None;
                    if disclosure == Disclosure::Remote {
                        // The index snippet is cut and highlighted from
                        // unmasked text, so a secret could slip through in
                        // pieces. Replace it with one cut from the masked
                        // whole message.
                        let mut check = || self.check_index(lease, &mut authorize_read);
                        shielded = Some(self.mask_remote_snippets(
                            &mut found.hits,
                            &request.queries,
                            &mut check,
                        )?);
                    }
                    let mut value =
                        serde_json::to_value(found).map_err(|_| IntegrationError::Serialization)?;
                    if let Some(masked) = shielded {
                        value["secret_shield"] = serde_json::json!({"masked": masked});
                        // bm25 statistics cover the whole index, private
                        // chats included, so no score number leaves a remote
                        // reply (MP-ADR-018 Amendment 2). Hit order stays.
                        remote_read::strip_scores(&mut value);
                    }
                    value
                }
                ToolName::MemoryFetch => {
                    let request: FetchRequest = serde_json::from_value(call.arguments.clone())
                        .map_err(|_| IntegrationError::InvalidArguments)?;
                    if disclosure == Disclosure::Remote {
                        // No whole-revision reads and a smaller byte cap.
                        remote_read::check_cloud_fetch(&request)?;
                    }
                    // Indistinguishable from an unknown source id.
                    if !scope.permits(&request.source_id) {
                        return Err(IntegrationError::Index(IndexError::InvalidQuery));
                    }
                    // Amendment A §3.3: a forgotten source fails exactly like
                    // an unknown one, before any stale index row is followed.
                    if batch_scope.conceals_hidden_ids()
                        && is_canonical_source_id(&request.source_id)
                        && !visible.is_visible(&request.source_id)?
                    {
                        return Err(IntegrationError::Index(IndexError::InvalidQuery));
                    }
                    let mut check = || self.check_index(lease, &mut authorize_read);
                    // Remote replies mask each whole message before the
                    // client's budget and cursor choose any bytes of it.
                    let masked = std::cell::Cell::new(0usize);
                    let mask = |text: &str| {
                        let (shown, count) = secret_shield::mask_text(text);
                        masked.set(masked.get() + count);
                        shown
                    };
                    let remote = disclosure == Disclosure::Remote;
                    let fetched = match self.archive {
                        ArchiveSource::Legacy(archive) if remote => self
                            .index
                            .fetch_viewed_with_check(archive, &request, &mut check, &mask)?,
                        ArchiveSource::Legacy(archive) => {
                            self.index.fetch_with_check(archive, &request, &mut check)?
                        }
                        #[cfg(feature = "vault-mcp")]
                        ArchiveSource::Vault(archive) if remote => self
                            .index
                            .fetch_vault_viewed_with_check(archive, &request, &mut check, &mask)?,
                        #[cfg(feature = "vault-mcp")]
                        ArchiveSource::Vault(archive) => self
                            .index
                            .fetch_vault_with_check(archive, &request, &mut check)?,
                    };
                    let mut value = serde_json::to_value(fetched)
                        .map_err(|_| IntegrationError::Serialization)?;
                    if remote {
                        value["secret_shield"] = serde_json::json!({"masked": masked.get()});
                    }
                    value
                }
                ToolName::ContextBuild => {
                    let request: ContextRequest = serde_json::from_value(call.arguments.clone())
                        .map_err(|_| IntegrationError::InvalidArguments)?;
                    let mut check = || self.check_index(lease, &mut authorize_read);
                    let context = match (self.archive, scope) {
                        (ArchiveSource::Legacy(archive), SourceScope::All) => self
                            .index
                            .build_context_with_check(archive, &request, &mut check)?,
                        (
                            ArchiveSource::Legacy(archive),
                            SourceScope::Only(_) | SourceScope::Except(_),
                        ) => self.index.build_context_scoped_with_check(
                            archive, &request, scope, &mut check,
                        )?,
                        #[cfg(feature = "vault-mcp")]
                        (ArchiveSource::Vault(archive), SourceScope::All) => self
                            .index
                            .build_context_vault_with_check(archive, &request, &mut check)?,
                        #[cfg(feature = "vault-mcp")]
                        (
                            ArchiveSource::Vault(archive),
                            SourceScope::Only(_) | SourceScope::Except(_),
                        ) => self.index.build_context_vault_scoped_with_check(
                            archive, &request, scope, &mut check,
                        )?,
                    };
                    serde_json::to_value(context).map_err(|_| IntegrationError::Serialization)?
                }
                ToolName::CurationPlan => {
                    let state = state.ok_or(IntegrationError::InvalidRequest)?;
                    let request: CurationPlanRequest =
                        serde_json::from_value(call.arguments.clone())
                            .map_err(|_| IntegrationError::InvalidArguments)?;
                    let plan = curation_gate::build_curation_plan_for(
                        self,
                        state,
                        &request,
                        &mut authorize_read,
                        visible,
                        batch_scope,
                    )?;
                    serde_json::to_value(plan).map_err(|_| IntegrationError::Serialization)?
                }
                ToolName::TopicIndex => {
                    let state = state.ok_or(IntegrationError::InvalidRequest)?;
                    let request: mind_place_state::TopicIndexRequest =
                        serde_json::from_value(call.arguments.clone())
                            .map_err(|_| IntegrationError::InvalidArguments)?;
                    let index = state
                        .topic_index(&request, scope)
                        .map_err(curation_gate::map_coverage_error)?;
                    serde_json::to_value(index).map_err(|_| IntegrationError::Serialization)?
                }
                ToolName::CuratedTopics => {
                    let state = state.ok_or(IntegrationError::InvalidRequest)?;
                    let request: mind_place_state::CuratedTopicsRequest =
                        serde_json::from_value(call.arguments.clone())
                            .map_err(|_| IntegrationError::InvalidArguments)?;
                    let topics = state
                        .curated_topics(&request, scope)
                        .map_err(curation_gate::map_coverage_error)?;
                    serde_json::to_value(topics).map_err(|_| IntegrationError::Serialization)?
                }
                ToolName::CuratedNode => {
                    let state = state.ok_or(IntegrationError::InvalidRequest)?;
                    let request: mind_place_state::CuratedNodeReadRequest =
                        serde_json::from_value(call.arguments.clone())
                            .map_err(|_| IntegrationError::InvalidArguments)?;
                    let node = state
                        .curated_node_read(&request, scope)
                        .map_err(curation_gate::map_coverage_error)?;
                    serde_json::to_value(node).map_err(|_| IntegrationError::Serialization)?
                }
                ToolName::CuratedEdges => {
                    let state = state.ok_or(IntegrationError::InvalidRequest)?;
                    let request: mind_place_state::CuratedEdgesRequest =
                        serde_json::from_value(call.arguments.clone())
                            .map_err(|_| IntegrationError::InvalidArguments)?;
                    let edges = state
                        .curated_edges(&request, scope)
                        .map_err(curation_gate::map_coverage_error)?;
                    serde_json::to_value(edges).map_err(|_| IntegrationError::Serialization)?
                }
            };
            self.check(lease, &mut authorize_read)?;
            results.push(ToolResponse {
                name: call.name,
                result,
            });
            if serde_json::to_vec(&results)
                .map_err(|_| IntegrationError::Serialization)?
                .len()
                > MAX_RESPONSE_BYTES
            {
                return Err(IntegrationError::ResourceLimit);
            }
        }
        self.check(lease, &mut authorize_read)?;
        Ok(ToolBatchResponse {
            schema_version: CONTRACT_VERSION,
            results,
        })
    }

    /// MP-9C shared privacy disclosure fence for the vault source. The legacy
    /// plaintext source cannot hold tombstones (redaction requires the vault)
    /// and its transport refuses to serve if one is ever found.
    pub fn disclosure_fence(
        &self,
    ) -> Result<Option<mind_place_security::vault_fence::PrivacyReadGuard>> {
        match self.archive {
            ArchiveSource::Legacy(_) => Ok(None),
            #[cfg(feature = "vault-mcp")]
            ArchiveSource::Vault(archive) => archive
                .disclosure_fence()
                .map(Some)
                .map_err(|_| IntegrationError::AccessDenied),
        }
    }

    /// MP-9C: reads fail closed with `StaleGeneration` while the derived index
    /// still holds a redacted source. Prune it through the vault's own sync
    /// (lease re-checked throughout) so the caller can retry once and the
    /// client never learns that a hidden source existed. Legacy plaintext
    /// archives cannot hold tombstones and have nothing to prune.
    pub(crate) fn prune_stale_projection(
        &self,
        state: &mind_place_state::StateStore,
        mut authorize_read: impl FnMut() -> Result<()>,
    ) -> Result<()> {
        let lease = self.security.require_unlocked()?;
        match self.archive {
            ArchiveSource::Legacy(_) => Err(IntegrationError::Index(IndexError::StaleGeneration)),
            #[cfg(feature = "vault-mcp")]
            ArchiveSource::Vault(archive) => {
                self.index.sync_vault_with_check(archive, state, || {
                    self.check_index(lease, &mut authorize_read)
                })?;
                Ok(())
            }
        }
    }

    fn check(
        &self,
        lease: UnlockLease,
        authorize_read: &mut impl FnMut() -> Result<()>,
    ) -> Result<()> {
        self.security.validate_lease(lease)?;
        authorize_read()?;
        self.security.validate_lease(lease)?;
        Ok(())
    }

    /// Cloud tier: sets each hit's snippet to one cut from the masked whole
    /// message (see [`remote_read::masked_snippet`]). Each revision is read
    /// and verified once; only the hit messages are masked and kept. A hit
    /// whose message cannot be read back keeps no snippet at all
    /// ([`REMOTE_SNIPPET`]); a failed authority or lease check fails the call.
    /// Returns how many replacements masking made in the hit messages.
    fn mask_remote_snippets(
        &self,
        hits: &mut [mind_place_index::RetrievalHit],
        queries: &[mind_place_index::QueryTerm],
        check: &mut impl FnMut() -> mind_place_index::Result<()>,
    ) -> Result<usize> {
        use std::collections::{BTreeMap, BTreeSet};
        type Revision = (String, String, String);
        let mut wanted: BTreeMap<Revision, BTreeSet<String>> = BTreeMap::new();
        for hit in hits.iter() {
            wanted
                .entry((
                    hit.source_id.clone(),
                    hit.archive_id.clone(),
                    hit.snapshot_id.clone(),
                ))
                .or_default()
                .insert(hit.message_id.clone());
        }
        let mut masked: BTreeMap<(Revision, String), String> = BTreeMap::new();
        let mut replaced = 0usize;
        for (revision, message_ids) in wanted {
            let (source_id, archive_id, snapshot_id) = &revision;
            let read = match self.archive {
                ArchiveSource::Legacy(archive) => self.index.read_verified_capture(
                    archive,
                    source_id,
                    archive_id,
                    snapshot_id,
                    &mut *check,
                ),
                #[cfg(feature = "vault-mcp")]
                ArchiveSource::Vault(archive) => self.index.read_verified_vault_capture(
                    archive,
                    source_id,
                    archive_id,
                    snapshot_id,
                    &mut *check,
                ),
            };
            let capture = match read {
                Ok(verified) => verified.conversation.capture,
                Err(IndexError::Revoked) => return Err(IndexError::Revoked.into()),
                Err(_) => continue,
            };
            for message in capture.messages {
                if message_ids.contains(&message.id) {
                    let (text, count) = secret_shield::mask_text(&message.text);
                    replaced += count;
                    masked.insert((revision.clone(), message.id), text);
                }
            }
        }
        check()?;
        for hit in hits.iter_mut() {
            let key = (
                (
                    hit.source_id.clone(),
                    hit.archive_id.clone(),
                    hit.snapshot_id.clone(),
                ),
                hit.message_id.clone(),
            );
            hit.snippet = match masked.get(&key) {
                Some(text) => remote_read::masked_snippet(text, queries),
                None => REMOTE_SNIPPET.to_owned(),
            };
        }
        Ok(replaced)
    }

    fn check_index(
        &self,
        lease: UnlockLease,
        authorize_read: &mut impl FnMut() -> Result<()>,
    ) -> mind_place_index::Result<()> {
        self.check(lease, authorize_read)
            .map_err(|_| IndexError::Revoked)
    }
}
