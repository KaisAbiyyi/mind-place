//! MP-R1-WP07: bounded read-only projections of the accepted curated store for
//! the Constellation page and the review-by-exception screen.
//!
//! Three read surfaces, all deterministic and all bounded before any row is
//! materialised:
//!
//! * [`StateStore::constellation_graph`] — the graph (nodes, edges and topic
//!   list) projected straight from `curated_nodes` / `curated_edges` with
//!   SQL `LIMIT`s. It never replays op logs and never loads the whole store,
//!   so a node update costs one indexed read, not a rebuild.
//! * [`StateStore::constellation_node`] — one node with the context an owner
//!   needs in an aside: current text, revisions, supersession links, related
//!   items and an evidence summary.
//! * [`StateStore::staged_generation_reviews`] /
//!   [`StateStore::review_staged_generation`] — a summary of a *staged*
//!   generation that is built for review by exception: counts, items needing a
//!   decision and a deterministic sample of the rest.
//!
//! Disclosure rules (same as the rest of the curated readers): only `published`
//! generations feed the graph; a node or edge whose evidence ever touched a
//! redacted source is excluded before it is counted, ranked or truncated; the
//! raw source ids, span hashes and message indexes of evidence are summarised,
//! never returned. Curated records stay derived assertions, so these views
//! carry `asserted_by` and generation provenance and never alter raw evidence.
use crate::{
    curated::{
        fetch_generation, withheld_op_causes, AttrValue, CuratedEdgeRel, CuratedNodeKind,
        CuratedNodeStatus, CurationProfile, GenerationStatus, WithheldCause,
    },
    source_redaction::source_is_redacted,
    topics::AssertionSource,
    valid_id, Result, StateError, StateStore,
};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashSet};

pub const CONSTELLATION_MAX_NODES: usize = 120;
pub const CONSTELLATION_MAX_EDGES: usize = 240;
pub const CONSTELLATION_MAX_TOPICS: usize = 200;
pub const CONSTELLATION_MAX_FIND_CHARS: usize = 64;
pub const MEMORY_LIST_MAX_ITEMS: usize = 120;
pub const MEMORY_FIND_MAX_CHARS: usize = 128;
/// Longest CNF key (`<topic>/<kind>/<slug>`): 64 + 1 + 9 + 1 + 64, rounded to the store's 140 column bound.
pub const CONSTELLATION_MAX_KEY_BYTES: usize = 140;
pub const NODE_MAX_REVISIONS: usize = 50;
pub const NODE_MAX_RELATIONS: usize = 50;
pub const NODE_MAX_QUOTES: usize = 3;
pub const NODE_MAX_QUOTE_CHARS: usize = 240;
pub const REVIEW_MAX_GENERATIONS: usize = 50;
pub const REVIEW_MAX_EXCEPTIONS: usize = 50;
pub const REVIEW_SAMPLE_SIZE: usize = 5;
/// Items below this confidence are surfaced for a decision instead of sampled.
pub const REVIEW_LOW_CONFIDENCE: f64 = 0.5;

#[derive(Clone, Copy, Debug, Default)]
pub struct ConstellationQuery<'a> {
    /// Restrict the map to one topic (exact slug).
    pub topic_slug: Option<&'a str>,
    /// "Find a topic": case-insensitive text matched against topic names and slugs.
    pub find: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ConstellationTopic {
    pub slug: String,
    pub name: String,
    pub is_project: bool,
    pub node_count: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ConstellationNode {
    pub key: String,
    pub topic_slug: String,
    pub topic_name: String,
    pub kind: CuratedNodeKind,
    pub title: String,
    pub summary: String,
    pub status: CuratedNodeStatus,
    /// Number of visible links touching the node; drives order and node size,
    /// never trust. A link counts when it is active, its own evidence is
    /// visible and both ends are visible `active`/`superseded` notes of active
    /// topics. "Superseded by" counts as one link whether or not a
    /// `supersedes` edge is stored too, exactly as `edges` lists it. Links to
    /// notes left out by a filter or by the node limit still count.
    pub degree: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct ConstellationEdge {
    pub from_key: String,
    pub rel: CuratedEdgeRel,
    pub to_key: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ConstellationGraph {
    pub topics: Vec<ConstellationTopic>,
    pub topics_truncated: bool,
    pub nodes: Vec<ConstellationNode>,
    pub edges: Vec<ConstellationEdge>,
    /// More nodes or edges matched than the bounds allow.
    pub truncated: bool,
    /// True when no published curated node exists at all (drives the empty state).
    pub store_empty: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NodeLink {
    pub key: String,
    pub title: String,
    pub status: CuratedNodeStatus,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NodeRelation {
    pub rel: CuratedEdgeRel,
    /// True when the selected node is the `from` side of the edge.
    pub outgoing: bool,
    pub other: NodeLink,
    /// Evidence recorded specifically for this link; empty counts/quotes mean none was recorded.
    pub evidence: NodeEvidenceSummary,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct CuratedMemoryQuery<'a> {
    /// Restrict the list to one topic (exact slug).
    pub topic_slug: Option<&'a str>,
    /// Case-insensitive text matched against title, summary, body, aliases and topic name.
    pub query: Option<&'a str>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CuratedMemoryItem {
    pub key: String,
    pub topic_slug: String,
    pub topic_name: String,
    pub kind: CuratedNodeKind,
    pub title: String,
    pub summary: String,
    pub status: CuratedNodeStatus,
    pub confidence: Option<f64>,
    pub updated_at_ms: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct CuratedMemoryList {
    pub topics: Vec<ConstellationTopic>,
    pub topics_truncated: bool,
    pub items: Vec<CuratedMemoryItem>,
    /// Total matching visible curated items before truncation.
    pub total: usize,
    pub truncated: bool,
    /// True when no published curated node exists at all.
    pub store_empty: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct NodeRevisionSummary {
    pub rev: i64,
    pub op: String,
    pub summary: String,
    pub recorded_at_ms: i64,
    pub asserted_by: AssertionSource,
    pub is_current: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct NodeEvidenceSummary {
    /// Distinct saved chats the node leans on (current revision).
    pub source_count: usize,
    /// Cited passages in the current revision.
    pub passage_count: usize,
    /// Verbatim quotes, only where the generation profile stored them.
    pub quotes: Vec<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ConstellationNodeDetail {
    pub key: String,
    pub topic_slug: String,
    pub topic_name: String,
    pub kind: CuratedNodeKind,
    pub title: String,
    pub summary: String,
    pub body: Option<String>,
    pub attrs: BTreeMap<String, AttrValue>,
    pub aliases: Vec<String>,
    pub status: CuratedNodeStatus,
    pub confidence: Option<f64>,
    pub asserted_by: AssertionSource,
    pub supersedes: Option<NodeLink>,
    pub superseded_by: Option<NodeLink>,
    pub relations: Vec<NodeRelation>,
    pub relations_truncated: bool,
    pub revisions: Vec<NodeRevisionSummary>,
    pub evidence: NodeEvidenceSummary,
    pub updated_at_ms: i64,
    // Technical details (shown only inside a collapsed disclosure).
    pub current_rev: i64,
    pub model_id: Option<String>,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewChange {
    New,
    Changed,
    Replaced,
    Removed,
    Linked,
    Unlinked,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ReviewReason {
    /// The node moved on after the agent read it (or never existed as assumed).
    Conflict,
    /// Replaces, removes or unlinks something already accepted.
    Risky,
    LowConfidence,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ReviewItem {
    /// Opaque, stable within a generation; used by the UI as a row key only.
    pub item_ref: String,
    pub change: ReviewChange,
    pub kind: Option<CuratedNodeKind>,
    pub title: String,
    pub summary: Option<String>,
    pub rel: Option<CuratedEdgeRel>,
    pub other_title: Option<String>,
    pub evidence_count: usize,
    pub confidence: Option<f64>,
    pub reasons: Vec<ReviewReason>,
}

#[derive(Clone, Debug, Default, Serialize, PartialEq, Eq)]
pub struct ReviewCounts {
    pub new: usize,
    pub changed: usize,
    pub replaced: usize,
    pub removed: usize,
    pub linked: usize,
    pub unlinked: usize,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct StagedPackageMember {
    pub source_id: String,
    pub removed: bool,
}

/// Conversation locator for one member of a staged draft package. Used only by
/// desktop owner review to resolve human chat titles without exposing raw
/// source identifiers in the UI or over MCP.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StagedPackageConversation {
    pub source_id: String,
    pub provider: String,
    pub source_namespace: String,
    pub conversation_id: String,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct StagedGenerationSummary {
    pub generation_id: String,
    pub topic_slug: String,
    pub topic_name: String,
    pub asserted_by: AssertionSource,
    pub created_at_ms: i64,
    pub item_count: usize,
    pub staged_by_display_name: Option<String>,
    pub topic_is_new: bool,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct StagedGenerationReview {
    pub generation_id: String,
    pub topic_slug: String,
    pub topic_name: String,
    pub profile: CurationProfile,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub created_at_ms: i64,
    pub total: usize,
    pub counts: ReviewCounts,
    pub conflict_count: usize,
    pub exception_total: usize,
    /// Items hidden because they cite a removed package member or a source the
    /// owner asked Mind Place to forget.
    pub withheld: usize,
    /// The part of `withheld` that only a record hidden by a forgotten chat
    /// holds back. These never stop the rest from being published.
    pub held_back: usize,
    pub exceptions: Vec<ReviewItem>,
    pub exceptions_truncated: bool,
    pub sample: Vec<ReviewItem>,
    /// Publishing is refused while any item conflicts with the accepted store.
    pub can_publish: bool,
    pub staged_by_display_name: Option<String>,
    pub topic_is_new: bool,
    pub is_package: bool,
    pub package_members: Vec<StagedPackageMember>,
}

fn redaction_json(store: &StateStore) -> Result<String> {
    let ids = store.redacted_source_ids()?;
    serde_json::to_string(&ids).map_err(|_| StateError::InvalidValue)
}

fn normalize_find(raw: Option<&str>) -> Result<Option<String>> {
    normalize_search_text(raw, CONSTELLATION_MAX_FIND_CHARS)
}

fn normalize_search_text(raw: Option<&str>, max_chars: usize) -> Result<Option<String>> {
    let Some(raw) = raw else { return Ok(None) };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().count() > max_chars || trimmed.chars().any(char::is_control) {
        return Err(StateError::InvalidValue);
    }
    Ok(Some(trimmed.to_lowercase()))
}

const NODE_NOT_REDACTED: &str = "NOT EXISTS (SELECT 1 FROM curated_node_evidence_spans es \
     WHERE es.node_id = n.id AND es.source_ref IN (SELECT value FROM json_each(?REDACTED)))";

fn node_visible_clause(param: usize) -> String {
    NODE_NOT_REDACTED.replace("?REDACTED", &format!("?{param}"))
}

impl StateStore {
    /// Bounded projection of the accepted curated store.
    pub fn constellation_graph(
        &self,
        query: &ConstellationQuery<'_>,
    ) -> Result<ConstellationGraph> {
        let find = normalize_find(query.find)?;
        let topic_slug = match query.topic_slug {
            Some(slug) => {
                crate::topics::valid_cnf_slug(slug)?;
                Some(slug)
            }
            None => None,
        };
        let redacted = redaction_json(self)?;
        let db = self.read_connection()?;

        // Topic list (always unfiltered by `find`, so the person can widen again).
        let topic_sql = format!(
            "SELECT t.slug, t.name, t.is_project, COUNT(*) AS c
             FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
             WHERE t.lifecycle = 'active' AND n.status = 'active' AND {}
             GROUP BY t.id
             ORDER BY c DESC, t.name, t.slug
             LIMIT ?2",
            node_visible_clause(1)
        );
        let mut topics = db
            .prepare(&topic_sql)?
            .query_map(
                params![redacted, (CONSTELLATION_MAX_TOPICS + 1) as i64],
                |r| {
                    Ok(ConstellationTopic {
                        slug: r.get(0)?,
                        name: r.get(1)?,
                        is_project: r.get::<_, i64>(2)? != 0,
                        node_count: r.get::<_, i64>(3)? as usize,
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let topics_truncated = topics.len() > CONSTELLATION_MAX_TOPICS;
        topics.truncate(CONSTELLATION_MAX_TOPICS);

        // `degree` ranks and truncates, so it may only count what the owner can
        // still see: visible notes are collected once, then the links between
        // them. `UNION` merges a stored `supersedes` edge with the implicit
        // link of the same pair, as the edge list below does.
        let node_sql = format!(
            "WITH visible AS MATERIALIZED (
               SELECT n.id, n.superseded_by_node_id
               FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
               WHERE t.lifecycle = 'active'
                 AND n.status IN ('active','superseded')
                 AND {}
             ),
             links(from_id, rel, to_id) AS MATERIALIZED (
               SELECT e.from_node_id, e.rel, e.to_node_id
               FROM curated_edges e
               WHERE e.status = 'active'
                 AND e.from_node_id IN (SELECT id FROM visible)
                 AND e.to_node_id IN (SELECT id FROM visible)
                 AND NOT EXISTS (SELECT 1 FROM curated_edge_evidence_spans ee
                       WHERE ee.edge_id = e.id
                         AND ee.source_ref IN (SELECT value FROM json_each(?3)))
               UNION
               SELECT v.superseded_by_node_id, 'supersedes', v.id
               FROM visible v
               WHERE v.superseded_by_node_id IN (SELECT id FROM visible)
             ),
             degrees(id, degree) AS MATERIALIZED (
               SELECT id, COUNT(*)
               FROM (SELECT from_id AS id FROM links UNION ALL SELECT to_id FROM links)
               GROUP BY id
             )
             SELECT n.id, n.canonical_key, t.slug, t.name, n.kind, n.title, n.summary, n.status,
                    COALESCE(d.degree, 0) AS degree
             FROM visible v
             JOIN curated_nodes n ON n.id = v.id
             JOIN topics t ON t.id = n.topic_id
             LEFT JOIN degrees d ON d.id = n.id
             WHERE (?1 IS NULL OR t.slug = ?1)
               AND (?2 IS NULL OR instr(lower(t.name), ?2) > 0 OR instr(t.slug, ?2) > 0)
             ORDER BY (n.status = 'active') DESC, degree DESC, n.updated_at_ms DESC, n.canonical_key
             LIMIT ?4",
            node_visible_clause(3)
        );
        let raw_nodes = db
            .prepare(&node_sql)?
            .query_map(
                params![
                    topic_slug,
                    find,
                    redacted,
                    (CONSTELLATION_MAX_NODES + 1) as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut truncated = raw_nodes.len() > CONSTELLATION_MAX_NODES;
        let mut ids = Vec::new();
        let mut nodes = Vec::new();
        for (id, key, slug, name, kind, title, summary, status, degree) in
            raw_nodes.into_iter().take(CONSTELLATION_MAX_NODES)
        {
            nodes.push(ConstellationNode {
                key,
                topic_slug: slug,
                topic_name: name,
                kind: CuratedNodeKind::parse(&kind).map_err(|_| StateError::Corrupt)?,
                title,
                summary,
                status: CuratedNodeStatus::parse(&status)?,
                degree: degree as usize,
            });
            ids.push(id);
        }

        let mut edges: Vec<ConstellationEdge> = Vec::new();
        if !ids.is_empty() {
            let ids_json = serde_json::to_string(&ids).map_err(|_| StateError::InvalidValue)?;
            let edge_rows = db
                .prepare(
                    "SELECT f.canonical_key, e.rel, g.canonical_key
                     FROM curated_edges e
                     JOIN curated_nodes f ON f.id = e.from_node_id
                     JOIN curated_nodes g ON g.id = e.to_node_id
                     WHERE e.status = 'active'
                       AND e.from_node_id IN (SELECT value FROM json_each(?1))
                       AND e.to_node_id IN (SELECT value FROM json_each(?1))
                       AND NOT EXISTS (SELECT 1 FROM curated_edge_evidence_spans ee
                             WHERE ee.edge_id = e.id
                               AND ee.source_ref IN (SELECT value FROM json_each(?2)))
                     ORDER BY f.canonical_key, e.rel, g.canonical_key
                     LIMIT ?3",
                )?
                .query_map(
                    params![ids_json, redacted, (CONSTELLATION_MAX_EDGES + 1) as i64],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            for (from_key, rel, to_key) in edge_rows {
                edges.push(ConstellationEdge {
                    from_key,
                    rel: CuratedEdgeRel::parse(&rel).map_err(|_| StateError::Corrupt)?,
                    to_key,
                });
            }
            // A superseded node is also linked implicitly by its replacement
            // even when no explicit `supersedes` edge was stored.
            let implicit = db
                .prepare(
                    "SELECT b.canonical_key, a.canonical_key
                     FROM curated_nodes a JOIN curated_nodes b ON b.id = a.superseded_by_node_id
                     WHERE a.id IN (SELECT value FROM json_each(?1))
                       AND b.id IN (SELECT value FROM json_each(?1))
                     ORDER BY b.canonical_key, a.canonical_key",
                )?
                .query_map(params![ids_json], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut seen: HashSet<(String, String)> = edges
                .iter()
                .filter(|e| e.rel == CuratedEdgeRel::Supersedes)
                .map(|e| (e.from_key.clone(), e.to_key.clone()))
                .collect();
            for (newer, older) in implicit {
                if seen.insert((newer.clone(), older.clone())) {
                    edges.push(ConstellationEdge {
                        from_key: newer,
                        rel: CuratedEdgeRel::Supersedes,
                        to_key: older,
                    });
                }
            }
            edges.sort_by(|a, b| {
                (a.from_key.as_str(), a.rel.as_str(), a.to_key.as_str()).cmp(&(
                    b.from_key.as_str(),
                    b.rel.as_str(),
                    b.to_key.as_str(),
                ))
            });
            if edges.len() > CONSTELLATION_MAX_EDGES {
                truncated = true;
                edges.truncate(CONSTELLATION_MAX_EDGES);
            }
        }

        let store_empty = if nodes.is_empty() {
            !any_visible_node(&db, &redacted)?
        } else {
            false
        };
        Ok(ConstellationGraph {
            topics,
            topics_truncated,
            nodes,
            edges,
            truncated,
            store_empty,
        })
    }

    /// One accepted node with the context shown in the Constellation aside.
    /// `None` when the key is unknown or the node leans on a redacted source.
    pub fn constellation_node(&self, key: &str) -> Result<Option<ConstellationNodeDetail>> {
        if key.len() > CONSTELLATION_MAX_KEY_BYTES {
            return Err(StateError::InvalidValue);
        }
        let parsed = crate::curated::CuratedKey::parse(key)?;
        let redacted = redaction_json(self)?;
        let db = self.read_connection()?;
        let sql = format!(
            "SELECT n.id, t.slug, t.name, n.kind, n.title, n.summary, n.body, n.attrs_json,
                    n.status, n.confidence, n.asserted_by, n.model_id, n.current_rev,
                    n.supersedes_node_id, n.superseded_by_node_id, n.updated_at_ms
             FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
             WHERE t.lifecycle = 'active' AND n.canonical_key = ?1 AND {}",
            node_visible_clause(2)
        );
        let row = db
            .query_row(&sql, params![parsed.canonical, redacted], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, Option<f64>>(9)?,
                    r.get::<_, String>(10)?,
                    r.get::<_, Option<String>>(11)?,
                    r.get::<_, i64>(12)?,
                    r.get::<_, Option<String>>(13)?,
                    r.get::<_, Option<String>>(14)?,
                    r.get::<_, i64>(15)?,
                ))
            })
            .optional()?;
        let Some((
            node_id,
            topic_slug,
            topic_name,
            kind,
            title,
            summary,
            body,
            attrs_json,
            status,
            confidence,
            asserted_by,
            model_id,
            current_rev,
            supersedes_id,
            superseded_by_id,
            updated_at_ms,
        )) = row
        else {
            return Ok(None);
        };
        let attrs: BTreeMap<String, AttrValue> =
            serde_json::from_str(&attrs_json).map_err(|_| StateError::Corrupt)?;
        let aliases: Vec<String> = {
            let mut stmt = db.prepare(
                "SELECT alias FROM curated_node_aliases WHERE node_id = ?1 ORDER BY alias",
            )?;
            let rows = stmt
                .query_map([&node_id], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        let link = |id: Option<String>| -> Result<Option<NodeLink>> {
            let Some(id) = id else { return Ok(None) };
            let sql = format!(
                "SELECT n.canonical_key, n.title, n.status FROM curated_nodes n
                 WHERE n.id = ?1 AND {}",
                node_visible_clause(2)
            );
            let found = db
                .query_row(&sql, params![id, redacted], |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                })
                .optional()?;
            found
                .map(|(key, title, status)| {
                    Ok(NodeLink {
                        key,
                        title,
                        status: CuratedNodeStatus::parse(&status)?,
                    })
                })
                .transpose()
        };
        let supersedes = link(supersedes_id)?;
        let superseded_by = link(superseded_by_id)?;

        // Related items: active edges either way, other end visible.
        let relation_sql = format!(
            "SELECT e.id, e.rel, (e.from_node_id = ?1) AS outgoing, n.canonical_key, n.title, n.status
             FROM curated_edges e
             JOIN curated_nodes n ON n.id = CASE WHEN e.from_node_id = ?1 THEN e.to_node_id ELSE e.from_node_id END
             WHERE e.status = 'active' AND (e.from_node_id = ?1 OR e.to_node_id = ?1)
               AND {}
               AND NOT EXISTS (SELECT 1 FROM curated_edge_evidence_spans ee
                     WHERE ee.edge_id = e.id
                       AND ee.source_ref IN (SELECT value FROM json_each(?2)))
             ORDER BY e.rel, n.canonical_key
             LIMIT ?3",
            node_visible_clause(2)
        );
        let rel_rows = db
            .prepare(&relation_sql)?
            .query_map(
                params![node_id, redacted, (NODE_MAX_RELATIONS + 1) as i64],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, i64>(2)? != 0,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let relations_truncated = rel_rows.len() > NODE_MAX_RELATIONS;
        let mut edge_count_stmt = db.prepare(
            "SELECT COUNT(DISTINCT source_ref), COUNT(*) FROM curated_edge_evidence_spans
             WHERE edge_id = ?1",
        )?;
        let mut edge_quote_stmt = db.prepare(
            "SELECT quote FROM curated_edge_evidence_spans
             WHERE edge_id = ?1 AND quote IS NOT NULL
             ORDER BY ordinal LIMIT ?2",
        )?;
        let mut relations = Vec::new();
        for (edge_id, rel, outgoing, other_key, other_title, other_status) in
            rel_rows.into_iter().take(NODE_MAX_RELATIONS)
        {
            let (edge_sources, edge_passages): (i64, i64) =
                edge_count_stmt.query_row([&edge_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            let edge_quotes = edge_quote_stmt
                .query_map(params![&edge_id, NODE_MAX_QUOTES as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?
                .into_iter()
                .map(|q| q.chars().take(NODE_MAX_QUOTE_CHARS).collect::<String>())
                .collect::<Vec<_>>();
            relations.push(NodeRelation {
                rel: CuratedEdgeRel::parse(&rel).map_err(|_| StateError::Corrupt)?,
                outgoing,
                other: NodeLink {
                    key: other_key,
                    title: other_title,
                    status: CuratedNodeStatus::parse(&other_status)?,
                },
                evidence: NodeEvidenceSummary {
                    source_count: edge_sources as usize,
                    passage_count: edge_passages as usize,
                    quotes: edge_quotes,
                },
            });
        }

        let revisions = {
            let mut stmt = db.prepare(
                "SELECT rev, op, summary, recorded_at_ms, asserted_by
                 FROM curated_node_revisions WHERE node_id = ?1
                 ORDER BY rev DESC LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(params![node_id, NODE_MAX_REVISIONS as i64], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, String>(4)?,
                    ))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut out = Vec::new();
            for (rev, op, summary, recorded_at_ms, by) in rows {
                out.push(NodeRevisionSummary {
                    rev,
                    op,
                    summary,
                    recorded_at_ms,
                    asserted_by: AssertionSource::parse(&by)?,
                    is_current: rev == current_rev,
                });
            }
            out
        };

        let (source_count, passage_count): (i64, i64) = db.query_row(
            "SELECT COUNT(DISTINCT source_ref), COUNT(*) FROM curated_node_evidence_spans
             WHERE node_id = ?1 AND rev = ?2",
            params![node_id, current_rev],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let quotes = {
            let mut stmt = db.prepare(
                "SELECT quote FROM curated_node_evidence_spans
                 WHERE node_id = ?1 AND rev = ?2 AND quote IS NOT NULL
                 ORDER BY ordinal LIMIT ?3",
            )?;
            let rows = stmt
                .query_map(params![node_id, current_rev, NODE_MAX_QUOTES as i64], |r| {
                    r.get::<_, String>(0)
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows.into_iter()
                .map(|q| q.chars().take(NODE_MAX_QUOTE_CHARS).collect::<String>())
                .collect::<Vec<_>>()
        };

        Ok(Some(ConstellationNodeDetail {
            key: parsed.canonical,
            topic_slug,
            topic_name,
            kind: CuratedNodeKind::parse(&kind).map_err(|_| StateError::Corrupt)?,
            title,
            summary,
            body,
            attrs,
            aliases,
            status: CuratedNodeStatus::parse(&status)?,
            confidence,
            asserted_by: AssertionSource::parse(&asserted_by)?,
            supersedes,
            superseded_by,
            relations,
            relations_truncated,
            revisions,
            evidence: NodeEvidenceSummary {
                source_count: source_count as usize,
                passage_count: passage_count as usize,
                quotes,
            },
            updated_at_ms,
            current_rev,
            model_id,
        }))
    }

    /// MP-R1-WP09.7 (D1): bounded readable list of the same published curated
    /// nodes shown on Constellation, ordered newest-first for Memory, Home and
    /// Global Search.
    pub fn curated_memory_list(&self, query: &CuratedMemoryQuery<'_>) -> Result<CuratedMemoryList> {
        let needle = normalize_search_text(query.query, MEMORY_FIND_MAX_CHARS)?;
        let topic_slug = match query.topic_slug {
            Some(slug) => {
                crate::topics::valid_cnf_slug(slug)?;
                Some(slug)
            }
            None => None,
        };
        let redacted = redaction_json(self)?;
        let db = self.read_connection()?;

        let topic_sql = format!(
            "SELECT t.slug, t.name, t.is_project, COUNT(*) AS c
             FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
             WHERE t.lifecycle = 'active' AND n.status IN ('active','superseded') AND {}
             GROUP BY t.id
             ORDER BY c DESC, t.name, t.slug
             LIMIT ?2",
            node_visible_clause(1)
        );
        let mut topics = db
            .prepare(&topic_sql)?
            .query_map(
                params![redacted, (CONSTELLATION_MAX_TOPICS + 1) as i64],
                |r| {
                    Ok(ConstellationTopic {
                        slug: r.get(0)?,
                        name: r.get(1)?,
                        is_project: r.get::<_, i64>(2)? != 0,
                        node_count: r.get::<_, i64>(3)? as usize,
                    })
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let topics_truncated = topics.len() > CONSTELLATION_MAX_TOPICS;
        topics.truncate(CONSTELLATION_MAX_TOPICS);

        let where_clause = format!(
            "t.lifecycle = 'active'
             AND n.status IN ('active','superseded')
             AND (?1 IS NULL OR t.slug = ?1)
             AND (?2 IS NULL
                  OR instr(lower(n.title), ?2) > 0
                  OR instr(lower(n.summary), ?2) > 0
                  OR (n.body IS NOT NULL AND instr(lower(n.body), ?2) > 0)
                  OR instr(lower(t.name), ?2) > 0
                  OR EXISTS (SELECT 1 FROM curated_node_aliases a
                              WHERE a.node_id = n.id AND instr(lower(a.alias), ?2) > 0))
             AND {}",
            node_visible_clause(3)
        );
        let total_sql = format!(
            "SELECT COUNT(*) FROM curated_nodes n JOIN topics t ON t.id = n.topic_id WHERE {where_clause}"
        );
        let total: i64 = db.query_row(&total_sql, params![topic_slug, needle, redacted], |r| {
            r.get(0)
        })?;

        let list_sql = format!(
            "SELECT n.canonical_key, t.slug, t.name, n.kind, n.title, n.summary,
                    n.status, n.confidence, n.updated_at_ms
             FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
             WHERE {where_clause}
             ORDER BY (n.status = 'active') DESC, n.updated_at_ms DESC, n.canonical_key
             LIMIT ?4"
        );
        let raw_items = db
            .prepare(&list_sql)?
            .query_map(
                params![
                    topic_slug,
                    needle,
                    redacted,
                    (MEMORY_LIST_MAX_ITEMS + 1) as i64
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<f64>>(7)?,
                        r.get::<_, i64>(8)?,
                    ))
                },
            )?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let truncated = raw_items.len() > MEMORY_LIST_MAX_ITEMS;
        let mut items = Vec::with_capacity(raw_items.len().min(MEMORY_LIST_MAX_ITEMS));
        for (key, slug, name, kind, title, summary, status, confidence, updated_at_ms) in
            raw_items.into_iter().take(MEMORY_LIST_MAX_ITEMS)
        {
            items.push(CuratedMemoryItem {
                key,
                topic_slug: slug,
                topic_name: name,
                kind: CuratedNodeKind::parse(&kind).map_err(|_| StateError::Corrupt)?,
                title,
                summary,
                status: CuratedNodeStatus::parse(&status)?,
                confidence,
                updated_at_ms,
            });
        }

        let store_empty = if items.is_empty() {
            !any_visible_node(&db, &redacted)?
        } else {
            false
        };
        Ok(CuratedMemoryList {
            topics,
            topics_truncated,
            items,
            total: total as usize,
            truncated,
            store_empty,
        })
    }

    /// MP-UI2-05: the conversations behind one accepted curated node, for the
    /// Constellation aside's "Chats behind this". Mirrors
    /// `memory_evidence_conversations` (MP-UI2-BG-02) for the curated store:
    /// - the input is a node key, never a source reference;
    /// - an unknown, malformed or redacted node gives an empty list, the same
    ///   way;
    /// - only sources cited by the node's current revision are considered, and
    ///   only conversations with an external key are returned (redacted or
    ///   non-canonical sources are skipped exactly like unknown ones);
    /// - bounded to `MAX_EVIDENCE_CONVERSATIONS`;
    /// - a redaction that lands during the read wins.
    pub fn curated_node_evidence_conversations(
        &self,
        key: &str,
    ) -> Result<Vec<crate::MemoryEvidenceConversation>> {
        if key.len() > CONSTELLATION_MAX_KEY_BYTES {
            return Ok(Vec::new());
        }
        let Ok(parsed) = crate::curated::CuratedKey::parse(key) else {
            return Ok(Vec::new());
        };
        let Some((node_id, current_rev)) = self.visible_node_revision(&parsed.canonical)? else {
            return Ok(Vec::new());
        };
        let refs: Vec<String> = {
            let db = self.read_connection()?;
            let mut stmt = db.prepare(
                "SELECT source_ref FROM curated_node_evidence_spans
                 WHERE node_id = ?1 AND rev = ?2
                 GROUP BY source_ref ORDER BY MIN(ordinal), source_ref",
            )?;
            let rows = stmt
                .query_map(params![node_id, current_rev], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        let mut out = Vec::new();
        for source_ref in refs {
            if out.len() == crate::MAX_EVIDENCE_CONVERSATIONS {
                break;
            }
            let record = match self.source(&source_ref) {
                Ok(Some(record)) => record,
                Ok(None) | Err(StateError::InvalidValue) => continue,
                Err(error) => return Err(error),
            };
            if record.source_kind != "conversation" || record.key_type != "external" {
                continue;
            }
            out.push(crate::MemoryEvidenceConversation {
                provider: record.provider,
                source_namespace: record.source_namespace,
                conversation_id: record.source_key,
                evidence_kind: "cited".to_owned(),
            });
        }
        if self
            .visible_node_revision(&parsed.canonical)?
            .map(|(_, rev)| rev)
            != Some(current_rev)
        {
            return Ok(Vec::new());
        }
        Ok(out)
    }

    /// Internal node id and current revision of a published node that does not
    /// lean on a redacted source.
    fn visible_node_revision(&self, canonical: &str) -> Result<Option<(String, i64)>> {
        let redacted = redaction_json(self)?;
        let db = self.read_connection()?;
        let sql = format!(
            "SELECT n.id, n.current_rev
             FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
             WHERE t.lifecycle = 'active' AND n.canonical_key = ?1 AND {}",
            node_visible_clause(2)
        );
        Ok(db
            .query_row(&sql, params![canonical, redacted], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
            })
            .optional()?)
    }

    /// MP-R1-WP05A Part B: conversation locators for one staged draft package so
    /// the desktop owner review screen can show human chat titles instead of raw
    /// source IDs. Takes only a generation id (never arbitrary source ids):
    /// unknown, malformed, non-staged, redacted and non-conversation entries
    /// never resolve. Bounded by `MAX_PACKAGE_SOURCES`.
    pub fn staged_package_conversations(
        &self,
        generation_id: &str,
    ) -> Result<Vec<StagedPackageConversation>> {
        if valid_id(generation_id).is_err() {
            return Ok(Vec::new());
        }
        let is_staged = || -> Result<bool> {
            let db = self.read_connection()?;
            let status: Option<String> = db
                .query_row(
                    "SELECT status FROM curation_generations WHERE id = ?1",
                    [generation_id],
                    |r| r.get(0),
                )
                .optional()?;
            Ok(status.as_deref() == Some("staged"))
        };
        if !is_staged()? {
            return Ok(Vec::new());
        }
        let refs: Vec<String> = {
            let db = self.read_connection()?;
            let mut stmt = db.prepare(
                "SELECT member_id FROM topic_memberships
                 WHERE staged_generation_id = ?1 AND member_kind = 'source'
                 ORDER BY recorded_at_ms, id
                 LIMIT ?2",
            )?;
            let rows = stmt
                .query_map(
                    params![generation_id, crate::MAX_PACKAGE_SOURCES as i64],
                    |r| r.get::<_, String>(0),
                )?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            rows
        };
        let mut out = Vec::with_capacity(refs.len());
        for source_id in refs {
            let record = match self.source(&source_id) {
                Ok(Some(record)) => record,
                Ok(None) | Err(StateError::InvalidValue) => continue,
                Err(error) => return Err(error),
            };
            if record.source_kind != "conversation" || record.key_type != "external" {
                continue;
            }
            out.push(StagedPackageConversation {
                source_id: record.id,
                provider: record.provider,
                source_namespace: record.source_namespace,
                conversation_id: record.source_key,
            });
        }
        if !is_staged()? {
            return Ok(Vec::new());
        }
        Ok(out)
    }

    /// Staged generations waiting for the owner, newest first.
    pub fn staged_generation_reviews(&self, limit: usize) -> Result<Vec<StagedGenerationSummary>> {
        if !(1..=REVIEW_MAX_GENERATIONS).contains(&limit) {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let mut stmt = db.prepare(
            "SELECT g.id, t.slug, t.name, g.asserted_by, g.created_at_ms,
                    (SELECT COUNT(*) FROM curated_op_log o WHERE o.generation_id = g.id),
                    CASE WHEN g.asserted_by = 'model' THEN c.display_name ELSE NULL END,
                    (t.lifecycle = 'staged')
             FROM curation_generations g
             JOIN topics t ON t.id = g.topic_id
             LEFT JOIN clients c ON c.id = g.staged_by_client_id
             WHERE g.status = 'staged'
               AND (
                 g.staged_by_client_id IS NOT NULL
                 OR t.lifecycle = 'staged'
                 OR EXISTS(SELECT 1 FROM topic_memberships tm WHERE tm.staged_generation_id = g.id)
                 OR EXISTS(SELECT 1 FROM curated_op_log o WHERE o.generation_id = g.id)
               )
             ORDER BY g.created_at_ms DESC, g.id
             LIMIT ?1",
        )?;
        let rows = stmt
            .query_map([limit as i64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, Option<String>>(6)?,
                    r.get::<_, i64>(7)? != 0,
                ))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        rows.into_iter()
            .map(
                |(id, slug, name, by, created, count, display_name, topic_is_new)| {
                    Ok(StagedGenerationSummary {
                        generation_id: id,
                        topic_slug: slug,
                        topic_name: name,
                        asserted_by: AssertionSource::parse(&by)?,
                        created_at_ms: created,
                        item_count: count as usize,
                        staged_by_display_name: display_name,
                        topic_is_new,
                    })
                },
            )
            .collect()
    }

    /// Review-by-exception summary of one staged generation. Streams the op
    /// log row by row and keeps only counters, at most
    /// [`REVIEW_MAX_EXCEPTIONS`] exception rows and a [`REVIEW_SAMPLE_SIZE`]
    /// sample, so memory is bounded regardless of how large the run was.
    pub fn review_staged_generation(&self, generation_id: &str) -> Result<StagedGenerationReview> {
        valid_id(generation_id)?;
        let redacted = redaction_json(self)?;
        let db = self.read_connection()?;
        let header = db
            .query_row(
                "SELECT t.slug, t.name, g.profile, g.asserted_by, g.model_id, g.created_at_ms,
                        g.status,
                        CASE WHEN g.asserted_by = 'model' THEN c.display_name ELSE NULL END,
                        (t.lifecycle = 'staged')
                 FROM curation_generations g
                 JOIN topics t ON t.id = g.topic_id
                 LEFT JOIN clients c ON c.id = g.staged_by_client_id
                 WHERE g.id = ?1",
                [generation_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, Option<String>>(4)?,
                        r.get::<_, i64>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, Option<String>>(7)?,
                        r.get::<_, i64>(8)? != 0,
                    ))
                },
            )
            .optional()?
            .ok_or(StateError::InvalidValue)?;
        let (
            topic_slug,
            topic_name,
            profile,
            asserted_by,
            model_id,
            created_at_ms,
            status,
            staged_by_display_name,
            topic_is_new,
        ) = header;
        if GenerationStatus::parse(&status)? != GenerationStatus::Staged {
            return Err(StateError::InvalidValue);
        }

        let mut pkg_stmt = db.prepare(
            "SELECT member_id, status FROM topic_memberships
             WHERE staged_generation_id = ?1 AND member_kind = 'source'
             ORDER BY recorded_at_ms, id",
        )?;
        let raw_pkg_members = pkg_stmt
            .query_map([generation_id], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        drop(pkg_stmt);
        let is_package = topic_is_new || !raw_pkg_members.is_empty();
        let mut package_members = Vec::with_capacity(raw_pkg_members.len());
        for (source_id, mem_status) in raw_pkg_members {
            if source_is_redacted(&db, &source_id)? {
                continue;
            }
            package_members.push(StagedPackageMember {
                source_id,
                removed: mem_status == "discarded",
            });
        }
        let gen_row = fetch_generation(&db, generation_id)?.ok_or(StateError::Corrupt)?;
        let withheld_causes = withheld_op_causes(&db, &gen_row, is_package)?;

        // Keys touched more than once, or created inside this generation, cannot
        // be judged against the accepted store alone (a later op builds on an
        // earlier one), so they are not flagged as conflicts here. Publishing
        // still enforces revision checks.
        let multi: HashSet<String> = {
            let mut stmt = db.prepare(
                "SELECT target_key FROM curated_op_log WHERE generation_id = ?1
                 AND op IN ('upsert','patch','supersede','retire')
                 GROUP BY target_key HAVING COUNT(*) > 1",
            )?;
            let rows = stmt
                .query_map([generation_id], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<HashSet<_>, _>>()?;
            rows
        };
        let created_here: HashSet<String> = {
            let mut stmt = db.prepare(
                "SELECT DISTINCT target_key FROM curated_op_log
                 WHERE generation_id = ?1 AND op IN ('upsert','supersede')",
            )?;
            let rows = stmt
                .query_map([generation_id], |r| r.get::<_, String>(0))?
                .collect::<std::result::Result<HashSet<_>, _>>()?;
            rows
        };

        let mut current_rev_stmt =
            db.prepare("SELECT current_rev FROM curated_nodes WHERE canonical_key = ?1")?;
        let mut ev_count_stmt = db.prepare(
            "SELECT COUNT(*) FROM curated_op_evidence_spans
             WHERE generation_id = ?1 AND shard_id = ?2 AND seq = ?3",
        )?;
        let mut stmt = db.prepare(
            "SELECT o.shard_id, o.seq, o.op, o.target_key, o.to_key, o.base_rev, o.payload_json,
                    EXISTS(SELECT 1 FROM curated_op_evidence_spans e
                           WHERE e.generation_id = o.generation_id AND e.shard_id = o.shard_id
                             AND e.seq = o.seq
                             AND e.source_ref IN (SELECT value FROM json_each(?2)))
             FROM curated_op_log o WHERE o.generation_id = ?1
             ORDER BY (o.shard_id = 'reconcile'), o.shard_id, o.seq",
        )?;
        let mut rows = stmt.query(params![generation_id, redacted])?;

        let mut counts = ReviewCounts::default();
        let mut total = 0usize;
        let mut conflict_count = 0usize;
        let mut exception_total = 0usize;
        let mut withheld = 0usize;
        let mut held_back = 0usize;
        let mut exceptions: Vec<ReviewItem> = Vec::new();
        // (score, shard, seq) of the lowest-scoring non-exception ops.
        let mut sample_picks: Vec<(u64, String, i64)> = Vec::new();

        while let Some(row) = rows.next()? {
            let shard: String = row.get(0)?;
            let seq: i64 = row.get(1)?;
            let op: String = row.get(2)?;
            let target_key: String = row.get(3)?;
            let to_key: Option<String> = row.get(4)?;
            let base_rev: i64 = row.get(5)?;
            let payload: String = row.get(6)?;
            let cites_redacted: bool = row.get::<_, i64>(7)? != 0;
            let cause = withheld_causes.get(&(shard.clone(), seq));
            total += 1;
            if cites_redacted || cause.is_some() {
                if !cites_redacted && cause == Some(&WithheldCause::HiddenRecord) {
                    held_back += 1;
                }
                // Never describe, count or sample what leans on a forgotten
                // or removed package source.
                withheld += 1;
                continue;
            }

            let change = match op.as_str() {
                "upsert" => ReviewChange::New, // refined below
                "patch" => ReviewChange::Changed,
                "supersede" => ReviewChange::Replaced,
                "retire" => ReviewChange::Removed,
                "link" => ReviewChange::Linked,
                "unlink" => ReviewChange::Unlinked,
                _ => return Err(StateError::Corrupt),
            };
            let is_node_op = !matches!(op.as_str(), "link" | "unlink");
            let current: Option<i64> = if is_node_op {
                current_rev_stmt
                    .query_row([&target_key], |r| r.get(0))
                    .optional()?
            } else {
                None
            };
            let mut change = change;
            let mut reasons: Vec<ReviewReason> = Vec::new();
            if is_node_op && !multi.contains(&target_key) {
                let conflict = match (op.as_str(), current) {
                    ("upsert", None) => base_rev != 0,
                    ("upsert", Some(rev)) => base_rev != rev,
                    ("supersede", None) => base_rev != 0,
                    ("supersede", Some(rev)) => base_rev != rev,
                    (_, None) => !created_here.contains(&target_key),
                    (_, Some(rev)) => base_rev != rev,
                };
                if conflict {
                    reasons.push(ReviewReason::Conflict);
                }
            }
            if op == "upsert" && current.is_some() {
                change = ReviewChange::Changed;
            }
            if matches!(
                change,
                ReviewChange::Replaced | ReviewChange::Removed | ReviewChange::Unlinked
            ) {
                reasons.push(ReviewReason::Risky);
            }
            let value: serde_json::Value =
                serde_json::from_str(&payload).map_err(|_| StateError::Corrupt)?;
            let confidence = value.get("confidence").and_then(serde_json::Value::as_f64);
            if confidence.is_some_and(|c| c < REVIEW_LOW_CONFIDENCE) {
                reasons.push(ReviewReason::LowConfidence);
            }

            match change {
                ReviewChange::New => counts.new += 1,
                ReviewChange::Changed => counts.changed += 1,
                ReviewChange::Replaced => counts.replaced += 1,
                ReviewChange::Removed => counts.removed += 1,
                ReviewChange::Linked => counts.linked += 1,
                ReviewChange::Unlinked => counts.unlinked += 1,
            }
            if reasons.contains(&ReviewReason::Conflict) {
                conflict_count += 1;
            }

            if !reasons.is_empty() {
                exception_total += 1;
                if exceptions.len() < REVIEW_MAX_EXCEPTIONS {
                    let evidence_count: i64 = ev_count_stmt
                        .query_row(params![generation_id, shard, seq], |r| r.get(0))?;
                    exceptions.push(build_item(
                        &db,
                        &redacted,
                        generation_id,
                        &shard,
                        seq,
                        change,
                        &target_key,
                        to_key.as_deref(),
                        &value,
                        evidence_count as usize,
                        reasons,
                    )?);
                }
            } else {
                let digest = Sha256::digest(format!("{generation_id}:{shard}:{seq}").as_bytes());
                let mut score_bytes = [0u8; 8];
                score_bytes.copy_from_slice(&digest[..8]);
                let score = u64::from_be_bytes(score_bytes);
                sample_picks.push((score, shard, seq));
                sample_picks.sort();
                sample_picks.truncate(REVIEW_SAMPLE_SIZE);
            }
        }
        drop(rows);
        drop(stmt);

        let mut sample = Vec::new();
        for (_, shard, seq) in &sample_picks {
            let (op, target_key, to_key, payload): (String, String, Option<String>, String) = db
                .query_row(
                    "SELECT op, target_key, to_key, payload_json FROM curated_op_log
                     WHERE generation_id = ?1 AND shard_id = ?2 AND seq = ?3",
                    params![generation_id, shard, seq],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )?;
            let value: serde_json::Value =
                serde_json::from_str(&payload).map_err(|_| StateError::Corrupt)?;
            let evidence_count: i64 =
                ev_count_stmt.query_row(params![generation_id, shard, seq], |r| r.get(0))?;
            let exists: bool = db
                .query_row(
                    "SELECT 1 FROM curated_nodes WHERE canonical_key = ?1",
                    [&target_key],
                    |_| Ok(true),
                )
                .optional()?
                .unwrap_or(false);
            let change = match op.as_str() {
                "upsert" if exists => ReviewChange::Changed,
                "upsert" => ReviewChange::New,
                "patch" => ReviewChange::Changed,
                "link" => ReviewChange::Linked,
                _ => return Err(StateError::Corrupt),
            };
            sample.push(build_item(
                &db,
                &redacted,
                generation_id,
                shard,
                *seq,
                change,
                &target_key,
                to_key.as_deref(),
                &value,
                evidence_count as usize,
                Vec::new(),
            )?);
        }

        Ok(StagedGenerationReview {
            generation_id: generation_id.to_owned(),
            topic_slug,
            topic_name,
            profile: CurationProfile::parse(&profile).map_err(|_| StateError::Corrupt)?,
            asserted_by: AssertionSource::parse(&asserted_by)?,
            model_id,
            created_at_ms,
            total,
            counts,
            conflict_count,
            exception_total,
            withheld,
            held_back,
            exceptions_truncated: exception_total > exceptions.len(),
            exceptions,
            sample,
            can_publish: if is_package {
                conflict_count == 0
            } else {
                total > withheld && conflict_count == 0 && withheld == held_back
            },
            staged_by_display_name,
            topic_is_new,
            is_package,
            package_members,
        })
    }
}

fn any_visible_node(db: &Connection, redacted: &str) -> Result<bool> {
    let sql = format!(
        "SELECT EXISTS(
           SELECT 1 FROM curated_nodes n JOIN topics t ON t.id = n.topic_id
           WHERE t.lifecycle = 'active' AND n.status IN ('active','superseded') AND {}
         )",
        node_visible_clause(1)
    );
    Ok(db.query_row(&sql, [redacted], |r| r.get::<_, i64>(0))? != 0)
}

/// Best human title for a CNF key: this generation's own record first, then the
/// accepted node, then the last key segment with dashes turned into spaces.
fn title_for_key(
    db: &Connection,
    redacted: &str,
    generation_id: &str,
    key: &str,
) -> Result<String> {
    let staged: Option<String> = db
        .query_row(
            "SELECT o.payload_json FROM curated_op_log o
             WHERE o.generation_id = ?1 AND o.target_key = ?2 AND o.op IN ('upsert','supersede')
               AND NOT EXISTS(SELECT 1 FROM curated_op_evidence_spans e
                              WHERE e.generation_id = o.generation_id AND e.shard_id = o.shard_id
                                AND e.seq = o.seq
                                AND e.source_ref IN (SELECT value FROM json_each(?3)))
             ORDER BY o.seq LIMIT 1",
            params![generation_id, key, redacted],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(json) = staged {
        let value: serde_json::Value =
            serde_json::from_str(&json).map_err(|_| StateError::Corrupt)?;
        if let Some(title) = value.get("title").and_then(serde_json::Value::as_str) {
            return Ok(title.to_owned());
        }
    }
    let accepted_sql = format!(
        "SELECT n.title FROM curated_nodes n WHERE n.canonical_key = ?1 AND {}",
        node_visible_clause(2)
    );
    let accepted: Option<String> = db
        .query_row(&accepted_sql, params![key, redacted], |r| r.get(0))
        .optional()?;
    if let Some(title) = accepted {
        return Ok(title);
    }
    Ok(key.rsplit('/').next().unwrap_or(key).replace('-', " "))
}

#[allow(clippy::too_many_arguments)]
fn build_item(
    db: &Connection,
    redacted: &str,
    generation_id: &str,
    shard: &str,
    seq: i64,
    change: ReviewChange,
    target_key: &str,
    to_key: Option<&str>,
    value: &serde_json::Value,
    evidence_count: usize,
    reasons: Vec<ReviewReason>,
) -> Result<ReviewItem> {
    let is_link = matches!(change, ReviewChange::Linked | ReviewChange::Unlinked);
    let title = match value.get("title").and_then(serde_json::Value::as_str) {
        Some(title) if !is_link => title.to_owned(),
        _ => title_for_key(db, redacted, generation_id, target_key)?,
    };
    let kind = value
        .get("kind")
        .and_then(serde_json::Value::as_str)
        .map(CuratedNodeKind::parse)
        .transpose()
        .map_err(|_| StateError::Corrupt)?;
    let rel = value
        .get("rel")
        .and_then(serde_json::Value::as_str)
        .map(CuratedEdgeRel::parse)
        .transpose()
        .map_err(|_| StateError::Corrupt)?;
    let other_title = match (is_link, to_key) {
        (true, Some(to)) => Some(title_for_key(db, redacted, generation_id, to)?),
        _ => None,
    };
    Ok(ReviewItem {
        item_ref: format!("{shard}:{seq}"),
        change,
        kind,
        title,
        summary: value
            .get("summary")
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned),
        rel,
        other_title,
        evidence_count,
        confidence: value.get("confidence").and_then(serde_json::Value::as_f64),
        reasons,
    })
}
