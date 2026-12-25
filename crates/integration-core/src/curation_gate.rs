//! Curation planning, strict CNF v1 evidence/scope verification, and
//! parallel-shard key/alias convergence prior to staging or publishing a
//! generation in [`mind_place_state::StateStore`].

use crate::{ArchiveSource, BatchScope, IntegrationCore, IntegrationError, ReadScope, Result};
use mind_place_index::{CurrentRevisionRef, IndexError, SourceVisibility, VerifiedIndexedCapture};
use mind_place_state::{
    AssertionSource, AttrValue, CnfRecord, CuratedEdgeRel, CuratedKey, CuratedNodeKind,
    CuratedNodeStatus, CurationProfile, EvidenceSpan, GenerationStatus, NewCurationGeneration,
    PublishedGenerationReceipt, PublishedTopicSnapshot, SourceScope, StateError, StateStore,
    TopicCoverageCounts, TopicCoverageSummary, MAX_CNF_RECORD_BYTES, MAX_EVIDENCE_SPANS_PER_RECORD,
    MAX_NODE_ALIASES, MAX_NODE_ATTRS, MAX_NODE_BODY_BYTES, MAX_NODE_SUMMARY_CHARS,
    MAX_NODE_TITLE_CHARS, MAX_RECORDS_PER_APPEND, MAX_SHARDS_PER_GENERATION,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use zeroize::Zeroizing;

pub const DEFAULT_MAX_MSGS_PER_SHARD: usize = 40;
pub const MAX_ALLOWED_MSGS_PER_SHARD: usize = 2_000;
pub const DEFAULT_MAX_CHARS_PER_SHARD: usize = 32_000;
pub const MAX_ALLOWED_CHARS_PER_SHARD: usize = 400_000;
pub const DEFAULT_PLAN_MAX_SHARDS: usize = MAX_SHARDS_PER_GENERATION;
const MAX_SOURCE_FILTER_ITEMS: usize = 1_024;
const RECONCILE_SHARD_ID: &str = "reconcile";

fn default_max_msgs_per_shard() -> usize {
    DEFAULT_MAX_MSGS_PER_SHARD
}

fn default_max_chars_per_shard() -> usize {
    DEFAULT_MAX_CHARS_PER_SHARD
}

fn default_max_shards() -> usize {
    DEFAULT_PLAN_MAX_SHARDS
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CurationPlanRequest {
    pub topic: String,
    #[serde(default)]
    pub source_ids: Option<Vec<String>>,
    #[serde(default)]
    pub include_covered: bool,
    #[serde(default)]
    pub profile: Option<CurationProfile>,
    #[serde(default = "default_max_msgs_per_shard")]
    pub max_msgs_per_shard: usize,
    #[serde(default = "default_max_chars_per_shard")]
    pub max_chars_per_shard: usize,
    #[serde(default = "default_max_shards")]
    pub max_shards: usize,
    #[serde(default)]
    pub proposal: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct ShardSourceSlice {
    pub source_id: String,
    pub archive_id: String,
    pub snapshot_id: String,
    pub provider: String,
    pub title: String,
    pub captured_at: String,
    pub start_msg: usize,
    pub end_msg: usize,
    pub message_count: usize,
    pub char_count: usize,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CurationShard {
    pub shard_id: String,
    pub message_count: usize,
    pub char_count: usize,
    pub slices: Vec<ShardSourceSlice>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CurationPlan {
    pub run_id: String,
    pub plan_sha256: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope_digest: Option<String>,
    pub plan_mac: String,
    pub topic_id: String,
    pub topic_slug: String,
    pub profile: CurationProfile,
    pub total_topic_sources: usize,
    pub covered_sources: usize,
    pub uncovered_sources: usize,
    pub candidate_sources: usize,
    pub shard_count: usize,
    pub truncated: bool,
    pub shards: Vec<CurationShard>,
    /// What a client does with this plan. Guidance only: not part of the plan
    /// digest or MAC.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_step: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CurationSubmission {
    pub shard_id: String,
    pub lines: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CurationIngestRequest {
    pub plan: CurationPlan,
    pub generation_id: String,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub base_generation_id: Option<String>,
    /// Owner-only explicit publish trigger. Must remain `false` for scoped/MCP
    /// callers (`ingest_curation_submissions` refuses `publish: true` when
    /// `caller_scope.is_some()`).
    pub publish: bool,
    /// Client read grants when invoked on behalf of a scoped caller, or `None`
    /// for trusted local owner ingestion.
    pub caller_scope: Option<Vec<String>>,
    pub submissions: Vec<CurationSubmission>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RejectionReason {
    InvalidCnfFormat,
    LimitExceeded,
    BriefProfileForbidsBody,
    TopicMismatch,
    CrossTopicKey,
    RedactedSource,
    SourceNotInTopic,
    OutsideCallerScope,
    OutsideShardWindow,
    InvalidMessageIndex,
    SpanOutOfBounds,
    UnsupportedDigestAlgorithm,
    EvidenceDigestMismatch,
    MissingQuoteForExactProfile,
    QuoteMismatch,
    /// Quote-only evidence (`{src,msg,quote}`): the quote is blank.
    EmptyQuote,
    /// The quote is not a verbatim substring of the cited message.
    QuoteNotFound,
    /// The quote appears more than once and no `occurrence` was given.
    AmbiguousQuote,
    /// `occurrence` is larger than the number of matches.
    QuoteOccurrenceOutOfRange,
    DanglingTargetNode,
    TargetNodeKindMismatch,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct RejectedRecord {
    pub shard_id: String,
    pub line_index: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    pub reason: RejectionReason,
    pub detail: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ConflictReason {
    StaleBaseRevision,
    UnexpectedBaseRevision,
    TargetNodeNotActive,
    AliasTargetRevisionMismatch,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct PendingConflict {
    pub shard_id: String,
    pub line_index: usize,
    pub original_key: String,
    pub resolved_key: String,
    pub op: String,
    pub declared_base_rev: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub live_rev: Option<i64>,
    pub reason: ConflictReason,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct MergedNodeNotice {
    pub shard_id: String,
    pub line_index: usize,
    pub original_key: String,
    pub resolved_key: String,
    pub matched_via: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CurationIngestReceipt {
    pub run_id: String,
    pub topic_id: String,
    pub topic_slug: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generation_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<GenerationStatus>,
    pub accepted_ops: usize,
    pub raw_valid_records: usize,
    pub converged_merges: Vec<MergedNodeNotice>,
    pub rejected_items: Vec<RejectedRecord>,
    pub pending_conflicts: Vec<PendingConflict>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub published_receipt: Option<PublishedGenerationReceipt>,
    pub coverage: TopicCoverageCounts,
}

/// Returned with every plan so an agent can continue with MCP tools alone.
const PLAN_NEXT_STEP: &str = "For each shard: read its messages with memory_fetch (source_id, archive_id, snapshot_id, granularity \"revision\", cursor {message_index: start_msg, byte_offset: 0}) and stop before end_msg. Then call curation_submit with this run_id and the shard_id. Cite evidence as {src: source_id, msg: message_index, quote: \"<exact words>\"}; add occurrence only when the words repeat. Nothing is published until the owner publishes it in Mind Place.";

/// Computes canonical CNF v1 SHA-256 evidence digest over UTF-8 excerpt bytes.
pub fn sha256_span_digest(excerpt: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(excerpt.as_bytes()))
}

/// Extracts a `[start_char, end_char)` Unicode scalar substring from `text`.
pub fn extract_char_span(text: &str, start_char: i64, end_char: i64) -> Option<&str> {
    if start_char < 0 || end_char <= start_char {
        return None;
    }
    let start = usize::try_from(start_char).ok()?;
    let end = usize::try_from(end_char).ok()?;
    let mut byte_start = None;
    let mut byte_end = None;
    for (idx, (offset, ch)) in text.char_indices().enumerate() {
        if idx == start {
            byte_start = Some(offset);
        }
        let next_idx = idx + 1;
        if next_idx == end {
            byte_end = Some(offset + ch.len_utf8());
            break;
        }
    }
    match (byte_start, byte_end) {
        (Some(s), Some(e)) if s < e && e <= text.len() => Some(&text[s..e]),
        _ => None,
    }
}

fn update_len_prefixed(hash: &mut Sha256, part: &[u8]) {
    hash.update((part.len() as u64).to_be_bytes());
    hash.update(part);
}

/// Computes deterministic content SHA-256 over a planned shard layout.
pub fn compute_plan_sha256(
    topic_id: &str,
    topic_slug: &str,
    profile: CurationProfile,
    shards: &[CurationShard],
) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curation-plan:v1\0");
    update_len_prefixed(&mut hash, topic_id.as_bytes());
    update_len_prefixed(&mut hash, topic_slug.as_bytes());
    update_len_prefixed(&mut hash, profile.as_str().as_bytes());
    hash.update((shards.len() as u64).to_be_bytes());
    for shard in shards {
        update_len_prefixed(&mut hash, shard.shard_id.as_bytes());
        hash.update((shard.slices.len() as u64).to_be_bytes());
        for slice in &shard.slices {
            update_len_prefixed(&mut hash, slice.source_id.as_bytes());
            update_len_prefixed(&mut hash, slice.archive_id.as_bytes());
            update_len_prefixed(&mut hash, slice.snapshot_id.as_bytes());
            update_len_prefixed(&mut hash, slice.provider.as_bytes());
            hash.update((slice.start_msg as u64).to_be_bytes());
            hash.update((slice.end_msg as u64).to_be_bytes());
            hash.update((slice.message_count as u64).to_be_bytes());
            hash.update((slice.char_count as u64).to_be_bytes());
        }
    }
    format!("{:x}", hash.finalize())
}

fn compute_scope_digest(scope: &[String]) -> String {
    let unique: BTreeSet<&str> = scope.iter().map(String::as_str).collect();
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curation-scope:v1\0");
    hash.update((unique.len() as u64).to_be_bytes());
    for source_id in unique {
        update_len_prefixed(&mut hash, source_id.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

/// Scope digest of a read-all plan (Amendment A §3.2): its own domain, bound
/// to the client, so a plan issued under one scope kind never authenticates
/// under the other. Chats saved later do not invalidate it (shards are fixed).
fn compute_all_visible_digest(client_id: &str) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curation-scope:all-visible:v1\0");
    update_len_prefixed(&mut hash, client_id.as_bytes());
    format!("{:x}", hash.finalize())
}

fn read_scope_digest(read: &ReadScope) -> String {
    match read {
        ReadScope::AllVisible { client_id } => compute_all_visible_digest(client_id),
        ReadScope::Sources(sources) => {
            compute_scope_digest(&sources.iter().cloned().collect::<Vec<_>>())
        }
        // Never issued a plan (refused above); a digest of its own, so it can
        // match no plan of another scope.
        ReadScope::AllExceptPrivate { .. } => "all-except-private".to_owned(),
    }
}

fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> [u8; 32] {
    let mut ipad = Zeroizing::new([0x36u8; 64]);
    let mut opad = Zeroizing::new([0x5cu8; 64]);
    for i in 0..32 {
        ipad[i] ^= key[i];
        opad[i] ^= key[i];
    }
    let mut inner = Sha256::new();
    inner.update(&*ipad);
    inner.update(message);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&*opad);
    outer.update(inner_digest);
    let mut tag = [0u8; 32];
    tag.copy_from_slice(&outer.finalize());
    tag
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[allow(clippy::too_many_arguments)]
fn compute_plan_mac(
    key: &[u8; 32],
    run_id: &str,
    plan_sha256: &str,
    scope_digest: Option<&str>,
    topic_id: &str,
    topic_slug: &str,
    profile: CurationProfile,
    shards: &[CurationShard],
) -> String {
    let mut payload = Vec::with_capacity(256);
    let push = |buf: &mut Vec<u8>, bytes: &[u8]| {
        buf.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
        buf.extend_from_slice(bytes);
    };
    payload.extend_from_slice(b"mind-place:curation-plan-mac:v1\0");
    push(&mut payload, run_id.as_bytes());
    push(&mut payload, plan_sha256.as_bytes());
    push(&mut payload, scope_digest.unwrap_or("owner").as_bytes());
    push(&mut payload, topic_id.as_bytes());
    push(&mut payload, topic_slug.as_bytes());
    push(&mut payload, profile.as_str().as_bytes());
    payload.extend_from_slice(&(shards.len() as u64).to_be_bytes());
    for shard in shards {
        push(&mut payload, shard.shard_id.as_bytes());
        payload.extend_from_slice(&(shard.slices.len() as u64).to_be_bytes());
        for slice in &shard.slices {
            push(&mut payload, slice.source_id.as_bytes());
            push(&mut payload, slice.archive_id.as_bytes());
            push(&mut payload, slice.snapshot_id.as_bytes());
            push(&mut payload, slice.provider.as_bytes());
            payload.extend_from_slice(&(slice.start_msg as u64).to_be_bytes());
            payload.extend_from_slice(&(slice.end_msg as u64).to_be_bytes());
            payload.extend_from_slice(&(slice.message_count as u64).to_be_bytes());
            payload.extend_from_slice(&(slice.char_count as u64).to_be_bytes());
        }
    }
    let tag = hmac_sha256(key, &payload);
    let hex: String = tag.iter().map(|b| format!("{b:02x}")).collect();
    format!("hmac-sha256:{hex}")
}

pub(crate) fn map_coverage_error(err: StateError) -> IntegrationError {
    match err {
        StateError::InvalidValue => IntegrationError::InvalidArguments,
        other => IntegrationError::Authority(other),
    }
}

/// Builds a deterministic sharded curation plan over visible, in-scope topic
/// sources with bounded message/character windows per shard.
pub fn build_curation_plan(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    request: &CurationPlanRequest,
    authorize_read: &mut impl FnMut() -> Result<()>,
    visible: &mut (impl SourceVisibility + ?Sized),
    scope: Option<&[String]>,
) -> Result<CurationPlan> {
    let scope: Option<BTreeSet<String>> = scope.map(|ids| ids.iter().cloned().collect());
    build_curation_plan_for(
        core,
        state,
        request,
        authorize_read,
        visible,
        BatchScope::internal(scope.as_ref()),
    )
}

pub(crate) fn build_curation_plan_for(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    request: &CurationPlanRequest,
    authorize_read: &mut impl FnMut() -> Result<()>,
    visible: &mut (impl SourceVisibility + ?Sized),
    batch_scope: BatchScope<'_>,
) -> Result<CurationPlan> {
    // A web app never plans curation, even if a transport let one ask.
    if matches!(
        batch_scope,
        BatchScope::Client(ReadScope::AllExceptPrivate { .. })
    ) {
        return Err(IntegrationError::AccessDenied);
    }
    let scope = batch_scope.source_scope();
    if request.topic.trim().is_empty()
        || request.max_msgs_per_shard == 0
        || request.max_msgs_per_shard > MAX_ALLOWED_MSGS_PER_SHARD
        || request.max_chars_per_shard == 0
        || request.max_chars_per_shard > MAX_ALLOWED_CHARS_PER_SHARD
        || request.max_shards == 0
        || request.max_shards > MAX_SHARDS_PER_GENERATION
    {
        return Err(IntegrationError::InvalidArguments);
    }
    if let Some(filter) = request.source_ids.as_ref() {
        if filter.len() > MAX_SOURCE_FILTER_ITEMS {
            return Err(IntegrationError::InvalidArguments);
        }
    }

    let (coverage, profile) = if let Some(proposal_run_id) = request.proposal.as_deref() {
        if proposal_run_id.trim().is_empty() {
            return Err(IntegrationError::InvalidArguments);
        }
        let client_id = match batch_scope {
            BatchScope::Client(ReadScope::AllVisible { client_id }) => client_id.as_str(),
            _ => return Err(IntegrationError::InvalidArguments),
        };
        let run = state
            .load_curation_run(client_id, proposal_run_id)?
            .ok_or(IntegrationError::InvalidArguments)?;
        let pkg_gen_id = run
            .package_generation_id
            .as_deref()
            .ok_or(IntegrationError::InvalidArguments)?;
        let generation = state
            .get_generation(pkg_gen_id)?
            .ok_or(IntegrationError::InvalidArguments)?;
        if generation.status != GenerationStatus::Staged {
            return Err(IntegrationError::InvalidArguments);
        }
        if let Some(req_profile) = request.profile {
            if req_profile != generation.profile {
                return Err(IntegrationError::InvalidArguments);
            }
        }
        let cov = state
            .topic_coverage_for_package(client_id, pkg_gen_id, scope)
            .map_err(map_coverage_error)?;
        let requested = request.topic.trim();
        if requested != cov.topic_id && requested != cov.topic_slug {
            return Err(IntegrationError::InvalidArguments);
        }
        (cov, generation.profile)
    } else {
        let cov = state
            .topic_coverage_scoped(&request.topic, scope)
            .map_err(map_coverage_error)?;
        (cov, request.profile.unwrap_or(CurationProfile::Brief))
    };

    plan_from_coverage(
        core,
        state,
        coverage,
        request.source_ids.as_deref(),
        request.include_covered,
        profile,
        request.max_msgs_per_shard,
        request.max_chars_per_shard,
        request.max_shards,
        authorize_read,
        visible,
        batch_scope,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn plan_from_coverage(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    coverage: TopicCoverageSummary,
    source_ids: Option<&[String]>,
    include_covered: bool,
    profile: CurationProfile,
    max_msgs_per_shard: usize,
    max_chars_per_shard: usize,
    max_shards: usize,
    authorize_read: &mut impl FnMut() -> Result<()>,
    visible: &mut (impl SourceVisibility + ?Sized),
    batch_scope: BatchScope<'_>,
) -> Result<CurationPlan> {
    let filter_set =
        source_ids.map(|items| items.iter().map(String::as_str).collect::<BTreeSet<_>>());
    let candidate_ids: Vec<String> = coverage
        .members
        .iter()
        .filter(|member| include_covered || !member.covered)
        .filter(|member| {
            filter_set
                .as_ref()
                .is_none_or(|allow| allow.contains(member.source_id.as_str()))
        })
        .map(|member| member.source_id.clone())
        .collect();

    let mut revisions = core
        .index
        .current_revisions_for_sources(&candidate_ids, visible)?;
    revisions.sort_by(|a, b| a.source_id.cmp(&b.source_id));

    let lease = core.security.require_unlocked()?;
    let mut slices = Vec::new();
    for rev in &revisions {
        let verified = read_verified_capture_checked(core, rev, lease, authorize_read)?;
        let msgs = &verified.conversation.capture.messages;
        partition_message_slices(
            rev,
            msgs.iter().map(|m| m.text.chars().count()),
            max_msgs_per_shard,
            max_chars_per_shard,
            &mut slices,
        );
    }

    let (shards, truncated) =
        pack_slices_into_shards(slices, max_msgs_per_shard, max_chars_per_shard, max_shards);
    let plan_sha256 =
        compute_plan_sha256(&coverage.topic_id, &coverage.topic_slug, profile, &shards);
    let run_id = format!("run:v1:{}", &plan_sha256[..24]);
    let scope_digest = match batch_scope {
        BatchScope::Owner => None,
        BatchScope::Allow(sources) => Some(compute_scope_digest(
            &sources.iter().cloned().collect::<Vec<_>>(),
        )),
        BatchScope::Client(read) => Some(read_scope_digest(read)),
    };
    // A client held to per-source grants (the hosted tunnel) can never submit,
    // so its planning stays a pure read: it never creates the install's plan
    // key. Without one its plan is tagged with a throwaway key.
    let mac_key = match batch_scope {
        BatchScope::Client(ReadScope::Sources(_)) => match state.read_plan_mac_key()? {
            Some(key) => key,
            None => {
                let mut key = Zeroizing::new([0u8; 32]);
                getrandom::fill(&mut *key).map_err(|_| IntegrationError::CredentialGeneration)?;
                key
            }
        },
        _ => state.plan_mac_key()?,
    };
    let plan_mac = compute_plan_mac(
        &mac_key,
        &run_id,
        &plan_sha256,
        scope_digest.as_deref(),
        &coverage.topic_id,
        &coverage.topic_slug,
        profile,
        &shards,
    );

    Ok(CurationPlan {
        run_id,
        plan_sha256,
        scope_digest,
        plan_mac,
        topic_id: coverage.topic_id,
        topic_slug: coverage.topic_slug,
        profile,
        total_topic_sources: coverage.total_sources,
        covered_sources: coverage.covered_sources,
        uncovered_sources: coverage.uncovered_sources,
        candidate_sources: candidate_ids.len(),
        shard_count: shards.len(),
        truncated,
        shards,
        next_step: Some(PLAN_NEXT_STEP.to_owned()),
    })
}

fn read_verified_capture_checked(
    core: &IntegrationCore<'_>,
    rev: &CurrentRevisionRef,
    lease: mind_place_security::UnlockLease,
    authorize_read: &mut impl FnMut() -> Result<()>,
) -> Result<VerifiedIndexedCapture> {
    let mut check = || core.check_index(lease, authorize_read);
    let verified = match core.archive {
        ArchiveSource::Legacy(archive) => core.index.read_verified_capture(
            archive,
            &rev.source_id,
            &rev.archive_id,
            &rev.snapshot_id,
            &mut check,
        )?,
        #[cfg(feature = "vault-mcp")]
        ArchiveSource::Vault(archive) => core.index.read_verified_vault_capture(
            archive,
            &rev.source_id,
            &rev.archive_id,
            &rev.snapshot_id,
            &mut check,
        )?,
    };
    Ok(verified)
}

fn read_verified_slice_checked(
    core: &IntegrationCore<'_>,
    slice: &ShardSourceSlice,
    lease: mind_place_security::UnlockLease,
) -> Result<VerifiedIndexedCapture> {
    let mut check = || {
        core.security
            .validate_lease(lease)
            .map_err(|_| IndexError::Revoked)
    };
    let verified = match core.archive {
        ArchiveSource::Legacy(archive) => core.index.read_verified_capture(
            archive,
            &slice.source_id,
            &slice.archive_id,
            &slice.snapshot_id,
            &mut check,
        )?,
        #[cfg(feature = "vault-mcp")]
        ArchiveSource::Vault(archive) => core.index.read_verified_vault_capture(
            archive,
            &slice.source_id,
            &slice.archive_id,
            &slice.snapshot_id,
            &mut check,
        )?,
    };
    Ok(verified)
}

fn partition_message_slices(
    rev: &CurrentRevisionRef,
    msg_char_lens: impl Iterator<Item = usize>,
    max_msgs: usize,
    max_chars: usize,
    out: &mut Vec<ShardSourceSlice>,
) {
    let lens: Vec<usize> = msg_char_lens.collect();
    if lens.is_empty() {
        return;
    }
    let mut start = 0usize;
    while start < lens.len() {
        let mut end = start;
        let mut chars = 0usize;
        while end < lens.len() && (end - start) < max_msgs {
            let next_chars = chars.saturating_add(lens[end]);
            if end > start && next_chars > max_chars {
                break;
            }
            chars = next_chars;
            end += 1;
            if chars >= max_chars {
                break;
            }
        }
        out.push(ShardSourceSlice {
            source_id: rev.source_id.clone(),
            archive_id: rev.archive_id.clone(),
            snapshot_id: rev.snapshot_id.clone(),
            provider: rev.provider.clone(),
            title: rev.title.clone(),
            captured_at: rev.captured_at.clone(),
            start_msg: start,
            end_msg: end,
            message_count: end - start,
            char_count: chars,
        });
        start = end;
    }
}

fn pack_slices_into_shards(
    slices: Vec<ShardSourceSlice>,
    max_msgs: usize,
    max_chars: usize,
    max_shards: usize,
) -> (Vec<CurationShard>, bool) {
    let mut shards: Vec<CurationShard> = Vec::new();
    let mut cur_slices: Vec<ShardSourceSlice> = Vec::new();
    let mut cur_msgs = 0usize;
    let mut cur_chars = 0usize;
    let mut truncated = false;

    for slice in slices {
        let exceeds = !cur_slices.is_empty()
            && (cur_msgs + slice.message_count > max_msgs
                || cur_chars.saturating_add(slice.char_count) > max_chars);
        if exceeds {
            let shard_idx = shards.len() + 1;
            shards.push(CurationShard {
                shard_id: format!("shard-{shard_idx:03}"),
                message_count: cur_msgs,
                char_count: cur_chars,
                slices: std::mem::take(&mut cur_slices),
            });
            cur_msgs = 0;
            cur_chars = 0;
            if shards.len() >= max_shards {
                truncated = true;
                break;
            }
        }
        cur_msgs += slice.message_count;
        cur_chars = cur_chars.saturating_add(slice.char_count);
        cur_slices.push(slice);
    }

    if !cur_slices.is_empty() && !truncated {
        if shards.len() >= max_shards {
            truncated = true;
        } else {
            let shard_idx = shards.len() + 1;
            shards.push(CurationShard {
                shard_id: format!("shard-{shard_idx:03}"),
                message_count: cur_msgs,
                char_count: cur_chars,
                slices: cur_slices,
            });
        }
    }

    (shards, truncated)
}

#[derive(Clone, Debug)]
struct VerifiedRecord {
    shard_id: String,
    line_index: usize,
    record: CnfRecord,
}

#[derive(Clone, Debug)]
struct PlannedOpSlot {
    target_shard: String,
    record: CnfRecord,
}

#[derive(Default)]
struct AliasDirectory {
    exact_published_aliases: BTreeMap<String, String>,
    /// `(kind, normalized_lower_token) -> Some(canonical_key)` if unique, `None` if ambiguous.
    tokens: BTreeMap<(CuratedNodeKind, String), Option<String>>,
}

impl AliasDirectory {
    fn from_snapshot(snapshot: &PublishedTopicSnapshot) -> Self {
        let mut dir = Self::default();
        for node in snapshot.nodes_by_key.values() {
            for alias in &node.aliases {
                dir.exact_published_aliases
                    .insert(alias.clone(), node.canonical_key.clone());
            }
            dir.register_node_tokens(
                node.kind,
                &node.canonical_key,
                &node.slug,
                &node.title,
                &node.aliases,
                true,
            );
        }
        dir
    }

    fn register_node_tokens(
        &mut self,
        kind: CuratedNodeKind,
        canonical_key: &str,
        slug: &str,
        title: &str,
        aliases: &[String],
        published_owner: bool,
    ) {
        let mut terms = vec![slug.to_owned(), title.to_owned()];
        terms.extend(aliases.iter().cloned());
        for raw in terms {
            let Some(norm) = normalize_token(&raw) else {
                continue;
            };
            self.insert_token(kind, norm, canonical_key, published_owner);
        }
    }

    fn insert_token(
        &mut self,
        kind: CuratedNodeKind,
        norm: String,
        owner_key: &str,
        published_owner: bool,
    ) {
        match self.tokens.get_mut(&(kind, norm.clone())) {
            None => {
                self.tokens.insert((kind, norm), Some(owner_key.to_owned()));
            }
            Some(Some(existing)) if existing == owner_key => {}
            Some(slot) => {
                // Ambiguous across distinct published nodes; never collapse two already
                // separate keys silently. When resolving an incoming batch, the caller
                // checks published nodes before accepting an ambiguous token.
                if published_owner {
                    *slot = None;
                }
            }
        }
    }

    fn resolve_candidate(
        &self,
        kind: CuratedNodeKind,
        key: &str,
        slug: &str,
        title: &str,
        aliases: &[String],
        published: &BTreeMap<String, mind_place_state::PublishedNodeHead>,
        known_batch_keys: &BTreeSet<String>,
    ) -> Option<(String, &'static str)> {
        if published.contains_key(key) || known_batch_keys.contains(key) {
            return Some((key.to_owned(), "key"));
        }

        for alias in aliases {
            if let Some(owner) = self.exact_published_aliases.get(alias.trim()) {
                if let Some(head) = published.get(owner) {
                    if head.kind == kind {
                        return Some((owner.clone(), "alias"));
                    }
                }
            }
        }

        let mut matches: BTreeMap<String, &'static str> = BTreeMap::new();
        for (source_tag, value) in [("slug", slug), ("title", title)] {
            if let Some(norm) = normalize_token(value) {
                if let Some(Some(owner)) = self.tokens.get(&(kind, norm)) {
                    matches.entry(owner.clone()).or_insert(source_tag);
                }
            }
        }
        for alias in aliases {
            if let Some(norm) = normalize_token(alias) {
                if let Some(Some(owner)) = self.tokens.get(&(kind, norm)) {
                    matches.entry(owner.clone()).or_insert("alias");
                }
            }
        }
        if matches.len() == 1 {
            return matches.into_iter().next();
        }
        None
    }
}

fn normalize_token(raw: &str) -> Option<String> {
    let mut collapsed = String::new();
    let mut prev_space = true;
    for ch in raw.trim().chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_alphanumeric() {
            collapsed.push(lower);
            prev_space = false;
        } else if !prev_space {
            collapsed.push(' ');
            prev_space = true;
        }
    }
    let trimmed = collapsed.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

/// Authenticates a plan against the install-local HMAC secret and verifies
/// its content integrity before any shard submission is inspected.
pub(crate) fn authenticate_plan(state: &StateStore, plan: &CurationPlan) -> Result<()> {
    let mac_key = state
        .read_plan_mac_key()?
        .ok_or(IntegrationError::AccessDenied)?;
    let expected_mac = compute_plan_mac(
        &mac_key,
        &plan.run_id,
        &plan.plan_sha256,
        plan.scope_digest.as_deref(),
        &plan.topic_id,
        &plan.topic_slug,
        plan.profile,
        &plan.shards,
    );
    if !constant_time_eq(expected_mac.as_bytes(), plan.plan_mac.as_bytes()) {
        return Err(IntegrationError::AccessDenied);
    }
    let expected_sha =
        compute_plan_sha256(&plan.topic_id, &plan.topic_slug, plan.profile, &plan.shards);
    if expected_sha != plan.plan_sha256 || plan.run_id != format!("run:v1:{}", &expected_sha[..24])
    {
        return Err(IntegrationError::AccessDenied);
    }
    Ok(())
}

/// Whether `read` is exactly the scope the plan was issued for.
pub(crate) fn plan_scope_matches(plan: &CurationPlan, read: &ReadScope) -> bool {
    plan.scope_digest.as_deref() == Some(read_scope_digest(read).as_str())
}

/// Verifies every submitted line of the given shards against the plan windows
/// and the verified archive. `live_check` runs before each line so a caller can
/// re-check live authority (policy revision, grants) while captures load.
#[allow(clippy::too_many_arguments)]
fn verify_submissions(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    snapshot: &PublishedTopicSnapshot,
    plan: &CurationPlan,
    submissions: &[CurationSubmission],
    caller_allow: Option<&BTreeSet<&str>>,
    conceal_hidden: bool,
    lease: mind_place_security::UnlockLease,
    live_check: &mut dyn FnMut() -> Result<()>,
) -> Result<(Vec<VerifiedRecord>, Vec<RejectedRecord>)> {
    let mut shard_windows: HashMap<&str, &[ShardSourceSlice]> = HashMap::new();
    for shard in &plan.shards {
        shard_windows.insert(shard.shard_id.as_str(), shard.slices.as_slice());
    }

    let mut sorted_subs: Vec<&CurationSubmission> = submissions.iter().collect();
    sorted_subs.sort_by(|a, b| {
        (a.shard_id == RECONCILE_SHARD_ID, &a.shard_id)
            .cmp(&(b.shard_id == RECONCILE_SHARD_ID, &b.shard_id))
    });
    for pair in sorted_subs.windows(2) {
        if pair[0].shard_id == pair[1].shard_id {
            return Err(IntegrationError::InvalidArguments);
        }
    }
    for sub in &sorted_subs {
        if sub.shard_id != RECONCILE_SHARD_ID && !shard_windows.contains_key(sub.shard_id.as_str())
        {
            return Err(IntegrationError::InvalidArguments);
        }
    }

    let mut capture_cache: HashMap<(String, String, String), VerifiedIndexedCapture> =
        HashMap::new();
    let mut verified_records = Vec::new();
    let mut rejected_items = Vec::new();

    for sub in sorted_subs {
        let allowed_slices: Vec<&ShardSourceSlice> = if sub.shard_id == RECONCILE_SHARD_ID {
            plan.shards.iter().flat_map(|s| s.slices.iter()).collect()
        } else {
            shard_windows[sub.shard_id.as_str()].iter().collect()
        };

        for (line_index, raw_line) in sub.lines.iter().enumerate() {
            let trimmed = raw_line.trim();
            if trimmed.is_empty() {
                continue;
            }
            core.security.validate_lease(lease)?;
            live_check()?;
            match validate_and_verify_line(
                core,
                state,
                snapshot,
                plan.profile,
                &sub.shard_id,
                line_index,
                raw_line,
                &allowed_slices,
                caller_allow,
                conceal_hidden,
                lease,
                &mut capture_cache,
            )? {
                Ok(record) => verified_records.push(VerifiedRecord {
                    shard_id: sub.shard_id.clone(),
                    line_index,
                    record,
                }),
                Err(rejected) => rejected_items.push(rejected),
            }
        }
    }

    Ok((verified_records, rejected_items))
}

/// Validates submitted shard records strictly against CNF v1, archive hashes,
/// verbatim spans/quotes, shard windows, and redaction policy, converges
/// parallel shards onto canonical nodes, quarantines `base_rev` conflicts, and
/// stages (and optionally publishes) the resulting generation.
pub fn ingest_curation_submissions(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    request: &CurationIngestRequest,
) -> Result<CurationIngestReceipt> {
    let _privacy = core.disclosure_fence()?;
    let lease = core.security.require_unlocked()?;

    // Scoped / worker paths may only stage; publish remains strictly owner-only.
    if request.caller_scope.is_some() && request.publish {
        return Err(IntegrationError::AccessDenied);
    }

    authenticate_plan(state, &request.plan)?;

    let caller_allow_set: Option<BTreeSet<String>> = request
        .caller_scope
        .as_ref()
        .map(|ids| ids.iter().cloned().collect());

    // Bind scoped callers strictly to plans issued for their exact grant set.
    let caller_allow: Option<BTreeSet<&str>> = if let Some(granted) = request.caller_scope.as_ref()
    {
        let caller_digest = compute_scope_digest(granted);
        if request.plan.scope_digest.as_deref() != Some(caller_digest.as_str()) {
            return Err(IntegrationError::AccessDenied);
        }
        Some(granted.iter().map(String::as_str).collect())
    } else {
        None
    };

    if request.generation_id.trim().is_empty()
        || request.plan.shards.len() > MAX_SHARDS_PER_GENERATION
        || (request.asserted_by == AssertionSource::Model
            && request
                .model_id
                .as_deref()
                .is_none_or(|m| m.trim().is_empty()))
    {
        return Err(IntegrationError::InvalidArguments);
    }

    let snapshot = state
        .published_topic_curation_snapshot_scoped(
            &request.plan.topic_id,
            caller_allow_set
                .as_ref()
                .map_or(SourceScope::All, SourceScope::Only),
        )
        .map_err(map_coverage_error)?;
    if snapshot.topic.id != request.plan.topic_id || snapshot.topic.slug != request.plan.topic_slug
    {
        return Err(IntegrationError::InvalidArguments);
    }

    let (verified_records, mut rejected_items) = verify_submissions(
        core,
        state,
        &snapshot,
        &request.plan,
        &request.submissions,
        caller_allow.as_ref(),
        false,
        lease,
        &mut || Ok(()),
    )?;

    let raw_valid_records = verified_records.len();
    let (staged_plan_ops, converged_merges, mut post_rejected, pending_conflicts) =
        reconcile_and_converge(&snapshot, request.plan.profile, verified_records)?;
    rejected_items.append(&mut post_rejected);

    let mut accepted_ops = 0usize;
    let mut generation_id = None;
    let mut status = None;
    let mut published_receipt = None;

    if !staged_plan_ops.is_empty() {
        let created = state.create_staged_generation(&NewCurationGeneration {
            id: &request.generation_id,
            topic_id: &snapshot.topic.id,
            run_id: &request.plan.run_id,
            profile: request.plan.profile,
            asserted_by: request.asserted_by,
            model_id: request.model_id.as_deref(),
            base_generation_id: request.base_generation_id.as_deref(),
        })?;

        let mut by_shard: BTreeMap<(bool, String), Vec<CnfRecord>> = BTreeMap::new();
        for op in staged_plan_ops {
            let is_reconcile = op.target_shard == RECONCILE_SHARD_ID;
            by_shard
                .entry((is_reconcile, op.target_shard))
                .or_default()
                .push(op.record);
        }

        for ((_, shard_id), records) in by_shard {
            for chunk in records.chunks(MAX_RECORDS_PER_APPEND) {
                core.security.validate_lease(lease)?;
                let appended = state.append_staged_ops(&created.id, &shard_id, chunk)?;
                accepted_ops += appended.len();
            }
        }

        generation_id = Some(created.id.clone());
        status = Some(created.status);

        if request.publish {
            core.security.validate_lease(lease)?;
            let receipt = state.publish_generation(&created.id)?;
            status = Some(GenerationStatus::Published);
            published_receipt = Some(receipt);
        }
    }

    let final_cov = state.topic_coverage_scoped(
        &snapshot.topic.id,
        caller_allow_set
            .as_ref()
            .map_or(SourceScope::All, SourceScope::Only),
    )?;
    let coverage = TopicCoverageCounts {
        total_sources: final_cov.total_sources,
        covered_sources: final_cov.covered_sources,
        uncovered_sources: final_cov.uncovered_sources,
        published_nodes: final_cov.published_nodes,
        active_edges: final_cov.active_edges,
    };

    Ok(CurationIngestReceipt {
        run_id: request.plan.run_id.clone(),
        topic_id: snapshot.topic.id,
        topic_slug: snapshot.topic.slug,
        generation_id,
        status,
        accepted_ops,
        raw_valid_records,
        converged_merges,
        rejected_items,
        pending_conflicts,
        published_receipt,
        coverage,
    })
}

fn record_keys(record: &CnfRecord) -> Vec<&str> {
    match record {
        CnfRecord::Upsert { key, .. }
        | CnfRecord::Patch { key, .. }
        | CnfRecord::Retire { key, .. } => vec![key.as_str()],
        CnfRecord::Supersede {
            key, supersedes, ..
        } => vec![key.as_str(), supersedes.as_str()],
        CnfRecord::Link { from, to, .. } | CnfRecord::Unlink { from, to, .. } => {
            vec![from.as_str(), to.as_str()]
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn validate_and_verify_line(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    snapshot: &PublishedTopicSnapshot,
    profile: CurationProfile,
    shard_id: &str,
    line_index: usize,
    raw_line: &str,
    allowed_slices: &[&ShardSourceSlice],
    caller_allow: Option<&BTreeSet<&str>>,
    conceal_hidden: bool,
    lease: mind_place_security::UnlockLease,
    cache: &mut HashMap<(String, String, String), VerifiedIndexedCapture>,
) -> Result<std::result::Result<CnfRecord, RejectedRecord>> {
    let make_err = |key: Option<String>,
                    op: Option<String>,
                    reason: RejectionReason,
                    detail: String| RejectedRecord {
        shard_id: shard_id.to_owned(),
        line_index,
        key,
        op,
        reason,
        detail,
    };

    let (line, quoted) = match prepare_quoted_evidence(raw_line) {
        Ok(prepared) => prepared,
        Err((reason, detail)) => return Ok(Err(make_err(None, None, reason, detail.into()))),
    };
    let mut record = match CnfRecord::from_json_line(&line) {
        Ok(rec) => rec,
        Err(StateError::CuratedLimit) => {
            return Ok(Err(make_err(
                None,
                None,
                RejectionReason::LimitExceeded,
                "record exceeded CNF v1 size or collection limits".into(),
            )));
        }
        Err(_) => {
            return Ok(Err(make_err(
                None,
                None,
                RejectionReason::InvalidCnfFormat,
                invalid_record_detail(&line).into(),
            )));
        }
    };

    let primary_key = record_keys(&record).first().map(|k| (*k).to_owned());
    let op_name = Some(record.op_name().to_owned());

    if profile == CurationProfile::Brief
        && matches!(
            record,
            CnfRecord::Upsert { body: Some(_), .. }
                | CnfRecord::Patch { body: Some(_), .. }
                | CnfRecord::Supersede { body: Some(_), .. }
        )
    {
        return Ok(Err(make_err(
            primary_key,
            op_name,
            RejectionReason::BriefProfileForbidsBody,
            "brief profile rejects non-empty body".into(),
        )));
    }

    for key in record_keys(&record) {
        let parsed = match CuratedKey::parse(key) {
            Ok(parsed) => parsed,
            Err(_) => {
                return Ok(Err(make_err(
                    primary_key,
                    op_name,
                    RejectionReason::InvalidCnfFormat,
                    format!("malformed key `{key}`"),
                )));
            }
        };
        if parsed.topic != snapshot.topic.slug {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::TopicMismatch,
                format!("key `{key}` topic does not match `{}`", snapshot.topic.slug),
            )));
        }
        if snapshot.other_topic_keys.contains(&parsed.canonical) {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::CrossTopicKey,
                format!("key `{key}` belongs to another topic"),
            )));
        }
    }

    let mut resolved: Vec<(usize, [i64; 2], String)> = Vec::new();
    for (position, span) in record.evidence().iter().enumerate() {
        if caller_allow.is_some_and(|allow| !allow.contains(span.src.as_str())) {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::OutsideCallerScope,
                "evidence source is outside the caller's read grants".to_owned(),
            )));
        }
        // Read-all has no allow-list in front of this check, so there a
        // forgotten source falls through to the same rejection as an unknown
        // one (it is not an active member of the visible topic).
        if !conceal_hidden && state.source_is_redacted(&span.src)? {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::RedactedSource,
                format!("source `{}` is redacted", span.src),
            )));
        }
        if !snapshot.active_source_ids.contains(&span.src) {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::SourceNotInTopic,
                format!("source `{}` is not an active member of topic", span.src),
            )));
        }

        let Some(slice) = allowed_slices.iter().copied().find(|slice| {
            slice.source_id == span.src
                && i64::try_from(slice.start_msg).is_ok_and(|s| span.msg >= s)
                && i64::try_from(slice.end_msg).is_ok_and(|e| span.msg < e)
        }) else {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::OutsideShardWindow,
                format!(
                    "evidence `{}` msg {} outside shard window",
                    span.src, span.msg
                ),
            )));
        };

        let cache_key = (
            slice.source_id.clone(),
            slice.archive_id.clone(),
            slice.snapshot_id.clone(),
        );
        if !cache.contains_key(&cache_key) {
            let loaded = read_verified_slice_checked(core, slice, lease)?;
            cache.insert(cache_key.clone(), loaded);
        }
        let capture = &cache[&cache_key].conversation.capture;
        let Ok(msg_idx) = usize::try_from(span.msg) else {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::InvalidMessageIndex,
                "negative message index".into(),
            )));
        };
        let Some(message) = capture.messages.get(msg_idx) else {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::InvalidMessageIndex,
                format!("message index {msg_idx} out of capture bounds"),
            )));
        };

        // Quote-only evidence: the character span and digest are computed here
        // from the immutable message text, after every scope check above.
        if let Some(Some(occurrence)) = quoted.get(position) {
            let quote = span.quote.as_deref().unwrap_or_default();
            match locate_quote(&message.text, quote, *occurrence) {
                Ok(chars) => resolved.push((position, chars, sha256_span_digest(quote))),
                Err((reason, detail)) => {
                    return Ok(Err(make_err(primary_key, op_name, reason, detail.into())));
                }
            }
            continue;
        }

        let Some(excerpt) = extract_char_span(&message.text, span.span[0], span.span[1]) else {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::SpanOutOfBounds,
                format!("span {:?} out of message bounds", span.span),
            )));
        };

        if !span.sha.starts_with("sha256:") {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::UnsupportedDigestAlgorithm,
                "only verifiable sha256: span digests are accepted".into(),
            )));
        }
        let expected_sha = sha256_span_digest(excerpt);
        if expected_sha != span.sha {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::EvidenceDigestMismatch,
                "evidence sha256 digest does not match verified archive text".into(),
            )));
        }

        if let Some(quote) = span.quote.as_deref() {
            if quote != excerpt {
                return Ok(Err(make_err(
                    primary_key,
                    op_name,
                    RejectionReason::QuoteMismatch,
                    "evidence quote is not a verbatim match of archive span".into(),
                )));
            }
        } else if profile == CurationProfile::Exact {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::MissingQuoteForExactProfile,
                "exact curation profile requires verbatim evidence quote".into(),
            )));
        }
    }

    if !resolved.is_empty() {
        let evidence = evidence_mut(&mut record);
        for (position, chars, sha) in resolved {
            evidence[position].span = chars;
            evidence[position].sha = sha;
        }
        // Two quotes of the same words must not become one span cited twice.
        let mut seen = BTreeSet::new();
        if !evidence
            .iter()
            .all(|item| seen.insert((item.src.clone(), item.msg, item.span, item.sha.clone())))
        {
            return Ok(Err(make_err(
                primary_key,
                op_name,
                RejectionReason::InvalidCnfFormat,
                "the same evidence is cited twice".into(),
            )));
        }
    }

    Ok(Ok(record))
}

type EvidenceRejection = (RejectionReason, &'static str);

/// For each evidence item, `Some(occurrence)` when it was given as a quote
/// only; `occurrence` is the 1-based match the client chose, if any.
type QuotedEvidence = Vec<Option<Option<usize>>>;

/// Why a record failed the CNF v1 shape check. The one mistake agents make
/// often (no or zero `base_rev` on a change) gets its own words; the record's
/// own text is never echoed.
fn invalid_record_detail(line: &str) -> &'static str {
    let record = serde_json::from_str::<serde_json::Value>(line).unwrap_or_default();
    let changes = matches!(record["op"].as_str(), Some("patch" | "retire"));
    if changes && record["base_rev"].as_i64().is_none_or(|rev| rev < 1) {
        "base_rev must be the note's current revision, at least 1 (a note first staged in this run is at revision 1)"
    } else {
        "invalid CNF v1 JSONL record"
    }
}

/// Accepts the agent form `{src,msg,quote,occurrence?}` next to the exact form
/// `{src,msg,span,sha,quote?}`. A quote-only item gets a placeholder span so
/// the record passes the same CNF v1 shape checks; `validate_and_verify_line`
/// replaces it with the span it computes, or rejects the record. A line without
/// such an item is returned untouched.
fn prepare_quoted_evidence(
    raw_line: &str,
) -> std::result::Result<(Cow<'_, str>, QuotedEvidence), EvidenceRejection> {
    let untouched = || Ok((Cow::Borrowed(raw_line), Vec::new()));
    if raw_line.len() > MAX_CNF_RECORD_BYTES || raw_line.contains(['\n', '\r', '\0']) {
        return untouched();
    }
    let Ok(mut record) = serde_json::from_str::<serde_json::Value>(raw_line) else {
        return untouched();
    };
    let Some(items) = record
        .get_mut("evidence")
        .and_then(serde_json::Value::as_array_mut)
    else {
        return untouched();
    };
    if items.len() > MAX_EVIDENCE_SPANS_PER_RECORD {
        return untouched();
    }
    let mut quoted = vec![None; items.len()];
    for (position, item) in items.iter_mut().enumerate() {
        let Some(item) = item.as_object_mut() else {
            continue;
        };
        if item.contains_key("span") || item.contains_key("sha") {
            continue;
        }
        let Some(quote) = item.get("quote").and_then(serde_json::Value::as_str) else {
            continue;
        };
        if quote.trim().is_empty() {
            return Err((RejectionReason::EmptyQuote, "evidence quote is blank"));
        }
        let occurrence = match item.remove("occurrence") {
            None => None,
            Some(value) => match value.as_u64().and_then(|n| usize::try_from(n).ok()) {
                Some(n) if n >= 1 => Some(n),
                _ => {
                    return Err((
                        RejectionReason::QuoteOccurrenceOutOfRange,
                        "occurrence is a whole number starting at 1",
                    ));
                }
            },
        };
        // Distinct per position, so two quotes of one message do not look
        // like a duplicate before they are resolved.
        item.insert("span".into(), serde_json::json!([position, position + 1]));
        item.insert(
            "sha".into(),
            serde_json::json!(format!("sha256:{}", "0".repeat(64))),
        );
        quoted[position] = Some(occurrence);
    }
    if quoted.iter().all(Option::is_none) {
        return untouched();
    }
    match serde_json::to_string(&record) {
        Ok(line) => Ok((Cow::Owned(line), quoted)),
        Err(_) => untouched(),
    }
}

/// The `[start_char, end_char)` of one verbatim, unambiguous match.
fn locate_quote(
    text: &str,
    quote: &str,
    occurrence: Option<usize>,
) -> std::result::Result<[i64; 2], EvidenceRejection> {
    // Every start position counts, including overlapping ones.
    let mut from = 0usize;
    let mut matches = std::iter::from_fn(|| {
        let at = from + text.get(from..)?.find(quote)?;
        from = at + text[at..].chars().next().map_or(1, char::len_utf8);
        Some(at)
    });
    let Some(first) = matches.next() else {
        return Err((
            RejectionReason::QuoteNotFound,
            "quote is not a verbatim part of that message; copy the words exactly",
        ));
    };
    let at = match occurrence {
        None => {
            if matches.next().is_some() {
                return Err((
                    RejectionReason::AmbiguousQuote,
                    "quote appears more than once; quote a longer phrase or set occurrence",
                ));
            }
            first
        }
        Some(1) => first,
        Some(n) => matches.nth(n - 2).ok_or((
            RejectionReason::QuoteOccurrenceOutOfRange,
            "occurrence is larger than the number of matches",
        ))?,
    };
    let start = text[..at].chars().count();
    let end = start + quote.chars().count();
    Ok([
        i64::try_from(start).unwrap_or(i64::MAX),
        i64::try_from(end).unwrap_or(i64::MAX),
    ])
}

fn evidence_mut(record: &mut CnfRecord) -> &mut Vec<EvidenceSpan> {
    match record {
        CnfRecord::Upsert { evidence, .. }
        | CnfRecord::Patch { evidence, .. }
        | CnfRecord::Supersede { evidence, .. }
        | CnfRecord::Retire { evidence, .. }
        | CnfRecord::Link { evidence, .. }
        | CnfRecord::Unlink { evidence, .. } => evidence,
    }
}

#[derive(Clone, Debug)]
struct MergedUpsertEntry {
    earliest_shard: String,
    key: String,
    kind: CuratedNodeKind,
    title: String,
    summary: String,
    body: Option<String>,
    attrs: BTreeMap<String, AttrValue>,
    aliases: Vec<String>,
    evidence: Vec<EvidenceSpan>,
    confidence: Option<f64>,
    base_rev: i64,
}

#[derive(Clone, Debug)]
struct MergedLinkEntry {
    from: String,
    rel: CuratedEdgeRel,
    to: String,
    evidence: Vec<EvidenceSpan>,
    confidence: Option<f64>,
}

fn reconcile_and_converge(
    snapshot: &PublishedTopicSnapshot,
    profile: CurationProfile,
    records: Vec<VerifiedRecord>,
) -> Result<(
    Vec<PlannedOpSlot>,
    Vec<MergedNodeNotice>,
    Vec<RejectedRecord>,
    Vec<PendingConflict>,
)> {
    let mut alias_dir = AliasDirectory::from_snapshot(snapshot);
    let mut batch_upserts: BTreeMap<String, MergedUpsertEntry> = BTreeMap::new();
    let mut known_batch_keys: BTreeSet<String> = BTreeSet::new();
    let mut key_redirect: BTreeMap<String, String> = BTreeMap::new();
    let mut merges: Vec<MergedNodeNotice> = Vec::new();
    let mut rejected: Vec<RejectedRecord> = Vec::new();
    let mut conflicts: Vec<PendingConflict> = Vec::new();

    // Also track any alias strings already claimed by existing distinct nodes so
    // `CuratedProjectionState::replace_aliases` cannot hit a cross-node error.
    let mut alias_owner: BTreeMap<String, String> = alias_dir.exact_published_aliases.clone();

    let mut follow_up_records: Vec<VerifiedRecord> = Vec::new();

    // Pass 1: resolve and merge `Upsert` records across shards deterministically.
    for item in records {
        let CnfRecord::Upsert {
            key,
            kind,
            title,
            summary,
            body,
            attrs,
            aliases,
            evidence,
            confidence,
            base_rev,
        } = item.record
        else {
            follow_up_records.push(item);
            continue;
        };
        let parsed = CuratedKey::parse(&key).map_err(map_coverage_error)?;
        let (target_key, via) = if let Some(found) = alias_dir.resolve_candidate(
            kind,
            &parsed.canonical,
            &parsed.slug,
            &title,
            &aliases,
            &snapshot.nodes_by_key,
            &known_batch_keys,
        ) {
            found
        } else {
            (parsed.canonical.clone(), "new")
        };

        if let Some(pub_head) = snapshot.nodes_by_key.get(&target_key) {
            if pub_head.kind != kind {
                rejected.push(RejectedRecord {
                    shard_id: item.shard_id,
                    line_index: item.line_index,
                    key: Some(key),
                    op: Some("upsert".into()),
                    reason: RejectionReason::TargetNodeKindMismatch,
                    detail: "cannot merge node into published node of a different kind".into(),
                });
                continue;
            }
            if pub_head.status != CuratedNodeStatus::Active {
                conflicts.push(PendingConflict {
                    shard_id: item.shard_id,
                    line_index: item.line_index,
                    original_key: key,
                    resolved_key: target_key,
                    op: "upsert".into(),
                    declared_base_rev: base_rev,
                    live_rev: Some(pub_head.current_rev),
                    reason: ConflictReason::TargetNodeNotActive,
                });
                continue;
            }
            if base_rev != pub_head.current_rev {
                conflicts.push(PendingConflict {
                    shard_id: item.shard_id,
                    line_index: item.line_index,
                    original_key: key,
                    resolved_key: target_key,
                    op: "upsert".into(),
                    declared_base_rev: base_rev,
                    live_rev: Some(pub_head.current_rev),
                    reason: if parsed.canonical == pub_head.canonical_key {
                        ConflictReason::StaleBaseRevision
                    } else {
                        ConflictReason::AliasTargetRevisionMismatch
                    },
                });
                continue;
            }
        } else if let Some(existing) = batch_upserts.get(&target_key) {
            if base_rev != existing.base_rev {
                conflicts.push(PendingConflict {
                    shard_id: item.shard_id,
                    line_index: item.line_index,
                    original_key: key,
                    resolved_key: target_key,
                    op: "upsert".into(),
                    declared_base_rev: base_rev,
                    live_rev: Some(existing.base_rev),
                    reason: ConflictReason::StaleBaseRevision,
                });
                continue;
            }
        } else if base_rev != 0 {
            conflicts.push(PendingConflict {
                shard_id: item.shard_id,
                line_index: item.line_index,
                original_key: key,
                resolved_key: target_key,
                op: "upsert".into(),
                declared_base_rev: base_rev,
                live_rev: None,
                reason: ConflictReason::UnexpectedBaseRevision,
            });
            continue;
        }

        if parsed.canonical != target_key {
            key_redirect.insert(parsed.canonical.clone(), target_key.clone());
            merges.push(MergedNodeNotice {
                shard_id: item.shard_id.clone(),
                line_index: item.line_index,
                original_key: parsed.canonical.clone(),
                resolved_key: target_key.clone(),
                matched_via: via.to_owned(),
            });
        } else if batch_upserts.contains_key(&target_key) {
            merges.push(MergedNodeNotice {
                shard_id: item.shard_id.clone(),
                line_index: item.line_index,
                original_key: parsed.canonical.clone(),
                resolved_key: target_key.clone(),
                matched_via: "key".into(),
            });
        }

        // Preserve any alternate key's slug / title as alias on the converged node.
        let mut extra_aliases = aliases;
        if parsed.canonical != target_key {
            extra_aliases.push(parsed.slug.clone());
            extra_aliases.push(title.trim().to_owned());
        }

        let target_parsed = CuratedKey::parse(&target_key).map_err(map_coverage_error)?;
        alias_dir.register_node_tokens(
            kind,
            &target_key,
            &target_parsed.slug,
            &title,
            &extra_aliases,
            false,
        );
        known_batch_keys.insert(target_key.clone());

        if let Some(entry) = batch_upserts.get_mut(&target_key) {
            merge_into_upsert_entry(
                entry,
                profile,
                &title,
                &summary,
                body.as_deref(),
                &attrs,
                &extra_aliases,
                &evidence,
                confidence,
                &mut alias_owner,
            );
        } else {
            let mut filtered_aliases = Vec::new();
            collect_unowned_aliases(
                &extra_aliases,
                &target_key,
                &mut alias_owner,
                &mut filtered_aliases,
            );
            let mut created = MergedUpsertEntry {
                earliest_shard: item.shard_id.clone(),
                key: target_key.clone(),
                kind,
                title: title.trim().to_owned(),
                summary: summary.trim().to_owned(),
                body,
                attrs,
                aliases: filtered_aliases,
                evidence,
                confidence,
                base_rev,
            };
            fit_upsert_to_record_budget(&mut created, profile);
            batch_upserts.insert(target_key, created);
        }
    }

    // Track simulated node state after converged upserts so follow-up Patch /
    // Supersede / Retire / Link / Unlink validate cleanly before staging.
    let mut sim_nodes: BTreeMap<String, (CuratedNodeKind, CuratedNodeStatus, i64)> = snapshot
        .nodes_by_key
        .iter()
        .map(|(k, v)| (k.clone(), (v.kind, v.status, v.current_rev)))
        .collect();
    let mut ops_out: Vec<PlannedOpSlot> = Vec::with_capacity(batch_upserts.len());
    for entry in batch_upserts.into_values() {
        sim_nodes.insert(
            entry.key.clone(),
            (entry.kind, CuratedNodeStatus::Active, entry.base_rev + 1),
        );
        ops_out.push(PlannedOpSlot {
            target_shard: entry.earliest_shard,
            record: CnfRecord::Upsert {
                key: entry.key,
                kind: entry.kind,
                title: entry.title,
                summary: entry.summary,
                body: entry.body,
                attrs: entry.attrs,
                aliases: entry.aliases,
                evidence: entry.evidence,
                confidence: entry.confidence,
                base_rev: entry.base_rev,
            },
        });
    }

    let mut sim_edges: BTreeSet<(String, CuratedEdgeRel, String)> = snapshot.active_edges.clone();
    let mut merged_links: BTreeMap<(String, CuratedEdgeRel, String), MergedLinkEntry> =
        BTreeMap::new();
    let mut deferred_reconcile_ops: Vec<CnfRecord> = Vec::new();

    for item in follow_up_records {
        match item.record {
            CnfRecord::Patch {
                key,
                title,
                summary,
                body,
                clear_body,
                attrs,
                aliases,
                evidence,
                confidence,
                base_rev,
            } => {
                let resolved_key = key_redirect
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| key.clone());
                let Some((_, status, live_rev)) = sim_nodes.get_mut(&resolved_key) else {
                    rejected.push(RejectedRecord {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        key: Some(key),
                        op: Some("patch".into()),
                        reason: RejectionReason::DanglingTargetNode,
                        detail: "patch target node does not exist".into(),
                    });
                    continue;
                };
                if *status != CuratedNodeStatus::Active {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key,
                        resolved_key,
                        op: "patch".into(),
                        declared_base_rev: base_rev,
                        live_rev: Some(*live_rev),
                        reason: ConflictReason::TargetNodeNotActive,
                    });
                    continue;
                }
                if base_rev != *live_rev {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key,
                        resolved_key,
                        op: "patch".into(),
                        declared_base_rev: base_rev,
                        live_rev: Some(*live_rev),
                        reason: ConflictReason::StaleBaseRevision,
                    });
                    continue;
                }
                let cleaned_aliases = aliases.map(|list| {
                    let mut out = Vec::new();
                    collect_unowned_aliases(&list, &resolved_key, &mut alias_owner, &mut out);
                    out
                });
                *live_rev += 1;
                deferred_reconcile_ops.push(CnfRecord::Patch {
                    key: resolved_key,
                    title,
                    summary,
                    body,
                    clear_body,
                    attrs,
                    aliases: cleaned_aliases,
                    evidence,
                    confidence,
                    base_rev,
                });
            }
            CnfRecord::Supersede {
                key,
                kind,
                supersedes,
                title,
                summary,
                body,
                attrs,
                aliases,
                evidence,
                confidence,
                base_rev,
            } => {
                let resolved_sup = key_redirect
                    .get(&supersedes)
                    .cloned()
                    .unwrap_or_else(|| supersedes.clone());
                let Some((_, old_status, _)) = sim_nodes.get(&resolved_sup).cloned() else {
                    rejected.push(RejectedRecord {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        key: Some(key),
                        op: Some("supersede".into()),
                        reason: RejectionReason::DanglingTargetNode,
                        detail: "superseded target node does not exist".into(),
                    });
                    continue;
                };
                if old_status != CuratedNodeStatus::Active || resolved_sup == key {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key,
                        resolved_key: resolved_sup,
                        op: "supersede".into(),
                        declared_base_rev: base_rev,
                        live_rev: None,
                        reason: ConflictReason::TargetNodeNotActive,
                    });
                    continue;
                }
                let expected_new_rev = sim_nodes.get(&key).map(|(_, _, rev)| *rev).unwrap_or(0);
                if base_rev != expected_new_rev {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key.clone(),
                        resolved_key: key,
                        op: "supersede".into(),
                        declared_base_rev: base_rev,
                        live_rev: (expected_new_rev > 0).then_some(expected_new_rev),
                        reason: ConflictReason::StaleBaseRevision,
                    });
                    continue;
                }
                let mut cleaned_aliases = Vec::new();
                collect_unowned_aliases(&aliases, &key, &mut alias_owner, &mut cleaned_aliases);
                if let Some(old_entry) = sim_nodes.get_mut(&resolved_sup) {
                    old_entry.1 = CuratedNodeStatus::Superseded;
                    old_entry.2 += 1;
                }
                sim_nodes.insert(
                    key.clone(),
                    (kind, CuratedNodeStatus::Active, expected_new_rev + 1),
                );
                sim_edges.insert((
                    key.clone(),
                    CuratedEdgeRel::Supersedes,
                    resolved_sup.clone(),
                ));
                deferred_reconcile_ops.push(CnfRecord::Supersede {
                    key,
                    kind,
                    supersedes: resolved_sup,
                    title,
                    summary,
                    body,
                    attrs,
                    aliases: cleaned_aliases,
                    evidence,
                    confidence,
                    base_rev,
                });
            }
            CnfRecord::Retire {
                key,
                reason,
                evidence,
                base_rev,
            } => {
                let resolved_key = key_redirect
                    .get(&key)
                    .cloned()
                    .unwrap_or_else(|| key.clone());
                let Some((_, status, live_rev)) = sim_nodes.get_mut(&resolved_key) else {
                    rejected.push(RejectedRecord {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        key: Some(key),
                        op: Some("retire".into()),
                        reason: RejectionReason::DanglingTargetNode,
                        detail: "retire target node does not exist".into(),
                    });
                    continue;
                };
                if *status != CuratedNodeStatus::Active {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key,
                        resolved_key,
                        op: "retire".into(),
                        declared_base_rev: base_rev,
                        live_rev: Some(*live_rev),
                        reason: ConflictReason::TargetNodeNotActive,
                    });
                    continue;
                }
                if base_rev != *live_rev {
                    conflicts.push(PendingConflict {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        original_key: key,
                        resolved_key,
                        op: "retire".into(),
                        declared_base_rev: base_rev,
                        live_rev: Some(*live_rev),
                        reason: ConflictReason::StaleBaseRevision,
                    });
                    continue;
                }
                *status = CuratedNodeStatus::Retired;
                *live_rev += 1;
                deferred_reconcile_ops.push(CnfRecord::Retire {
                    key: resolved_key,
                    reason,
                    evidence,
                    base_rev,
                });
            }
            CnfRecord::Link {
                from,
                rel,
                to,
                evidence,
                confidence,
            } => {
                let rf = key_redirect
                    .get(&from)
                    .cloned()
                    .unwrap_or_else(|| from.clone());
                let rt = key_redirect.get(&to).cloned().unwrap_or_else(|| to.clone());
                if rf == rt || !sim_nodes.contains_key(&rf) || !sim_nodes.contains_key(&rt) {
                    rejected.push(RejectedRecord {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        key: Some(from),
                        op: Some("link".into()),
                        reason: RejectionReason::DanglingTargetNode,
                        detail: "link endpoint node missing or converged onto itself".into(),
                    });
                    continue;
                }
                sim_edges.insert((rf.clone(), rel, rt.clone()));
                if let Some(existing) = merged_links.get_mut(&(rf.clone(), rel, rt.clone())) {
                    merge_evidence_spans(&mut existing.evidence, &evidence);
                    existing.confidence = max_confidence(existing.confidence, confidence);
                } else {
                    merged_links.insert(
                        (rf.clone(), rel, rt.clone()),
                        MergedLinkEntry {
                            from: rf,
                            rel,
                            to: rt,
                            evidence,
                            confidence,
                        },
                    );
                }
            }
            CnfRecord::Unlink {
                from,
                rel,
                to,
                evidence,
            } => {
                let rf = key_redirect.get(&from).cloned().unwrap_or(from);
                let rt = key_redirect.get(&to).cloned().unwrap_or(to);
                if !sim_edges.remove(&(rf.clone(), rel, rt.clone())) {
                    rejected.push(RejectedRecord {
                        shard_id: item.shard_id,
                        line_index: item.line_index,
                        key: Some(rf),
                        op: Some("unlink".into()),
                        reason: RejectionReason::DanglingTargetNode,
                        detail: "unlink edge is not currently active".into(),
                    });
                    continue;
                }
                merged_links.remove(&(rf.clone(), rel, rt.clone()));
                deferred_reconcile_ops.push(CnfRecord::Unlink {
                    from: rf,
                    rel,
                    to: rt,
                    evidence,
                });
            }
            CnfRecord::Upsert { .. } => {}
        }
    }

    for rec in deferred_reconcile_ops {
        ops_out.push(PlannedOpSlot {
            target_shard: RECONCILE_SHARD_ID.to_owned(),
            record: rec,
        });
    }
    for link in merged_links.into_values() {
        let mut rec = CnfRecord::Link {
            from: link.from,
            rel: link.rel,
            to: link.to,
            evidence: link.evidence,
            confidence: link.confidence,
        };
        shrink_link_to_budget(&mut rec);
        ops_out.push(PlannedOpSlot {
            target_shard: RECONCILE_SHARD_ID.to_owned(),
            record: rec,
        });
    }

    Ok((ops_out, merges, rejected, conflicts))
}

fn collect_unowned_aliases(
    candidates: &[String],
    owner_key: &str,
    alias_owner: &mut BTreeMap<String, String>,
    dest: &mut Vec<String>,
) {
    let mut existing: BTreeSet<String> = dest.iter().cloned().collect();
    for raw in candidates {
        if dest.len() >= MAX_NODE_ALIASES {
            break;
        }
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_NODE_TITLE_CHARS
            || trimmed.chars().any(char::is_control)
        {
            continue;
        }
        if let Some(current_owner) = alias_owner.get(trimmed) {
            if current_owner != owner_key {
                continue;
            }
        } else {
            alias_owner.insert(trimmed.to_owned(), owner_key.to_owned());
        }
        if existing.insert(trimmed.to_owned()) {
            dest.push(trimmed.to_owned());
        }
    }
    dest.sort();
}

#[allow(clippy::too_many_arguments)]
fn merge_into_upsert_entry(
    entry: &mut MergedUpsertEntry,
    profile: CurationProfile,
    other_title: &str,
    other_summary: &str,
    other_body: Option<&str>,
    other_attrs: &BTreeMap<String, AttrValue>,
    other_aliases: &[String],
    other_evidence: &[EvidenceSpan],
    other_confidence: Option<f64>,
    alias_owner: &mut BTreeMap<String, String>,
) {
    let ot = other_title.trim();
    if !ot.is_empty() && ot != entry.title {
        if ot.chars().count() > entry.title.chars().count() {
            let prev = std::mem::replace(&mut entry.title, ot.to_owned());
            collect_unowned_aliases(&[prev], &entry.key, alias_owner, &mut entry.aliases);
        } else {
            collect_unowned_aliases(
                &[ot.to_owned()],
                &entry.key,
                alias_owner,
                &mut entry.aliases,
            );
        }
    }

    let os = other_summary.trim();
    if !os.is_empty() && os != entry.summary && !entry.summary.contains(os) {
        if os.contains(&entry.summary) {
            entry.summary = os.to_owned();
        } else {
            let joined = format!("{}; {}", entry.summary, os);
            if joined.chars().count() <= MAX_NODE_SUMMARY_CHARS {
                entry.summary = joined;
            } else if os.chars().count() > entry.summary.chars().count() {
                entry.summary = os.to_owned();
            }
        }
    }

    if profile != CurationProfile::Brief {
        if let Some(ob) = other_body {
            match entry.body.as_mut() {
                None => entry.body = Some(ob.to_owned()),
                Some(eb) if eb != ob && !eb.contains(ob) => {
                    let combined = format!("{eb}\n\n{ob}");
                    if combined.len() <= MAX_NODE_BODY_BYTES {
                        *eb = combined;
                    }
                }
                _ => {}
            }
        }
    }

    for (k, v) in other_attrs {
        if entry.attrs.len() >= MAX_NODE_ATTRS {
            break;
        }
        entry.attrs.entry(k.clone()).or_insert_with(|| v.clone());
    }

    collect_unowned_aliases(other_aliases, &entry.key, alias_owner, &mut entry.aliases);
    merge_evidence_spans(&mut entry.evidence, other_evidence);
    entry.confidence = max_confidence(entry.confidence, other_confidence);
    fit_upsert_to_record_budget(entry, profile);
}

fn merge_evidence_spans(dest: &mut Vec<EvidenceSpan>, extra: &[EvidenceSpan]) {
    let mut seen: BTreeSet<(String, i64, i64, i64, String)> = dest
        .iter()
        .map(|s| (s.src.clone(), s.msg, s.span[0], s.span[1], s.sha.clone()))
        .collect();
    for item in extra {
        if dest.len() >= MAX_EVIDENCE_SPANS_PER_RECORD {
            break;
        }
        let tuple = (
            item.src.clone(),
            item.msg,
            item.span[0],
            item.span[1],
            item.sha.clone(),
        );
        if seen.insert(tuple) {
            dest.push(item.clone());
        }
    }
    dest.sort_by(|a, b| {
        (&a.src, a.msg, a.span[0], a.span[1]).cmp(&(&b.src, b.msg, b.span[0], b.span[1]))
    });
}

fn max_confidence(a: Option<f64>, b: Option<f64>) -> Option<f64> {
    match (a, b) {
        (Some(x), Some(y)) => Some(x.max(y)),
        (x, y) => x.or(y),
    }
}

fn fit_upsert_to_record_budget(entry: &mut MergedUpsertEntry, profile: CurationProfile) {
    let encode_len = |e: &MergedUpsertEntry| -> usize {
        serde_json::to_vec(&CnfRecord::Upsert {
            key: e.key.clone(),
            kind: e.kind,
            title: e.title.clone(),
            summary: e.summary.clone(),
            body: e.body.clone(),
            attrs: e.attrs.clone(),
            aliases: e.aliases.clone(),
            evidence: e.evidence.clone(),
            confidence: e.confidence,
            base_rev: e.base_rev,
        })
        .map_or(usize::MAX, |v| v.len())
    };
    while encode_len(entry) > MAX_CNF_RECORD_BYTES && entry.evidence.len() > 1 {
        entry.evidence.pop();
    }
    if profile != CurationProfile::Exact && encode_len(entry) > MAX_CNF_RECORD_BYTES {
        for idx in 0..entry.evidence.len() {
            if entry.evidence[idx].quote.take().is_some()
                && encode_len(entry) <= MAX_CNF_RECORD_BYTES
            {
                break;
            }
        }
    }
    while encode_len(entry) > MAX_CNF_RECORD_BYTES && !entry.aliases.is_empty() {
        entry.aliases.pop();
    }
}

fn shrink_link_to_budget(rec: &mut CnfRecord) {
    loop {
        if serde_json::to_vec(rec).map_or(usize::MAX, |v| v.len()) <= MAX_CNF_RECORD_BYTES {
            break;
        }
        let CnfRecord::Link { evidence, .. } = rec else {
            break;
        };
        if evidence.len() <= 1 {
            break;
        }
        evidence.pop();
    }
}

/// MP-R1-WP05 input for one fenced submission of one shard of an issued run.
pub struct RunSubmission<'a> {
    pub plan: &'a CurationPlan,
    pub shard_id: &'a str,
    pub lines: &'a [String],
    pub client_id: &'a str,
    pub policy_revision: i64,
    /// What the client may read right now; the evidence scope.
    pub scope: &'a ReadScope,
    pub model_id: &'a str,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct RunSubmissionReceipt {
    #[serde(flatten)]
    pub receipt: CurationIngestReceipt,
    pub shard_id: String,
    pub staged_ops_total: usize,
}

pub(crate) fn map_stage_error(err: StateError) -> IntegrationError {
    match err {
        StateError::MemoryDenied => IntegrationError::AccessDenied,
        StateError::RevisionConflict => IntegrationError::CurationBusy,
        StateError::CuratedLimit => IntegrationError::ResourceLimit,
        StateError::InvalidValue | StateError::TopicSlugConflict => {
            IntegrationError::InvalidArguments
        }
        other => IntegrationError::Authority(other),
    }
}

/// The published snapshot with this run's already staged ops applied, so a
/// later submit converges against (and conflicts with) what earlier submits
/// of the same run staged. The op log is append-only, so convergence across
/// calls is expressed as conflicts/patches, never as rewrites.
///
/// A staged change can outlive the visibility of the record it changes, when a
/// chat is forgotten after it was staged. The hidden record stays absent here;
/// publishing holds that change back.
fn overlay_staged_ops(
    snapshot: &PublishedTopicSnapshot,
    staged: &[mind_place_state::StagedRunRecord],
) -> Result<PublishedTopicSnapshot> {
    let mut out = snapshot.clone();
    let corrupt = || IntegrationError::Authority(StateError::Corrupt);
    for item in staged {
        match &item.record {
            CnfRecord::Upsert {
                key,
                kind,
                title,
                summary,
                body,
                attrs,
                aliases,
                confidence,
                ..
            }
            | CnfRecord::Supersede {
                key,
                kind,
                title,
                summary,
                body,
                attrs,
                aliases,
                confidence,
                ..
            } => {
                let parsed = CuratedKey::parse(key).map_err(|_| corrupt())?;
                let rev = out
                    .nodes_by_key
                    .get(&parsed.canonical)
                    .map_or(1, |head| head.current_rev + 1);
                out.nodes_by_key.insert(
                    parsed.canonical.clone(),
                    mind_place_state::PublishedNodeHead {
                        id: mind_place_state::curated_node_id_for_key(&parsed.canonical)
                            .map_err(|_| corrupt())?,
                        canonical_key: parsed.canonical,
                        kind: *kind,
                        slug: parsed.slug,
                        current_rev: rev,
                        status: CuratedNodeStatus::Active,
                        title: title.trim().to_owned(),
                        summary: summary.trim().to_owned(),
                        body: body.clone(),
                        attrs: attrs.clone(),
                        aliases: aliases.clone(),
                        asserted_by: AssertionSource::Model,
                        model_id: None,
                        confidence: *confidence,
                    },
                );
                if let CnfRecord::Supersede {
                    supersedes, key, ..
                } = &item.record
                {
                    if let Some(old) = out.nodes_by_key.get_mut(supersedes) {
                        old.status = CuratedNodeStatus::Superseded;
                        old.current_rev += 1;
                        out.active_edges.insert((
                            key.clone(),
                            CuratedEdgeRel::Supersedes,
                            supersedes.clone(),
                        ));
                    }
                }
            }
            CnfRecord::Patch {
                key,
                title,
                summary,
                body,
                clear_body,
                aliases,
                ..
            } => {
                let Some(head) = out.nodes_by_key.get_mut(key) else {
                    continue;
                };
                head.current_rev += 1;
                if let Some(title) = title {
                    head.title = title.trim().to_owned();
                }
                if let Some(summary) = summary {
                    head.summary = summary.trim().to_owned();
                }
                if *clear_body {
                    head.body = None;
                } else if body.is_some() {
                    head.body = body.clone();
                }
                if let Some(list) = aliases {
                    head.aliases = list.clone();
                }
            }
            CnfRecord::Retire { key, .. } => {
                if let Some(head) = out.nodes_by_key.get_mut(key) {
                    head.status = CuratedNodeStatus::Retired;
                    head.current_rev += 1;
                }
            }
            CnfRecord::Link { from, rel, to, .. } => {
                let known = |key: &String| {
                    out.nodes_by_key.contains_key(key) || out.other_topic_keys.contains(key)
                };
                if known(from) && known(to) {
                    out.active_edges.insert((from.clone(), *rel, to.clone()));
                }
            }
            CnfRecord::Unlink { from, rel, to, .. } => {
                out.active_edges.remove(&(from.clone(), *rel, to.clone()));
            }
        }
    }
    Ok(out)
}

/// Verifies and stages one shard's records of an issued run (MP-R1-WP05).
///
/// Everything the WP04 gate enforces applies unchanged (CNF v1 schema, shard
/// window, verified archive hash and verbatim quote, topic scope, redaction,
/// read-grant scope, `base_rev` conflicts). On top of that this is staging
/// only: it can never publish, it re-verifies the caller's live authority
/// before each line and again inside the writer transaction, and it appends to
/// the one generation derived from this client's run.
pub fn stage_curation_run_submission(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    input: &RunSubmission<'_>,
    live_check: &mut dyn FnMut() -> Result<()>,
) -> Result<RunSubmissionReceipt> {
    // Staging is for local principals and per-chat grants; the web scope never
    // writes.
    let granted = match input.scope {
        ReadScope::AllVisible { .. } => None,
        ReadScope::Sources(sources) => Some(sources),
        ReadScope::AllExceptPrivate { .. } => return Err(IntegrationError::AccessDenied),
    };
    let _privacy = core.disclosure_fence()?;
    let lease = core.security.require_unlocked()?;
    let plan = input.plan;
    authenticate_plan(state, plan)?;
    // The plan was issued for an exact scope; any change since means the
    // credential must plan again.
    if !plan_scope_matches(plan, input.scope) {
        return Err(IntegrationError::AccessDenied);
    }
    if input.model_id.trim().is_empty()
        || plan.shards.len() > MAX_SHARDS_PER_GENERATION
        || (input.shard_id != RECONCILE_SHARD_ID
            && !plan.shards.iter().any(|s| s.shard_id == input.shard_id))
    {
        return Err(IntegrationError::InvalidArguments);
    }
    let coverage_scope = input.scope.source_scope();
    let caller_allow: Option<BTreeSet<&str>> =
        granted.map(|items| items.iter().map(String::as_str).collect());

    let staged = state.staged_run_snapshot(input.client_id, &plan.run_id)?;
    if staged
        .generation
        .as_ref()
        .is_some_and(|g| g.status != GenerationStatus::Staged)
    {
        return Err(IntegrationError::CurationRunClosed);
    }
    let snapshot = state
        .curation_snapshot_for_run(input.client_id, &plan.run_id, coverage_scope)
        .map_err(map_coverage_error)?;
    if snapshot.topic.id != plan.topic_id || snapshot.topic.slug != plan.topic_slug {
        return Err(IntegrationError::InvalidArguments);
    }
    let effective = overlay_staged_ops(&snapshot, &staged.records)?;

    let submissions = [CurationSubmission {
        shard_id: input.shard_id.to_owned(),
        lines: input.lines.to_vec(),
    }];
    let (verified, mut rejected_items) = verify_submissions(
        core,
        state,
        &effective,
        plan,
        &submissions,
        caller_allow.as_ref(),
        granted.is_none(),
        lease,
        live_check,
    )?;
    let raw_valid_records = verified.len();
    let (planned_ops, converged_merges, mut post_rejected, pending_conflicts) =
        reconcile_and_converge(&effective, plan.profile, verified)?;
    rejected_items.append(&mut post_rejected);

    let mut accepted_ops = 0usize;
    let mut generation_id = staged.generation.as_ref().map(|g| g.id.clone());
    let mut status = staged.generation.as_ref().map(|g| g.status);
    let mut staged_ops_total = staged.records.len();
    if !planned_ops.is_empty() {
        let mut by_shard: BTreeMap<(bool, String), Vec<CnfRecord>> = BTreeMap::new();
        for op in planned_ops {
            by_shard
                .entry((op.target_shard == RECONCILE_SHARD_ID, op.target_shard))
                .or_default()
                .push(op.record);
        }
        let ops_by_shard: Vec<(String, Vec<CnfRecord>)> = by_shard
            .into_iter()
            .map(|((_, shard), records)| (shard, records))
            .collect();
        live_check()?;
        core.security.validate_lease(lease)?;
        let receipt = state
            .stage_curation_run_ops(&mind_place_state::CurationRunStage {
                fence: mind_place_state::CurationWriteFence {
                    client_id: input.client_id,
                    policy_revision: input.policy_revision,
                    topic_id: &plan.topic_id,
                    // Only the credentialed write path reaches here, after the
                    // eligibility decision (`curation_write`).
                    local_principal: matches!(input.scope, ReadScope::AllVisible { .. }),
                },
                run_id: &plan.run_id,
                profile: plan.profile,
                model_id: input.model_id,
                expected_prior_digest: &staged.digest,
                ops_by_shard: &ops_by_shard,
            })
            .map_err(map_stage_error)?;
        accepted_ops = receipt.accepted_ops;
        staged_ops_total = receipt.staged_ops_total;
        generation_id = Some(receipt.generation_id);
        status = Some(GenerationStatus::Staged);
    }

    let run = state.load_curation_run(input.client_id, &plan.run_id)?;
    let final_cov = match run.and_then(|r| r.package_generation_id) {
        Some(pkg_gen_id) => {
            state.topic_coverage_for_package(input.client_id, &pkg_gen_id, coverage_scope)?
        }
        None => state.topic_coverage_scoped(&snapshot.topic.id, coverage_scope)?,
    };
    Ok(RunSubmissionReceipt {
        receipt: CurationIngestReceipt {
            run_id: plan.run_id.clone(),
            topic_id: snapshot.topic.id,
            topic_slug: snapshot.topic.slug,
            generation_id,
            status,
            accepted_ops,
            raw_valid_records,
            converged_merges,
            rejected_items,
            pending_conflicts,
            published_receipt: None,
            coverage: TopicCoverageCounts {
                total_sources: final_cov.total_sources,
                covered_sources: final_cov.covered_sources,
                uncovered_sources: final_cov.uncovered_sources,
                published_nodes: final_cov.published_nodes,
                active_edges: final_cov.active_edges,
            },
        },
        shard_id: input.shard_id.to_owned(),
        staged_ops_total,
    })
}

#[cfg(test)]
mod tests {
    use super::invalid_record_detail;

    #[test]
    fn invalid_record_detail_explains_missing_or_zero_base_rev_on_changes() {
        let missing = r#"{"op":"patch","key":"alpha/fact/x","summary":"s","evidence":[]}"#;
        let zero_patch =
            r#"{"op":"patch","key":"alpha/fact/x","base_rev":0,"summary":"s","evidence":[]}"#;
        let zero_retire = r#"{"op":"retire","key":"alpha/fact/x","base_rev":0,"evidence":[]}"#;
        let other_patch = r#"{"op":"patch","key":"alpha/fact/x","base_rev":1,"unknown":true}"#;
        let bad_upsert = r#"{"op":"upsert","key":"alpha/fact/x","base_rev":0}"#;

        for line in [missing, zero_patch, zero_retire] {
            let detail = invalid_record_detail(line);
            assert!(
                detail.contains("base_rev") && detail.contains("at least 1"),
                "expected base_rev guidance for {line}, got: {detail}"
            );
        }
        assert_eq!(
            invalid_record_detail(other_patch),
            "invalid CNF v1 JSONL record"
        );
        assert_eq!(
            invalid_record_detail(bad_upsert),
            "invalid CNF v1 JSONL record"
        );
    }
}
