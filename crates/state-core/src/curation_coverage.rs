//! Read-only topic coverage counts, compact topic indexes, and published
//! snapshot helpers for curation planning and ingestion.

use crate::curated::{
    fetch_generation, load_edge_evidence, load_node_aliases, load_node_all_evidence,
    load_node_rev_evidence, AttrValue, CuratedEdgeRel, CuratedEdgeStatus, CuratedNodeKind,
    CuratedNodeStatus, GenerationStatus, HiddenCuratedRecords,
};
use crate::source_redaction::source_is_redacted;
use crate::topics::{
    fetch_topic_any_lifecycle, resolve_topic_by_id_or_slug, AssertionSource, Topic, TopicLifecycle,
    TopicMemberRole,
};
use crate::{valid_id, Result, SourceScope, StateError, StateStore};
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
        scope: SourceScope<'_>,
    ) -> Result<Vec<TopicSourceMember>> {
        Ok(self.topic_coverage_scoped(topic_id_or_slug, scope)?.members)
    }

    /// Returns topic-level curation coverage counts and source member states.
    pub fn topic_coverage(&self, topic_id_or_slug: &str) -> Result<TopicCoverageSummary> {
        self.topic_coverage_scoped(topic_id_or_slug, SourceScope::All)
    }

    /// Scoped variant of [`StateStore::topic_coverage`] enforcing client read grants.
    pub fn topic_coverage_scoped(
        &self,
        topic_id_or_slug: &str,
        scope: SourceScope<'_>,
    ) -> Result<TopicCoverageSummary> {
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, topic_id_or_slug)?.ok_or(StateError::InvalidValue)?;
        let (counts, members, _) = inspect_topic_coverage(&db, &topic, scope, None)?;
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

    /// Package-scoped topic coverage for the client that staged `generation_id`:
    /// candidates are the topic's active memberships plus ONLY this package's
    /// staged memberships, never another package's (Amendment A §4.2, P10).
    pub fn topic_coverage_for_package(
        &self,
        client_id: &str,
        generation_id: &str,
        scope: SourceScope<'_>,
    ) -> Result<TopicCoverageSummary> {
        valid_id(client_id)?;
        valid_id(generation_id)?;
        let db = self.read_connection()?;
        let (topic, _) = load_client_staged_package_topic(&db, client_id, generation_id)?;
        let (counts, members, _) = inspect_topic_coverage(&db, &topic, scope, Some(generation_id))?;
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
        scope: SourceScope<'_>,
    ) -> Result<TopicIndexResponse> {
        if request.limit == 0 || request.limit > MAX_TOPIC_INDEX_LIMIT {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, &request.topic)?.ok_or(StateError::InvalidValue)?;
        let (coverage, _, visible_nodes) = inspect_topic_coverage(&db, &topic, scope, None)?;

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
    /// Records the read surfaces hide are absent, as if they never existed.
    pub fn published_topic_curation_snapshot(
        &self,
        topic_id_or_slug: &str,
    ) -> Result<PublishedTopicSnapshot> {
        self.published_topic_curation_snapshot_scoped(topic_id_or_slug, SourceScope::All)
    }

    /// Same, for a caller that may only see notes and links whose every cited
    /// source is in `scope`. Topic membership itself is not narrowed.
    pub fn published_topic_curation_snapshot_scoped(
        &self,
        topic_id_or_slug: &str,
        scope: SourceScope<'_>,
    ) -> Result<PublishedTopicSnapshot> {
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, topic_id_or_slug)?.ok_or(StateError::InvalidValue)?;
        let active_source_ids =
            load_active_visible_topic_sources(&db, &topic.id, SourceScope::All)?
                .into_iter()
                .map(|(source_id, _, _)| source_id)
                .collect::<BTreeSet<String>>();
        build_topic_snapshot(&db, topic, active_source_ids, scope)
    }

    /// Loads the authoritative snapshot for one client run: for a `topic_propose`
    /// package run, resolves the package's topic (even while staged) and
    /// includes this package's staged source memberships alongside active ones.
    /// Notes and links are limited to `scope`, like the published snapshot.
    pub fn curation_snapshot_for_run(
        &self,
        client_id: &str,
        run_id: &str,
        scope: SourceScope<'_>,
    ) -> Result<PublishedTopicSnapshot> {
        valid_id(client_id)?;
        valid_id(run_id)?;
        let run = self
            .load_curation_run(client_id, run_id)?
            .ok_or(StateError::InvalidValue)?;
        let Some(pkg_gen_id) = run.package_generation_id else {
            return self.published_topic_curation_snapshot_scoped(&run.topic_id, scope);
        };
        let db = self.read_connection()?;
        let (topic, _) = load_client_staged_package_topic(&db, client_id, &pkg_gen_id)?;
        let active_source_ids =
            load_package_visible_topic_sources(&db, &topic.id, &pkg_gen_id, SourceScope::All)?
                .into_iter()
                .map(|(source_id, _, _)| source_id)
                .collect::<BTreeSet<String>>();
        build_topic_snapshot(&db, topic, active_source_ids, scope)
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

fn load_client_staged_package_topic(
    db: &Connection,
    client_id: &str,
    generation_id: &str,
) -> Result<(Topic, crate::curated::CurationGeneration)> {
    let generation = fetch_generation(db, generation_id)?.ok_or(StateError::InvalidValue)?;
    if generation.status != GenerationStatus::Staged
        || generation.staged_by_client_id.as_deref() != Some(client_id)
    {
        return Err(StateError::InvalidValue);
    }
    let topic_row =
        fetch_topic_any_lifecycle(db, &generation.topic_id)?.ok_or(StateError::InvalidValue)?;
    match topic_row.lifecycle {
        TopicLifecycle::Active => {}
        TopicLifecycle::Staged
            if topic_row.proposed_by_generation_id.as_deref() == Some(generation_id) => {}
        TopicLifecycle::Staged | TopicLifecycle::Discarded => return Err(StateError::InvalidValue),
    }
    Ok((topic_row.topic, generation))
}

/// The snapshot answers submissions, so it follows the read rule: a note or
/// link that a reader could not see is left out, never described by a
/// conflict, a merge or a rejection.
fn build_topic_snapshot(
    db: &Connection,
    topic: Topic,
    active_source_ids: BTreeSet<String>,
    scope: SourceScope<'_>,
) -> Result<PublishedTopicSnapshot> {
    let rows = load_topic_node_rows(db, &topic.id)?;
    let mut nodes_by_key = BTreeMap::new();
    for row in rows {
        if !sources_visible(db, &row.all_sources, scope)? {
            continue;
        }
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
    let mut other_topic_keys = stmt
        .query_map([&topic.id], |r| r.get::<_, String>(0))?
        .collect::<std::result::Result<BTreeSet<String>, _>>()?;
    drop(stmt);
    let hidden = HiddenCuratedRecords::load(db, &topic.id)?;
    other_topic_keys.retain(|key| !hidden.has_key(key));

    let mut edge_stmt = db.prepare(
        "SELECT f.canonical_key, e.rel, t.canonical_key, e.id
         FROM curated_edges e
         JOIN curated_nodes f ON f.id = e.from_node_id
         JOIN curated_nodes t ON t.id = e.to_node_id
         WHERE (e.topic_id = ?1 OR f.topic_id = ?1 OR t.topic_id = ?1)
           AND e.status = 'active'",
    )?;
    let edges = edge_stmt
        .query_map([&topic.id], |r| {
            let from_key = r.get::<_, String>(0)?;
            let rel = CuratedEdgeRel::parse(&r.get::<_, String>(1)?)
                .map_err(|_| rusqlite::Error::InvalidQuery)?;
            let to_key = r.get::<_, String>(2)?;
            Ok(((from_key, rel, to_key), r.get::<_, String>(3)?))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(edge_stmt);
    let known = |key: &String| nodes_by_key.contains_key(key) || other_topic_keys.contains(key);
    let mut active_edges = BTreeSet::new();
    for (edge, edge_id) in edges {
        if !known(&edge.0) || !known(&edge.2) {
            continue;
        }
        let sources: Vec<String> = load_edge_evidence(db, &edge_id)?
            .into_iter()
            .map(|span| span.src)
            .collect();
        if sources_visible(db, &sources, scope)? {
            active_edges.insert(edge);
        }
    }

    Ok(PublishedTopicSnapshot {
        topic,
        active_source_ids,
        nodes_by_key,
        other_topic_keys,
        active_edges,
    })
}

/// The one visibility rule for a record: every source it cites is in scope and
/// none was forgotten.
fn sources_visible(db: &Connection, sources: &[String], scope: SourceScope<'_>) -> Result<bool> {
    for source in sources {
        if !scope.permits(source) || source_is_redacted(db, source)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn load_active_visible_topic_sources(
    db: &Connection,
    topic_id: &str,
    scope: SourceScope<'_>,
) -> Result<Vec<(String, TopicMemberRole, i64)>> {
    let mut stmt = db.prepare(
        "SELECT tm.source_ref, tm.role, tm.valid_from_ms
         FROM topic_memberships tm
         JOIN topics t ON t.id = tm.topic_id
         WHERE tm.topic_id = ?1
           AND t.lifecycle = 'active'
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
    filter_visible_topic_sources(db, rows, scope)
}

fn load_package_visible_topic_sources(
    db: &Connection,
    topic_id: &str,
    generation_id: &str,
    scope: SourceScope<'_>,
) -> Result<Vec<(String, TopicMemberRole, i64)>> {
    let mut stmt = db.prepare(
        "SELECT tm.source_ref, tm.role, tm.valid_from_ms
         FROM topic_memberships tm
         JOIN topics t ON t.id = tm.topic_id
         WHERE tm.topic_id = ?1
           AND tm.member_kind = 'source'
           AND tm.source_ref IS NOT NULL
           AND (
             (t.lifecycle = 'active' AND tm.status = 'active')
             OR (tm.staged_generation_id = ?2 AND tm.status = 'staged')
           )
         ORDER BY tm.source_ref, (tm.status = 'active') DESC",
    )?;
    let rows = stmt
        .query_map(params![topic_id, generation_id], |r| {
            let source_id = r.get::<_, String>(0)?;
            let role_raw = r.get::<_, String>(1)?;
            let valid_from_ms = r.get::<_, i64>(2)?;
            Ok((source_id, role_raw, valid_from_ms))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut deduped = Vec::with_capacity(rows.len());
    let mut seen = HashSet::new();
    for row in rows {
        if seen.insert(row.0.clone()) {
            deduped.push(row);
        }
    }
    filter_visible_topic_sources(db, deduped, scope)
}

fn filter_visible_topic_sources(
    db: &Connection,
    rows: Vec<(String, String, i64)>,
    scope: SourceScope<'_>,
) -> Result<Vec<(String, TopicMemberRole, i64)>> {
    let mut out = Vec::with_capacity(rows.len());
    for (source_id, role_raw, valid_from_ms) in rows {
        if !scope.permits(&source_id) {
            continue;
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
    scope: SourceScope<'_>,
    package_generation_id: Option<&str>,
) -> Result<(TopicCoverageCounts, Vec<TopicSourceMember>, Vec<NodeRow>)> {
    let raw_members = match package_generation_id {
        Some(gen_id) => load_package_visible_topic_sources(db, &topic.id, gen_id, scope)?,
        None => load_active_visible_topic_sources(db, &topic.id, scope)?,
    };
    let node_rows = load_topic_node_rows(db, &topic.id)?;

    let mut visible_nodes = Vec::with_capacity(node_rows.len());
    let mut visible_node_ids = HashSet::new();
    let mut covered_sources_set = BTreeSet::new();
    let mut published_active_nodes = 0usize;

    for node in node_rows {
        // A note citing any chat outside the scope stays hidden whole.
        if !sources_visible(db, &node.all_sources, scope)? {
            continue;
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
            if !scope.permits(&span.src) {
                edge_visible = false;
                break;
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

// ---------------------------------------------------------------------------
// MP-R1-WP09: curated-layer read model for the cloud tier.
//
// These reads expose only the accepted (published) curated layer: topics,
// curated nodes, curated edges and the evidence spans those records cite,
// including the short quote the curator stored with each span. They never
// read raw archive or index bytes. Visibility is exactly the `topic_index`
// rule: a node or edge is hidden when any source it cites is redacted, and,
// under a client read scope, unless every cited source is granted. A topic
// with no visible node is not listed, so an ungranted topic is
// indistinguishable from an unknown one.
// ---------------------------------------------------------------------------

pub const DEFAULT_CURATED_TOPICS_LIMIT: usize = 100;
pub const MAX_CURATED_TOPICS_LIMIT: usize = 200;
pub const DEFAULT_CURATED_EDGES_LIMIT: usize = 200;
pub const MAX_CURATED_EDGES_LIMIT: usize = 500;
/// Upper bound on evidence spans returned for one node.
pub const MAX_CURATED_NODE_EVIDENCE: usize = 32;
/// Upper bound on edges returned with one node.
pub const MAX_CURATED_NODE_EDGES: usize = 64;

fn default_curated_topics_limit() -> usize {
    DEFAULT_CURATED_TOPICS_LIMIT
}
fn default_curated_edges_limit() -> usize {
    DEFAULT_CURATED_EDGES_LIMIT
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CuratedTopicsRequest {
    #[serde(default = "default_curated_topics_limit")]
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CuratedTopicEntry {
    pub topic_id: String,
    pub topic_slug: String,
    pub topic_title: String,
    pub active_nodes: usize,
    pub active_edges: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct CuratedTopicsResponse {
    pub topics: Vec<CuratedTopicEntry>,
    pub truncated: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CuratedNodeReadRequest {
    pub topic: String,
    /// Canonical key or alias of a node in `topic`.
    pub key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedEvidenceExcerpt {
    pub source_id: String,
    pub message_index: i64,
    pub span: [i64; 2],
    pub span_sha256: String,
    /// The short quote the curator stored with the span, if any.
    pub excerpt: Option<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedNodeLink {
    pub direction: String,
    pub rel: CuratedEdgeRel,
    pub other_key: String,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedNodeView {
    pub node_id: String,
    pub canonical_key: String,
    pub kind: CuratedNodeKind,
    pub title: String,
    pub summary: String,
    pub body: Option<String>,
    pub attrs: BTreeMap<String, AttrValue>,
    pub aliases: Vec<String>,
    pub status: CuratedNodeStatus,
    pub rev: i64,
    pub asserted_by: AssertionSource,
    pub model_id: Option<String>,
    pub confidence: Option<f64>,
    pub source_ids: Vec<String>,
    pub links: Vec<CuratedNodeLink>,
    pub evidence: Vec<CuratedEvidenceExcerpt>,
    pub evidence_truncated: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedNodeReadResponse {
    pub topic_id: String,
    pub topic_slug: String,
    pub topic_title: String,
    /// Exactly one node; an array so the MP-SEC-11 envelope reads provenance.
    pub nodes: Vec<CuratedNodeView>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct CuratedEdgesRequest {
    pub topic: String,
    #[serde(default)]
    pub offset: usize,
    #[serde(default = "default_curated_edges_limit")]
    pub limit: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedEdgeView {
    pub edge_id: String,
    pub from_key: String,
    pub rel: CuratedEdgeRel,
    pub to_key: String,
    pub asserted_by: AssertionSource,
    pub confidence: Option<f64>,
    pub source_ids: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CuratedEdgesResponse {
    pub topic_id: String,
    pub topic_slug: String,
    pub topic_title: String,
    pub total_edges: usize,
    pub next_offset: Option<usize>,
    pub edges: Vec<CuratedEdgeView>,
}

/// A visible active edge between two visible nodes, with the sources it cites.
struct VisibleEdge {
    id: String,
    from_id: String,
    rel: CuratedEdgeRel,
    to_id: String,
    asserted_by: AssertionSource,
    confidence: Option<f64>,
    sources: Vec<String>,
}

fn visible_topic_edges(
    db: &Connection,
    topic_id: &str,
    visible_node_ids: &HashSet<String>,
    scope: SourceScope<'_>,
) -> Result<Vec<VisibleEdge>> {
    let mut stmt = db.prepare(
        "SELECT id, from_node_id, rel, to_node_id, asserted_by, confidence
         FROM curated_edges
         WHERE topic_id = ?1 AND status = 'active'
         ORDER BY id",
    )?;
    let rows = stmt
        .query_map(params![topic_id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, Option<f64>>(5)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    drop(stmt);
    let mut out = Vec::new();
    for (id, from_id, rel, to_id, asserted_by, confidence) in rows {
        if !visible_node_ids.contains(&from_id) || !visible_node_ids.contains(&to_id) {
            continue;
        }
        let evidence = load_edge_evidence(db, &id)?;
        if evidence.is_empty() {
            continue;
        }
        let mut visible = true;
        for span in &evidence {
            if source_is_redacted(db, &span.src)? || !scope.permits(&span.src) {
                visible = false;
                break;
            }
        }
        if !visible {
            continue;
        }
        let mut sources: Vec<String> = evidence.into_iter().map(|span| span.src).collect();
        sources.sort();
        sources.dedup();
        out.push(VisibleEdge {
            id,
            from_id,
            rel: CuratedEdgeRel::parse(&rel)?,
            to_id,
            asserted_by: AssertionSource::parse(&asserted_by)?,
            confidence,
            sources,
        });
    }
    Ok(out)
}

impl StateStore {
    /// Topics that hold at least one visible published node for the scope.
    pub fn curated_topics(
        &self,
        request: &CuratedTopicsRequest,
        scope: SourceScope<'_>,
    ) -> Result<CuratedTopicsResponse> {
        if request.limit == 0 || request.limit > MAX_CURATED_TOPICS_LIMIT {
            return Err(StateError::InvalidValue);
        }
        let topics = self.list_topics(None, false, crate::topics::MAX_TOPICS_PAGE)?;
        let page_full = topics.len() == crate::topics::MAX_TOPICS_PAGE;
        let db = self.read_connection()?;
        let mut out = Vec::new();
        let mut truncated = page_full;
        for topic in topics {
            let (_, _, nodes) = inspect_topic_coverage(&db, &topic, scope, None)?;
            let active_ids: HashSet<String> = nodes
                .iter()
                .filter(|node| node.status == CuratedNodeStatus::Active)
                .map(|node| node.id.clone())
                .collect();
            let active = active_ids.len();
            if active == 0 {
                continue;
            }
            if out.len() == request.limit {
                truncated = true;
                break;
            }
            // The same edges `curated_edges` lists: both ends Active.
            let active_edges = visible_topic_edges(&db, &topic.id, &active_ids, scope)?.len();
            out.push(CuratedTopicEntry {
                topic_id: topic.id,
                topic_slug: topic.slug,
                topic_title: topic.name,
                active_nodes: active,
                active_edges,
            });
        }
        Ok(CuratedTopicsResponse {
            topics: out,
            truncated,
        })
    }

    /// One visible published node with its visible links and cited evidence.
    /// Only `Active` nodes are read ("what is true now", MP-ADR-018
    /// Amendment 1 layer 1), matching `curated_topics`: an unknown, hidden,
    /// superseded, retired or ungranted node fails with `InvalidValue`, so the
    /// reply never reveals that it exists. Links to superseded nodes are not
    /// listed either.
    pub fn curated_node_read(
        &self,
        request: &CuratedNodeReadRequest,
        scope: SourceScope<'_>,
    ) -> Result<CuratedNodeReadResponse> {
        if request.key.is_empty() || request.key.len() > 512 {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, &request.topic)?.ok_or(StateError::InvalidValue)?;
        let (_, _, nodes) = inspect_topic_coverage(&db, &topic, scope, None)?;
        let visible_ids: HashSet<String> = nodes
            .iter()
            .filter(|node| node.status == CuratedNodeStatus::Active)
            .map(|node| node.id.clone())
            .collect();
        let key_by_id: BTreeMap<&str, &str> = nodes
            .iter()
            .map(|node| (node.id.as_str(), node.canonical_key.as_str()))
            .collect();
        let node = nodes
            .iter()
            .filter(|node| node.status == CuratedNodeStatus::Active)
            .find(|node| {
                node.canonical_key == request.key || node.aliases.iter().any(|a| a == &request.key)
            })
            .ok_or(StateError::InvalidValue)?;

        let mut links = Vec::new();
        for edge in visible_topic_edges(&db, &topic.id, &visible_ids, scope)? {
            let (direction, other) = if edge.from_id == node.id {
                ("outgoing", &edge.to_id)
            } else if edge.to_id == node.id {
                ("incoming", &edge.from_id)
            } else {
                continue;
            };
            let Some(other_key) = key_by_id.get(other.as_str()) else {
                continue;
            };
            links.push(CuratedNodeLink {
                direction: direction.to_owned(),
                rel: edge.rel,
                other_key: (*other_key).to_owned(),
            });
            if links.len() == MAX_CURATED_NODE_EDGES {
                break;
            }
        }

        let spans = load_node_rev_evidence(&db, &node.id, node.current_rev)?;
        let evidence_truncated = spans.len() > MAX_CURATED_NODE_EVIDENCE;
        let evidence = spans
            .into_iter()
            .take(MAX_CURATED_NODE_EVIDENCE)
            .map(|span| CuratedEvidenceExcerpt {
                source_id: span.src,
                message_index: span.msg,
                span: span.span,
                span_sha256: span.sha,
                excerpt: span.quote,
            })
            .collect();

        Ok(CuratedNodeReadResponse {
            topic_id: topic.id.clone(),
            topic_slug: topic.slug.clone(),
            topic_title: topic.name.clone(),
            nodes: vec![CuratedNodeView {
                node_id: node.id.clone(),
                canonical_key: node.canonical_key.clone(),
                kind: node.kind,
                title: node.title.clone(),
                summary: node.summary.clone(),
                body: node.body.clone(),
                attrs: node.attrs.clone(),
                aliases: node.aliases.clone(),
                status: node.status,
                rev: node.current_rev,
                asserted_by: node.asserted_by,
                model_id: node.model_id.clone(),
                confidence: node.confidence,
                source_ids: node.current_rev_sources.clone(),
                links,
                evidence,
                evidence_truncated,
            }],
        })
    }

    /// Visible active edges of one topic between `Active` nodes, paged. An
    /// edge touching a superseded or retired node is not listed.
    pub fn curated_edges(
        &self,
        request: &CuratedEdgesRequest,
        scope: SourceScope<'_>,
    ) -> Result<CuratedEdgesResponse> {
        if request.limit == 0 || request.limit > MAX_CURATED_EDGES_LIMIT {
            return Err(StateError::InvalidValue);
        }
        let db = self.read_connection()?;
        let topic =
            resolve_topic_by_id_or_slug(&db, &request.topic)?.ok_or(StateError::InvalidValue)?;
        let (_, _, nodes) = inspect_topic_coverage(&db, &topic, scope, None)?;
        let visible_ids: HashSet<String> = nodes
            .iter()
            .filter(|node| node.status == CuratedNodeStatus::Active)
            .map(|node| node.id.clone())
            .collect();
        let key_by_id: BTreeMap<&str, &str> = nodes
            .iter()
            .map(|node| (node.id.as_str(), node.canonical_key.as_str()))
            .collect();
        let mut all: Vec<CuratedEdgeView> =
            visible_topic_edges(&db, &topic.id, &visible_ids, scope)?
                .into_iter()
                .filter_map(|edge| {
                    Some(CuratedEdgeView {
                        edge_id: edge.id,
                        from_key: (*key_by_id.get(edge.from_id.as_str())?).to_owned(),
                        rel: edge.rel,
                        to_key: (*key_by_id.get(edge.to_id.as_str())?).to_owned(),
                        asserted_by: edge.asserted_by,
                        confidence: edge.confidence,
                        source_ids: edge.sources,
                    })
                })
                .collect();
        all.sort_by(|a, b| {
            (a.from_key.as_str(), a.rel.as_str(), a.to_key.as_str()).cmp(&(
                b.from_key.as_str(),
                b.rel.as_str(),
                b.to_key.as_str(),
            ))
        });
        let total_edges = all.len();
        let start = request.offset.min(total_edges);
        let end = start.saturating_add(request.limit).min(total_edges);
        Ok(CuratedEdgesResponse {
            topic_id: topic.id,
            topic_slug: topic.slug,
            topic_title: topic.name,
            total_edges,
            next_offset: (end < total_edges).then_some(end),
            edges: all[start..end].to_vec(),
        })
    }
}
