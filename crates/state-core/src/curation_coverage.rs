//! Read-only topic coverage counts, compact topic indexes, and published
//! snapshot helpers for curation planning and ingestion.

use crate::curated::{
    load_edge_evidence, load_node_aliases, load_node_all_evidence, load_node_rev_evidence,
    AttrValue, CuratedEdgeRel, CuratedEdgeStatus, CuratedNodeKind, CuratedNodeStatus,
};
use crate::source_redaction::source_is_redacted;
use crate::topics::{resolve_topic_by_id_or_slug, AssertionSource, Topic, TopicMemberRole};
use crate::{Result, StateError, StateStore};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use zeroize::Zeroizing;

const PLAN_MAC_KEY_SETTING: &str = "curation:plan-mac-key:v1";

pub const DEFAULT_TOPIC_INDEX_LIMIT: usize = 100;
pub const MAX_TOPIC_INDEX_LIMIT: usize = 500;

fn default_topic_index_limit() -> usize {
    DEFAULT_TOPIC_INDEX_LIMIT
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicSourceMember {
    pub source_id: String,
    pub role: TopicMemberRole,
    pub covered: bool,
    pub valid_from_ms: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicCoverageCounts {
    pub total_sources: usize,
    pub covered_sources: usize,
    pub uncovered_sources: usize,
    pub published_nodes: usize,
    pub active_edges: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicCoverageSummary {
    pub topic_id: String,
    pub topic_slug: String,
    pub topic_title: String,
    pub total_sources: usize,
    pub covered_sources: usize,
    pub uncovered_sources: usize,
    pub published_nodes: usize,
    pub active_edges: usize,
    pub members: Vec<TopicSourceMember>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct TopicIndexRequest {
    pub topic: String,
    #[serde(default)]
    pub include_summaries: bool,
    #[serde(default)]
    pub include_superseded: bool,
    #[serde(default)]
    pub kind: Option<CuratedNodeKind>,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_topic_index_limit")]
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicIndexEntry {
    pub node_id: String,
    pub canonical_key: String,
    pub kind: CuratedNodeKind,
    pub slug: String,
    pub title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    pub aliases: Vec<String>,
    pub rev: i64,
    pub status: CuratedNodeStatus,
    pub asserted_by: AssertionSource,
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct TopicIndexResponse {
    pub topic_id: String,
    pub topic_slug: String,
    pub topic_title: String,
    pub coverage: TopicCoverageCounts,
    pub total_nodes: usize,
    pub returned_nodes: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_offset: Option<usize>,
    pub nodes: Vec<TopicIndexEntry>,
}

#[derive(Clone, Debug)]
pub struct PublishedNodeHead {
    pub id: String,
    pub canonical_key: String,
    pub kind: CuratedNodeKind,
    pub slug: String,
    pub current_rev: i64,
    pub status: CuratedNodeStatus,
    pub title: String,
    pub summary: String,
    pub body: Option<String>,
    pub attrs: BTreeMap<String, AttrValue>,
    pub aliases: Vec<String>,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PublishedEdgeHead {
    pub id: String,
    pub from_key: String,
    pub rel: CuratedEdgeRel,
    pub to_key: String,
    pub status: CuratedEdgeStatus,
}

#[derive(Clone, Debug)]
pub struct PublishedTopicSnapshot {
    pub topic: Topic,
    pub active_source_ids: BTreeSet<String>,
    pub nodes_by_key: BTreeMap<String, PublishedNodeHead>,
    pub other_topic_keys: BTreeSet<String>,
    pub active_edges: BTreeSet<(String, CuratedEdgeRel, String)>,
}

struct NodeRow {
    id: String,
    canonical_key: String,
    kind: CuratedNodeKind,
    slug: String,
    current_rev: i64,
    title: String,
    summary: String,
    body: Option<String>,
    attrs: BTreeMap<String, AttrValue>,
    status: CuratedNodeStatus,
    asserted_by: AssertionSource,
    model_id: Option<String>,
    confidence: Option<f64>,
    aliases: Vec<String>,
    current_rev_sources: Vec<String>,
    all_sources: Vec<String>,
}

impl StateStore {
    /// Returns per-topic source memberships with deterministic published
    /// curation coverage flags, filtered by redactions and optional read scope.
    pub fn topic_source_members(
        &self,
        topic_id_or_slug: &str,
        granted_sources: Option<&[String]>,
    ) -> Result<Vec<TopicSourceMember>> {
        Ok(self
            .topic_coverage_scoped(topic_id_or_slug, granted_sources)?
            .members)
    }

    /// Returns topic-level curation coverage counts and source member states.
    pub fn topic_coverage(&self, topic_id_or_slug: &str) -> Result<TopicCoverageSummary> {
        self.topic_coverage_scoped(topic_id_or_slug, None)
    }

    /// Scoped variant of [`StateStore::topic_coverage`] enforcing client read grants.
    pub fn topic_coverage_scoped(
        &self,
        topic_id_or_slug: &str,
        granted_sources: Option<&[String]>,
    ) -> Result<TopicCoverageSummary> {
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, topic_id_or_slug)?.ok_or(StateError::InvalidValue)?;
        let granted = granted_sources
            .map(|items| items.iter().map(String::as_str).collect::<BTreeSet<&str>>());
        let (counts, members, _) = inspect_topic_coverage(&db, &topic, granted.as_ref())?;
        Ok(TopicCoverageSummary {
            topic_id: topic.id,
            topic_slug: topic.slug,
            topic_title: topic.name,
            total_sources: counts.total_sources,
            covered_sources: counts.covered_sources,
            uncovered_sources: counts.uncovered_sources,
            published_nodes: counts.published_nodes,
            active_edges: counts.active_edges,
            members,
        })
    }

    /// Builds a compact, evidence-text-free index of published curated nodes in
    /// `request.topic`, plus per-topic coverage counts.
    pub fn topic_index(
        &self,
        request: &TopicIndexRequest,
        granted_sources: Option<&[String]>,
    ) -> Result<TopicIndexResponse> {
        if request.limit == 0 || request.limit > MAX_TOPIC_INDEX_LIMIT {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, &request.topic)?.ok_or(StateError::InvalidValue)?;
        let granted = granted_sources
            .map(|items| items.iter().map(String::as_str).collect::<BTreeSet<&str>>());
        let (coverage, _, visible_nodes) = inspect_topic_coverage(&db, &topic, granted.as_ref())?;

        let mut filtered: Vec<TopicIndexEntry> = visible_nodes
            .into_iter()
            .filter(|node| match node.status {
                CuratedNodeStatus::Active => true,
                CuratedNodeStatus::Superseded => request.include_superseded,
                CuratedNodeStatus::Retired => false,
            })
            .filter(|node| request.kind.is_none_or(|k| node.kind == k))
            .map(|node| TopicIndexEntry {
                node_id: node.id,
                canonical_key: node.canonical_key,
                kind: node.kind,
                slug: node.slug,
                title: node.title,
                summary: request.include_summaries.then_some(node.summary),
                aliases: node.aliases,
                rev: node.current_rev,
                status: node.status,
                asserted_by: node.asserted_by,
                source_ids: node.current_rev_sources,
            })
            .collect();

        filtered.sort_by(|a, b| a.canonical_key.cmp(&b.canonical_key));
        let total_nodes = filtered.len();
        let slice_start = request.offset.min(total_nodes);
        let slice_end = slice_start.saturating_add(request.limit).min(total_nodes);
        let nodes = filtered[slice_start..slice_end].to_vec();
        let returned_nodes = nodes.len();
        let next_offset = (slice_end < total_nodes).then_some(slice_end);

        Ok(TopicIndexResponse {
            topic_id: topic.id,
            topic_slug: topic.slug,
            topic_title: topic.name,
            coverage,
            total_nodes,
            returned_nodes,
            next_offset,
            nodes,
        })
    }

    /// Loads the authoritative published snapshot for one topic so ingest can
    /// resolve aliases, detect `base_rev` conflicts, and converge shards.
    pub fn published_topic_curation_snapshot(
        &self,
        topic_id_or_slug: &str,
    ) -> Result<PublishedTopicSnapshot> {
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, topic_id_or_slug)?.ok_or(StateError::InvalidValue)?;
        let active_source_ids = load_active_visible_topic_sources(&db, &topic.id, None)?
            .into_iter()
            .map(|(source_id, _, _)| source_id)
            .collect::<BTreeSet<String>>();

        let rows = load_topic_node_rows(&db, &topic.id)?;
        let mut nodes_by_key = BTreeMap::new();
        let mut key_by_id = BTreeMap::new();
        for row in rows {
            key_by_id.insert(row.id.clone(), row.canonical_key.clone());
            nodes_by_key.insert(
                row.canonical_key.clone(),
                PublishedNodeHead {
                    id: row.id,
                    canonical_key: row.canonical_key,
                    kind: row.kind,
                    slug: row.slug,
                    current_rev: row.current_rev,
                    status: row.status,
                    title: row.title,
                    summary: row.summary,
                    body: row.body,
                    attrs: row.attrs,
                    aliases: row.aliases,
                    asserted_by: row.asserted_by,
                    model_id: row.model_id,
                    confidence: row.confidence,
                },
            );
        }

        let mut stmt = db.prepare(
            "SELECT canonical_key FROM curated_nodes WHERE topic_id != ?1 ORDER BY canonical_key",
        )?;
        let other_topic_keys = stmt
            .query_map([&topic.id], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<BTreeSet<String>, _>>()?;
        drop(stmt);

        let mut edge_stmt = db.prepare(
            "SELECT f.canonical_key, e.rel, t.canonical_key
             FROM curated_edges e
             JOIN curated_nodes f ON f.id = e.from_node_id
             JOIN curated_nodes t ON t.id = e.to_node_id
             WHERE (e.topic_id = ?1 OR f.topic_id = ?1 OR t.topic_id = ?1)
               AND e.status = 'active'",
        )?;
        let active_edges = edge_stmt
            .query_map([&topic.id], |r| {
                let from_key = r.get::<_, String>(0)?;
                let rel = CuratedEdgeRel::parse(&r.get::<_, String>(1)?)
                    .map_err(|_| rusqlite::Error::InvalidQuery)?;
                let to_key = r.get::<_, String>(2)?;
                Ok((from_key, rel, to_key))
            })?
            .collect::<std::result::Result<BTreeSet<_>, _>>()?;

        Ok(PublishedTopicSnapshot {
            topic,
            active_source_ids,
            nodes_by_key,
            other_topic_keys,
            active_edges,
        })
    }

    /// Reads the install-local 256-bit HMAC key used to authenticate issued
    /// curation plans, returning `Ok(None)` if no plan has been issued yet.
    pub fn read_plan_mac_key(&self) -> Result<Option<Zeroizing<[u8; 32]>>> {
        let db = self.read_connection()?;
        read_plan_mac_key_conn(&db)
    }

    /// Returns the install-local 256-bit curation plan HMAC key, generating and
    /// persisting it once inside `settings` if absent.
    pub fn plan_mac_key(&self) -> Result<Zeroizing<[u8; 32]>> {
        if let Some(existing) = self.read_plan_mac_key()? {
            return Ok(existing);
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(existing) = read_plan_mac_key_conn(&tx)? {
            return Ok(existing);
        }
        let mut key = Zeroizing::new([0u8; 32]);
        getrandom::fill(&mut *key).map_err(|_| StateError::Corrupt)?;
        let hex_key = Zeroizing::new(key.iter().map(|b| format!("{b:02x}")).collect::<String>());
        let encoded = Zeroizing::new(
            serde_json::to_string(hex_key.as_str()).map_err(|_| StateError::Corrupt)?,
        );
        tx.execute(
            "INSERT INTO settings(key, value_json) VALUES(?1, ?2)",
            params![PLAN_MAC_KEY_SETTING, encoded.as_str()],
        )?;
        tx.commit()?;
        Ok(key)
    }
}

fn read_plan_mac_key_conn(db: &Connection) -> Result<Option<Zeroizing<[u8; 32]>>> {
    let raw: Option<String> = db
        .query_row(
            "SELECT value_json FROM settings WHERE key=?1",
            [PLAN_MAC_KEY_SETTING],
            |r| r.get(0),
        )
        .optional()?;
    let Some(json_val) = raw else {
        return Ok(None);
    };
    let hex_key: Zeroizing<String> =
        Zeroizing::new(serde_json::from_str(&json_val).map_err(|_| StateError::Corrupt)?);
    if hex_key.len() != 64 {
        return Err(StateError::Corrupt);
    }
    let mut out = Zeroizing::new([0u8; 32]);
    for (idx, chunk) in hex_key.as_bytes().chunks_exact(2).enumerate() {
        let pair = std::str::from_utf8(chunk).map_err(|_| StateError::Corrupt)?;
        if !pair
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(StateError::Corrupt);
        }
        out[idx] = u8::from_str_radix(pair, 16).map_err(|_| StateError::Corrupt)?;
    }
    Ok(Some(out))
}

fn load_active_visible_topic_sources(
    db: &Connection,
    topic_id: &str,
    granted: Option<&BTreeSet<&str>>,
) -> Result<Vec<(String, TopicMemberRole, i64)>> {
    let mut stmt = db.prepare(
        "SELECT tm.source_ref, tm.role, tm.valid_from_ms
         FROM topic_memberships tm
         WHERE tm.topic_id = ?1
           AND tm.member_kind = 'source'
           AND tm.status = 'active'
           AND tm.source_ref IS NOT NULL
         ORDER BY tm.source_ref",
    )?;
    let rows = stmt
        .query_map([topic_id], |r| {
            let source_id = r.get::<_, String>(0)?;
            let role_raw = r.get::<_, String>(1)?;
            let valid_from_ms = r.get::<_, i64>(2)?;
            Ok((source_id, role_raw, valid_from_ms))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (source_id, role_raw, valid_from_ms) in rows {
        if let Some(allow) = granted {
            if !allow.contains(source_id.as_str()) {
                continue;
            }
        }
        if source_is_redacted(db, &source_id)? {
            continue;
        }
        out.push((source_id, TopicMemberRole::parse(&role_raw)?, valid_from_ms));
    }
    Ok(out)
}

fn load_topic_node_rows(db: &Connection, topic_id: &str) -> Result<Vec<NodeRow>> {
    let mut stmt = db.prepare(
        "SELECT id, canonical_key, kind, slug, current_rev, title, summary, body,
                attrs_json, status, asserted_by, model_id, confidence
         FROM curated_nodes
         WHERE topic_id = ?1
         ORDER BY canonical_key",
    )?;
    let raw = stmt
        .query_map([topic_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, Option<String>>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
                r.get::<_, String>(10)?,
                r.get::<_, Option<String>>(11)?,
                r.get::<_, Option<f64>>(12)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);

    let mut out = Vec::with_capacity(raw.len());
    for row in raw {
        let id = row.0;
        let current_rev = row.4;
        let attrs: BTreeMap<String, AttrValue> =
            serde_json::from_str(&row.8).map_err(|_| StateError::Corrupt)?;
        let aliases = load_node_aliases(db, &id)?;
        let rev_evidence = load_node_rev_evidence(db, &id, current_rev)?;
        if rev_evidence.is_empty() {
            return Err(StateError::Corrupt);
        }
        let all_evidence = load_node_all_evidence(db, &id)?;
        let current_rev_sources = rev_evidence
            .into_iter()
            .map(|span| span.src)
            .collect::<BTreeSet<String>>()
            .into_iter()
            .collect();
        let all_sources = all_evidence
            .into_iter()
            .map(|(_, span)| span.src)
            .collect::<BTreeSet<String>>()
            .into_iter()
            .collect();
        out.push(NodeRow {
            id,
            canonical_key: row.1,
            kind: CuratedNodeKind::parse(&row.2).map_err(|_| StateError::Corrupt)?,
            slug: row.3,
            current_rev,
            title: row.5,
            summary: row.6,
            body: row.7,
            attrs,
            status: CuratedNodeStatus::parse(&row.9)?,
            asserted_by: AssertionSource::parse(&row.10)?,
            model_id: row.11,
            confidence: row.12,
            aliases,
            current_rev_sources,
            all_sources,
        });
    }
    Ok(out)
}

fn inspect_topic_coverage(
    db: &Connection,
    topic: &Topic,
    granted: Option<&BTreeSet<&str>>,
) -> Result<(TopicCoverageCounts, Vec<TopicSourceMember>, Vec<NodeRow>)> {
    let raw_members = load_active_visible_topic_sources(db, &topic.id, granted)?;
    let node_rows = load_topic_node_rows(db, &topic.id)?;

    let mut visible_nodes = Vec::with_capacity(node_rows.len());
    let mut visible_node_ids = HashSet::new();
    let mut covered_sources_set = BTreeSet::new();
    let mut published_active_nodes = 0usize;

    for node in node_rows {
        let mut node_redacted = false;
        for src in &node.all_sources {
            if source_is_redacted(db, src)? {
                node_redacted = true;
                break;
            }
        }
        if node_redacted {
            continue;
        }
        if let Some(allow) = granted {
            if !node
                .all_sources
                .iter()
                .all(|src| allow.contains(src.as_str()))
            {
                continue;
            }
        }
        if node.status != CuratedNodeStatus::Retired {
            for src in &node.all_sources {
                covered_sources_set.insert(src.clone());
            }
            visible_node_ids.insert(node.id.clone());
        }
        if node.status == CuratedNodeStatus::Active {
            published_active_nodes += 1;
        }
        visible_nodes.push(node);
    }

    let mut edge_stmt = db.prepare(
        "SELECT id, from_node_id, to_node_id
         FROM curated_edges
         WHERE topic_id = ?1 AND status = 'active'",
    )?;
    let edges = edge_stmt
        .query_map(params![&topic.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(edge_stmt);

    let mut active_edges = 0usize;
    for (edge_id, from_id, to_id) in edges {
        if !visible_node_ids.contains(&from_id) || !visible_node_ids.contains(&to_id) {
            continue;
        }
        let edge_evidence = load_edge_evidence(db, &edge_id)?;
        let mut edge_visible = !edge_evidence.is_empty();
        for span in &edge_evidence {
            if source_is_redacted(db, &span.src)? {
                edge_visible = false;
                break;
            }
            if let Some(allow) = granted {
                if !allow.contains(span.src.as_str()) {
                    edge_visible = false;
                    break;
                }
            }
        }
        if !edge_visible {
            continue;
        }
        active_edges += 1;
        for span in edge_evidence {
            covered_sources_set.insert(span.src);
        }
    }

    let mut members = Vec::with_capacity(raw_members.len());
    let mut covered_count = 0usize;
    for (source_id, role, valid_from_ms) in raw_members {
        let covered = covered_sources_set.contains(&source_id);
        if covered {
            covered_count += 1;
        }
        members.push(TopicSourceMember {
            source_id,
            role,
            covered,
            valid_from_ms,
        });
    }
    let total_sources = members.len();
    let uncovered_sources = total_sources.saturating_sub(covered_count);
    let counts = TopicCoverageCounts {
        total_sources,
        covered_sources: covered_count,
        uncovered_sources,
        published_nodes: published_active_nodes,
        active_edges,
    };
    Ok((counts, members, visible_nodes))
}
