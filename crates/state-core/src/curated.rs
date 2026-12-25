//! MP-R1-WP03: Curated Node Format (CNF v1) authoritative state store.
//!
//! Stores staged curation generations, immutable per-shard op logs with
//! span-level evidence (`src`, `msg`, `span`, `sha`, optional `quote`), and
//! the materialized accepted curated nodes, revisions, aliases and edges.
//!
//! MCP tool handlers and the deterministic archive-span ingest gate belong to
//! `MP-R1-WP04` / `MP-R1-WP05` and are deliberately absent here.
use crate::{
    source_record,
    topics::{
        fetch_topic, fetch_topic_any_lifecycle, next_curated_clock, now_secs, slug_exists,
        valid_cnf_slug, AssertionSource, TopicLifecycle,
    },
    valid_id, valid_text, verify_source_record, Result, StateError, StateStore,
};
use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashMap};

pub const MAX_SHARDS_PER_GENERATION: usize = 64;
pub const MAX_RECORDS_PER_SHARD: usize = 2_000;
pub const MAX_RECORDS_PER_APPEND: usize = 200;
pub const MAX_CNF_RECORD_BYTES: usize = 8 * 1024;
pub const MAX_EVIDENCE_SPANS_PER_RECORD: usize = 16;
pub const MAX_NODE_TITLE_CHARS: usize = 120;
pub const MAX_NODE_SUMMARY_CHARS: usize = 400;
pub const MAX_NODE_BODY_BYTES: usize = 4 * 1024;
pub const MAX_NODE_ATTRS: usize = 16;
pub const MAX_NODE_ALIASES: usize = 16;
pub const MAX_EVIDENCE_QUOTE_BYTES: usize = 8 * 1024;
const MAX_QUERY_LIMIT: usize = 500;

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CuratedNodeKind {
    Topic,
    Entity,
    Concept,
    Decision,
    Fact,
    Question,
    Task,
    Event,
    Artifact,
}

impl CuratedNodeKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Topic => "topic",
            Self::Entity => "entity",
            Self::Concept => "concept",
            Self::Decision => "decision",
            Self::Fact => "fact",
            Self::Question => "question",
            Self::Task => "task",
            Self::Event => "event",
            Self::Artifact => "artifact",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "topic" => Ok(Self::Topic),
            "entity" => Ok(Self::Entity),
            "concept" => Ok(Self::Concept),
            "decision" => Ok(Self::Decision),
            "fact" => Ok(Self::Fact),
            "question" => Ok(Self::Question),
            "task" => Ok(Self::Task),
            "event" => Ok(Self::Event),
            "artifact" => Ok(Self::Artifact),
            _ => Err(StateError::InvalidValue),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum CuratedEdgeRel {
    PartOf,
    About,
    DependsOn,
    Supports,
    Contradicts,
    Supersedes,
    DecidedIn,
    Mentions,
    RelatedTo,
}

impl CuratedEdgeRel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PartOf => "part_of",
            Self::About => "about",
            Self::DependsOn => "depends_on",
            Self::Supports => "supports",
            Self::Contradicts => "contradicts",
            Self::Supersedes => "supersedes",
            Self::DecidedIn => "decided_in",
            Self::Mentions => "mentions",
            Self::RelatedTo => "related_to",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "part_of" => Ok(Self::PartOf),
            "about" => Ok(Self::About),
            "depends_on" => Ok(Self::DependsOn),
            "supports" => Ok(Self::Supports),
            "contradicts" => Ok(Self::Contradicts),
            "supersedes" => Ok(Self::Supersedes),
            "decided_in" => Ok(Self::DecidedIn),
            "mentions" => Ok(Self::Mentions),
            "related_to" => Ok(Self::RelatedTo),
            _ => Err(StateError::InvalidValue),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CurationProfile {
    Exact,
    Detailed,
    Brief,
}

impl CurationProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Detailed => "detailed",
            Self::Brief => "brief",
        }
    }

    pub fn parse(raw: &str) -> Result<Self> {
        match raw {
            "exact" => Ok(Self::Exact),
            "detailed" => Ok(Self::Detailed),
            "brief" => Ok(Self::Brief),
            _ => Err(StateError::InvalidValue),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GenerationStatus {
    Staged,
    Published,
    Rejected,
}

impl GenerationStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Staged => "staged",
            Self::Published => "published",
            Self::Rejected => "rejected",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self> {
        match raw {
            "staged" => Ok(Self::Staged),
            "published" => Ok(Self::Published),
            "rejected" => Ok(Self::Rejected),
            _ => Err(StateError::Corrupt),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CuratedNodeStatus {
    Active,
    Superseded,
    Retired,
}

impl CuratedNodeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Superseded => "superseded",
            Self::Retired => "retired",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self> {
        match raw {
            "active" => Ok(Self::Active),
            "superseded" => Ok(Self::Superseded),
            "retired" => Ok(Self::Retired),
            _ => Err(StateError::Corrupt),
        }
    }
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum CuratedEdgeStatus {
    Active,
    Unlinked,
}

impl CuratedEdgeStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Unlinked => "unlinked",
        }
    }

    pub(crate) fn parse(raw: &str) -> Result<Self> {
        match raw {
            "active" => Ok(Self::Active),
            "unlinked" => Ok(Self::Unlinked),
            _ => Err(StateError::Corrupt),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CuratedKey {
    pub topic: String,
    pub kind: CuratedNodeKind,
    pub slug: String,
    pub canonical: String,
}

impl CuratedKey {
    /// Parses `<topic>/<kind>/<slug>` strictly per CNF v1.
    pub fn parse(raw: &str) -> Result<Self> {
        let mut parts = raw.split('/');
        let Some(topic) = parts.next() else {
            return Err(StateError::InvalidValue);
        };
        let Some(kind_str) = parts.next() else {
            return Err(StateError::InvalidValue);
        };
        let Some(slug) = parts.next() else {
            return Err(StateError::InvalidValue);
        };
        if parts.next().is_some() {
            return Err(StateError::InvalidValue);
        }
        valid_cnf_slug(topic)?;
        let kind = CuratedNodeKind::parse(kind_str)?;
        valid_cnf_slug(slug)?;
        Ok(Self {
            topic: topic.to_owned(),
            kind,
            slug: slug.to_owned(),
            canonical: raw.to_owned(),
        })
    }
}

/// Deterministic internal node identifier derived from canonical key `<topic>/<kind>/<slug>`.
pub fn curated_node_id_for_key(canonical_key: &str) -> Result<String> {
    let parsed = CuratedKey::parse(canonical_key)?;
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curated-node:v1\0");
    hash.update((parsed.canonical.len() as u64).to_be_bytes());
    hash.update(parsed.canonical.as_bytes());
    Ok(format!("cn:v1:{:x}", hash.finalize()))
}

/// Deterministic edge identifier derived from `(from_node_id, rel, to_node_id)`.
pub fn curated_edge_id(
    from_node_id: &str,
    rel: CuratedEdgeRel,
    to_node_id: &str,
) -> Result<String> {
    valid_id(from_node_id)?;
    valid_id(to_node_id)?;
    if from_node_id == to_node_id {
        return Err(StateError::InvalidValue);
    }
    let mut hash = Sha256::new();
    hash.update(b"mind-place:curated-edge:v1\0");
    for part in [from_node_id, rel.as_str(), to_node_id] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part.as_bytes());
    }
    Ok(format!("ce:v1:{:x}", hash.finalize()))
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum AttrValue {
    Bool(bool),
    Integer(i64),
    Float(f64),
    String(String),
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct EvidenceSpan {
    pub src: String,
    pub msg: i64,
    pub span: [i64; 2],
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quote: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum CnfRecord {
    Upsert {
        key: String,
        kind: CuratedNodeKind,
        title: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default)]
        attrs: BTreeMap<String, AttrValue>,
        #[serde(default)]
        aliases: Vec<String>,
        evidence: Vec<EvidenceSpan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        #[serde(default)]
        base_rev: i64,
    },
    Patch {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        title: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        summary: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default)]
        clear_body: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        attrs: Option<BTreeMap<String, AttrValue>>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        aliases: Option<Vec<String>>,
        evidence: Vec<EvidenceSpan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        base_rev: i64,
    },
    Supersede {
        key: String,
        kind: CuratedNodeKind,
        supersedes: String,
        title: String,
        summary: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        body: Option<String>,
        #[serde(default)]
        attrs: BTreeMap<String, AttrValue>,
        #[serde(default)]
        aliases: Vec<String>,
        evidence: Vec<EvidenceSpan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
        #[serde(default)]
        base_rev: i64,
    },
    Retire {
        key: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
        evidence: Vec<EvidenceSpan>,
        base_rev: i64,
    },
    Link {
        from: String,
        rel: CuratedEdgeRel,
        to: String,
        evidence: Vec<EvidenceSpan>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        confidence: Option<f64>,
    },
    Unlink {
        from: String,
        rel: CuratedEdgeRel,
        to: String,
        evidence: Vec<EvidenceSpan>,
    },
}

impl CnfRecord {
    /// Parses and strictly validates one CNF v1 JSONL line (`<= 8 KiB`, UTF-8, no unknown fields).
    pub fn from_json_line(line: &str) -> Result<Self> {
        if line.is_empty()
            || line.len() > MAX_CNF_RECORD_BYTES
            || line.contains('\n')
            || line.contains('\r')
            || line.contains('\0')
        {
            return Err(StateError::InvalidValue);
        }
        let record: Self = serde_json::from_str(line).map_err(|_| StateError::InvalidValue)?;
        record.validate_shape()?;
        Ok(record)
    }

    pub fn op_name(&self) -> &'static str {
        match self {
            Self::Upsert { .. } => "upsert",
            Self::Patch { .. } => "patch",
            Self::Supersede { .. } => "supersede",
            Self::Retire { .. } => "retire",
            Self::Link { .. } => "link",
            Self::Unlink { .. } => "unlink",
        }
    }

    pub fn target_topic(&self) -> Result<String> {
        match self {
            Self::Upsert { key, .. }
            | Self::Patch { key, .. }
            | Self::Supersede { key, .. }
            | Self::Retire { key, .. } => Ok(CuratedKey::parse(key)?.topic),
            Self::Link { from, .. } | Self::Unlink { from, .. } => {
                Ok(CuratedKey::parse(from)?.topic)
            }
        }
    }

    /// Topic-scope rule (MP-R1-WP03-F2). A staged generation belongs to one
    /// topic and may only change nodes of that topic:
    ///
    /// * the node a record writes (`key`, or `from` for `link`/`unlink`) must be
    ///   in the topic;
    /// * `supersede.supersedes` and the `to` of `link supersedes` mutate the
    ///   *old* node (status, revision), so they must be in the topic too;
    /// * a `link` with any other relation only adds an edge owned by the
    ///   generation's topic and never mutates the `to` node, so cross-topic
    ///   `to` is allowed (the Markdown export already renders such edges).
    pub(crate) fn check_topic_scope(&self, topic_slug: &str) -> Result<()> {
        if self.target_topic()? != topic_slug {
            return Err(StateError::InvalidValue);
        }
        let mutated_other = match self {
            Self::Supersede { supersedes, .. } => Some(supersedes),
            Self::Link {
                rel: CuratedEdgeRel::Supersedes,
                to,
                ..
            } => Some(to),
            _ => None,
        };
        if let Some(other) = mutated_other {
            if CuratedKey::parse(other)?.topic != topic_slug {
                return Err(StateError::InvalidValue);
            }
        }
        Ok(())
    }

    pub fn evidence(&self) -> &[EvidenceSpan] {
        match self {
            Self::Upsert { evidence, .. }
            | Self::Patch { evidence, .. }
            | Self::Supersede { evidence, .. }
            | Self::Retire { evidence, .. }
            | Self::Link { evidence, .. }
            | Self::Unlink { evidence, .. } => evidence,
        }
    }

    pub(crate) fn validate_shape(&self) -> Result<()> {
        let encoded = serde_json::to_vec(self).map_err(|_| StateError::InvalidValue)?;
        if encoded.len() > MAX_CNF_RECORD_BYTES {
            return Err(StateError::CuratedLimit);
        }
        validate_evidence_list(self.evidence(), false)?;
        match self {
            Self::Upsert {
                key,
                kind,
                title,
                summary,
                body,
                attrs,
                aliases,
                confidence,
                base_rev,
                ..
            } => {
                let parsed = CuratedKey::parse(key)?;
                if parsed.kind != *kind || *base_rev < 0 {
                    return Err(StateError::InvalidValue);
                }
                validate_title(title)?;
                validate_summary(summary)?;
                if let Some(b) = body.as_deref() {
                    validate_body(b)?;
                }
                validate_attrs(attrs)?;
                validate_aliases(aliases)?;
                validate_confidence(*confidence)?;
            }
            Self::Patch {
                key,
                title,
                summary,
                body,
                clear_body,
                attrs,
                aliases,
                confidence,
                base_rev,
                ..
            } => {
                let _ = CuratedKey::parse(key)?;
                if *base_rev < 1 || (*clear_body && body.is_some()) {
                    return Err(StateError::InvalidValue);
                }
                if let Some(t) = title.as_deref() {
                    validate_title(t)?;
                }
                if let Some(s) = summary.as_deref() {
                    validate_summary(s)?;
                }
                if let Some(b) = body.as_deref() {
                    validate_body(b)?;
                }
                if let Some(map) = attrs.as_ref() {
                    validate_attrs(map)?;
                }
                if let Some(list) = aliases.as_ref() {
                    validate_aliases(list)?;
                }
                validate_confidence(*confidence)?;
            }
            Self::Supersede {
                key,
                kind,
                supersedes,
                title,
                summary,
                body,
                attrs,
                aliases,
                confidence,
                base_rev,
                ..
            } => {
                let parsed = CuratedKey::parse(key)?;
                let old = CuratedKey::parse(supersedes)?;
                if parsed.kind != *kind || parsed.canonical == old.canonical || *base_rev < 0 {
                    return Err(StateError::InvalidValue);
                }
                validate_title(title)?;
                validate_summary(summary)?;
                if let Some(b) = body.as_deref() {
                    validate_body(b)?;
                }
                validate_attrs(attrs)?;
                validate_aliases(aliases)?;
                validate_confidence(*confidence)?;
            }
            Self::Retire {
                key,
                reason,
                base_rev,
                ..
            } => {
                let _ = CuratedKey::parse(key)?;
                if *base_rev < 1 {
                    return Err(StateError::InvalidValue);
                }
                if let Some(r) = reason.as_deref() {
                    valid_text(r)?;
                    if r.chars().count() > MAX_NODE_SUMMARY_CHARS {
                        return Err(StateError::InvalidValue);
                    }
                }
            }
            Self::Link {
                from,
                to,
                confidence,
                ..
            } => {
                let f = CuratedKey::parse(from)?;
                let t = CuratedKey::parse(to)?;
                if f.canonical == t.canonical {
                    return Err(StateError::InvalidValue);
                }
                validate_confidence(*confidence)?;
            }
            Self::Unlink { from, to, .. } => {
                let f = CuratedKey::parse(from)?;
                let t = CuratedKey::parse(to)?;
                if f.canonical == t.canonical {
                    return Err(StateError::InvalidValue);
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug)]
pub struct NewCurationGeneration<'a> {
    pub id: &'a str,
    pub topic_id: &'a str,
    pub run_id: &'a str,
    pub profile: CurationProfile,
    pub asserted_by: AssertionSource,
    pub model_id: Option<&'a str>,
    pub base_generation_id: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CurationGeneration {
    pub id: String,
    pub topic_id: String,
    pub run_id: String,
    pub profile: CurationProfile,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub status: GenerationStatus,
    pub base_generation_id: Option<String>,
    pub projection_sha256: Option<String>,
    pub created_at_ms: i64,
    pub published_at_ms: Option<i64>,
    pub staged_by_client_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct RecordedCuratedOp {
    pub generation_id: String,
    pub shard_id: String,
    pub seq: i64,
    pub op: String,
    pub target_key: String,
    pub record_sha256: String,
    pub recorded_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CuratedNode {
    pub id: String,
    pub topic_id: String,
    pub canonical_key: String,
    pub kind: CuratedNodeKind,
    pub slug: String,
    pub current_rev: i64,
    pub title: String,
    pub summary: String,
    pub body: Option<String>,
    pub attrs: BTreeMap<String, AttrValue>,
    pub aliases: Vec<String>,
    pub status: CuratedNodeStatus,
    pub supersedes_node_id: Option<String>,
    pub superseded_by_node_id: Option<String>,
    pub generation_id: String,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CuratedNodeRevision {
    pub node_id: String,
    pub rev: i64,
    pub base_rev: i64,
    pub generation_id: String,
    pub op: String,
    pub canonical_key: String,
    pub kind: CuratedNodeKind,
    pub title: String,
    pub summary: String,
    pub body: Option<String>,
    pub attrs: BTreeMap<String, AttrValue>,
    pub aliases: Vec<String>,
    pub status: CuratedNodeStatus,
    pub supersedes_node_id: Option<String>,
    pub superseded_by_node_id: Option<String>,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
    pub recorded_at_ms: i64,
    pub evidence: Vec<EvidenceSpan>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CuratedEdge {
    pub id: String,
    pub topic_id: String,
    pub from_node_id: String,
    pub from_key: String,
    pub rel: CuratedEdgeRel,
    pub to_node_id: String,
    pub to_key: String,
    pub status: CuratedEdgeStatus,
    pub generation_id: String,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
    pub evidence: Vec<EvidenceSpan>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct PublishedGenerationReceipt {
    pub generation_id: String,
    pub topic_id: String,
    pub ops_applied: usize,
    pub ops_withheld: usize,
    pub published_at_ms: i64,
    pub projection_sha256: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CuratedRebuildReceipt {
    pub published_generations: usize,
    pub ops_replayed: usize,
    pub node_count: usize,
    pub revision_count: usize,
    pub edge_count: usize,
    pub projection_sha256: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CuratedIntegrityReport {
    pub foreign_key_violations: usize,
    pub op_log_count: usize,
    pub node_count: usize,
    pub revision_count: usize,
    pub edge_count: usize,
    /// Digest of the materialized tables as they are now.
    pub projection_sha256: String,
    /// Latest published generation (same order as rebuild), if any.
    pub published_generation_id: Option<String>,
    /// Digest that generation recorded when it was published.
    pub published_projection_sha256: Option<String>,
    /// `false` means the materialized tables drifted from the op log; run
    /// `rebuild_curated_store` only after investigating the cause.
    pub projection_matches_published: bool,
    /// Nodes whose canonical-key topic prefix is not their topic's slug.
    pub topic_slug_mismatches: usize,
}

impl CuratedIntegrityReport {
    /// True when no check found a problem.
    pub fn is_consistent(&self) -> bool {
        self.foreign_key_violations == 0
            && self.projection_matches_published
            && self.topic_slug_mismatches == 0
    }
}

fn valid_hex_64(raw: &str) -> bool {
    raw.len() == 64
        && raw
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_span_sha(raw: &str) -> bool {
    if let Some(rest) = raw.strip_prefix("b3:") {
        return valid_hex_64(rest);
    }
    if let Some(rest) = raw.strip_prefix("sha256:") {
        return valid_hex_64(rest);
    }
    false
}

fn validate_title(title: &str) -> Result<()> {
    valid_text(title)?;
    if title.trim().chars().count() > MAX_NODE_TITLE_CHARS || title.chars().any(char::is_control) {
        return Err(StateError::InvalidValue);
    }
    Ok(())
}

fn validate_summary(summary: &str) -> Result<()> {
    valid_text(summary)?;
    if summary.trim().chars().count() > MAX_NODE_SUMMARY_CHARS {
        return Err(StateError::InvalidValue);
    }
    Ok(())
}

fn validate_body(body: &str) -> Result<()> {
    valid_text(body)?;
    if body.len() > MAX_NODE_BODY_BYTES {
        return Err(StateError::CuratedLimit);
    }
    Ok(())
}

fn validate_confidence(confidence: Option<f64>) -> Result<()> {
    if let Some(c) = confidence {
        if !c.is_finite() || !(0.0..=1.0).contains(&c) {
            return Err(StateError::InvalidValue);
        }
    }
    Ok(())
}

fn normalize_confidence(confidence: Option<f64>) -> Option<f64> {
    confidence.map(|c| if c == 0.0 { 0.0 } else { c })
}

fn validate_attr_key(key: &str) -> Result<()> {
    let mut bytes = key.bytes();
    let Some(first) = bytes.next() else {
        return Err(StateError::InvalidValue);
    };
    if !first.is_ascii_lowercase() || key.len() > 48 {
        return Err(StateError::InvalidValue);
    }
    if !bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_') {
        return Err(StateError::InvalidValue);
    }
    Ok(())
}

fn validate_attrs(attrs: &BTreeMap<String, AttrValue>) -> Result<()> {
    if attrs.len() > MAX_NODE_ATTRS {
        return Err(StateError::CuratedLimit);
    }
    for (k, v) in attrs {
        validate_attr_key(k)?;
        match v {
            AttrValue::Bool(_) | AttrValue::Integer(_) => {}
            AttrValue::Float(f) => {
                if !f.is_finite() {
                    return Err(StateError::InvalidValue);
                }
            }
            AttrValue::String(s) => {
                if s.chars().count() > 512 || s.chars().any(char::is_control) {
                    return Err(StateError::InvalidValue);
                }
            }
        }
    }
    Ok(())
}

fn normalize_aliases(aliases: &[String]) -> Result<Vec<String>> {
    if aliases.len() > MAX_NODE_ALIASES {
        return Err(StateError::CuratedLimit);
    }
    let mut set = BTreeSet::new();
    for raw in aliases {
        let trimmed = raw.trim();
        if trimmed.is_empty()
            || trimmed.chars().count() > MAX_NODE_TITLE_CHARS
            || trimmed.chars().any(char::is_control)
        {
            return Err(StateError::InvalidValue);
        }
        set.insert(trimmed.to_owned());
    }
    Ok(set.into_iter().collect())
}

fn validate_aliases(aliases: &[String]) -> Result<()> {
    let _ = normalize_aliases(aliases)?;
    Ok(())
}

fn validate_evidence_list(evidence: &[EvidenceSpan], require_quote: bool) -> Result<()> {
    if evidence.is_empty() || evidence.len() > MAX_EVIDENCE_SPANS_PER_RECORD {
        return Err(StateError::InvalidValue);
    }
    let mut seen = BTreeSet::new();
    for item in evidence {
        valid_id(&item.src)?;
        if !item.src.starts_with("src:v1:") || !valid_hex_64(&item.src[7..]) {
            return Err(StateError::InvalidValue);
        }
        if item.msg < 0 || item.span[0] < 0 || item.span[1] <= item.span[0] {
            return Err(StateError::InvalidValue);
        }
        if !valid_span_sha(&item.sha) {
            return Err(StateError::InvalidValue);
        }
        if let Some(q) = item.quote.as_deref() {
            if q.is_empty() || q.len() > MAX_EVIDENCE_QUOTE_BYTES || q.contains('\0') {
                return Err(StateError::InvalidValue);
            }
        } else if require_quote {
            return Err(StateError::InvalidValue);
        }
        if !seen.insert((
            item.src.as_str(),
            item.msg,
            item.span[0],
            item.span[1],
            item.sha.as_str(),
        )) {
            return Err(StateError::InvalidValue);
        }
    }
    Ok(())
}

fn verify_registered_sources(db: &Connection, evidence: &[EvidenceSpan]) -> Result<()> {
    for item in evidence {
        let record = db
            .query_row(
                "SELECT id,provider,source_namespace,source_kind,key_type,source_key
                 FROM source_identities WHERE id=?1",
                [&item.src],
                source_record,
            )
            .optional()?
            .ok_or(StateError::InvalidValue)?;
        verify_source_record(&record)?;
        crate::source_redaction::assert_source_not_redacted(db, &item.src)?;
    }
    Ok(())
}

type RawGenerationRow = (
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    Option<String>,
    Option<String>,
    i64,
    Option<i64>,
    Option<String>,
);

fn generation_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RawGenerationRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
        row.get(6)?,
        row.get(7)?,
        row.get(8)?,
        row.get(9)?,
        row.get(10)?,
        row.get(11)?,
    ))
}

fn build_generation(tuple: RawGenerationRow) -> Result<CurationGeneration> {
    Ok(CurationGeneration {
        id: tuple.0,
        topic_id: tuple.1,
        run_id: tuple.2,
        profile: CurationProfile::parse(&tuple.3).map_err(|_| StateError::Corrupt)?,
        asserted_by: AssertionSource::parse(&tuple.4)?,
        model_id: tuple.5,
        status: GenerationStatus::parse(&tuple.6)?,
        base_generation_id: tuple.7,
        projection_sha256: tuple.8,
        created_at_ms: tuple.9,
        published_at_ms: tuple.10,
        staged_by_client_id: tuple.11,
    })
}

pub(crate) fn fetch_generation(
    db: &Connection,
    generation_id: &str,
) -> Result<Option<CurationGeneration>> {
    let raw = db
        .query_row(
            "SELECT id,topic_id,run_id,profile,asserted_by,model_id,status,
                    base_generation_id,projection_sha256,created_at_ms,published_at_ms,
                    staged_by_client_id
             FROM curation_generations WHERE id=?1",
            [generation_id],
            generation_from_row,
        )
        .optional()?;
    raw.map(build_generation).transpose()
}

struct StoredOp {
    generation_id: String,
    shard_id: String,
    seq: i64,
    record: CnfRecord,
    record_sha256: String,
    recorded_at_ms: i64,
    asserted_by: AssertionSource,
    model_id: Option<String>,
    topic_id: String,
    profile: CurationProfile,
}

/// One staged op of a generation as the run-staging path needs it.
#[derive(Clone, Debug)]
pub(crate) struct StagedOpRecord {
    pub shard_id: String,
    pub seq: i64,
    pub record: CnfRecord,
    pub record_sha256: String,
}

/// Integrity-verified staged ops of one generation in publish order.
pub(crate) fn staged_op_records(
    db: &Connection,
    generation: &CurationGeneration,
) -> Result<Vec<StagedOpRecord>> {
    Ok(load_generation_ops(db, generation)?
        .into_iter()
        .map(|op| StagedOpRecord {
            shard_id: op.shard_id,
            seq: op.seq,
            record: op.record,
            record_sha256: op.record_sha256,
        })
        .collect())
}

fn load_generation_ops(db: &Connection, generation: &CurationGeneration) -> Result<Vec<StoredOp>> {
    let mut stmt = db.prepare(
        "SELECT shard_id,seq,payload_json,record_sha256,recorded_at_ms
         FROM curated_op_log
         WHERE generation_id=?1
           AND NOT EXISTS(
             SELECT 1 FROM curated_published_withheld_ops w
             WHERE w.generation_id=curated_op_log.generation_id
               AND w.shard_id=curated_op_log.shard_id
               AND w.seq=curated_op_log.seq
           )",
    )?;
    let raw_ops = stmt
        .query_map([&generation.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut ops = Vec::with_capacity(raw_ops.len());
    for (shard_id, seq, payload_json, record_sha256, recorded_at_ms) in raw_ops {
        let actual_sha = format!("{:x}", Sha256::digest(payload_json.as_bytes()));
        if actual_sha != record_sha256 {
            return Err(StateError::Corrupt);
        }
        let record = CnfRecord::from_json_line(&payload_json).map_err(|_| StateError::Corrupt)?;
        let mut ev_stmt = db.prepare_cached(
            "SELECT source_ref,msg_index,span_start,span_end,span_sha,quote
             FROM curated_op_evidence_spans
             WHERE generation_id=?1 AND shard_id=?2 AND seq=?3
             ORDER BY ordinal",
        )?;
        let stored_ev = ev_stmt
            .query_map(params![&generation.id, &shard_id, seq], |r| {
                Ok(EvidenceSpan {
                    src: r.get(0)?,
                    msg: r.get(1)?,
                    span: [r.get(2)?, r.get(3)?],
                    sha: r.get(4)?,
                    quote: r.get(5)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        if stored_ev != record.evidence() {
            return Err(StateError::Corrupt);
        }
        ops.push(StoredOp {
            generation_id: generation.id.clone(),
            shard_id,
            seq,
            record,
            record_sha256,
            recorded_at_ms,
            asserted_by: generation.asserted_by,
            model_id: generation.model_id.clone(),
            topic_id: generation.topic_id.clone(),
            profile: generation.profile,
        });
    }
    ops.sort_by(|a, b| {
        (a.shard_id == "reconcile", &a.shard_id, a.seq).cmp(&(
            b.shard_id == "reconcile",
            &b.shard_id,
            b.seq,
        ))
    });
    Ok(ops)
}

#[derive(Clone, Debug)]
struct MaterializedNode {
    id: String,
    topic_id: String,
    canonical_key: String,
    kind: CuratedNodeKind,
    slug: String,
    current_rev: i64,
    title: String,
    summary: String,
    body: Option<String>,
    attrs: BTreeMap<String, AttrValue>,
    aliases: Vec<String>,
    status: CuratedNodeStatus,
    supersedes_node_id: Option<String>,
    superseded_by_node_id: Option<String>,
    generation_id: String,
    asserted_by: AssertionSource,
    model_id: Option<String>,
    confidence: Option<f64>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Clone, Debug)]
struct MaterializedRevision {
    node_id: String,
    rev: i64,
    base_rev: i64,
    generation_id: String,
    op: String,
    canonical_key: String,
    kind: CuratedNodeKind,
    title: String,
    summary: String,
    body: Option<String>,
    attrs: BTreeMap<String, AttrValue>,
    aliases: Vec<String>,
    status: CuratedNodeStatus,
    supersedes_node_id: Option<String>,
    superseded_by_node_id: Option<String>,
    asserted_by: AssertionSource,
    model_id: Option<String>,
    confidence: Option<f64>,
    recorded_at_ms: i64,
    evidence: Vec<EvidenceSpan>,
}

#[derive(Clone, Debug)]
struct MaterializedEdge {
    id: String,
    topic_id: String,
    from_node_id: String,
    rel: CuratedEdgeRel,
    to_node_id: String,
    status: CuratedEdgeStatus,
    generation_id: String,
    asserted_by: AssertionSource,
    model_id: Option<String>,
    confidence: Option<f64>,
    created_at_ms: i64,
    updated_at_ms: i64,
    evidence: Vec<EvidenceSpan>,
}

#[derive(Default)]
struct CuratedProjectionState {
    nodes_by_key: BTreeMap<String, MaterializedNode>,
    key_by_id: HashMap<String, String>,
    aliases_by_topic: BTreeMap<(String, String), String>,
    revisions: Vec<MaterializedRevision>,
    edges: BTreeMap<String, MaterializedEdge>,
    /// Incremental-write tracking, used by `publish_generation` only (rebuild
    /// always rewrites every table). Canonical keys of nodes changed since load.
    dirty_nodes: BTreeSet<String>,
    /// Edge ids created or changed since load.
    dirty_edges: BTreeSet<String>,
    /// Number of `revisions` already persisted when the state was loaded;
    /// revisions are append-only, so `revisions[persisted_revisions..]` is new.
    persisted_revisions: usize,
}

impl CuratedProjectionState {
    fn put_node(&mut self, node: MaterializedNode) {
        self.dirty_nodes.insert(node.canonical_key.clone());
        self.nodes_by_key.insert(node.canonical_key.clone(), node);
    }

    fn apply_op(&mut self, op: &StoredOp) -> Result<()> {
        let _ = &op.record_sha256;
        match &op.record {
            CnfRecord::Upsert {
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
            } => {
                if op.profile == CurationProfile::Brief && body.is_some() {
                    return Err(StateError::InvalidValue);
                }
                let parsed = CuratedKey::parse(key)?;
                let node_id = curated_node_id_for_key(&parsed.canonical)?;
                let norm_aliases = normalize_aliases(aliases)?;
                let norm_conf = normalize_confidence(*confidence);
                let (new_rev, created_at_ms, supersedes_node_id) =
                    if let Some(existing) = self.nodes_by_key.get(&parsed.canonical) {
                        if existing.status != CuratedNodeStatus::Active {
                            return Err(StateError::InvalidValue);
                        }
                        if *base_rev != existing.current_rev {
                            return Err(StateError::RevisionConflict);
                        }
                        (
                            existing.current_rev + 1,
                            existing.created_at_ms,
                            existing.supersedes_node_id.clone(),
                        )
                    } else {
                        if *base_rev != 0 {
                            return Err(StateError::RevisionConflict);
                        }
                        (1, op.recorded_at_ms, None)
                    };
                self.replace_aliases(&op.topic_id, &node_id, &norm_aliases)?;
                let node = MaterializedNode {
                    id: node_id.clone(),
                    topic_id: op.topic_id.clone(),
                    canonical_key: parsed.canonical.clone(),
                    kind: *kind,
                    slug: parsed.slug,
                    current_rev: new_rev,
                    title: title.trim().to_owned(),
                    summary: summary.trim().to_owned(),
                    body: body.clone(),
                    attrs: attrs.clone(),
                    aliases: norm_aliases.clone(),
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id: supersedes_node_id.clone(),
                    superseded_by_node_id: None,
                    generation_id: op.generation_id.clone(),
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    created_at_ms,
                    updated_at_ms: op.recorded_at_ms,
                };
                self.key_by_id
                    .insert(node_id.clone(), parsed.canonical.clone());
                self.put_node(node.clone());
                self.revisions.push(MaterializedRevision {
                    node_id,
                    rev: new_rev,
                    base_rev: *base_rev,
                    generation_id: op.generation_id.clone(),
                    op: "upsert".into(),
                    canonical_key: parsed.canonical,
                    kind: *kind,
                    title: node.title,
                    summary: node.summary,
                    body: node.body,
                    attrs: node.attrs,
                    aliases: norm_aliases,
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id,
                    superseded_by_node_id: None,
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    recorded_at_ms: op.recorded_at_ms,
                    evidence: evidence.clone(),
                });
            }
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
                if op.profile == CurationProfile::Brief && body.is_some() {
                    return Err(StateError::InvalidValue);
                }
                let parsed = CuratedKey::parse(key)?;
                let existing = self
                    .nodes_by_key
                    .get(&parsed.canonical)
                    .cloned()
                    .ok_or(StateError::InvalidValue)?;
                if existing.status != CuratedNodeStatus::Active {
                    return Err(StateError::InvalidValue);
                }
                if *base_rev != existing.current_rev {
                    return Err(StateError::RevisionConflict);
                }
                let next_title = title
                    .as_deref()
                    .map(|t| t.trim().to_owned())
                    .unwrap_or(existing.title);
                let next_summary = summary
                    .as_deref()
                    .map(|s| s.trim().to_owned())
                    .unwrap_or(existing.summary);
                let next_body = if *clear_body {
                    None
                } else if body.is_some() {
                    body.clone()
                } else {
                    existing.body
                };
                let mut next_attrs = existing.attrs;
                if let Some(patch_attrs) = attrs {
                    for (k, v) in patch_attrs {
                        next_attrs.insert(k.clone(), v.clone());
                    }
                    validate_attrs(&next_attrs)?;
                }
                let next_aliases = if let Some(list) = aliases {
                    let norm = normalize_aliases(list)?;
                    self.replace_aliases(&existing.topic_id, &existing.id, &norm)?;
                    norm
                } else {
                    existing.aliases
                };
                let new_rev = existing.current_rev + 1;
                let norm_conf = normalize_confidence(*confidence).or(existing.confidence);
                let node = MaterializedNode {
                    id: existing.id.clone(),
                    topic_id: existing.topic_id.clone(),
                    canonical_key: existing.canonical_key.clone(),
                    kind: existing.kind,
                    slug: existing.slug,
                    current_rev: new_rev,
                    title: next_title.clone(),
                    summary: next_summary.clone(),
                    body: next_body.clone(),
                    attrs: next_attrs.clone(),
                    aliases: next_aliases.clone(),
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id: existing.supersedes_node_id.clone(),
                    superseded_by_node_id: None,
                    generation_id: op.generation_id.clone(),
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    created_at_ms: existing.created_at_ms,
                    updated_at_ms: op.recorded_at_ms,
                };
                self.put_node(node);
                self.revisions.push(MaterializedRevision {
                    node_id: existing.id,
                    rev: new_rev,
                    base_rev: *base_rev,
                    generation_id: op.generation_id.clone(),
                    op: "patch".into(),
                    canonical_key: parsed.canonical,
                    kind: existing.kind,
                    title: next_title,
                    summary: next_summary,
                    body: next_body,
                    attrs: next_attrs,
                    aliases: next_aliases,
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id: existing.supersedes_node_id,
                    superseded_by_node_id: None,
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    recorded_at_ms: op.recorded_at_ms,
                    evidence: evidence.clone(),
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
                if op.profile == CurationProfile::Brief && body.is_some() {
                    return Err(StateError::InvalidValue);
                }
                let parsed = CuratedKey::parse(key)?;
                let old_key = CuratedKey::parse(supersedes)?;
                let old_node = self
                    .nodes_by_key
                    .get(&old_key.canonical)
                    .cloned()
                    .ok_or(StateError::InvalidValue)?;
                if old_node.status != CuratedNodeStatus::Active {
                    return Err(StateError::InvalidValue);
                }
                let new_id = curated_node_id_for_key(&parsed.canonical)?;
                if new_id == old_node.id {
                    return Err(StateError::InvalidValue);
                }
                let (new_rev, created_at_ms) =
                    if let Some(existing_b) = self.nodes_by_key.get(&parsed.canonical) {
                        if existing_b.status != CuratedNodeStatus::Active {
                            return Err(StateError::InvalidValue);
                        }
                        if *base_rev != existing_b.current_rev {
                            return Err(StateError::RevisionConflict);
                        }
                        (existing_b.current_rev + 1, existing_b.created_at_ms)
                    } else {
                        if *base_rev != 0 {
                            return Err(StateError::RevisionConflict);
                        }
                        (1, op.recorded_at_ms)
                    };
                let norm_aliases = normalize_aliases(aliases)?;
                let norm_conf = normalize_confidence(*confidence);
                self.replace_aliases(&op.topic_id, &new_id, &norm_aliases)?;
                let new_node = MaterializedNode {
                    id: new_id.clone(),
                    topic_id: op.topic_id.clone(),
                    canonical_key: parsed.canonical.clone(),
                    kind: *kind,
                    slug: parsed.slug,
                    current_rev: new_rev,
                    title: title.trim().to_owned(),
                    summary: summary.trim().to_owned(),
                    body: body.clone(),
                    attrs: attrs.clone(),
                    aliases: norm_aliases.clone(),
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id: Some(old_node.id.clone()),
                    superseded_by_node_id: None,
                    generation_id: op.generation_id.clone(),
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    created_at_ms,
                    updated_at_ms: op.recorded_at_ms,
                };
                self.key_by_id
                    .insert(new_id.clone(), parsed.canonical.clone());
                self.put_node(new_node.clone());
                self.revisions.push(MaterializedRevision {
                    node_id: new_id.clone(),
                    rev: new_rev,
                    base_rev: *base_rev,
                    generation_id: op.generation_id.clone(),
                    op: "supersede".into(),
                    canonical_key: parsed.canonical,
                    kind: *kind,
                    title: new_node.title,
                    summary: new_node.summary,
                    body: new_node.body,
                    attrs: new_node.attrs,
                    aliases: norm_aliases,
                    status: CuratedNodeStatus::Active,
                    supersedes_node_id: Some(old_node.id.clone()),
                    superseded_by_node_id: None,
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: norm_conf,
                    recorded_at_ms: op.recorded_at_ms,
                    evidence: evidence.clone(),
                });

                self.mark_node_superseded(&old_node, &new_id, op, "supersede", evidence);
                self.upsert_edge_internal(
                    op,
                    &new_id,
                    CuratedEdgeRel::Supersedes,
                    &old_node.id,
                    evidence,
                    norm_conf,
                )?;
            }
            CnfRecord::Retire {
                key,
                reason,
                evidence,
                base_rev,
            } => {
                let parsed = CuratedKey::parse(key)?;
                let existing = self
                    .nodes_by_key
                    .get(&parsed.canonical)
                    .cloned()
                    .ok_or(StateError::InvalidValue)?;
                if existing.status != CuratedNodeStatus::Active {
                    return Err(StateError::InvalidValue);
                }
                if *base_rev != existing.current_rev {
                    return Err(StateError::RevisionConflict);
                }
                let new_rev = existing.current_rev + 1;
                let summary = reason
                    .as_deref()
                    .map(|r| r.trim().to_owned())
                    .unwrap_or(existing.summary);
                let node = MaterializedNode {
                    id: existing.id.clone(),
                    topic_id: existing.topic_id.clone(),
                    canonical_key: existing.canonical_key.clone(),
                    kind: existing.kind,
                    slug: existing.slug,
                    current_rev: new_rev,
                    title: existing.title.clone(),
                    summary: summary.clone(),
                    body: existing.body.clone(),
                    attrs: existing.attrs.clone(),
                    aliases: existing.aliases.clone(),
                    status: CuratedNodeStatus::Retired,
                    supersedes_node_id: existing.supersedes_node_id.clone(),
                    superseded_by_node_id: existing.superseded_by_node_id.clone(),
                    generation_id: op.generation_id.clone(),
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: existing.confidence,
                    created_at_ms: existing.created_at_ms,
                    updated_at_ms: op.recorded_at_ms,
                };
                self.put_node(node);
                self.revisions.push(MaterializedRevision {
                    node_id: existing.id,
                    rev: new_rev,
                    base_rev: *base_rev,
                    generation_id: op.generation_id.clone(),
                    op: "retire".into(),
                    canonical_key: parsed.canonical,
                    kind: existing.kind,
                    title: existing.title,
                    summary,
                    body: existing.body,
                    attrs: existing.attrs,
                    aliases: existing.aliases,
                    status: CuratedNodeStatus::Retired,
                    supersedes_node_id: existing.supersedes_node_id,
                    superseded_by_node_id: existing.superseded_by_node_id,
                    asserted_by: op.asserted_by,
                    model_id: op.model_id.clone(),
                    confidence: existing.confidence,
                    recorded_at_ms: op.recorded_at_ms,
                    evidence: evidence.clone(),
                });
            }
            CnfRecord::Link {
                from,
                rel,
                to,
                evidence,
                confidence,
            } => {
                let f = CuratedKey::parse(from)?;
                let t = CuratedKey::parse(to)?;
                let from_node = self
                    .nodes_by_key
                    .get(&f.canonical)
                    .cloned()
                    .ok_or(StateError::InvalidValue)?;
                let to_node = self
                    .nodes_by_key
                    .get(&t.canonical)
                    .cloned()
                    .ok_or(StateError::InvalidValue)?;
                if from_node.id == to_node.id {
                    return Err(StateError::InvalidValue);
                }
                if *rel == CuratedEdgeRel::Supersedes {
                    if from_node.status != CuratedNodeStatus::Active {
                        return Err(StateError::InvalidValue);
                    }
                    match to_node.status {
                        CuratedNodeStatus::Active => {
                            self.mark_node_superseded(
                                &to_node,
                                &from_node.id,
                                op,
                                "link",
                                evidence,
                            );
                            if let Some(mut updated_from) =
                                self.nodes_by_key.get(&from_node.canonical_key).cloned()
                            {
                                if updated_from.supersedes_node_id.is_none() {
                                    updated_from.supersedes_node_id = Some(to_node.id.clone());
                                    self.put_node(updated_from);
                                }
                            }
                        }
                        CuratedNodeStatus::Superseded
                            if to_node.superseded_by_node_id.as_deref() == Some(&from_node.id) => {}
                        _ => return Err(StateError::InvalidValue),
                    }
                }
                self.upsert_edge_internal(
                    op,
                    &from_node.id,
                    *rel,
                    &to_node.id,
                    evidence,
                    normalize_confidence(*confidence),
                )?;
            }
            CnfRecord::Unlink {
                from,
                rel,
                to,
                evidence,
            } => {
                let f = CuratedKey::parse(from)?;
                let t = CuratedKey::parse(to)?;
                let from_node = self
                    .nodes_by_key
                    .get(&f.canonical)
                    .ok_or(StateError::InvalidValue)?;
                let to_node = self
                    .nodes_by_key
                    .get(&t.canonical)
                    .ok_or(StateError::InvalidValue)?;
                let edge_id = curated_edge_id(&from_node.id, *rel, &to_node.id)?;
                self.dirty_edges.insert(edge_id.clone());
                let existing = self
                    .edges
                    .get_mut(&edge_id)
                    .ok_or(StateError::InvalidValue)?;
                if existing.status != CuratedEdgeStatus::Active {
                    return Err(StateError::InvalidValue);
                }
                existing.status = CuratedEdgeStatus::Unlinked;
                existing.generation_id = op.generation_id.clone();
                existing.asserted_by = op.asserted_by;
                existing.model_id = op.model_id.clone();
                existing.updated_at_ms = op.recorded_at_ms;
                existing.evidence = evidence.clone();
            }
        }
        Ok(())
    }

    fn replace_aliases(&mut self, topic_id: &str, node_id: &str, aliases: &[String]) -> Result<()> {
        for alias in aliases {
            if let Some(owner) = self
                .aliases_by_topic
                .get(&(topic_id.to_owned(), alias.clone()))
            {
                if owner != node_id {
                    return Err(StateError::InvalidValue);
                }
            }
        }
        // Drop only this node's previous aliases (O(aliases of the node)),
        // not a scan of every alias in the store.
        let previous: Vec<String> = self
            .key_by_id
            .get(node_id)
            .and_then(|key| self.nodes_by_key.get(key))
            .map(|n| n.aliases.clone())
            .unwrap_or_default();
        for alias in previous {
            self.aliases_by_topic.remove(&(topic_id.to_owned(), alias));
        }
        for alias in aliases {
            self.aliases_by_topic
                .insert((topic_id.to_owned(), alias.clone()), node_id.to_owned());
        }
        Ok(())
    }

    fn mark_node_superseded(
        &mut self,
        old_node: &MaterializedNode,
        by_node_id: &str,
        op: &StoredOp,
        rev_op: &str,
        evidence: &[EvidenceSpan],
    ) {
        let next_rev = old_node.current_rev + 1;
        let updated = MaterializedNode {
            current_rev: next_rev,
            status: CuratedNodeStatus::Superseded,
            superseded_by_node_id: Some(by_node_id.to_owned()),
            generation_id: op.generation_id.clone(),
            asserted_by: op.asserted_by,
            model_id: op.model_id.clone(),
            updated_at_ms: op.recorded_at_ms,
            ..old_node.clone()
        };
        self.put_node(updated);
        self.revisions.push(MaterializedRevision {
            node_id: old_node.id.clone(),
            rev: next_rev,
            base_rev: old_node.current_rev,
            generation_id: op.generation_id.clone(),
            op: rev_op.to_owned(),
            canonical_key: old_node.canonical_key.clone(),
            kind: old_node.kind,
            title: old_node.title.clone(),
            summary: old_node.summary.clone(),
            body: old_node.body.clone(),
            attrs: old_node.attrs.clone(),
            aliases: old_node.aliases.clone(),
            status: CuratedNodeStatus::Superseded,
            supersedes_node_id: old_node.supersedes_node_id.clone(),
            superseded_by_node_id: Some(by_node_id.to_owned()),
            asserted_by: op.asserted_by,
            model_id: op.model_id.clone(),
            confidence: old_node.confidence,
            recorded_at_ms: op.recorded_at_ms,
            evidence: evidence.to_vec(),
        });
    }

    fn upsert_edge_internal(
        &mut self,
        op: &StoredOp,
        from_node_id: &str,
        rel: CuratedEdgeRel,
        to_node_id: &str,
        evidence: &[EvidenceSpan],
        confidence: Option<f64>,
    ) -> Result<()> {
        let edge_id = curated_edge_id(from_node_id, rel, to_node_id)?;
        self.dirty_edges.insert(edge_id.clone());
        let created_at_ms = self
            .edges
            .get(&edge_id)
            .map_or(op.recorded_at_ms, |e| e.created_at_ms);
        self.edges.insert(
            edge_id.clone(),
            MaterializedEdge {
                id: edge_id,
                topic_id: op.topic_id.clone(),
                from_node_id: from_node_id.to_owned(),
                rel,
                to_node_id: to_node_id.to_owned(),
                status: CuratedEdgeStatus::Active,
                generation_id: op.generation_id.clone(),
                asserted_by: op.asserted_by,
                model_id: op.model_id.clone(),
                confidence,
                created_at_ms,
                updated_at_ms: op.recorded_at_ms,
                evidence: evidence.to_vec(),
            },
        );
        Ok(())
    }

    fn digest(&self) -> Result<String> {
        let mut hash = Sha256::new();
        hash.update(b"mind-place:curated-projection:v1\0");
        let mut nodes: Vec<&MaterializedNode> = self.nodes_by_key.values().collect();
        nodes.sort_by(|a, b| a.canonical_key.cmp(&b.canonical_key));
        for node in nodes {
            let attrs = serde_json::to_string(&node.attrs).map_err(|_| StateError::Corrupt)?;
            let aliases = serde_json::to_string(&node.aliases).map_err(|_| StateError::Corrupt)?;
            let conf = node
                .confidence
                .map(|v| format!("{v:.12}"))
                .unwrap_or_default();
            for field in [
                "N",
                &node.id,
                &node.topic_id,
                &node.canonical_key,
                node.kind.as_str(),
                &node.slug,
                &node.current_rev.to_string(),
                &node.title,
                &node.summary,
                node.body.as_deref().unwrap_or(""),
                &attrs,
                &aliases,
                node.status.as_str(),
                node.supersedes_node_id.as_deref().unwrap_or(""),
                node.superseded_by_node_id.as_deref().unwrap_or(""),
                &node.generation_id,
                node.asserted_by.as_str(),
                node.model_id.as_deref().unwrap_or(""),
                &conf,
                &node.created_at_ms.to_string(),
                &node.updated_at_ms.to_string(),
            ] {
                hash_field(&mut hash, field);
            }
        }
        let mut revs: Vec<&MaterializedRevision> = self.revisions.iter().collect();
        revs.sort_by(|a, b| a.node_id.cmp(&b.node_id).then_with(|| a.rev.cmp(&b.rev)));
        for rev in revs {
            let attrs = serde_json::to_string(&rev.attrs).map_err(|_| StateError::Corrupt)?;
            let aliases = serde_json::to_string(&rev.aliases).map_err(|_| StateError::Corrupt)?;
            let ev = serde_json::to_string(&rev.evidence).map_err(|_| StateError::Corrupt)?;
            for field in [
                "R",
                &rev.node_id,
                &rev.rev.to_string(),
                &rev.base_rev.to_string(),
                &rev.generation_id,
                &rev.op,
                &rev.canonical_key,
                rev.kind.as_str(),
                &rev.title,
                &rev.summary,
                rev.body.as_deref().unwrap_or(""),
                &attrs,
                &aliases,
                rev.status.as_str(),
                rev.supersedes_node_id.as_deref().unwrap_or(""),
                rev.superseded_by_node_id.as_deref().unwrap_or(""),
                &rev.recorded_at_ms.to_string(),
                &ev,
            ] {
                hash_field(&mut hash, field);
            }
        }
        let mut edges: Vec<&MaterializedEdge> = self.edges.values().collect();
        edges.sort_by(|a, b| a.id.cmp(&b.id));
        for edge in edges {
            let ev = serde_json::to_string(&edge.evidence).map_err(|_| StateError::Corrupt)?;
            let conf = edge
                .confidence
                .map(|v| format!("{v:.12}"))
                .unwrap_or_default();
            for field in [
                "E",
                &edge.id,
                &edge.topic_id,
                &edge.from_node_id,
                edge.rel.as_str(),
                &edge.to_node_id,
                edge.status.as_str(),
                &edge.generation_id,
                edge.asserted_by.as_str(),
                edge.model_id.as_deref().unwrap_or(""),
                &conf,
                &edge.created_at_ms.to_string(),
                &edge.updated_at_ms.to_string(),
                &ev,
            ] {
                hash_field(&mut hash, field);
            }
        }
        Ok(format!("{:x}", hash.finalize()))
    }

    /// Rewrites every materialized curated table from this in-memory state in
    /// one transaction while keeping `PRAGMA foreign_keys = ON` and existing
    /// `topic_memberships` FKs valid. Used by `rebuild_curated_store`; publish
    /// uses [`Self::write_incremental`].
    fn write_to_db(&self, tx: &Transaction<'_>) -> Result<()> {
        tx.execute("DELETE FROM curated_edge_evidence_spans", [])?;
        tx.execute("DELETE FROM curated_edges", [])?;
        tx.execute("DELETE FROM curated_node_evidence_spans", [])?;
        tx.execute("DELETE FROM curated_node_revisions", [])?;
        tx.execute("DELETE FROM curated_node_aliases", [])?;
        tx.execute(
            "UPDATE curated_nodes SET status='active',supersedes_node_id=NULL,superseded_by_node_id=NULL",
            [],
        )?;

        let mut existing_ids = Vec::new();
        {
            let mut stmt = tx.prepare("SELECT id FROM curated_nodes")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            for row in rows {
                existing_ids.push(row?);
            }
        }
        let live_ids: BTreeSet<&str> = self.nodes_by_key.values().map(|n| n.id.as_str()).collect();

        for node in self.nodes_by_key.values() {
            write_node_row(tx, node)?;
        }

        for id in existing_ids {
            if !live_ids.contains(id.as_str()) {
                tx.execute("DELETE FROM curated_nodes WHERE id=?1", [&id])
                    .map_err(|_| StateError::Corrupt)?;
            }
        }

        for node in self.nodes_by_key.values() {
            write_node_links(tx, node)?;
        }

        for ((topic_id, alias), node_id) in &self.aliases_by_topic {
            insert_alias_row(tx, topic_id, alias, node_id)?;
        }

        let mut revs: Vec<&MaterializedRevision> = self.revisions.iter().collect();
        revs.sort_by(|a, b| a.node_id.cmp(&b.node_id).then_with(|| a.rev.cmp(&b.rev)));
        for rev in revs {
            write_revision_row(tx, rev)?;
        }

        for edge in self.edges.values() {
            write_edge_row(tx, edge)?;
        }
        Ok(())
    }

    /// Writes only what `apply_op` changed since [`load_published_projection_from_db`]:
    /// dirty nodes (and their aliases), newly appended revisions and dirty edges.
    /// Cost is proportional to the generation, not to the store. The result is
    /// row-for-row what `write_to_db` would produce for the same state (the
    /// tests compare both through `rebuild_curated_store` digests).
    fn write_incremental(&self, tx: &Transaction<'_>) -> Result<()> {
        let dirty: Vec<&MaterializedNode> = self
            .dirty_nodes
            .iter()
            .filter_map(|key| self.nodes_by_key.get(key))
            .collect();
        for node in &dirty {
            write_node_row(tx, node)?;
        }
        for node in &dirty {
            tx.prepare_cached("DELETE FROM curated_node_aliases WHERE node_id=?1")?
                .execute([&node.id])?;
        }
        for node in &dirty {
            write_node_links(tx, node)?;
        }
        // Alias rows are written after every dirty node exists and after all
        // stale rows of dirty nodes are gone, so ownership moves between nodes
        // inside one generation cannot collide on (topic_id, alias).
        for node in &dirty {
            for alias in &node.aliases {
                insert_alias_row(tx, &node.topic_id, alias, &node.id)?;
            }
        }
        for rev in &self.revisions[self.persisted_revisions..] {
            write_revision_row(tx, rev)?;
        }
        for edge_id in &self.dirty_edges {
            if let Some(edge) = self.edges.get(edge_id) {
                tx.prepare_cached("DELETE FROM curated_edge_evidence_spans WHERE edge_id=?1")?
                    .execute([edge_id])?;
                write_edge_row(tx, edge)?;
            }
        }
        Ok(())
    }
}

/// Upserts one node row as `active` without supersession links; the links are
/// applied afterwards by [`write_node_links`] so FKs between nodes written in
/// the same pass never reference a missing row.
fn write_node_row(tx: &Transaction<'_>, node: &MaterializedNode) -> Result<()> {
    let attrs_json = serde_json::to_string(&node.attrs).map_err(|_| StateError::Corrupt)?;
    tx.prepare_cached(
        "INSERT INTO curated_nodes (
           id,topic_id,canonical_key,kind,slug,current_rev,title,summary,body,attrs_json,
           status,supersedes_node_id,superseded_by_node_id,generation_id,asserted_by,
           model_id,confidence,created_at_ms,updated_at_ms
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,'active',NULL,NULL,?11,?12,?13,?14,?15,?16)
         ON CONFLICT(id) DO UPDATE SET
           topic_id=excluded.topic_id,
           canonical_key=excluded.canonical_key,
           kind=excluded.kind,
           slug=excluded.slug,
           current_rev=excluded.current_rev,
           title=excluded.title,
           summary=excluded.summary,
           body=excluded.body,
           attrs_json=excluded.attrs_json,
           status='active',
           supersedes_node_id=NULL,
           superseded_by_node_id=NULL,
           generation_id=excluded.generation_id,
           asserted_by=excluded.asserted_by,
           model_id=excluded.model_id,
           confidence=excluded.confidence,
           created_at_ms=excluded.created_at_ms,
           updated_at_ms=excluded.updated_at_ms",
    )?
    .execute(params![
        node.id,
        node.topic_id,
        node.canonical_key,
        node.kind.as_str(),
        node.slug,
        node.current_rev,
        node.title,
        node.summary,
        node.body,
        attrs_json,
        node.generation_id,
        node.asserted_by.as_str(),
        node.model_id,
        node.confidence,
        node.created_at_ms,
        node.updated_at_ms,
    ])?;
    Ok(())
}

fn write_node_links(tx: &Transaction<'_>, node: &MaterializedNode) -> Result<()> {
    if node.status != CuratedNodeStatus::Active
        || node.supersedes_node_id.is_some()
        || node.superseded_by_node_id.is_some()
    {
        tx.prepare_cached(
            "UPDATE curated_nodes
             SET status=?2,supersedes_node_id=?3,superseded_by_node_id=?4
             WHERE id=?1",
        )?
        .execute(params![
            node.id,
            node.status.as_str(),
            node.supersedes_node_id,
            node.superseded_by_node_id,
        ])?;
    }
    Ok(())
}

fn insert_alias_row(
    tx: &Transaction<'_>,
    topic_id: &str,
    alias: &str,
    node_id: &str,
) -> Result<()> {
    tx.prepare_cached("INSERT INTO curated_node_aliases(topic_id,alias,node_id) VALUES(?1,?2,?3)")?
        .execute(params![topic_id, alias, node_id])?;
    Ok(())
}

fn write_revision_row(tx: &Transaction<'_>, rev: &MaterializedRevision) -> Result<()> {
    let attrs_json = serde_json::to_string(&rev.attrs).map_err(|_| StateError::Corrupt)?;
    let aliases_json = serde_json::to_string(&rev.aliases).map_err(|_| StateError::Corrupt)?;
    tx.prepare_cached(
        "INSERT INTO curated_node_revisions (
           node_id,rev,base_rev,generation_id,op,canonical_key,kind,title,summary,body,
           attrs_json,aliases_json,status,supersedes_node_id,superseded_by_node_id,
           asserted_by,model_id,confidence,recorded_at_ms
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19)",
    )?
    .execute(params![
        rev.node_id,
        rev.rev,
        rev.base_rev,
        rev.generation_id,
        rev.op,
        rev.canonical_key,
        rev.kind.as_str(),
        rev.title,
        rev.summary,
        rev.body,
        attrs_json,
        aliases_json,
        rev.status.as_str(),
        rev.supersedes_node_id,
        rev.superseded_by_node_id,
        rev.asserted_by.as_str(),
        rev.model_id,
        rev.confidence,
        rev.recorded_at_ms,
    ])?;
    for (ordinal, span) in rev.evidence.iter().enumerate() {
        tx.prepare_cached(
            "INSERT INTO curated_node_evidence_spans (
               node_id,rev,ordinal,source_ref,msg_index,span_start,span_end,span_sha,quote
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        )?
        .execute(params![
            rev.node_id,
            rev.rev,
            ordinal as i64,
            span.src,
            span.msg,
            span.span[0],
            span.span[1],
            span.sha,
            span.quote,
        ])?;
    }
    Ok(())
}

/// Upserts one edge row and (re)inserts its evidence. Callers that replace an
/// existing edge must delete its stale evidence rows first.
fn write_edge_row(tx: &Transaction<'_>, edge: &MaterializedEdge) -> Result<()> {
    tx.prepare_cached(
        "INSERT INTO curated_edges (
           id,topic_id,from_node_id,rel,to_node_id,status,generation_id,asserted_by,
           model_id,confidence,created_at_ms,updated_at_ms
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)
         ON CONFLICT(id) DO UPDATE SET
           topic_id=excluded.topic_id,
           status=excluded.status,
           generation_id=excluded.generation_id,
           asserted_by=excluded.asserted_by,
           model_id=excluded.model_id,
           confidence=excluded.confidence,
           created_at_ms=excluded.created_at_ms,
           updated_at_ms=excluded.updated_at_ms",
    )?
    .execute(params![
        edge.id,
        edge.topic_id,
        edge.from_node_id,
        edge.rel.as_str(),
        edge.to_node_id,
        edge.status.as_str(),
        edge.generation_id,
        edge.asserted_by.as_str(),
        edge.model_id,
        edge.confidence,
        edge.created_at_ms,
        edge.updated_at_ms,
    ])?;
    for (ordinal, span) in edge.evidence.iter().enumerate() {
        tx.prepare_cached(
            "INSERT INTO curated_edge_evidence_spans (
               edge_id,ordinal,source_ref,msg_index,span_start,span_end,span_sha,quote
             ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
        )?
        .execute(params![
            edge.id,
            ordinal as i64,
            span.src,
            span.msg,
            span.span[0],
            span.span[1],
            span.sha,
            span.quote,
        ])?;
    }
    Ok(())
}

fn hash_field(hash: &mut Sha256, value: &str) {
    hash.update((value.len() as u64).to_be_bytes());
    hash.update(value.as_bytes());
}

const NODE_COLUMNS: &str = "id,topic_id,canonical_key,kind,slug,current_rev,title,summary,body,
     attrs_json,status,supersedes_node_id,superseded_by_node_id,generation_id,asserted_by,
     model_id,confidence,created_at_ms,updated_at_ms";

type RawNode = (
    String,
    String,
    String,
    String,
    String,
    i64,
    String,
    String,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    String,
    Option<String>,
    Option<f64>,
    i64,
    i64,
);

fn raw_node(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawNode> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
        r.get(13)?,
        r.get(14)?,
        r.get(15)?,
        r.get(16)?,
        r.get(17)?,
        r.get(18)?,
    ))
}

fn build_node(raw: RawNode, aliases: Vec<String>) -> Result<MaterializedNode> {
    let attrs: BTreeMap<String, AttrValue> =
        serde_json::from_str(&raw.9).map_err(|_| StateError::Corrupt)?;
    Ok(MaterializedNode {
        id: raw.0,
        topic_id: raw.1,
        canonical_key: raw.2,
        kind: CuratedNodeKind::parse(&raw.3).map_err(|_| StateError::Corrupt)?,
        slug: raw.4,
        current_rev: raw.5,
        title: raw.6,
        summary: raw.7,
        body: raw.8,
        attrs,
        aliases,
        status: CuratedNodeStatus::parse(&raw.10)?,
        supersedes_node_id: raw.11,
        superseded_by_node_id: raw.12,
        generation_id: raw.13,
        asserted_by: AssertionSource::parse(&raw.14)?,
        model_id: raw.15,
        confidence: raw.16,
        created_at_ms: raw.17,
        updated_at_ms: raw.18,
    })
}

const REVISION_COLUMNS: &str = "node_id,rev,base_rev,generation_id,op,canonical_key,kind,title,
     summary,body,attrs_json,aliases_json,status,supersedes_node_id,superseded_by_node_id,
     asserted_by,model_id,confidence,recorded_at_ms";

type RawRevision = (
    String,
    i64,
    i64,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    String,
    String,
    String,
    Option<String>,
    Option<String>,
    String,
    Option<String>,
    Option<f64>,
    i64,
);

fn raw_revision(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawRevision> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
        r.get(12)?,
        r.get(13)?,
        r.get(14)?,
        r.get(15)?,
        r.get(16)?,
        r.get(17)?,
        r.get(18)?,
    ))
}

fn build_revision(raw: RawRevision, evidence: Vec<EvidenceSpan>) -> Result<MaterializedRevision> {
    let attrs: BTreeMap<String, AttrValue> =
        serde_json::from_str(&raw.10).map_err(|_| StateError::Corrupt)?;
    let aliases: Vec<String> = serde_json::from_str(&raw.11).map_err(|_| StateError::Corrupt)?;
    if evidence.is_empty() {
        return Err(StateError::Corrupt);
    }
    Ok(MaterializedRevision {
        node_id: raw.0,
        rev: raw.1,
        base_rev: raw.2,
        generation_id: raw.3,
        op: raw.4,
        canonical_key: raw.5,
        kind: CuratedNodeKind::parse(&raw.6).map_err(|_| StateError::Corrupt)?,
        title: raw.7,
        summary: raw.8,
        body: raw.9,
        attrs,
        aliases,
        status: CuratedNodeStatus::parse(&raw.12)?,
        supersedes_node_id: raw.13,
        superseded_by_node_id: raw.14,
        asserted_by: AssertionSource::parse(&raw.15)?,
        model_id: raw.16,
        confidence: raw.17,
        recorded_at_ms: raw.18,
        evidence,
    })
}

const EDGE_COLUMNS: &str = "id,topic_id,from_node_id,rel,to_node_id,status,generation_id,
     asserted_by,model_id,confidence,created_at_ms,updated_at_ms";

type RawEdge = (
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    String,
    Option<String>,
    Option<f64>,
    i64,
    i64,
);

fn raw_edge(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawEdge> {
    Ok((
        r.get(0)?,
        r.get(1)?,
        r.get(2)?,
        r.get(3)?,
        r.get(4)?,
        r.get(5)?,
        r.get(6)?,
        r.get(7)?,
        r.get(8)?,
        r.get(9)?,
        r.get(10)?,
        r.get(11)?,
    ))
}

fn build_edge(raw: RawEdge, evidence: Vec<EvidenceSpan>) -> Result<MaterializedEdge> {
    if evidence.is_empty() {
        return Err(StateError::Corrupt);
    }
    Ok(MaterializedEdge {
        id: raw.0,
        topic_id: raw.1,
        from_node_id: raw.2,
        rel: CuratedEdgeRel::parse(&raw.3).map_err(|_| StateError::Corrupt)?,
        to_node_id: raw.4,
        status: CuratedEdgeStatus::parse(&raw.5)?,
        generation_id: raw.6,
        asserted_by: AssertionSource::parse(&raw.7)?,
        model_id: raw.8,
        confidence: raw.9,
        created_at_ms: raw.10,
        updated_at_ms: raw.11,
        evidence,
    })
}

fn evidence_from_row(r: &rusqlite::Row<'_>, first: usize) -> rusqlite::Result<EvidenceSpan> {
    Ok(EvidenceSpan {
        src: r.get(first)?,
        msg: r.get(first + 1)?,
        span: [r.get(first + 2)?, r.get(first + 3)?],
        sha: r.get(first + 4)?,
        quote: r.get(first + 5)?,
    })
}

/// Loads the whole accepted projection with a fixed number of queries (no
/// per-node or per-revision round trips). Used by publish (which must hash the
/// full projection), integrity verification and `curated_projection_digest`.
/// Read APIs use the targeted `fetch_*` helpers instead.
fn load_published_projection_from_db(db: &Connection) -> Result<CuratedProjectionState> {
    let mut state = CuratedProjectionState::default();

    let mut aliases_by_node: HashMap<String, Vec<String>> = HashMap::new();
    {
        let mut stmt =
            db.prepare("SELECT node_id,alias FROM curated_node_aliases ORDER BY node_id, alias")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for row in rows {
            let (node_id, alias) = row?;
            aliases_by_node.entry(node_id).or_default().push(alias);
        }
        for aliases in aliases_by_node.values_mut() {
            aliases.sort();
        }
    }

    {
        let mut stmt = db.prepare(&format!("SELECT {NODE_COLUMNS} FROM curated_nodes"))?;
        let rows = stmt.query_map([], raw_node)?;
        for row in rows {
            let raw = row?;
            let aliases = aliases_by_node.remove(&raw.0).unwrap_or_default();
            let node = build_node(raw, aliases)?;
            for alias in &node.aliases {
                state
                    .aliases_by_topic
                    .insert((node.topic_id.clone(), alias.clone()), node.id.clone());
            }
            state
                .key_by_id
                .insert(node.id.clone(), node.canonical_key.clone());
            state.nodes_by_key.insert(node.canonical_key.clone(), node);
        }
    }

    let mut node_evidence: HashMap<(String, i64), Vec<(i64, EvidenceSpan)>> = HashMap::new();
    {
        let mut stmt = db.prepare(
            "SELECT node_id,rev,ordinal,source_ref,msg_index,span_start,span_end,span_sha,quote
             FROM curated_node_evidence_spans",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                evidence_from_row(r, 3)?,
            ))
        })?;
        for row in rows {
            let (node_id, rev, ordinal, span) = row?;
            node_evidence
                .entry((node_id, rev))
                .or_default()
                .push((ordinal, span));
        }
    }
    {
        let mut stmt = db.prepare(&format!(
            "SELECT {REVISION_COLUMNS} FROM curated_node_revisions"
        ))?;
        let rows = stmt.query_map([], raw_revision)?;
        for row in rows {
            let raw = row?;
            let mut indexed = node_evidence
                .remove(&(raw.0.clone(), raw.1))
                .unwrap_or_default();
            indexed.sort_by_key(|(ordinal, _)| *ordinal);
            let evidence = indexed.into_iter().map(|(_, span)| span).collect();
            state.revisions.push(build_revision(raw, evidence)?);
        }
        state
            .revisions
            .sort_by(|a, b| a.node_id.cmp(&b.node_id).then_with(|| a.rev.cmp(&b.rev)));
    }
    state.persisted_revisions = state.revisions.len();

    let mut edge_evidence: HashMap<String, Vec<(i64, EvidenceSpan)>> = HashMap::new();
    {
        let mut stmt = db.prepare(
            "SELECT edge_id,ordinal,source_ref,msg_index,span_start,span_end,span_sha,quote
             FROM curated_edge_evidence_spans",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?,
                evidence_from_row(r, 2)?,
            ))
        })?;
        for row in rows {
            let (edge_id, ordinal, span) = row?;
            edge_evidence
                .entry(edge_id)
                .or_default()
                .push((ordinal, span));
        }
    }
    {
        let mut stmt = db.prepare(&format!("SELECT {EDGE_COLUMNS} FROM curated_edges"))?;
        let rows = stmt.query_map([], raw_edge)?;
        for row in rows {
            let raw = row?;
            let mut indexed = edge_evidence.remove(&raw.0).unwrap_or_default();
            indexed.sort_by_key(|(ordinal, _)| *ordinal);
            let evidence = indexed.into_iter().map(|(_, span)| span).collect();
            let edge = build_edge(raw, evidence)?;
            state.edges.insert(edge.id.clone(), edge);
        }
    }

    Ok(state)
}

/// Single-node targeted read by canonical key (SQL-filtered, no projection load).
fn fetch_node_by_key(db: &Connection, canonical_key: &str) -> Result<Option<MaterializedNode>> {
    let raw = db
        .prepare_cached(&format!(
            "SELECT {NODE_COLUMNS} FROM curated_nodes
             WHERE canonical_key=?1
               AND EXISTS(SELECT 1 FROM topics t WHERE t.id=curated_nodes.topic_id AND t.lifecycle='active')"
        ))?
        .query_row([canonical_key], raw_node)
        .optional()?;
    match raw {
        Some(raw) => {
            let aliases = load_node_aliases(db, &raw.0)?;
            Ok(Some(build_node(raw, aliases)?))
        }
        None => Ok(None),
    }
}

pub(crate) fn load_node_aliases(db: &Connection, node_id: &str) -> Result<Vec<String>> {
    let mut stmt =
        db.prepare("SELECT alias FROM curated_node_aliases WHERE node_id=?1 ORDER BY alias")?;
    let out = stmt
        .query_map([node_id], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(out)
}

pub(crate) fn load_node_rev_evidence(
    db: &Connection,
    node_id: &str,
    rev: i64,
) -> Result<Vec<EvidenceSpan>> {
    let mut stmt = db.prepare(
        "SELECT source_ref,msg_index,span_start,span_end,span_sha,quote
         FROM curated_node_evidence_spans
         WHERE node_id=?1 AND rev=?2 ORDER BY ordinal",
    )?;
    let out = stmt
        .query_map(params![node_id, rev], |r| {
            Ok(EvidenceSpan {
                src: r.get(0)?,
                msg: r.get(1)?,
                span: [r.get(2)?, r.get(3)?],
                sha: r.get(4)?,
                quote: r.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(out)
}

pub(crate) fn load_node_all_evidence(
    db: &Connection,
    node_id: &str,
) -> Result<Vec<(i64, EvidenceSpan)>> {
    let mut stmt = db.prepare(
        "SELECT rev,source_ref,msg_index,span_start,span_end,span_sha,quote
         FROM curated_node_evidence_spans
         WHERE node_id=?1 ORDER BY rev, ordinal",
    )?;
    let out = stmt
        .query_map([node_id], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                EvidenceSpan {
                    src: r.get(1)?,
                    msg: r.get(2)?,
                    span: [r.get(3)?, r.get(4)?],
                    sha: r.get(5)?,
                    quote: r.get(6)?,
                },
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(out)
}

pub(crate) fn load_edge_evidence(db: &Connection, edge_id: &str) -> Result<Vec<EvidenceSpan>> {
    let mut stmt = db.prepare(
        "SELECT source_ref,msg_index,span_start,span_end,span_sha,quote
         FROM curated_edge_evidence_spans
         WHERE edge_id=?1 ORDER BY ordinal",
    )?;
    let out = stmt
        .query_map([edge_id], |r| {
            Ok(EvidenceSpan {
                src: r.get(0)?,
                msg: r.get(1)?,
                span: [r.get(2)?, r.get(3)?],
                sha: r.get(4)?,
                quote: r.get(5)?,
            })
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok(out)
}

pub(crate) fn evidence_spans_have_redacted_source(
    db: &Connection,
    spans: &[EvidenceSpan],
) -> Result<bool> {
    for span in spans {
        if crate::source_redaction::source_is_redacted(db, &span.src)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// True when any revision of the node cites a redacted source. One query over
/// the node's distinct sources (not one per span).
pub(crate) fn curated_node_has_redacted_source(db: &Connection, node_id: &str) -> Result<bool> {
    let mut stmt = db.prepare_cached(
        "SELECT DISTINCT source_ref FROM curated_node_evidence_spans WHERE node_id=?1",
    )?;
    let sources = stmt
        .query_map([node_id], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    for source in sources {
        if crate::source_redaction::source_is_redacted(db, &source)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Redacted source ids loaded once per read, so list reads test membership in
/// memory. Empty in the common case, which makes the per-node check free.
struct RedactedSources(std::collections::HashSet<String>);

impl RedactedSources {
    fn load(db: &Connection) -> Result<Self> {
        Ok(Self(
            crate::source_redaction::redacted_source_ids_connection(db)?
                .into_iter()
                .collect(),
        ))
    }

    fn spans_touched(&self, spans: &[EvidenceSpan]) -> bool {
        !self.0.is_empty() && spans.iter().any(|s| self.0.contains(&s.src))
    }

    fn node_touched(&self, db: &Connection, node_id: &str) -> Result<bool> {
        if self.0.is_empty() {
            return Ok(false);
        }
        let mut stmt = db.prepare_cached(
            "SELECT DISTINCT source_ref FROM curated_node_evidence_spans WHERE node_id=?1",
        )?;
        let sources = stmt
            .query_map([node_id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        Ok(sources.iter().any(|s| self.0.contains(s)))
    }
}

/// True when a node of the topic carries a canonical-key prefix that is not the
/// topic's current slug (the slug is part of `canonical_key`; renaming it
/// behind the API would orphan keys). No schema trigger guards this because it
/// would need schema v11; the check runs at publish and in integrity reports.
pub(crate) fn topic_has_slug_drift(db: &Connection, topic_id: &str) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM curated_nodes n JOIN topics t ON t.id=n.topic_id
           WHERE n.topic_id=?1
             AND t.lifecycle='active'
             AND substr(n.canonical_key,1,length(t.slug)+1) != t.slug || '/'
         )",
        [topic_id],
        |r| r.get(0),
    )?)
}

fn count_slug_drift(db: &Connection) -> Result<usize> {
    let n: i64 = db.query_row(
        "SELECT COUNT(*) FROM curated_nodes n JOIN topics t ON t.id=n.topic_id
         WHERE t.lifecycle='active'
           AND substr(n.canonical_key,1,length(t.slug)+1) != t.slug || '/'",
        [],
        |r| r.get(0),
    )?;
    Ok(n as usize)
}

pub(crate) fn verify_curated_invariants_connection(db: &Connection) -> Result<()> {
    let bad_node_rev: bool = db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM curated_nodes n
           WHERE NOT EXISTS(
             SELECT 1 FROM curated_node_revisions r
             WHERE r.node_id=n.id AND r.rev=n.current_rev
           )
         )",
        [],
        |r| r.get(0),
    )?;
    let bad_op_evidence: bool = db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM curated_op_log o
           WHERE NOT EXISTS(
             SELECT 1 FROM curated_op_evidence_spans e
             WHERE e.generation_id=o.generation_id AND e.shard_id=o.shard_id AND e.seq=o.seq
           )
         )",
        [],
        |r| r.get(0),
    )?;
    let bad_rev_evidence: bool = db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM curated_node_revisions r
           WHERE NOT EXISTS(
             SELECT 1 FROM curated_node_evidence_spans e
             WHERE e.node_id=r.node_id AND e.rev=r.rev
           )
         )",
        [],
        |r| r.get(0),
    )?;
    let bad_edge_evidence: bool = db.query_row(
        "SELECT EXISTS(
           SELECT 1 FROM curated_edges c
           WHERE NOT EXISTS(
             SELECT 1 FROM curated_edge_evidence_spans e
             WHERE e.edge_id=c.id
           )
         )",
        [],
        |r| r.get(0),
    )?;
    if bad_node_rev || bad_op_evidence || bad_rev_evidence || bad_edge_evidence {
        return Err(StateError::Corrupt);
    }
    Ok(())
}

impl StateStore {
    /// Creates a new `staged` curation generation anchored to a topic.
    pub fn create_staged_generation(
        &self,
        input: &NewCurationGeneration<'_>,
    ) -> Result<CurationGeneration> {
        validate_new_generation(input)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let created = create_staged_generation_in_tx(&tx, input, None)?;
        tx.commit()?;
        Ok(created)
    }

    /// Appends validated CNF v1 records into one shard of a `staged` generation
    /// without mutating accepted curated nodes or touching raw evidence.
    pub fn append_staged_ops(
        &self,
        generation_id: &str,
        shard_id: &str,
        records: &[CnfRecord],
    ) -> Result<Vec<RecordedCuratedOp>> {
        valid_id(generation_id)?;
        valid_id(shard_id)?;
        if shard_id.len() > 64 || records.is_empty() {
            return Err(StateError::InvalidValue);
        }
        if records.len() > MAX_RECORDS_PER_APPEND {
            return Err(StateError::CuratedLimit);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let receipts = append_staged_ops_in_tx(&tx, generation_id, shard_id, records)?;
        tx.commit()?;
        Ok(receipts)
    }
}

/// Shared shape validation for a new generation (`create_staged_generation`
/// and the MP-R1-WP05 run staging path).
pub(crate) fn validate_new_generation(input: &NewCurationGeneration<'_>) -> Result<()> {
    valid_id(input.id)?;
    valid_id(input.topic_id)?;
    valid_id(input.run_id)?;
    if input.asserted_by == AssertionSource::Model && input.model_id.is_none() {
        return Err(StateError::InvalidValue);
    }
    if let Some(m) = input.model_id {
        valid_text(m)?;
        if m.trim().len() > 128 || m.chars().any(char::is_control) {
            return Err(StateError::InvalidValue);
        }
    }
    if let Some(base) = input.base_generation_id {
        valid_id(base)?;
        if base == input.id {
            return Err(StateError::InvalidValue);
        }
    }
    Ok(())
}

/// Inserts a `staged` generation inside the caller's IMMEDIATE transaction.
/// Callers validate the input first (see `create_staged_generation`).
pub(crate) fn create_staged_generation_in_tx(
    tx: &rusqlite::Transaction<'_>,
    input: &NewCurationGeneration<'_>,
    staged_by_client_id: Option<&str>,
) -> Result<CurationGeneration> {
    let topic_row =
        fetch_topic_any_lifecycle(tx, input.topic_id)?.ok_or(StateError::InvalidValue)?;
    match topic_row.lifecycle {
        TopicLifecycle::Active => {}
        TopicLifecycle::Staged
            if topic_row.proposed_by_generation_id.as_deref() == Some(input.id) => {}
        TopicLifecycle::Staged | TopicLifecycle::Discarded => {
            return Err(StateError::InvalidValue);
        }
    }
    let topic = topic_row.topic;
    if let Some(base) = input.base_generation_id {
        let base_gen = fetch_generation(tx, base)?.ok_or(StateError::InvalidValue)?;
        if base_gen.topic_id != topic.id || base_gen.status != GenerationStatus::Published {
            return Err(StateError::InvalidValue);
        }
    }
    let clock = next_curated_clock(tx, 0)?;
    let trimmed_model = input.model_id.map(str::trim);
    tx.execute(
        "INSERT INTO curation_generations (
               id,topic_id,run_id,profile,asserted_by,model_id,status,
               base_generation_id,projection_sha256,created_at_ms,published_at_ms,
               staged_by_client_id
             ) VALUES (?1,?2,?3,?4,?5,?6,'staged',?7,NULL,?8,NULL,?9)",
        params![
            input.id,
            topic.id,
            input.run_id,
            input.profile.as_str(),
            input.asserted_by.as_str(),
            trimmed_model,
            input.base_generation_id,
            clock,
            staged_by_client_id,
        ],
    )
    .map_err(|err| match err {
        rusqlite::Error::SqliteFailure(code, _)
            if code.code == rusqlite::ErrorCode::ConstraintViolation =>
        {
            StateError::InvalidValue
        }
        other => StateError::Sql(other),
    })?;
    let created = fetch_generation(tx, input.id)?.ok_or(StateError::Corrupt)?;
    Ok(created)
}

/// Appends validated records to one shard of a staged generation inside the
/// caller's IMMEDIATE transaction. Shared by `append_staged_ops` and the
/// MP-R1-WP05 atomic run staging so both enforce identical record rules.
pub(crate) fn append_staged_ops_in_tx(
    tx: &rusqlite::Transaction<'_>,
    generation_id: &str,
    shard_id: &str,
    records: &[CnfRecord],
) -> Result<Vec<RecordedCuratedOp>> {
    {
        let generation = fetch_generation(tx, generation_id)?.ok_or(StateError::InvalidValue)?;
        if generation.status != GenerationStatus::Staged {
            return Err(StateError::InvalidValue);
        }
        let topic_row =
            fetch_topic_any_lifecycle(tx, &generation.topic_id)?.ok_or(StateError::Corrupt)?;
        match topic_row.lifecycle {
            TopicLifecycle::Active => {}
            TopicLifecycle::Staged
                if topic_row.proposed_by_generation_id.as_deref() == Some(generation_id) => {}
            TopicLifecycle::Staged | TopicLifecycle::Discarded => {
                return Err(StateError::InvalidValue);
            }
        }
        let topic = topic_row.topic;

        let shard_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM curated_op_log WHERE generation_id=?1 AND shard_id=?2)",
            params![generation_id, shard_id],
            |r| r.get(0),
        )?;
        let shard_count: i64 = tx.query_row(
            "SELECT COUNT(DISTINCT shard_id) FROM curated_op_log WHERE generation_id=?1",
            [generation_id],
            |r| r.get(0),
        )?;
        if !shard_exists && shard_count as usize >= MAX_SHARDS_PER_GENERATION {
            return Err(StateError::CuratedLimit);
        }
        let mut next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq),0) FROM curated_op_log WHERE generation_id=?1 AND shard_id=?2",
            params![generation_id, shard_id],
            |r| r.get(0),
        )?;
        if (next_seq as usize) + records.len() > MAX_RECORDS_PER_SHARD {
            return Err(StateError::CuratedLimit);
        }

        let mut receipts = Vec::with_capacity(records.len());
        for record in records {
            record.validate_shape()?;
            record.check_topic_scope(&topic.slug)?;
            if generation.profile == CurationProfile::Brief
                && matches!(
                    record,
                    CnfRecord::Upsert { body: Some(_), .. }
                        | CnfRecord::Patch { body: Some(_), .. }
                        | CnfRecord::Supersede { body: Some(_), .. }
                )
            {
                return Err(StateError::InvalidValue);
            }
            validate_evidence_list(
                record.evidence(),
                generation.profile == CurationProfile::Exact,
            )?;
            verify_registered_sources(&tx, record.evidence())?;

            let payload_json =
                serde_json::to_string(record).map_err(|_| StateError::InvalidValue)?;
            if payload_json.len() > MAX_CNF_RECORD_BYTES {
                return Err(StateError::CuratedLimit);
            }
            let record_sha256 = format!("{:x}", Sha256::digest(payload_json.as_bytes()));
            next_seq += 1;
            let clock = next_curated_clock(&tx, generation.created_at_ms)?;

            let (target_key, kind_str, rel_str, to_key, supersedes_key, base_rev): (
                String,
                Option<&'static str>,
                Option<&'static str>,
                Option<String>,
                Option<String>,
                i64,
            ) = match record {
                CnfRecord::Upsert {
                    key,
                    kind,
                    base_rev,
                    ..
                } => (
                    key.clone(),
                    Some(kind.as_str()),
                    None,
                    None,
                    None,
                    *base_rev,
                ),
                CnfRecord::Patch { key, base_rev, .. } => {
                    (key.clone(), None, None, None, None, *base_rev)
                }
                CnfRecord::Supersede {
                    key,
                    kind,
                    supersedes,
                    base_rev,
                    ..
                } => (
                    key.clone(),
                    Some(kind.as_str()),
                    None,
                    None,
                    Some(supersedes.clone()),
                    *base_rev,
                ),
                CnfRecord::Retire { key, base_rev, .. } => {
                    (key.clone(), None, None, None, None, *base_rev)
                }
                CnfRecord::Link { from, rel, to, .. } | CnfRecord::Unlink { from, rel, to, .. } => {
                    (
                        from.clone(),
                        None,
                        Some(rel.as_str()),
                        Some(to.clone()),
                        None,
                        0,
                    )
                }
            };

            tx.execute(
                "INSERT INTO curated_op_log (
                   generation_id,shard_id,seq,op,target_key,kind,rel,to_key,supersedes_key,
                   base_rev,payload_json,record_sha256,recorded_at_ms
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
                params![
                    generation_id,
                    shard_id,
                    next_seq,
                    record.op_name(),
                    target_key,
                    kind_str,
                    rel_str,
                    to_key,
                    supersedes_key,
                    base_rev,
                    payload_json,
                    record_sha256,
                    clock,
                ],
            )?;
            for (ordinal, span) in record.evidence().iter().enumerate() {
                tx.execute(
                    "INSERT INTO curated_op_evidence_spans (
                       generation_id,shard_id,seq,ordinal,source_ref,msg_index,
                       span_start,span_end,span_sha,quote
                     ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                    params![
                        generation_id,
                        shard_id,
                        next_seq,
                        ordinal as i64,
                        span.src,
                        span.msg,
                        span.span[0],
                        span.span[1],
                        span.sha,
                        span.quote,
                    ],
                )?;
            }
            receipts.push(RecordedCuratedOp {
                generation_id: generation_id.to_owned(),
                shard_id: shard_id.to_owned(),
                seq: next_seq,
                op: record.op_name().to_owned(),
                target_key,
                record_sha256,
                recorded_at_ms: clock,
            });
        }
        Ok(receipts)
    }
}

/// Published records that lean on a forgotten chat. They stay stored but no
/// reader sees them, so nothing may resolve to, change or replace them.
#[derive(Default)]
pub(crate) struct HiddenCuratedRecords {
    keys: std::collections::HashSet<String>,
    /// Aliases the hidden nodes of the topic still own.
    aliases: std::collections::HashSet<String>,
    /// Active or not; hidden by their own evidence. An edge with a hidden end
    /// is covered by `keys`.
    edges: std::collections::HashSet<EdgeKey>,
}

/// `(from canonical key, relation, to canonical key)`.
type EdgeKey = (String, &'static str, String);

fn canonical(key: &str) -> Result<String> {
    Ok(CuratedKey::parse(key)?.canonical)
}

fn edge_key(from: &str, rel: CuratedEdgeRel, to: &str) -> Result<EdgeKey> {
    Ok((canonical(from)?, rel.as_str(), canonical(to)?))
}

impl HiddenCuratedRecords {
    pub(crate) fn load(db: &Connection, topic_id: &str) -> Result<Self> {
        let redacted = crate::source_redaction::redacted_source_ids_connection(db)?;
        if redacted.is_empty() {
            return Ok(Self::default());
        }
        let redacted = serde_json::to_string(&redacted).map_err(|_| StateError::Corrupt)?;
        let mut out = Self::default();
        let mut stmt = db.prepare(
            "SELECT n.canonical_key, a.alias
             FROM curated_nodes n
             LEFT JOIN curated_node_aliases a ON a.node_id=n.id AND n.topic_id=?2
             WHERE n.id IN (SELECT node_id FROM curated_node_evidence_spans
                            WHERE source_ref IN (SELECT value FROM json_each(?1)))",
        )?;
        let mut rows = stmt.query(params![redacted, topic_id])?;
        while let Some(row) = rows.next()? {
            out.keys.insert(row.get(0)?);
            if let Some(alias) = row.get(1)? {
                out.aliases.insert(alias);
            }
        }
        let mut stmt = db.prepare(
            "SELECT f.canonical_key, e.rel, t.canonical_key
             FROM curated_edges e
             JOIN curated_nodes f ON f.id=e.from_node_id
             JOIN curated_nodes t ON t.id=e.to_node_id
             WHERE e.id IN (SELECT edge_id FROM curated_edge_evidence_spans
                            WHERE source_ref IN (SELECT value FROM json_each(?1)))",
        )?;
        let mut rows = stmt.query([redacted])?;
        while let Some(row) = rows.next()? {
            let rel = CuratedEdgeRel::parse(&row.get::<_, String>(1)?)?;
            out.edges.insert((row.get(0)?, rel.as_str(), row.get(2)?));
        }
        Ok(out)
    }

    pub(crate) fn has_key(&self, key: &str) -> bool {
        self.keys.contains(key)
    }

    /// Whether applying `record` would touch, or claim the key or alias of, a
    /// hidden record.
    fn touched_by(&self, record: &CnfRecord) -> Result<bool> {
        if self.keys.is_empty() && self.edges.is_empty() {
            return Ok(false);
        }
        let has_alias = |aliases: &[String]| -> Result<bool> {
            Ok(normalize_aliases(aliases)?
                .iter()
                .any(|alias| self.aliases.contains(alias)))
        };
        Ok(match record {
            CnfRecord::Upsert { key, aliases, .. } => {
                self.has_key(&canonical(key)?) || has_alias(aliases)?
            }
            CnfRecord::Patch { key, aliases, .. } => {
                self.has_key(&canonical(key)?) || has_alias(aliases.as_deref().unwrap_or(&[]))?
            }
            CnfRecord::Retire { key, .. } => self.has_key(&canonical(key)?),
            CnfRecord::Supersede {
                key,
                supersedes,
                aliases,
                ..
            } => {
                let edge = edge_key(key, CuratedEdgeRel::Supersedes, supersedes)?;
                self.has_key(&edge.0)
                    || self.has_key(&edge.2)
                    || self.edges.contains(&edge)
                    || has_alias(aliases)?
            }
            CnfRecord::Link { from, rel, to, .. } | CnfRecord::Unlink { from, rel, to, .. } => {
                let edge = edge_key(from, *rel, to)?;
                self.has_key(&edge.0) || self.has_key(&edge.2) || self.edges.contains(&edge)
            }
        })
    }
}

/// Why publish leaves one staged op out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WithheldCause {
    /// Cites a chat the owner removed from the package.
    MemberRemoved,
    /// Cites a forgotten chat.
    SourceRedacted,
    /// Would touch a record that is hidden because of a forgotten chat.
    HiddenRecord,
}

impl WithheldCause {
    /// The stored reason. A hidden record is hidden by a redacted source, so it
    /// shares that reason and needs no new schema value.
    fn reason(self) -> &'static str {
        match self {
            Self::MemberRemoved => "member_removed",
            Self::SourceRedacted | Self::HiddenRecord => "source_redacted",
        }
    }
}

type PartitionedOps<'a> = (Vec<&'a StoredOp>, Vec<(&'a StoredOp, WithheldCause)>);

/// Separates the ops of a generation to apply from the ops to withhold: those
/// that would touch a hidden record and, in a draft package, those citing a
/// removed (`discarded_sources`) or forgotten chat. An op that only makes sense
/// on top of a withheld one is withheld with it, so the rest always applies.
/// Outside a package a forgotten citation still refuses the whole publish (see
/// `publish_generation`), so it is not partitioned here.
fn partition_ops<'a>(
    db: &Connection,
    ops: &'a [StoredOp],
    topic_id: &str,
    is_package: bool,
    discarded_sources: &std::collections::HashSet<String>,
) -> Result<PartitionedOps<'a>> {
    let hidden = HiddenCuratedRecords::load(db, topic_id)?;
    let mut rev_stmt =
        db.prepare_cached("SELECT current_rev FROM curated_nodes WHERE canonical_key=?1")?;
    let mut edge_stmt = db.prepare_cached(
        "SELECT EXISTS(
           SELECT 1 FROM curated_edges e
           JOIN curated_nodes f ON f.id=e.from_node_id
           JOIN curated_nodes t ON t.id=e.to_node_id
           WHERE f.canonical_key=?1 AND e.rel=?2 AND t.canonical_key=?3 AND e.status='active')",
    )?;
    // Revisions as they stand after the ops kept so far; `None` = no such node.
    let mut revs: HashMap<String, Option<i64>> = HashMap::new();
    let mut withheld_nodes: HashMap<String, WithheldCause> = HashMap::new();
    let mut withheld_edges: HashMap<EdgeKey, WithheldCause> = HashMap::new();
    // Alias ownership in the topic after the ops kept so far.
    let mut alias_owner: HashMap<String, String> = HashMap::new();
    let mut aliases_of: HashMap<String, Vec<String>> = HashMap::new();
    let mut alias_stmt = db.prepare(
        "SELECT a.alias, n.canonical_key FROM curated_node_aliases a
         JOIN curated_nodes n ON n.id=a.node_id WHERE a.topic_id=?1",
    )?;
    let mut alias_rows = alias_stmt.query([topic_id])?;
    while let Some(row) = alias_rows.next()? {
        let (alias, key): (String, String) = (row.get(0)?, row.get(1)?);
        aliases_of
            .entry(key.clone())
            .or_default()
            .push(alias.clone());
        alias_owner.insert(alias, key);
    }
    let mut apply: Vec<&StoredOp> = Vec::with_capacity(ops.len());
    let mut withheld: Vec<(&StoredOp, WithheldCause)> = Vec::new();
    for op in ops {
        // (node written, its base revision), nodes that must exist, edge.
        let (written, needs, edge) = match &op.record {
            CnfRecord::Upsert { key, base_rev, .. } => {
                (Some((canonical(key)?, *base_rev)), vec![], None)
            }
            CnfRecord::Patch { key, base_rev, .. } | CnfRecord::Retire { key, base_rev, .. } => {
                let key = canonical(key)?;
                (Some((key.clone(), *base_rev)), vec![key], None)
            }
            CnfRecord::Supersede {
                key,
                supersedes,
                base_rev,
                ..
            } => {
                let edge = edge_key(key, CuratedEdgeRel::Supersedes, supersedes)?;
                (
                    Some((edge.0.clone(), *base_rev)),
                    vec![edge.2.clone()],
                    Some(edge),
                )
            }
            CnfRecord::Link { from, rel, to, .. } | CnfRecord::Unlink { from, rel, to, .. } => {
                let edge = edge_key(from, *rel, to)?;
                (None, vec![edge.0.clone(), edge.2.clone()], Some(edge))
            }
        };
        for key in needs.iter().chain(written.iter().map(|(key, _)| key)) {
            if !revs.contains_key(key) {
                let rev = rev_stmt.query_row([key], |r| r.get(0)).optional()?;
                revs.insert(key.clone(), rev);
            }
        }

        let mut cause = None;
        if is_package {
            for ev in op.record.evidence() {
                if discarded_sources.contains(&ev.src) {
                    cause = Some(WithheldCause::MemberRemoved);
                    break;
                }
                if crate::source_redaction::source_is_redacted(db, &ev.src)? {
                    cause = Some(WithheldCause::SourceRedacted);
                }
            }
        }
        if cause.is_none() && hidden.touched_by(&op.record)? {
            cause = Some(WithheldCause::HiddenRecord);
        }
        // A node this op needs was never created because its op was withheld.
        for key in &needs {
            if cause.is_none() && revs[key].is_none() {
                cause = withheld_nodes.get(key).copied();
            }
        }
        // It builds on a revision that a withheld op would have made.
        if let Some((key, base_rev)) = &written {
            if cause.is_none() && revs[key].unwrap_or(0) != *base_rev {
                cause = withheld_nodes.get(key).copied();
            }
        }
        // It takes an alias that a withheld op would have given up.
        let new_aliases = match &op.record {
            CnfRecord::Upsert { aliases, .. } | CnfRecord::Supersede { aliases, .. } => {
                Some(normalize_aliases(aliases)?)
            }
            CnfRecord::Patch { aliases, .. } => {
                aliases.as_deref().map(normalize_aliases).transpose()?
            }
            _ => None,
        };
        if let (Some((key, _)), Some(aliases)) = (&written, &new_aliases) {
            for owner in aliases.iter().filter_map(|alias| alias_owner.get(alias)) {
                if cause.is_none() && owner != key {
                    cause = withheld_nodes.get(owner).copied();
                }
            }
        }
        // It removes a link that a withheld op would have made.
        if let (None, CnfRecord::Unlink { .. }, Some(edge)) = (cause, &op.record, &edge) {
            if let Some(earlier) = withheld_edges.get(edge) {
                let active: bool =
                    edge_stmt.query_row(params![edge.0, edge.1, edge.2], |r| r.get(0))?;
                if !active {
                    cause = Some(*earlier);
                }
            }
        }

        // A supersedes link also gives the replaced node a new revision.
        let replaces = edge
            .as_ref()
            .filter(|edge| {
                edge.1 == CuratedEdgeRel::Supersedes.as_str()
                    && !matches!(op.record, CnfRecord::Unlink { .. })
            })
            .map(|edge| edge.2.clone());
        if let Some(cause) = cause {
            for key in written.map(|(key, _)| key).into_iter().chain(replaces) {
                withheld_nodes.entry(key).or_insert(cause);
            }
            if let (false, Some(edge)) = (matches!(op.record, CnfRecord::Unlink { .. }), edge) {
                withheld_edges.entry(edge).or_insert(cause);
            }
            withheld.push((op, cause));
            continue;
        }
        if let Some((key, base_rev)) = written {
            if let Some(aliases) = new_aliases {
                for alias in aliases_of.remove(&key).unwrap_or_default() {
                    alias_owner.remove(&alias);
                }
                for alias in &aliases {
                    alias_owner.insert(alias.clone(), key.clone());
                }
                aliases_of.insert(key.clone(), aliases);
            }
            revs.insert(key, Some(base_rev + 1));
        }
        if let Some(Some(rev)) = replaces.and_then(|key| revs.get_mut(&key)) {
            *rev += 1;
        }
        apply.push(op);
    }
    Ok((apply, withheld))
}

/// Staged ops of `generation`, by `(shard_id, seq)`, that publish will leave
/// out, with the cause. The same partition `publish_generation` applies.
pub(crate) fn withheld_op_causes(
    db: &Connection,
    generation: &CurationGeneration,
    is_package: bool,
) -> Result<HashMap<(String, i64), WithheldCause>> {
    let mut mem_stmt = db.prepare(
        "SELECT member_id FROM topic_memberships
         WHERE staged_generation_id=?1 AND member_kind='source' AND status='discarded'",
    )?;
    let discarded_sources = mem_stmt
        .query_map([&generation.id], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<std::collections::HashSet<_>, _>>()?;
    drop(mem_stmt);
    let ops = load_generation_ops(db, generation)?;
    let (_, withheld) = partition_ops(
        db,
        &ops,
        &generation.topic_id,
        is_package,
        &discarded_sources,
    )?;
    Ok(withheld
        .into_iter()
        .map(|(op, cause)| ((op.shard_id.clone(), op.seq), cause))
        .collect())
}

impl StateStore {
    /// Publishes a staged generation atomically into the accepted curated store.
    /// For draft packages, also promotes the staged topic and non-removed,
    /// non-redacted memberships, withholding ops that cite removed or forgotten
    /// chats. Any generation withholds ops that would touch a record hidden by a
    /// forgotten chat, whenever it was staged or the chat was forgotten. Refuses
    /// (without mutating anything) if the topic slug is now taken by another
    /// active topic.
    pub fn publish_generation(&self, generation_id: &str) -> Result<PublishedGenerationReceipt> {
        valid_id(generation_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation = fetch_generation(&tx, generation_id)?.ok_or(StateError::InvalidValue)?;
        if generation.status != GenerationStatus::Staged {
            return Err(StateError::InvalidValue);
        }
        let topic_row =
            fetch_topic_any_lifecycle(&tx, &generation.topic_id)?.ok_or(StateError::Corrupt)?;
        match topic_row.lifecycle {
            TopicLifecycle::Discarded => return Err(StateError::InvalidValue),
            TopicLifecycle::Staged => {
                if topic_row.proposed_by_generation_id.as_deref() != Some(generation_id) {
                    return Err(StateError::Corrupt);
                }
                if slug_exists(&tx, &topic_row.topic.slug)? {
                    return Err(StateError::TopicSlugConflict);
                }
                if let Some(parent_id) = topic_row.topic.parent_topic_id.as_deref() {
                    if fetch_topic(&tx, parent_id)?.is_none() {
                        return Err(StateError::InvalidValue);
                    }
                }
            }
            TopicLifecycle::Active => {
                // A renamed topic slug would silently orphan canonical keys.
                if topic_has_slug_drift(&tx, &topic_row.topic.id)? {
                    return Err(StateError::Corrupt);
                }
            }
        }
        let topic = topic_row.topic;

        let mut mem_stmt = tx.prepare(
            "SELECT id, member_kind, member_id, status, valid_from_ms
             FROM topic_memberships
             WHERE staged_generation_id=?1
             ORDER BY recorded_at_ms, id",
        )?;
        let pkg_members = mem_stmt
            .query_map([generation_id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(mem_stmt);

        let is_package = topic_row.lifecycle == TopicLifecycle::Staged || !pkg_members.is_empty();
        let mut discarded_sources: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut redacted_memberships: Vec<(String, i64)> = Vec::new();
        let mut active_candidate_memberships: Vec<(String, String, String, i64)> = Vec::new();
        for (mem_id, member_kind, member_id, status, valid_from_ms) in pkg_members {
            match status.as_str() {
                "discarded" => {
                    if member_kind == "source" {
                        discarded_sources.insert(member_id);
                    }
                }
                "staged" => {
                    if member_kind == "source"
                        && crate::source_redaction::source_is_redacted(&tx, &member_id)?
                    {
                        redacted_memberships.push((mem_id, valid_from_ms));
                    } else {
                        active_candidate_memberships.push((
                            mem_id,
                            member_kind,
                            member_id,
                            valid_from_ms,
                        ));
                    }
                }
                _ => return Err(StateError::Corrupt),
            }
        }

        let ops = load_generation_ops(&tx, &generation)?;
        if !is_package && ops.is_empty() {
            return Err(StateError::InvalidValue);
        }
        // Defense in depth: ops staged by an older build are re-checked here,
        // never in `apply_op`, so `rebuild_curated_store` stays a faithful replay.
        for op in &ops {
            op.record.check_topic_scope(&topic.slug)?;
        }

        let mut state = load_published_projection_from_db(&tx)?;
        if !is_package {
            for ev in ops.iter().flat_map(|op| op.record.evidence()) {
                crate::source_redaction::assert_source_not_redacted(&tx, &ev.src)?;
            }
        }
        let (ops_to_apply, withheld_ops) =
            partition_ops(&tx, &ops, &topic.id, is_package, &discarded_sources)?;

        let mut min_clock = ops
            .iter()
            .map(|o| o.recorded_at_ms)
            .max()
            .unwrap_or(generation.created_at_ms);
        for (_, _, _, valid_from_ms) in &active_candidate_memberships {
            min_clock = min_clock.max(*valid_from_ms);
        }
        for (_, valid_from_ms) in &redacted_memberships {
            min_clock = min_clock.max(*valid_from_ms);
        }
        let published_at_ms = next_curated_clock(&tx, min_clock)?;

        if topic_row.lifecycle == TopicLifecycle::Staged {
            let now = now_secs()?;
            tx.execute(
                "UPDATE topics SET lifecycle='active', updated_at=?2
                 WHERE id=?1 AND lifecycle='staged'",
                params![topic.id, now],
            )?;
        }
        for (mem_id, _) in &redacted_memberships {
            tx.execute(
                "UPDATE topic_memberships
                 SET status='discarded', valid_until_ms=?2
                 WHERE id=?1 AND status='staged'",
                params![mem_id, published_at_ms],
            )?;
        }
        for (mem_id, member_kind, member_id, _) in &active_candidate_memberships {
            let already_active: bool = tx.query_row(
                "SELECT EXISTS(
                   SELECT 1 FROM topic_memberships
                   WHERE topic_id=?1 AND member_kind=?2 AND member_id=?3 AND status='active'
                 )",
                params![topic.id, member_kind, member_id],
                |r| r.get(0),
            )?;
            if already_active {
                tx.execute(
                    "UPDATE topic_memberships
                     SET status='discarded', valid_until_ms=?2
                     WHERE id=?1 AND status='staged'",
                    params![mem_id, published_at_ms],
                )?;
            } else {
                tx.execute(
                    "UPDATE topic_memberships
                     SET status='active'
                     WHERE id=?1 AND status='staged'",
                    [mem_id],
                )?;
            }
        }

        for (op, cause) in &withheld_ops {
            tx.execute(
                "INSERT INTO curated_published_withheld_ops(generation_id,shard_id,seq,reason)
                 VALUES(?1,?2,?3,?4)",
                params![generation_id, op.shard_id, op.seq, cause.reason()],
            )?;
        }

        for op in &ops_to_apply {
            state.apply_op(op)?;
        }
        let projection_sha256 = state.digest()?;
        tx.execute(
            "UPDATE curation_generations
             SET status='published',published_at_ms=?2,projection_sha256=?3
             WHERE id=?1",
            params![generation_id, published_at_ms, projection_sha256],
        )?;
        state.write_incremental(&tx)?;
        // `foreign_keys=ON` makes every curated FK immediate, so the incremental
        // write cannot leave a dangling reference. This relies on the pragma set
        // in `StateStore::connection` (the only writer connection) and on no
        // curated FK being declared DEFERRABLE; if either changes, restore the
        // unconditional check. The full-database
        // `foreign_key_check` is O(store) and therefore only runs in debug/test
        // builds here; `rebuild_curated_store` and `verify_curated_integrity`
        // always run it.
        if cfg!(debug_assertions) {
            let fk_bad: Option<i64> = tx
                .query_row("SELECT 1 FROM pragma_foreign_key_check LIMIT 1", [], |r| {
                    r.get(0)
                })
                .optional()?;
            if fk_bad.is_some() {
                return Err(StateError::Corrupt);
            }
        }
        verify_curated_invariants_connection(&tx)?;
        tx.commit()?;
        Ok(PublishedGenerationReceipt {
            generation_id: generation.id,
            topic_id: generation.topic_id,
            ops_applied: ops_to_apply.len(),
            ops_withheld: withheld_ops.len(),
            published_at_ms,
            projection_sha256,
        })
    }

    /// Marks a staged generation as rejected without touching accepted nodes or raw evidence.
    /// For draft packages, also marks the staged topic and staged memberships as discarded.
    pub fn reject_generation(&self, generation_id: &str) -> Result<CurationGeneration> {
        valid_id(generation_id)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let generation = fetch_generation(&tx, generation_id)?.ok_or(StateError::InvalidValue)?;
        if generation.status != GenerationStatus::Staged {
            return Err(StateError::InvalidValue);
        }
        let clock = next_curated_clock(&tx, generation.created_at_ms)?;
        let now = now_secs()?;
        tx.execute(
            "UPDATE curation_generations SET status='rejected' WHERE id=?1",
            [generation_id],
        )?;
        tx.execute(
            "UPDATE topics SET lifecycle='discarded', updated_at=?2
             WHERE proposed_by_generation_id=?1 AND lifecycle='staged'",
            params![generation_id, now],
        )?;
        tx.execute(
            "UPDATE topic_memberships
             SET status='discarded', valid_until_ms=MAX(valid_from_ms, ?2)
             WHERE staged_generation_id=?1 AND status='staged'",
            params![generation_id, clock],
        )?;
        let updated = fetch_generation(&tx, generation_id)?.ok_or(StateError::Corrupt)?;
        tx.commit()?;
        Ok(updated)
    }

    /// Deterministically rebuilds the entire accepted curated store from
    /// published `curation_generations` and `curated_op_log`, leaving raw
    /// evidence, staged/rejected generations, and `topic_memberships` intact.
    pub fn rebuild_curated_store(&self) -> Result<CuratedRebuildReceipt> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut stmt = tx.prepare(
            "SELECT id,topic_id,run_id,profile,asserted_by,model_id,status,
                    base_generation_id,projection_sha256,created_at_ms,published_at_ms,
                    staged_by_client_id
             FROM curation_generations
             WHERE status='published'
             ORDER BY published_at_ms, id",
        )?;
        let gens = stmt
            .query_map([], generation_from_row)?
            .collect::<std::result::Result<Vec<_>, _>>()?
            .into_iter()
            .map(build_generation)
            .collect::<Result<Vec<_>>>()?;
        drop(stmt);

        let mut state = CuratedProjectionState::default();
        let mut ops_replayed = 0usize;
        for gen in &gens {
            let ops = load_generation_ops(&tx, gen)?;
            for op in &ops {
                state.apply_op(op)?;
                ops_replayed += 1;
            }
            if let Some(expected_sha) = gen.projection_sha256.as_deref() {
                if state.digest()? != expected_sha {
                    return Err(StateError::Corrupt);
                }
            }
        }
        let projection_sha256 = state.digest()?;
        state.write_to_db(&tx)?;
        let fk_bad: Option<i64> = tx
            .query_row("SELECT 1 FROM pragma_foreign_key_check LIMIT 1", [], |r| {
                r.get(0)
            })
            .optional()?;
        if fk_bad.is_some() {
            return Err(StateError::Corrupt);
        }
        verify_curated_invariants_connection(&tx)?;
        let receipt = CuratedRebuildReceipt {
            published_generations: gens.len(),
            ops_replayed,
            node_count: state.nodes_by_key.len(),
            revision_count: state.revisions.len(),
            edge_count: state.edges.len(),
            projection_sha256,
        };
        tx.commit()?;
        Ok(receipt)
    }

    pub fn get_generation(&self, generation_id: &str) -> Result<Option<CurationGeneration>> {
        valid_id(generation_id)?;
        let db = self.read_connection()?;
        fetch_generation(&db, generation_id)
    }

    pub fn list_topic_generations(
        &self,
        topic_id: &str,
        status: Option<GenerationStatus>,
        limit: usize,
    ) -> Result<Vec<CurationGeneration>> {
        valid_id(topic_id)?;
        if !(1..=MAX_QUERY_LIMIT).contains(&limit) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let mut stmt = db.prepare(
            "SELECT id,topic_id,run_id,profile,asserted_by,model_id,status,
                    base_generation_id,projection_sha256,created_at_ms,published_at_ms,
                    staged_by_client_id
             FROM curation_generations
             WHERE topic_id=?1 AND (?2 IS NULL OR status=?2)
             ORDER BY created_at_ms, id
             LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(
                params![topic_id, status.map(GenerationStatus::as_str), limit as i64],
                generation_from_row,
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter().map(build_generation).collect()
    }

    pub fn get_curated_node(&self, key: &str) -> Result<Option<CuratedNode>> {
        let parsed = CuratedKey::parse(key)?;
        let db = self.read_connection()?;
        let Some(node) = fetch_node_by_key(&db, &parsed.canonical)? else {
            return Ok(None);
        };
        if RedactedSources::load(&db)?.node_touched(&db, &node.id)? {
            return Ok(None);
        }
        Ok(Some(materialized_to_public_node(&node)))
    }

    pub fn list_topic_curated_nodes(
        &self,
        topic_id: &str,
        include_non_active: bool,
        limit: usize,
    ) -> Result<Vec<CuratedNode>> {
        valid_id(topic_id)?;
        if !(1..=MAX_QUERY_LIMIT).contains(&limit) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let redacted = RedactedSources::load(&db)?;
        let mut stmt = db.prepare_cached(&format!(
            "SELECT {NODE_COLUMNS} FROM curated_nodes
             WHERE topic_id=?1 AND (?2 OR status='active')
               AND EXISTS(SELECT 1 FROM topics t WHERE t.id=curated_nodes.topic_id AND t.lifecycle='active')
             ORDER BY canonical_key"
        ))?;
        let mut rows = stmt.query(params![topic_id, include_non_active])?;
        let mut out: Vec<CuratedNode> = Vec::with_capacity(limit.min(64));
        while let Some(row) = rows.next()? {
            let raw = raw_node(row)?;
            if redacted.node_touched(&db, &raw.0)? {
                continue;
            }
            let aliases = load_node_aliases(&db, &raw.0)?;
            out.push(materialized_to_public_node(&build_node(raw, aliases)?));
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn curated_node_revisions(&self, key: &str) -> Result<Vec<CuratedNodeRevision>> {
        let parsed = CuratedKey::parse(key)?;
        let node_id = curated_node_id_for_key(&parsed.canonical)?;
        let db = self.read_connection()?;
        if RedactedSources::load(&db)?.node_touched(&db, &node_id)? {
            return Ok(Vec::new());
        }
        let mut stmt = db.prepare_cached(&format!(
            "SELECT {REVISION_COLUMNS} FROM curated_node_revisions
             WHERE node_id=?1
               AND EXISTS(
                 SELECT 1 FROM curated_nodes n JOIN topics t ON t.id=n.topic_id
                 WHERE n.id=curated_node_revisions.node_id AND t.lifecycle='active'
               )
             ORDER BY rev"
        ))?;
        let raws = stmt
            .query_map([&node_id], raw_revision)?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut out = Vec::with_capacity(raws.len());
        for raw in raws {
            let evidence = load_node_rev_evidence(&db, &raw.0, raw.1)?;
            let r = build_revision(raw, evidence)?;
            out.push(CuratedNodeRevision {
                node_id: r.node_id,
                rev: r.rev,
                base_rev: r.base_rev,
                generation_id: r.generation_id,
                op: r.op,
                canonical_key: r.canonical_key,
                kind: r.kind,
                title: r.title,
                summary: r.summary,
                body: r.body,
                attrs: r.attrs,
                aliases: r.aliases,
                status: r.status,
                supersedes_node_id: r.supersedes_node_id,
                superseded_by_node_id: r.superseded_by_node_id,
                asserted_by: r.asserted_by,
                model_id: r.model_id,
                confidence: r.confidence,
                recorded_at_ms: r.recorded_at_ms,
                evidence: r.evidence,
            });
        }
        Ok(out)
    }

    pub fn list_topic_curated_edges(
        &self,
        topic_id: &str,
        include_unlinked: bool,
        limit: usize,
    ) -> Result<Vec<CuratedEdge>> {
        valid_id(topic_id)?;
        if !(1..=MAX_QUERY_LIMIT).contains(&limit) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let redacted = RedactedSources::load(&db)?;
        let mut stmt = db.prepare_cached(
            "SELECT e.id,e.topic_id,e.from_node_id,e.rel,e.to_node_id,e.status,e.generation_id,
                    e.asserted_by,e.model_id,e.confidence,e.created_at_ms,e.updated_at_ms,
                    f.canonical_key,t.canonical_key
             FROM curated_edges e
             JOIN topics tp ON tp.id=e.topic_id AND tp.lifecycle='active'
             JOIN curated_nodes f ON f.id=e.from_node_id
             JOIN curated_nodes t ON t.id=e.to_node_id
             WHERE e.topic_id=?1 AND (?2 OR e.status='active')
             ORDER BY f.canonical_key, e.rel, t.canonical_key",
        )?;
        let mut rows = stmt.query(params![topic_id, include_unlinked])?;
        let mut out = Vec::with_capacity(limit.min(64));
        while let Some(row) = rows.next()? {
            let raw = raw_edge(row)?;
            let from_key: String = row.get(12)?;
            let to_key: String = row.get(13)?;
            let evidence = load_edge_evidence(&db, &raw.0)?;
            let edge = build_edge(raw, evidence)?;
            if redacted.spans_touched(&edge.evidence)
                || redacted.node_touched(&db, &edge.from_node_id)?
                || redacted.node_touched(&db, &edge.to_node_id)?
            {
                continue;
            }
            out.push(CuratedEdge {
                id: edge.id,
                topic_id: edge.topic_id,
                from_node_id: edge.from_node_id,
                from_key,
                rel: edge.rel,
                to_node_id: edge.to_node_id,
                to_key,
                status: edge.status,
                generation_id: edge.generation_id,
                asserted_by: edge.asserted_by,
                model_id: edge.model_id,
                confidence: edge.confidence,
                created_at_ms: edge.created_at_ms,
                updated_at_ms: edge.updated_at_ms,
                evidence: edge.evidence,
            });
            if out.len() == limit {
                break;
            }
        }
        Ok(out)
    }

    pub fn curated_projection_digest(&self) -> Result<String> {
        let db = self.read_connection()?;
        load_published_projection_from_db(&db)?.digest()
    }

    /// Verifies the curated store without rebuilding it. Besides FK and
    /// invariant checks, the digest of the materialized tables is compared with
    /// the `projection_sha256` recorded by the latest published generation, so
    /// a change made outside the publish path is reported as drift
    /// (`projection_matches_published == false`) and never silently repaired.
    pub fn verify_curated_integrity(&self) -> Result<CuratedIntegrityReport> {
        let db = self.read_connection()?;
        let mut fk_stmt = db.prepare("SELECT rowid FROM pragma_foreign_key_check")?;
        let fk_violations = fk_stmt.query_map([], |_| Ok(()))?.count();
        drop(fk_stmt);
        verify_curated_invariants_connection(&db)?;
        let op_log_count: i64 =
            db.query_row("SELECT COUNT(*) FROM curated_op_log", [], |r| r.get(0))?;
        let projection = load_published_projection_from_db(&db)?;
        let projection_sha256 = projection.digest()?;
        // Same order as `rebuild_curated_store`; the last row is the latest.
        let latest: Option<(String, String)> = db
            .query_row(
                "SELECT id,projection_sha256 FROM curation_generations
                 WHERE status='published'
                 ORDER BY published_at_ms DESC, id DESC LIMIT 1",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        let (published_generation_id, published_projection_sha256) = match latest {
            Some((id, sha)) => (Some(id), Some(sha)),
            None => (None, None),
        };
        let projection_matches_published = match published_projection_sha256.as_deref() {
            Some(expected) => expected == projection_sha256,
            None => {
                projection.nodes_by_key.is_empty()
                    && projection.revisions.is_empty()
                    && projection.edges.is_empty()
            }
        };
        Ok(CuratedIntegrityReport {
            foreign_key_violations: fk_violations,
            op_log_count: op_log_count as usize,
            node_count: projection.nodes_by_key.len(),
            revision_count: projection.revisions.len(),
            edge_count: projection.edges.len(),
            projection_sha256,
            published_generation_id,
            published_projection_sha256,
            projection_matches_published,
            topic_slug_mismatches: count_slug_drift(&db)?,
        })
    }
}

fn materialized_to_public_node(node: &MaterializedNode) -> CuratedNode {
    CuratedNode {
        id: node.id.clone(),
        topic_id: node.topic_id.clone(),
        canonical_key: node.canonical_key.clone(),
        kind: node.kind,
        slug: node.slug.clone(),
        current_rev: node.current_rev,
        title: node.title.clone(),
        summary: node.summary.clone(),
        body: node.body.clone(),
        attrs: node.attrs.clone(),
        aliases: node.aliases.clone(),
        status: node.status,
        supersedes_node_id: node.supersedes_node_id.clone(),
        superseded_by_node_id: node.superseded_by_node_id.clone(),
        generation_id: node.generation_id.clone(),
        asserted_by: node.asserted_by,
        model_id: node.model_id.clone(),
        confidence: node.confidence,
        created_at_ms: node.created_at_ms,
        updated_at_ms: node.updated_at_ms,
    }
}
