//! MP-R1-WP07: Constellation projection, node detail and staged-generation review.
use mind_place_state::{
    AssertionSource, CnfRecord, ConstellationGraph, ConstellationQuery, CuratedEdgeRel,
    CuratedMemoryQuery, CuratedNodeKind, CuratedNodeStatus, CurationProfile, EvidenceSpan,
    NewCurationGeneration, NewTopic, ReviewChange, ReviewReason, SourceDescriptor, SourceKey,
    StateStore, CONSTELLATION_MAX_EDGES, CONSTELLATION_MAX_NODES, MEMORY_FIND_MAX_CHARS,
    MEMORY_LIST_MAX_ITEMS, REVIEW_MAX_EXCEPTIONS, REVIEW_SAMPLE_SIZE,
};
use rusqlite::Connection;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

fn span(src: &str, msg: i64, quote: Option<&str>) -> EvidenceSpan {
    let digest = format!("{:x}", Sha256::digest(format!("{src}:{msg}").as_bytes()));
    EvidenceSpan {
        src: src.to_owned(),
        msg,
        span: [0, 12],
        sha: format!("b3:{digest}"),
        quote: quote.map(str::to_owned),
    }
}

fn upsert(key: &str, kind: CuratedNodeKind, title: &str, src: &str, base_rev: i64) -> CnfRecord {
    CnfRecord::Upsert {
        key: key.to_owned(),
        kind,
        title: title.to_owned(),
        summary: format!("About {title}"),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span(src, 1, None)],
        confidence: Some(0.9),
        base_rev,
    }
}

fn link(from: &str, rel: CuratedEdgeRel, to: &str, src: &str) -> CnfRecord {
    CnfRecord::Link {
        from: from.to_owned(),
        rel,
        to: to.to_owned(),
        evidence: vec![span(src, 2, None)],
        confidence: Some(0.8),
    }
}

struct Fixture {
    _dir: tempfile::TempDir,
    db: StateStore,
    path: std::path::PathBuf,
    s1: String,
    s2: String,
}

fn fixture() -> Fixture {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("state.sqlite3");
    let db = StateStore::open(&path).unwrap();
    let register = |key: &str| {
        db.register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "acct-1",
            source_kind: "conversation",
            key: SourceKey::External(key),
        })
        .unwrap()
    };
    let s1 = register("c-1");
    let s2 = register("c-2");
    for (id, slug, name) in [
        ("topic:sibambo", "sibambo", "Sibambo"),
        ("topic:garden", "garden", "Home Garden"),
    ] {
        db.create_topic(&NewTopic {
            id,
            slug,
            name,
            parent_topic_id: None,
            is_project: slug == "sibambo",
            work_status: None,
            description: None,
        })
        .unwrap();
    }
    Fixture {
        _dir: dir,
        db,
        path,
        s1,
        s2,
    }
}

fn generation(
    db: &StateStore,
    id: &str,
    topic_id: &str,
    profile: CurationProfile,
    records: &[CnfRecord],
) {
    db.create_staged_generation(&NewCurationGeneration {
        id,
        topic_id,
        run_id: &format!("run:{id}"),
        profile,
        asserted_by: AssertionSource::Model,
        model_id: Some("claude-haiku-5.5"),
        base_generation_id: None,
    })
    .unwrap();
    db.append_staged_ops(id, "shard-00", records).unwrap();
}

fn publish(db: &StateStore, id: &str, topic_id: &str, records: &[CnfRecord]) {
    generation(db, id, topic_id, CurationProfile::Detailed, records);
    db.publish_generation(id).unwrap();
}

fn tombstone(path: &std::path::Path, source: &str) {
    let db = Connection::open(path).unwrap();
    let json = format!(
        r#"{{"version":1,"source_id":"{source}","actor_id":"owner","reason_sha256":"{}","recorded_at_ms":1}}"#,
        "a".repeat(64)
    );
    db.execute(
        "INSERT INTO settings(key,value_json) VALUES (?1,?2)",
        rusqlite::params![format!("privacy:source-redaction:v1:{source}"), json],
    )
    .unwrap();
}

#[test]
fn empty_store_reports_empty_and_unknown_inputs_are_refused() {
    let fx = fixture();
    let graph = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert!(graph.store_empty);
    assert!(graph.nodes.is_empty() && graph.edges.is_empty() && graph.topics.is_empty());
    assert!(!graph.truncated);

    assert!(fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: Some("Bad Slug"),
            find: None
        })
        .is_err());
    assert!(fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: None,
            find: Some(&"x".repeat(65))
        })
        .is_err());
    assert!(fx
        .db
        .constellation_node("sibambo/fact/nope")
        .unwrap()
        .is_none());
    assert!(fx.db.constellation_node("not a key").is_err());
}

#[test]
fn graph_projects_only_published_nodes_with_topics_edges_and_find() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:a",
        "topic:sibambo",
        &[
            upsert(
                "sibambo/decision/rust-port",
                CuratedNodeKind::Decision,
                "Port to Rust",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/concept/bom",
                CuratedNodeKind::Concept,
                "Bill of materials",
                &fx.s1,
                0,
            ),
            link(
                "sibambo/decision/rust-port",
                CuratedEdgeRel::About,
                "sibambo/concept/bom",
                &fx.s1,
            ),
        ],
    );
    publish(
        &fx.db,
        "gen:b",
        "topic:garden",
        &[upsert(
            "garden/fact/tomatoes",
            CuratedNodeKind::Fact,
            "Tomatoes need sun",
            &fx.s2,
            0,
        )],
    );
    // Staged work never reaches the graph.
    generation(
        &fx.db,
        "gen:draft",
        "topic:garden",
        CurationProfile::Detailed,
        &[upsert(
            "garden/fact/draft",
            CuratedNodeKind::Fact,
            "Draft only",
            &fx.s2,
            0,
        )],
    );

    let all = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert!(!all.store_empty);
    assert_eq!(all.nodes.len(), 3);
    assert!(all.nodes.iter().all(|n| n.title != "Draft only"));
    assert_eq!(all.edges.len(), 1);
    assert_eq!(all.edges[0].rel, CuratedEdgeRel::About);
    assert_eq!(all.topics.len(), 2);
    assert_eq!(all.topics[0].slug, "sibambo");
    assert_eq!(all.topics[0].node_count, 2);
    // Linked nodes outrank the isolated one.
    assert_eq!(all.nodes[0].degree, 1);
    assert_eq!(all.nodes.last().unwrap().degree, 0);

    let by_slug = fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: Some("garden"),
            find: None,
        })
        .unwrap();
    assert_eq!(by_slug.nodes.len(), 1);
    assert!(by_slug.edges.is_empty());

    // Find is case-insensitive over topic names and slugs, and keeps the topic list.
    let found = fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: None,
            find: Some("  HOME gar "),
        })
        .unwrap();
    assert_eq!(found.nodes.len(), 1);
    assert_eq!(found.nodes[0].topic_name, "Home Garden");
    assert_eq!(found.topics.len(), 2);
    let none = fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: None,
            find: Some("zzz"),
        })
        .unwrap();
    assert!(none.nodes.is_empty() && !none.store_empty);
}

#[test]
fn graph_is_bounded_and_reports_truncation() {
    let fx = fixture();
    let total = CONSTELLATION_MAX_NODES + 7;
    for chunk in (0..total).collect::<Vec<_>>().chunks(150) {
        let records: Vec<CnfRecord> = chunk
            .iter()
            .map(|i| {
                upsert(
                    &format!("sibambo/fact/item-{i:03}"),
                    CuratedNodeKind::Fact,
                    &format!("Item {i}"),
                    &fx.s1,
                    0,
                )
            })
            .collect();
        publish(
            &fx.db,
            &format!("gen:bulk-{}", chunk[0]),
            "topic:sibambo",
            &records,
        );
    }
    let graph = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert_eq!(graph.nodes.len(), CONSTELLATION_MAX_NODES);
    assert!(graph.truncated);
    assert_eq!(graph.topics[0].node_count, total);
    assert!(graph.edges.len() <= CONSTELLATION_MAX_EDGES);
}

#[test]
fn node_detail_shows_supersession_relations_revisions_and_evidence_summary_only() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:1",
        "topic:sibambo",
        &[
            upsert(
                "sibambo/decision/patch-ruby",
                CuratedNodeKind::Decision,
                "Patch the Ruby plugin",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/concept/bom",
                CuratedNodeKind::Concept,
                "Bill of materials",
                &fx.s1,
                0,
            ),
        ],
    );
    // Second generation: patch the concept and supersede the decision.
    generation(
        &fx.db,
        "gen:2",
        "topic:sibambo",
        CurationProfile::Detailed,
        &[
            CnfRecord::Patch {
                key: "sibambo/concept/bom".into(),
                title: None,
                summary: Some("Updated summary".into()),
                body: None,
                clear_body: false,
                attrs: None,
                aliases: Some(vec!["BOM".into()]),
                evidence: vec![span(&fx.s2, 3, Some("verbatim quote"))],
                confidence: Some(0.7),
                base_rev: 1,
            },
            CnfRecord::Supersede {
                key: "sibambo/decision/rust-port".into(),
                kind: CuratedNodeKind::Decision,
                supersedes: "sibambo/decision/patch-ruby".into(),
                title: "Port to Rust".into(),
                summary: "Chosen over patching".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![span(&fx.s2, 4, None)],
                confidence: Some(0.95),
                base_rev: 0,
            },
            link(
                "sibambo/decision/rust-port",
                CuratedEdgeRel::About,
                "sibambo/concept/bom",
                &fx.s2,
            ),
        ],
    );
    fx.db.publish_generation("gen:2").unwrap();

    let bom = fx
        .db
        .constellation_node("sibambo/concept/bom")
        .unwrap()
        .unwrap();
    assert_eq!(bom.summary, "Updated summary");
    assert_eq!(bom.aliases, vec!["BOM".to_owned()]);
    assert_eq!(bom.revisions.len(), 2);
    assert_eq!(bom.revisions[0].rev, 2);
    assert!(bom.revisions[0].is_current && !bom.revisions[1].is_current);
    assert_eq!(bom.evidence.source_count, 1);
    assert_eq!(bom.evidence.passage_count, 1);
    assert_eq!(bom.evidence.quotes, vec!["verbatim quote".to_owned()]);
    assert_eq!(bom.relations.len(), 1);
    assert!(!bom.relations[0].outgoing);
    assert_eq!(bom.relations[0].other.title, "Port to Rust");
    assert_eq!(bom.topic_name, "Sibambo");
    assert_eq!(bom.current_rev, 2);

    let old = fx
        .db
        .constellation_node("sibambo/decision/patch-ruby")
        .unwrap()
        .unwrap();
    assert_eq!(old.status, CuratedNodeStatus::Superseded);
    assert_eq!(old.superseded_by.as_ref().unwrap().title, "Port to Rust");
    let new = fx
        .db
        .constellation_node("sibambo/decision/rust-port")
        .unwrap()
        .unwrap();
    assert_eq!(
        new.supersedes.as_ref().unwrap().title,
        "Patch the Ruby plugin"
    );

    // Graph carries the supersession link and both nodes.
    let graph = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert_eq!(graph.nodes.len(), 3);
    assert!(graph
        .edges
        .iter()
        .any(|e| e.rel == CuratedEdgeRel::Supersedes
            && e.from_key == "sibambo/decision/rust-port"
            && e.to_key == "sibambo/decision/patch-ruby"));
    // Superseded nodes never rank above active ones.
    assert_eq!(
        graph.nodes.last().unwrap().status,
        CuratedNodeStatus::Superseded
    );

    // Evidence shape never exposes source ids or hashes.
    let json = serde_json::to_string(&new).unwrap();
    assert!(!json.contains("src:v1:") && !json.contains("b3:"));
}

#[test]
fn redacted_sources_remove_nodes_edges_counts_and_detail() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:r",
        "topic:sibambo",
        &[
            upsert(
                "sibambo/fact/public",
                CuratedNodeKind::Fact,
                "Public fact",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/fact/private",
                CuratedNodeKind::Fact,
                "Private fact",
                &fx.s2,
                0,
            ),
            link(
                "sibambo/fact/public",
                CuratedEdgeRel::RelatedTo,
                "sibambo/fact/private",
                &fx.s1,
            ),
        ],
    );
    let before = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert_eq!(before.nodes.len(), 2);
    assert_eq!(before.edges.len(), 1);
    assert!(before.nodes.iter().all(|n| n.degree == 1));

    tombstone(&fx.path, &fx.s2);
    let after = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert_eq!(after.nodes.len(), 1);
    assert_eq!(after.nodes[0].title, "Public fact");
    assert!(after.edges.is_empty());
    // The visible note must not keep counting its link to the hidden one.
    assert_eq!(after.nodes[0].degree, 0);
    assert_eq!(after.topics[0].node_count, 1);
    assert!(fx
        .db
        .constellation_node("sibambo/fact/private")
        .unwrap()
        .is_none());
    let public = fx
        .db
        .constellation_node("sibambo/fact/public")
        .unwrap()
        .unwrap();
    assert!(public.relations.is_empty());

    // Redacting the remaining source empties the map without revealing history.
    tombstone(&fx.path, &fx.s1);
    let gone = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert!(gone.nodes.is_empty() && gone.topics.is_empty());
    assert!(gone.store_empty);
}

fn fact(name: &str, src: &str) -> CnfRecord {
    upsert(
        &format!("sibambo/fact/{name}"),
        CuratedNodeKind::Fact,
        name,
        src,
        0,
    )
}

fn default_graph(fx: &Fixture) -> ConstellationGraph {
    fx.db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap()
}

/// Holds whenever nothing was cut: a note counts exactly the links drawn on it.
fn assert_degree_matches_edges(graph: &ConstellationGraph) {
    assert!(!graph.truncated);
    for node in &graph.nodes {
        let drawn = graph
            .edges
            .iter()
            .filter(|e| e.from_key == node.key || e.to_key == node.key)
            .count();
        assert_eq!(node.degree, drawn, "{}", node.key);
    }
}

#[test]
fn hidden_links_change_neither_note_order_nor_which_notes_survive_truncation() {
    let fx = fixture();
    let total = CONSTELLATION_MAX_NODES + 4;
    let item = |i: usize| format!("item-{i:03}");
    let key = |i: usize| format!("sibambo/fact/{}", item(i));
    let mut records: Vec<CnfRecord> = (0..total).map(|i| fact(&item(i), &fx.s1)).collect();
    records.push(fact("private", &fx.s2));
    // Hidden because the note at the other end cites the forgotten chat.
    records.push(link(
        &key(0),
        CuratedEdgeRel::RelatedTo,
        "sibambo/fact/private",
        &fx.s1,
    ));
    // Hidden because the link's own evidence cites it; both ends stay visible.
    records.push(link(&key(1), CuratedEdgeRel::RelatedTo, &key(2), &fx.s2));
    publish(&fx.db, "gen:order", "topic:sibambo", &records);

    // While everything is visible the links lift the three oldest notes, which
    // the limit would otherwise cut, to the top.
    let before = default_graph(&fx);
    assert!(before.nodes[..4].iter().all(|n| n.degree == 1));
    for i in 0..3 {
        assert!(before.nodes[..4].iter().any(|n| n.key == key(i)));
    }

    tombstone(&fx.path, &fx.s2);
    let after = default_graph(&fx);
    assert!(after.truncated);
    assert!(after.edges.is_empty());
    assert!(after.nodes.iter().all(|n| n.degree == 0));
    // Exactly the order of a store that never held a link: newest first, so the
    // oldest notes are the ones cut.
    let keys: Vec<String> = after.nodes.iter().map(|n| n.key.clone()).collect();
    let expected: Vec<String> = (4..total).rev().map(key).collect();
    assert_eq!(keys, expected);
}

#[test]
fn degree_equals_the_visible_links_of_a_note_when_nothing_is_cut() {
    let fx = fixture();
    let rel = CuratedEdgeRel::RelatedTo;
    publish(
        &fx.db,
        "gen:garden",
        "topic:garden",
        &[upsert(
            "garden/fact/soil",
            CuratedNodeKind::Fact,
            "Soil",
            &fx.s1,
            0,
        )],
    );
    publish(
        &fx.db,
        "gen:1",
        "topic:sibambo",
        &[
            fact("hub", &fx.s1),
            fact("old", &fx.s1),
            fact("leaf", &fx.s1),
            fact("retired", &fx.s1),
            fact("private", &fx.s2),
            // Two different relations between the same pair are two links.
            link("sibambo/fact/hub", rel, "sibambo/fact/leaf", &fx.s1),
            link(
                "sibambo/fact/hub",
                CuratedEdgeRel::Supports,
                "sibambo/fact/leaf",
                &fx.s1,
            ),
            link("sibambo/fact/hub", rel, "garden/fact/soil", &fx.s1),
            link("sibambo/fact/hub", rel, "sibambo/fact/retired", &fx.s1),
            link("sibambo/fact/hub", rel, "sibambo/fact/private", &fx.s1),
            link("sibambo/fact/leaf", rel, "sibambo/fact/old", &fx.s2),
            link("sibambo/fact/leaf", rel, "garden/fact/soil", &fx.s1),
        ],
    );
    publish(
        &fx.db,
        "gen:2",
        "topic:sibambo",
        &[
            CnfRecord::Retire {
                key: "sibambo/fact/retired".into(),
                reason: None,
                evidence: vec![span(&fx.s1, 5, None)],
                base_rev: 1,
            },
            CnfRecord::Unlink {
                from: "sibambo/fact/leaf".into(),
                rel,
                to: "garden/fact/soil".into(),
                evidence: vec![span(&fx.s1, 6, None)],
            },
            link(
                "sibambo/fact/hub",
                CuratedEdgeRel::Supersedes,
                "sibambo/fact/old",
                &fx.s1,
            ),
        ],
    );
    let degree = |graph: &ConstellationGraph, name: &str| {
        graph
            .nodes
            .iter()
            .find(|n| n.key.ends_with(&format!("/{name}")))
            .unwrap()
            .degree
    };

    let before = default_graph(&fx);
    assert_degree_matches_edges(&before);
    // leaf x2, soil, private, old; the retired note is not on the map. The
    // stored `supersedes` link and the implicit one count once together.
    assert_eq!(degree(&before, "hub"), 5);

    tombstone(&fx.path, &fx.s2);
    let after = default_graph(&fx);
    assert_degree_matches_edges(&after);
    assert_eq!(degree(&after, "hub"), 4);
    assert_eq!(degree(&after, "leaf"), 2);
    assert_eq!(degree(&after, "old"), 1);
    assert_eq!(degree(&after, "soil"), 1);

    // Without the stored link the replacement is still drawn, so it still counts.
    publish(
        &fx.db,
        "gen:3",
        "topic:sibambo",
        &[CnfRecord::Unlink {
            from: "sibambo/fact/hub".into(),
            rel: CuratedEdgeRel::Supersedes,
            to: "sibambo/fact/old".into(),
            evidence: vec![span(&fx.s1, 7, None)],
        }],
    );
    let implicit = default_graph(&fx);
    assert_degree_matches_edges(&implicit);
    assert_eq!(degree(&implicit, "hub"), 4);
    assert_eq!(degree(&implicit, "old"), 1);

    // A topic filter draws fewer notes but does not change what a note counts.
    let garden = fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: Some("garden"),
            find: None,
        })
        .unwrap();
    assert!(garden.edges.is_empty());
    assert_eq!(degree(&garden, "soil"), 1);
}

#[test]
fn review_flags_conflicts_risky_and_low_confidence_and_samples_deterministically() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:base",
        "topic:sibambo",
        &[
            upsert("sibambo/fact/a", CuratedNodeKind::Fact, "Fact A", &fx.s1, 0),
            upsert("sibambo/fact/b", CuratedNodeKind::Fact, "Fact B", &fx.s1, 0),
            upsert("sibambo/fact/c", CuratedNodeKind::Fact, "Fact C", &fx.s1, 0),
        ],
    );

    assert!(fx.db.staged_generation_reviews(10).unwrap().is_empty());
    assert!(fx.db.staged_generation_reviews(0).is_err());

    let mut records = vec![
        // Brand new, fine.
        upsert(
            "sibambo/fact/new-1",
            CuratedNodeKind::Fact,
            "New one",
            &fx.s1,
            0,
        ),
        // Update of an accepted node, current revision known.
        upsert(
            "sibambo/fact/a",
            CuratedNodeKind::Fact,
            "Fact A v2",
            &fx.s1,
            1,
        ),
        // Stale: the agent read revision 7 but the accepted node is at 1.
        CnfRecord::Patch {
            key: "sibambo/fact/b".into(),
            title: Some("B renamed".into()),
            summary: None,
            body: None,
            clear_body: false,
            attrs: None,
            aliases: None,
            evidence: vec![span(&fx.s1, 5, None)],
            confidence: Some(0.9),
            base_rev: 7,
        },
        // Risky removal.
        CnfRecord::Retire {
            key: "sibambo/fact/c".into(),
            reason: Some("outdated".into()),
            evidence: vec![span(&fx.s1, 6, None)],
            base_rev: 1,
        },
        // Low confidence.
        CnfRecord::Upsert {
            key: "sibambo/fact/shaky".into(),
            kind: CuratedNodeKind::Fact,
            title: "Shaky".into(),
            summary: "Maybe".into(),
            body: None,
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![span(&fx.s1, 8, None)],
            confidence: Some(0.2),
            base_rev: 0,
        },
        link(
            "sibambo/fact/new-1",
            CuratedEdgeRel::Supports,
            "sibambo/fact/a",
            &fx.s1,
        ),
    ];
    for i in 0..8 {
        records.push(upsert(
            &format!("sibambo/fact/bulk-{i}"),
            CuratedNodeKind::Fact,
            &format!("Bulk {i}"),
            &fx.s1,
            0,
        ));
    }
    generation(
        &fx.db,
        "gen:review",
        "topic:sibambo",
        CurationProfile::Detailed,
        &records,
    );

    let listed = fx.db.staged_generation_reviews(10).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].generation_id, "gen:review");
    assert_eq!(listed[0].item_count, records.len());
    assert_eq!(listed[0].topic_name, "Sibambo");

    let review = fx.db.review_staged_generation("gen:review").unwrap();
    assert_eq!(review.total, records.len());
    assert_eq!(review.counts.new, 10); // new-1, shaky, 8 bulk
    assert_eq!(review.counts.changed, 2); // fact/a, fact/b
    assert_eq!(review.counts.removed, 1);
    assert_eq!(review.counts.linked, 1);
    assert_eq!(review.conflict_count, 1);
    assert!(!review.can_publish);
    assert_eq!(review.exception_total, 3);
    assert!(!review.exceptions_truncated);
    let titles: Vec<&str> = review.exceptions.iter().map(|i| i.title.as_str()).collect();
    assert_eq!(titles, vec!["B renamed", "Fact C", "Shaky"]);
    assert_eq!(review.exceptions[0].reasons, vec![ReviewReason::Conflict]);
    assert_eq!(review.exceptions[1].reasons, vec![ReviewReason::Risky]);
    assert_eq!(review.exceptions[1].change, ReviewChange::Removed);
    assert_eq!(
        review.exceptions[2].reasons,
        vec![ReviewReason::LowConfidence]
    );
    assert_eq!(review.sample.len(), REVIEW_SAMPLE_SIZE);
    assert!(review.sample.iter().all(|i| i.reasons.is_empty()));
    // Link rows are described in words, not keys.
    assert_eq!(review.profile, CurationProfile::Detailed);
    assert_eq!(review.model_id.as_deref(), Some("claude-haiku-5.5"));

    // The sample is deterministic.
    let again = fx.db.review_staged_generation("gen:review").unwrap();
    assert_eq!(review.sample, again.sample);

    // A generation with no conflicts can be published.
    generation(
        &fx.db,
        "gen:clean",
        "topic:garden",
        CurationProfile::Detailed,
        &[upsert(
            "garden/fact/ok",
            CuratedNodeKind::Fact,
            "Fine",
            &fx.s2,
            0,
        )],
    );
    let clean = fx.db.review_staged_generation("gen:clean").unwrap();
    assert!(clean.can_publish);
    assert_eq!(clean.exception_total, 0);
    assert_eq!(clean.sample.len(), 1);

    // Published and unknown generations are not reviewable.
    fx.db.publish_generation("gen:clean").unwrap();
    assert!(fx.db.review_staged_generation("gen:clean").is_err());
    assert!(fx.db.review_staged_generation("gen:missing").is_err());
}

#[test]
fn review_keeps_exceptions_bounded() {
    let fx = fixture();
    let mut records = Vec::new();
    for i in 0..(REVIEW_MAX_EXCEPTIONS + 10) {
        records.push(CnfRecord::Upsert {
            key: format!("sibambo/fact/low-{i:03}"),
            kind: CuratedNodeKind::Fact,
            title: format!("Low {i}"),
            summary: "Unsure".into(),
            body: None,
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![span(&fx.s1, i as i64, None)],
            confidence: Some(0.1),
            base_rev: 0,
        });
    }
    for chunk in records.chunks(100) {
        if chunk.as_ptr() == records.as_ptr() {
            generation(
                &fx.db,
                "gen:many",
                "topic:sibambo",
                CurationProfile::Detailed,
                chunk,
            );
        } else {
            fx.db
                .append_staged_ops("gen:many", "shard-01", chunk)
                .unwrap();
        }
    }
    let review = fx.db.review_staged_generation("gen:many").unwrap();
    assert_eq!(review.exception_total, REVIEW_MAX_EXCEPTIONS + 10);
    assert_eq!(review.exceptions.len(), REVIEW_MAX_EXCEPTIONS);
    assert!(review.exceptions_truncated);
    assert!(review.sample.is_empty());
    assert!(review.can_publish);
}

#[test]
fn updating_one_node_leaves_other_nodes_and_the_digest_of_untouched_data_stable() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:one",
        "topic:sibambo",
        &[
            upsert("sibambo/fact/a", CuratedNodeKind::Fact, "Fact A", &fx.s1, 0),
            upsert("sibambo/fact/b", CuratedNodeKind::Fact, "Fact B", &fx.s1, 0),
        ],
    );
    let before_b = fx.db.constellation_node("sibambo/fact/b").unwrap().unwrap();
    publish(
        &fx.db,
        "gen:two",
        "topic:sibambo",
        &[upsert(
            "sibambo/fact/a",
            CuratedNodeKind::Fact,
            "Fact A v2",
            &fx.s1,
            1,
        )],
    );
    let after_b = fx.db.constellation_node("sibambo/fact/b").unwrap().unwrap();
    assert_eq!(before_b, after_b);
    let graph = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert!(graph.nodes.iter().any(|n| n.title == "Fact A v2"));
    assert_eq!(graph.nodes.len(), 2);
    // The graph read is a projection of the accepted tables: it agrees with a rebuild.
    let digest = fx.db.curated_projection_digest().unwrap();
    fx.db.rebuild_curated_store().unwrap();
    assert_eq!(digest, fx.db.curated_projection_digest().unwrap());
    assert_eq!(
        graph,
        fx.db
            .constellation_graph(&ConstellationQuery::default())
            .unwrap()
    );
}

#[test]
fn review_withholds_items_that_cite_a_forgotten_source() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:base",
        "topic:sibambo",
        &[upsert(
            "sibambo/fact/kept",
            CuratedNodeKind::Fact,
            "Kept fact",
            &fx.s1,
            0,
        )],
    );
    generation(
        &fx.db,
        "gen:staged",
        "topic:sibambo",
        CurationProfile::Detailed,
        &[
            upsert(
                "sibambo/fact/fine",
                CuratedNodeKind::Fact,
                "Fine item",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/fact/secret",
                CuratedNodeKind::Fact,
                "Secret item",
                &fx.s2,
                0,
            ),
            link(
                "sibambo/fact/fine",
                CuratedEdgeRel::Supports,
                "sibambo/fact/secret",
                &fx.s1,
            ),
        ],
    );
    let before = fx.db.review_staged_generation("gen:staged").unwrap();
    assert_eq!(before.withheld, 0);
    assert!(before.can_publish);

    tombstone(&fx.path, &fx.s2);
    let after = fx.db.review_staged_generation("gen:staged").unwrap();
    assert_eq!(after.total, 3);
    assert_eq!(after.withheld, 1);
    assert!(!after.can_publish, "never accept what the owner cannot see");
    assert_eq!(after.counts.new, 1);
    let json = serde_json::to_string(&after).unwrap();
    assert!(
        !json.contains("Secret item"),
        "withheld text never leaves the store"
    );
    // The link row names its other end without borrowing the withheld title.
    let link_row = after
        .sample
        .iter()
        .chain(after.exceptions.iter())
        .find(|i| i.change == ReviewChange::Linked)
        .expect("link row is listed");
    assert_eq!(link_row.other_title.as_deref(), Some("secret"));
}

#[test]
fn graph_read_stays_cheap_on_a_large_store_and_after_a_single_node_update() {
    let fx = fixture();
    let total = 2_000usize;
    fx.db
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:large",
            topic_id: "topic:sibambo",
            run_id: "run:large",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-haiku-5.5"),
            base_generation_id: None,
        })
        .unwrap();
    let records: Vec<CnfRecord> = (0..total)
        .map(|i| {
            upsert(
                &format!("sibambo/fact/item-{i:04}"),
                CuratedNodeKind::Fact,
                &format!("Item {i}"),
                &fx.s1,
                0,
            )
        })
        .collect();
    for chunk in records.chunks(200) {
        fx.db
            .append_staged_ops("gen:large", "shard-00", chunk)
            .unwrap();
    }
    fx.db.publish_generation("gen:large").unwrap();

    let time = |label: &str| {
        let started = std::time::Instant::now();
        for _ in 0..5 {
            let graph = fx
                .db
                .constellation_graph(&ConstellationQuery::default())
                .unwrap();
            assert_eq!(graph.nodes.len(), CONSTELLATION_MAX_NODES);
            assert!(graph.truncated);
        }
        let per_read = started.elapsed() / 5;
        eprintln!("{label}: {per_read:?} per graph read over {total} accepted nodes");
        per_read
    };
    let before = time("before update");
    publish(
        &fx.db,
        "gen:update",
        "topic:sibambo",
        &[upsert(
            "sibambo/fact/item-0000",
            CuratedNodeKind::Fact,
            "Item zero, updated",
            &fx.s1,
            1,
        )],
    );
    let after = time("after update");
    // A graph read is a bounded projection of indexed tables, not a replay of the op log.
    assert!(before < std::time::Duration::from_secs(2), "{before:?}");
    assert!(after < std::time::Duration::from_secs(2), "{after:?}");
    assert!(after < before * 4 + std::time::Duration::from_millis(100));
    let graph = fx
        .db
        .constellation_graph(&ConstellationQuery::default())
        .unwrap();
    assert_eq!(graph.topics[0].node_count, total);
}

#[test]
fn a_forgotten_node_is_indistinguishable_from_an_unknown_one_and_inputs_are_capped() {
    let fx = fixture();
    publish(
        &fx.db,
        "gen:probe",
        "topic:sibambo",
        &[upsert(
            "sibambo/fact/private",
            CuratedNodeKind::Fact,
            "Private fact",
            &fx.s2,
            0,
        )],
    );
    assert!(fx
        .db
        .constellation_node("sibambo/fact/private")
        .unwrap()
        .is_some());
    tombstone(&fx.path, &fx.s2);
    // Same answer for a redacted key and for one that never existed: no probing.
    let redacted = fx.db.constellation_node("sibambo/fact/private").unwrap();
    let unknown = fx
        .db
        .constellation_node("sibambo/fact/never-existed")
        .unwrap();
    assert_eq!(redacted, None);
    assert_eq!(redacted, unknown);

    let long_slug = "a".repeat(65);
    assert!(fx
        .db
        .constellation_node(&format!("sibambo/fact/{long_slug}"))
        .is_err());
    assert!(fx.db.constellation_node(&"a/".repeat(5_000)).is_err());
    assert!(fx.db.constellation_node(&"a".repeat(1_000_000)).is_err());
    assert!(fx
        .db
        .constellation_graph(&ConstellationQuery {
            topic_slug: Some(&long_slug),
            find: None
        })
        .is_err());
    assert!(fx.db.review_staged_generation(&"g".repeat(257)).is_err());
}

#[test]
fn ui2_05_node_resolves_to_the_conversations_its_current_revision_cites() {
    let fx = fixture();
    let doc = fx
        .db
        .register_source(&SourceDescriptor {
            provider: "files",
            source_namespace: "acct-1",
            source_kind: "document",
            key: SourceKey::External("doc-1"),
        })
        .unwrap();
    let mut two_sources = upsert(
        "sibambo/decision/rust",
        CuratedNodeKind::Decision,
        "Keep the host in Rust",
        &fx.s1,
        0,
    );
    if let CnfRecord::Upsert { evidence, .. } = &mut two_sources {
        evidence.push(span(&fx.s2, 3, None));
        evidence.push(span(&fx.s1, 4, None));
        evidence.push(span(&doc, 1, None));
    }
    publish(&fx.db, "gen:n", "topic:sibambo", &[two_sources]);

    let found = fx
        .db
        .curated_node_evidence_conversations("sibambo/decision/rust")
        .unwrap();
    let keys: Vec<&str> = found.iter().map(|c| c.conversation_id.as_str()).collect();
    assert_eq!(
        keys,
        ["c-1", "c-2"],
        "each conversation once, in citation order; documents are left out"
    );
    assert!(found.iter().all(|c| c.provider == "chatgpt"));

    // Unknown, malformed and oversized keys answer the same way: nothing.
    for key in ["sibambo/fact/nope", "not a key", &"a/".repeat(5_000)] {
        assert!(fx
            .db
            .curated_node_evidence_conversations(key)
            .unwrap()
            .is_empty());
    }

    // A node leaning on a redacted source disappears, like an unknown one.
    tombstone(&fx.path, &fx.s2);
    assert!(fx
        .db
        .curated_node_evidence_conversations("sibambo/decision/rust")
        .unwrap()
        .is_empty());
}

#[test]
fn wp09_7_constellation_node_returns_edge_evidence_without_raw_source_ids() {
    let fx = fixture();
    let long_quote = "q".repeat(300);
    publish(
        &fx.db,
        "gen:edge-ev",
        "topic:sibambo",
        &[
            upsert(
                "sibambo/decision/rust-port",
                CuratedNodeKind::Decision,
                "Port to Rust",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/concept/bom",
                CuratedNodeKind::Concept,
                "Bill of materials",
                &fx.s1,
                0,
            ),
            upsert(
                "sibambo/fact/speed",
                CuratedNodeKind::Fact,
                "Faster startup",
                &fx.s1,
                0,
            ),
            CnfRecord::Link {
                from: "sibambo/decision/rust-port".into(),
                rel: CuratedEdgeRel::About,
                to: "sibambo/concept/bom".into(),
                evidence: vec![
                    span(&fx.s1, 2, Some("Rust owns the BOM schema")),
                    span(&fx.s2, 4, Some(&long_quote)),
                ],
                confidence: Some(0.9),
            },
            CnfRecord::Link {
                from: "sibambo/fact/speed".into(),
                rel: CuratedEdgeRel::Supports,
                to: "sibambo/decision/rust-port".into(),
                evidence: vec![span(&fx.s1, 3, None)],
                confidence: Some(0.8),
            },
        ],
    );

    let detail = fx
        .db
        .constellation_node("sibambo/decision/rust-port")
        .unwrap()
        .unwrap();
    assert_eq!(detail.relations.len(), 2);

    let about = detail
        .relations
        .iter()
        .find(|r| r.rel == CuratedEdgeRel::About)
        .unwrap();
    assert!(about.outgoing);
    assert_eq!(about.evidence.source_count, 2);
    assert_eq!(about.evidence.passage_count, 2);
    assert_eq!(about.evidence.quotes.len(), 2);
    assert_eq!(about.evidence.quotes[0], "Rust owns the BOM schema");
    assert_eq!(about.evidence.quotes[1].chars().count(), 240);

    let supports = detail
        .relations
        .iter()
        .find(|r| r.rel == CuratedEdgeRel::Supports)
        .unwrap();
    assert!(!supports.outgoing);
    assert_eq!(supports.evidence.source_count, 1);
    assert_eq!(supports.evidence.passage_count, 1);
    assert!(supports.evidence.quotes.is_empty());

    let json = serde_json::to_string(&detail).unwrap();
    assert!(!json.contains(&fx.s1) && !json.contains(&fx.s2) && !json.contains("b3:"));

    // Redacting s2 hides the edge that cites s2 while keeping the s1-only edge.
    tombstone(&fx.path, &fx.s2);
    let after = fx
        .db
        .constellation_node("sibambo/decision/rust-port")
        .unwrap()
        .unwrap();
    assert_eq!(after.relations.len(), 1);
    assert_eq!(after.relations[0].rel, CuratedEdgeRel::Supports);
}

#[test]
fn wp09_7_curated_memory_list_unifies_memory_with_curated_nodes() {
    let fx = fixture();
    let empty = fx
        .db
        .curated_memory_list(&CuratedMemoryQuery::default())
        .unwrap();
    assert!(empty.store_empty);
    assert_eq!(empty.total, 0);
    assert!(empty.items.is_empty());

    let mut with_alias = upsert(
        "sibambo/concept/bom",
        CuratedNodeKind::Concept,
        "Bill of materials",
        &fx.s1,
        0,
    );
    if let CnfRecord::Upsert { body, aliases, .. } = &mut with_alias {
        *body = Some("Covers timber and steel takeoffs.".into());
        *aliases = vec!["BOM ledger".into()];
    }
    publish(
        &fx.db,
        "gen:m1",
        "topic:sibambo",
        &[
            upsert(
                "sibambo/decision/rust-port",
                CuratedNodeKind::Decision,
                "Port to Rust",
                &fx.s1,
                0,
            ),
            with_alias,
        ],
    );
    publish(
        &fx.db,
        "gen:m2",
        "topic:garden",
        &[upsert(
            "garden/fact/tomatoes",
            CuratedNodeKind::Fact,
            "Tomatoes need sun",
            &fx.s2,
            0,
        )],
    );
    // Staged records stay hidden.
    generation(
        &fx.db,
        "gen:m-draft",
        "topic:garden",
        CurationProfile::Detailed,
        &[upsert(
            "garden/fact/draft",
            CuratedNodeKind::Fact,
            "Unpublished draft",
            &fx.s1,
            0,
        )],
    );

    let all = fx
        .db
        .curated_memory_list(&CuratedMemoryQuery::default())
        .unwrap();
    assert!(!all.store_empty);
    assert_eq!(all.total, 3);
    assert_eq!(all.items.len(), 3);
    assert!(!all.truncated);
    assert_eq!(all.topics.len(), 2);
    assert!(all.items.iter().all(|i| i.title != "Unpublished draft"));

    // Search matches title, body, alias and topic name case-insensitively.
    for (needle, expected_key) in [
        ("PORT TO", "sibambo/decision/rust-port"),
        ("timber", "sibambo/concept/bom"),
        ("bom ledger", "sibambo/concept/bom"),
        ("home garden", "garden/fact/tomatoes"),
    ] {
        let found = fx
            .db
            .curated_memory_list(&CuratedMemoryQuery {
                topic_slug: None,
                query: Some(needle),
            })
            .unwrap();
        assert_eq!(found.items.len(), 1, "needle={needle}");
        assert_eq!(found.items[0].key, expected_key);
        assert_eq!(found.total, 1);
    }

    // Topic filter + query compose cleanly.
    let filtered = fx
        .db
        .curated_memory_list(&CuratedMemoryQuery {
            topic_slug: Some("sibambo"),
            query: Some("rust"),
        })
        .unwrap();
    assert_eq!(filtered.items.len(), 1);
    assert_eq!(filtered.items[0].key, "sibambo/decision/rust-port");

    // Redaction hides nodes leaning on the redacted source.
    tombstone(&fx.path, &fx.s2);
    let after = fx
        .db
        .curated_memory_list(&CuratedMemoryQuery::default())
        .unwrap();
    assert_eq!(after.total, 2);
    assert!(after.items.iter().all(|i| i.topic_slug != "garden"));

    // Bounds are enforced.
    assert!(fx
        .db
        .curated_memory_list(&CuratedMemoryQuery {
            topic_slug: None,
            query: Some(&"x".repeat(MEMORY_FIND_MAX_CHARS + 1)),
        })
        .is_err());
    assert!(fx
        .db
        .curated_memory_list(&CuratedMemoryQuery {
            topic_slug: Some("Bad Slug"),
            query: None,
        })
        .is_err());
    assert!(MEMORY_LIST_MAX_ITEMS >= 50);
}
