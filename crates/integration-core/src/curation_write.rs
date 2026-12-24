//! MP-R1-WP05 / WP05A: local-tier curated write tools (`topic_propose`,
//! `curation_submit`, `node_patch`).
//!
//! These are the only MCP tools that change state, and what they change is
//! narrow: they stage `asserted_by=model` records into the one staged
//! generation of a run this very client was issued by `curation_plan`. They
//! can never publish (owner-only), never touch raw evidence, and never reach
//! a topic, run, shard or source the credential was not given:
//!
//! - authority is the live `read` capability of an eligible local principal
//!   (accepted Amendment A to MP-7MCP-01): no per-topic grant, and never the
//!   legacy `write`/`admin` bits;
//! - the run is looked up under the caller's own client id, so another
//!   client's run id is indistinguishable from an unknown one;
//! - the plan is re-authenticated (HMAC) and bound to the caller's read
//!   scope, the shard must be one the plan lists (or the reserved `reconcile`
//!   shard), and every evidence span must resolve inside the shard window
//!   against the verified archive (WP04 gate);
//! - live authority is re-checked before each line and again inside the
//!   writer transaction, so a revoke, rotation, disable, `read` withdrawal or
//!   lock during the request wins.
//!
//! Eligibility is decided from the transport the request arrived on and the
//! stored client, never from anything the request body says. The hosted tunnel
//! helper dials the same loopback endpoint as local apps and so arrives on the
//! local tier; it is excluded by its reserved client name. The remote gateway
//! (MP-R1-WP08) is the cloud tier and is refused before any authority lookup.
use crate::curation_gate::{
    self, CurationPlan, RunSubmission, DEFAULT_MAX_CHARS_PER_SHARD, DEFAULT_MAX_MSGS_PER_SHARD,
    DEFAULT_PLAN_MAX_SHARDS, MAX_ALLOWED_CHARS_PER_SHARD, MAX_ALLOWED_MSGS_PER_SHARD,
};
use crate::{mcp, IntegrationCore, IntegrationError, ReadScope, Result, MAX_RESPONSE_BYTES};
use mind_place_state::{
    valid_cnf_slug, ClientCapability, CnfRecord, CurationProfile, GenerationStatus,
    StageTopicPackage, StateStore, TopicCoverageSummary, TopicMemberRole, TopicPackageTarget,
    TopicSourceMember, MAX_CNF_RECORD_BYTES, MAX_PACKAGE_SOURCES, MAX_RECORDS_PER_APPEND,
    MAX_SHARDS_PER_GENERATION,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashSet};

pub const MAX_SUBMIT_RECORDS: usize = MAX_RECORDS_PER_APPEND;
pub const MAX_MODEL_CHARS: usize = 128;
const DEFAULT_MODEL: &str = "unspecified";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteToolName {
    TopicPropose,
    CurationSubmit,
    NodePatch,
}

impl WriteToolName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::TopicPropose => "topic_propose",
            Self::CurationSubmit => "curation_submit",
            Self::NodePatch => "node_patch",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "topic_propose" => Some(Self::TopicPropose),
            "curation_submit" => Some(Self::CurationSubmit),
            "node_patch" => Some(Self::NodePatch),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WriteToolDefinition {
    pub name: WriteToolName,
    pub description: &'static str,
    pub input_schema: Value,
}

/// Machine-readable discovery contract of the write tools. Schemas stay flat
/// (no `oneOf`/`anyOf`/`allOf`, type arrays, `format` or exclusive bounds) so
/// strict function-calling clients accept them. Advertised only to eligible
/// local principals; serde/backend validation is authoritative.
pub fn write_tool_catalog() -> Vec<WriteToolDefinition> {
    vec![
        WriteToolDefinition {
            name: WriteToolName::TopicPropose,
            description: "Propose a new topic (name and slug) or attach chosen chats (source_ids) to an existing topic as one staged draft package for owner review, returning a sharded curation_plan. Nothing becomes active or published until the owner publishes.",
            input_schema: json!({
                "type": "object",
                "required": ["source_ids"],
                "additionalProperties": false,
                "properties": {
                    "topic_id": {"type": "string"},
                    "name": {"type": "string", "minLength": 1, "maxLength": 160},
                    "slug": {"type": "string", "minLength": 1, "maxLength": 64},
                    "description": {"type": "string", "maxLength": 4096},
                    "parent_topic_id": {"type": "string"},
                    "source_ids": {
                        "type": "array",
                        "items": {"type": "string"},
                        "minItems": 1,
                        "maxItems": MAX_PACKAGE_SOURCES
                    },
                    "include_covered": {"type": "boolean"},
                    "profile": {"enum": ["exact", "detailed", "brief"]},
                    "max_msgs_per_shard": {"type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_MSGS_PER_SHARD},
                    "max_chars_per_shard": {"type": "integer", "minimum": 1, "maximum": MAX_ALLOWED_CHARS_PER_SHARD},
                    "max_shards": {"type": "integer", "minimum": 1, "maximum": MAX_SHARDS_PER_GENERATION},
                    "model": {"type": "string", "maxLength": MAX_MODEL_CHARS}
                }
            }),
        },
        WriteToolDefinition {
            name: WriteToolName::CurationSubmit,
            description: "Stage curated-node records (CNF v1, one JSON object per entry) for ONE shard of a run returned by curation_plan or topic_propose. Each evidence item is {src, msg, quote, occurrence?} with a verbatim quote of message msg (Mind Place computes the span and digest), or {src, msg, span, sha, quote?}. Example record: {\"op\":\"upsert\",\"key\":\"<topic_slug>/decision/<slug>\",\"kind\":\"decision\",\"title\":\"...\",\"summary\":\"...\",\"evidence\":[{\"src\":\"src:v1:...\",\"msg\":3,\"quote\":\"exact words\"}]}. Records are evidence-checked against the archive and staged for owner review; nothing is published. Use shard_id \"reconcile\" for cross-shard merges and links. Returns accepted counts, rejected records with reasons, and base_rev conflicts.",
            input_schema: json!({
                "type": "object",
                "required": ["run_id", "shard_id", "records"],
                "additionalProperties": false,
                "properties": {
                    "run_id": {"type": "string"},
                    "shard_id": {"type": "string"},
                    "records": {
                        "type": "array",
                        "items": {"type": "string", "maxLength": MAX_CNF_RECORD_BYTES},
                        "minItems": 1,
                        "maxItems": MAX_SUBMIT_RECORDS
                    },
                    "model": {"type": "string", "maxLength": MAX_MODEL_CHARS}
                }
            }),
        },
        WriteToolDefinition {
            name: WriteToolName::NodePatch,
            description: "Stage a field patch of ONE existing curated node (by key and base_rev) within a shard of an issued run, with the evidence that supports the change. base_rev is the note's current revision and is at least 1; a note first staged in this same run is at revision 1. Same checks and staging as curation_submit; nothing is published.",
            input_schema: json!({
                "type": "object",
                "required": ["run_id", "shard_id", "key", "base_rev", "evidence"],
                "additionalProperties": false,
                "properties": {
                    "run_id": {"type": "string"},
                    "shard_id": {"type": "string"},
                    "key": {"type": "string"},
                    "base_rev": {"type": "integer", "minimum": 1},
                    "title": {"type": "string"},
                    "summary": {"type": "string"},
                    "body": {"type": "string"},
                    "clear_body": {"type": "boolean"},
                    "aliases": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
                    "evidence": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16,
                        "items": {
                            "type": "object",
                            "required": ["src", "msg"],
                            "additionalProperties": false,
                            "properties": {
                                "src": {"type": "string"},
                                "msg": {"type": "integer", "minimum": 0},
                                "span": {
                                    "type": "array",
                                    "items": {"type": "integer", "minimum": 0},
                                    "minItems": 2,
                                    "maxItems": 2
                                },
                                "sha": {"type": "string"},
                                "quote": {"type": "string"},
                                "occurrence": {"type": "integer", "minimum": 1}
                            }
                        }
                    },
                    "confidence": {"type": "number", "minimum": 0, "maximum": 1},
                    "model": {"type": "string", "maxLength": MAX_MODEL_CHARS}
                }
            }),
        },
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArgs {
    run_id: String,
    shard_id: String,
    records: Vec<Value>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchArgs {
    run_id: String,
    shard_id: String,
    key: String,
    base_rev: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    clear_body: bool,
    #[serde(default)]
    aliases: Option<Vec<String>>,
    // Either evidence form; the gate validates each item.
    evidence: Vec<Value>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TopicProposeArgs {
    #[serde(default)]
    topic_id: Option<String>,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    slug: Option<String>,
    #[serde(default)]
    description: Option<String>,
    #[serde(default)]
    parent_topic_id: Option<String>,
    source_ids: Vec<String>,
    #[serde(default)]
    include_covered: bool,
    #[serde(default)]
    profile: Option<CurationProfile>,
    #[serde(default)]
    max_msgs_per_shard: Option<usize>,
    #[serde(default)]
    max_chars_per_shard: Option<usize>,
    #[serde(default)]
    max_shards: Option<usize>,
    #[serde(default)]
    model: Option<String>,
}

struct Normalized {
    run_id: String,
    shard_id: String,
    lines: Vec<String>,
    model: String,
}

fn random_prefixed_id(prefix: &str) -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| IntegrationError::CredentialGeneration)?;
    let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    Ok(format!("{prefix}{hex}"))
}

fn normalize_model(model: Option<String>) -> Result<String> {
    let model = model.unwrap_or_else(|| DEFAULT_MODEL.to_owned());
    let model = model.trim();
    if model.is_empty()
        || model.chars().count() > MAX_MODEL_CHARS
        || model.chars().any(char::is_control)
    {
        return Err(IntegrationError::InvalidArguments);
    }
    Ok(model.to_owned())
}

fn normalize(tool: WriteToolName, arguments: &Value) -> Result<Normalized> {
    if !arguments.is_object() {
        return Err(IntegrationError::InvalidArguments);
    }
    match tool {
        WriteToolName::TopicPropose => unreachable!("topic_propose has its own request parser"),
        WriteToolName::CurationSubmit => {
            let args: SubmitArgs = serde_json::from_value(arguments.clone())
                .map_err(|_| IntegrationError::InvalidArguments)?;
            if args.records.is_empty() || args.records.len() > MAX_SUBMIT_RECORDS {
                return Err(IntegrationError::InvalidArguments);
            }
            let mut lines = Vec::with_capacity(args.records.len());
            for record in args.records {
                lines.push(match record {
                    Value::String(line) => line,
                    // A client that sends the record as an object is served
                    // as well; the gate parses the same canonical line.
                    Value::Object(_) => serde_json::to_string(&record)
                        .map_err(|_| IntegrationError::InvalidArguments)?,
                    _ => return Err(IntegrationError::InvalidArguments),
                });
            }
            Ok(Normalized {
                run_id: args.run_id,
                shard_id: args.shard_id,
                lines,
                model: normalize_model(args.model)?,
            })
        }
        WriteToolName::NodePatch => {
            let args: PatchArgs = serde_json::from_value(arguments.clone())
                .map_err(|_| IntegrationError::InvalidArguments)?;
            let record = CnfRecord::Patch {
                key: args.key,
                title: args.title,
                summary: args.summary,
                body: args.body,
                clear_body: args.clear_body,
                attrs: None,
                aliases: args.aliases,
                evidence: Vec::new(),
                confidence: args.confidence,
                base_rev: args.base_rev,
            };
            let mut record =
                serde_json::to_value(&record).map_err(|_| IntegrationError::InvalidArguments)?;
            record["evidence"] = Value::Array(args.evidence);
            let line =
                serde_json::to_string(&record).map_err(|_| IntegrationError::InvalidArguments)?;
            Ok(Normalized {
                run_id: args.run_id,
                shard_id: args.shard_id,
                lines: vec![line],
                model: normalize_model(args.model)?,
            })
        }
    }
}

/// Remembers a plan that `curation_plan` just issued to `client_id`, so only
/// that client can stage records for its run. Best effort and silent: a caller
/// that is not an eligible local principal, or that has no room for another
/// draft, causes no state write, and a failed registration only means the
/// credential cannot submit for that run. Returns whether the run was
/// registered.
pub fn register_issued_plan(
    state: &StateStore,
    tier: mcp::Tier<'_>,
    client_id: &str,
    plan: &Value,
) -> bool {
    let Ok(plan) = serde_json::from_value::<CurationPlan>(plan.clone()) else {
        return false;
    };
    let Ok(json) = serde_json::to_string(&plan) else {
        return false;
    };
    let eligible = crate::clients::is_eligible_local_principal(
        state,
        matches!(tier, mcp::Tier::Local),
        client_id,
    )
    .unwrap_or(false);
    state
        .register_curation_run(client_id, eligible, &plan.topic_id, &plan.run_id, &json)
        .unwrap_or(false)
}

/// Re-binds a `curation_plan(proposal: ...)` re-plan to the original package's
/// staged generation without allocating a new draft slot.
pub fn register_issued_package_replan(
    state: &StateStore,
    tier: mcp::Tier<'_>,
    client_id: &str,
    proposal_run_id: &str,
    plan: &Value,
) -> bool {
    let Ok(plan) = serde_json::from_value::<CurationPlan>(plan.clone()) else {
        return false;
    };
    let Ok(json) = serde_json::to_string(&plan) else {
        return false;
    };
    let eligible = crate::clients::is_eligible_local_principal(
        state,
        matches!(tier, mcp::Tier::Local),
        client_id,
    )
    .unwrap_or(false);
    state
        .register_curation_package_replan(client_id, eligible, proposal_run_id, &plan.run_id, &json)
        .unwrap_or(false)
}

impl IntegrationCore<'_> {
    /// Executes one credentialed curated-write call. Returns the receipt
    /// object (the caller wraps it in the untrusted-data envelope).
    pub fn execute_client_curation_write(
        &self,
        state: &StateStore,
        tier: mcp::Tier<'_>,
        credential: &str,
        tool: WriteToolName,
        arguments: &Value,
    ) -> Result<Value> {
        let _privacy = self.disclosure_fence()?;
        let lease = self.security.require_unlocked()?;
        let hash = crate::clients::credential_hash(credential)?;
        if !arguments.is_object() {
            return Err(IntegrationError::InvalidArguments);
        }

        // The credential and its policy revision in one consistent snapshot.
        // Anything unknown, ineligible or issued to a different client is the
        // same opaque denial.
        let local_listener = matches!(tier, mcp::Tier::Local);
        let scope = state
            .authorize_client_read_scope(&hash)?
            .ok_or(IntegrationError::AccessDenied)?;
        let eligible =
            crate::clients::is_eligible_local_principal(state, local_listener, &scope.client_id)?;
        let auth = state
            .authorize_client_curation(&hash, eligible)?
            .ok_or(IntegrationError::AccessDenied)?;
        if auth.client_id != scope.client_id || auth.policy_revision != scope.policy_revision {
            return Err(IntegrationError::AccessDenied);
        }

        if tool == WriteToolName::TopicPropose {
            return self.execute_topic_propose(state, lease, &hash, &auth, arguments);
        }

        let call = normalize(tool, arguments)?;
        // A caller at the open-draft cap is told so (413) when this call could
        // only have started another draft. Unknown and foreign run ids get the
        // same answer, so it says nothing about whose run an id is.
        let run = state.load_curation_run(&auth.client_id, &call.run_id)?;
        let has_draft = match &run {
            Some(run) => state
                .get_generation(&run.generation_id)?
                .is_some_and(|g| g.status == GenerationStatus::Staged),
            None => false,
        };
        if !has_draft && state.curation_draft_cap_reached(&auth.client_id)? {
            return Err(IntegrationError::ResourceLimit);
        }
        let run = run.ok_or(IntegrationError::AccessDenied)?;
        let plan: CurationPlan = serde_json::from_str(&run.plan_json)
            .map_err(|_| IntegrationError::Authority(mind_place_state::StateError::Corrupt))?;
        if plan.run_id != call.run_id || plan.topic_id != run.topic_id {
            return Err(IntegrationError::Authority(
                mind_place_state::StateError::Corrupt,
            ));
        }
        let read = ReadScope::AllVisible {
            client_id: auth.client_id.clone(),
        };

        let fence = mind_place_state::CurationWriteFence {
            client_id: &auth.client_id,
            policy_revision: auth.policy_revision,
            topic_id: &plan.topic_id,
            local_principal: true,
        };
        let live = || -> Result<()> {
            self.security.validate_lease(lease)?;
            if state
                .authorize_client_hash(&hash, ClientCapability::Read)?
                .as_deref()
                == Some(auth.client_id.as_str())
                && state.curation_write_fence_holds(&fence)?
            {
                Ok(())
            } else {
                Err(IntegrationError::AccessDenied)
            }
        };
        live()?;
        let receipt = curation_gate::stage_curation_run_submission(
            self,
            state,
            &RunSubmission {
                plan: &plan,
                shard_id: &call.shard_id,
                lines: &call.lines,
                client_id: &auth.client_id,
                policy_revision: auth.policy_revision,
                scope: &read,
                model_id: &call.model,
            },
            &mut || live(),
        )?;
        // Never disclose a receipt for a request that lost its authority.
        live()?;
        let value = serde_json::to_value(&receipt).map_err(|_| IntegrationError::Serialization)?;
        if serde_json::to_vec(&value)
            .map_err(|_| IntegrationError::Serialization)?
            .len()
            > MAX_RESPONSE_BYTES
        {
            return Err(IntegrationError::ResourceLimit);
        }
        Ok(value)
    }

    fn execute_topic_propose(
        &self,
        state: &StateStore,
        lease: mind_place_security::UnlockLease,
        hash: &str,
        auth: &mind_place_state::CurationWriteAuth,
        arguments: &Value,
    ) -> Result<Value> {
        if state.curation_draft_cap_reached(&auth.client_id)? {
            return Err(IntegrationError::ResourceLimit);
        }
        let args: TopicProposeArgs = serde_json::from_value(arguments.clone())
            .map_err(|_| IntegrationError::InvalidArguments)?;
        let model = normalize_model(args.model)?;
        let max_msgs = args
            .max_msgs_per_shard
            .unwrap_or(DEFAULT_MAX_MSGS_PER_SHARD);
        let max_chars = args
            .max_chars_per_shard
            .unwrap_or(DEFAULT_MAX_CHARS_PER_SHARD);
        let max_shards = args.max_shards.unwrap_or(DEFAULT_PLAN_MAX_SHARDS);
        if max_msgs == 0
            || max_msgs > MAX_ALLOWED_MSGS_PER_SHARD
            || max_chars == 0
            || max_chars > MAX_ALLOWED_CHARS_PER_SHARD
            || max_shards == 0
            || max_shards > MAX_SHARDS_PER_GENERATION
        {
            return Err(IntegrationError::InvalidArguments);
        }
        if args.source_ids.is_empty() || args.source_ids.len() > MAX_PACKAGE_SOURCES {
            return Err(IntegrationError::InvalidArguments);
        }
        let mut unique_set = BTreeSet::new();
        for src in &args.source_ids {
            if src.trim().is_empty() {
                return Err(IntegrationError::InvalidArguments);
            }
            unique_set.insert(src.clone());
        }
        let unique_sources: Vec<String> = unique_set.into_iter().collect();
        for src in &unique_sources {
            // `StateStore::source` returns Ok(None) for both unknown and
            // redacted sources, so existence is never disclosed.
            match state.source(src) {
                Ok(Some(_)) => {}
                Ok(None) | Err(mind_place_state::StateError::InvalidValue) => {
                    return Err(IntegrationError::InvalidArguments);
                }
                Err(err) => return Err(IntegrationError::Authority(err)),
            }
        }

        let profile = args.profile.unwrap_or(CurationProfile::Brief);
        let (coverage, owned_new_id, new_slug, new_name, new_parent, new_desc) =
            match (args.topic_id, args.name, args.slug) {
                (Some(topic_id), None, None) => {
                    if args.description.is_some() || args.parent_topic_id.is_some() {
                        return Err(IntegrationError::InvalidArguments);
                    }
                    let topic = state
                        .get_topic(&topic_id)
                        .map_err(curation_gate::map_coverage_error)?
                        .ok_or(IntegrationError::InvalidArguments)?;
                    let mut cov = state
                        .topic_coverage_scoped(&topic.id, mind_place_state::SourceScope::All)
                        .map_err(curation_gate::map_coverage_error)?;
                    let existing: HashSet<String> =
                        cov.members.iter().map(|m| m.source_id.clone()).collect();
                    let mut added = 0usize;
                    for src in &unique_sources {
                        if !existing.contains(src) {
                            cov.members.push(TopicSourceMember {
                                source_id: src.clone(),
                                role: TopicMemberRole::Member,
                                covered: false,
                                valid_from_ms: 0,
                            });
                            cov.total_sources += 1;
                            cov.uncovered_sources += 1;
                            added += 1;
                        }
                    }
                    if added == 0 {
                        return Err(IntegrationError::TopicProposalNoChanges);
                    }
                    cov.members.sort_by(|a, b| a.source_id.cmp(&b.source_id));
                    (cov, None, None, None, None, None)
                }
                (None, Some(name), Some(slug)) => {
                    valid_cnf_slug(&slug).map_err(curation_gate::map_coverage_error)?;
                    let trimmed_name = name.trim().to_owned();
                    if trimmed_name.is_empty()
                        || trimmed_name.chars().count() > 160
                        || trimmed_name.contains('\0')
                    {
                        return Err(IntegrationError::InvalidArguments);
                    }
                    let trimmed_desc = match args.description {
                        Some(d) => {
                            let td = d.trim().to_owned();
                            if td.is_empty() || td.len() > 4096 || td.contains('\0') {
                                return Err(IntegrationError::InvalidArguments);
                            }
                            Some(td)
                        }
                        None => None,
                    };
                    if let Some(parent_id) = args.parent_topic_id.as_deref() {
                        if state
                            .get_topic(parent_id)
                            .map_err(curation_gate::map_coverage_error)?
                            .is_none()
                        {
                            return Err(IntegrationError::InvalidArguments);
                        }
                    }
                    if state
                        .get_topic_by_slug(&slug)
                        .map_err(curation_gate::map_coverage_error)?
                        .is_some()
                    {
                        return Err(IntegrationError::InvalidArguments);
                    }
                    let topic_id = random_prefixed_id("topic:v1:")?;
                    let members = unique_sources
                        .iter()
                        .map(|src| TopicSourceMember {
                            source_id: src.clone(),
                            role: TopicMemberRole::Member,
                            covered: false,
                            valid_from_ms: 0,
                        })
                        .collect::<Vec<_>>();
                    let cov = TopicCoverageSummary {
                        topic_id: topic_id.clone(),
                        topic_slug: slug.clone(),
                        topic_title: trimmed_name.clone(),
                        total_sources: members.len(),
                        covered_sources: 0,
                        uncovered_sources: members.len(),
                        published_nodes: 0,
                        active_edges: 0,
                        members,
                    };
                    (
                        cov,
                        Some(topic_id),
                        Some(slug),
                        Some(trimmed_name),
                        args.parent_topic_id,
                        trimmed_desc,
                    )
                }
                _ => return Err(IntegrationError::InvalidArguments),
            };

        let read = ReadScope::AllVisible {
            client_id: auth.client_id.clone(),
        };
        let topic_id = coverage.topic_id.clone();
        let fence = mind_place_state::CurationWriteFence {
            client_id: &auth.client_id,
            policy_revision: auth.policy_revision,
            topic_id: &topic_id,
            local_principal: true,
        };
        let live = || -> Result<()> {
            self.security.validate_lease(lease)?;
            if state
                .authorize_client_hash(hash, ClientCapability::Read)?
                .as_deref()
                == Some(auth.client_id.as_str())
                && state.curation_write_fence_holds(&fence)?
            {
                Ok(())
            } else {
                Err(IntegrationError::AccessDenied)
            }
        };
        live()?;
        let mut visible = mind_place_index::AuthorityVisibility(state);
        let plan = curation_gate::plan_from_coverage(
            self,
            state,
            coverage,
            None,
            args.include_covered,
            profile,
            max_msgs,
            max_chars,
            max_shards,
            &mut || live(),
            &mut visible,
            crate::BatchScope::Client(&read),
        )?;
        let generation_id = random_prefixed_id("gen:v1:")?;
        let plan_json =
            serde_json::to_string(&plan).map_err(|_| IntegrationError::Serialization)?;
        let target = match (&owned_new_id, &new_slug, &new_name) {
            (Some(id), Some(slug), Some(name)) => TopicPackageTarget::New {
                id,
                slug,
                name,
                parent_topic_id: new_parent.as_deref(),
                description: new_desc.as_deref(),
            },
            _ => TopicPackageTarget::Existing {
                topic_id: &plan.topic_id,
            },
        };
        live()?;
        state
            .stage_topic_package(&StageTopicPackage {
                fence: mind_place_state::CurationWriteFence {
                    client_id: &auth.client_id,
                    policy_revision: auth.policy_revision,
                    topic_id: &topic_id,
                    local_principal: true,
                },
                generation_id: &generation_id,
                run_id: &plan.run_id,
                target,
                source_ids: &unique_sources,
                profile,
                model_id: &model,
                plan_json: &plan_json,
            })
            .map_err(curation_gate::map_stage_error)?;
        live()?;
        let value = serde_json::to_value(&plan).map_err(|_| IntegrationError::Serialization)?;
        if serde_json::to_vec(&value)
            .map_err(|_| IntegrationError::Serialization)?
            .len()
            > MAX_RESPONSE_BYTES
        {
            return Err(IntegrationError::ResourceLimit);
        }
        Ok(value)
    }
}
