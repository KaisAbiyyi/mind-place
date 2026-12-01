#![cfg(feature = "sqlcipher-preview")]
//! MP-R1-WP03-F1: the forget preview counts the curated records a tombstone
//! conceals, by the same rules the read surfaces use, and binds them into the
//! preview hash. Runs on encrypted state (source forget refuses plaintext).
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability as Cap, CnfRecord, CuratedEdgeRel, CuratedForgetImpact,
    CuratedNodeKind, CurationProfile, EvidenceSpan, NewCurationGeneration, NewTopic,
    NewTopicMembership, SourceDescriptor, SourceKey, StateError, StateStore, TopicMemberKind,
    TopicMemberRole,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;

const KEY: [u8; 32] = [0x52; 32];

fn span(src: &str, msg: i64) -> EvidenceSpan {
    let digest = format!("{:x}", Sha256::digest(format!("{src}:{msg}").as_bytes()));
    EvidenceSpan {
        src: src.to_owned(),
        msg,
        span: [0, 12],
        sha: format!("b3:{digest}"),
        quote: Some("synthetic quote".to_owned()),
    }
}

fn upsert(key: &str, src: &str, msg: i64) -> CnfRecord {
    CnfRecord::Upsert {
        key: key.to_owned(),
        kind: CuratedNodeKind::Fact,
        title: "Synthetic fact".into(),
        summary: "Synthetic curated summary.".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span(src, msg)],
        confidence: Some(0.9),
        base_rev: 0,
    }
}

fn link(from: &str, rel: CuratedEdgeRel, to: &str, src: &str, msg: i64) -> CnfRecord {
    CnfRecord::Link {
        from: from.to_owned(),
        rel,
        to: to.to_owned(),
        evidence: vec![span(src, msg)],
        confidence: Some(0.8),
    }
}

fn publish(db: &StateStore, topic: &str, id: &str, shards: &[(&str, Vec<CnfRecord>)]) {
    let generation = db
        .create_staged_generation(&NewCurationGeneration {
            id,
            topic_id: topic,
            run_id: &format!("run:{id}"),
            profile: CurationProfile::Detailed,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-haiku-5.5"),
            base_generation_id: None,
        })
        .unwrap();
    for (shard, records) in shards {
        db.append_staged_ops(&generation.id, shard, records)
            .unwrap();
    }
    db.publish_generation(&generation.id).unwrap();
}

fn member(
    db: &StateStore,
    topic: &str,
    id: &str,
    kind: TopicMemberKind,
    member_id: &str,
    by: AssertionSource,
    evidence: Option<&str>,
) {
    db.add_topic_membership(&NewTopicMembership {
        id,
        topic_id: topic,
        member_kind: kind,
        member_id,
        role: TopicMemberRole::Member,
        asserted_by: by,
        epistemic_origin: if evidence.is_some() {
            "inferred"
        } else {
            "explicit"
        },
        evidence_source_ref: evidence,
        evidence_locator: None,
        confidence: None,
    })
    .unwrap();
}

fn register(db: &StateStore, key: &str) -> String {
    db.register_source(&SourceDescriptor {
        provider: "chatgpt",
        source_namespace: "synthetic",
        source_kind: "conversation",
        key: SourceKey::External(key),
    })
    .unwrap()
}

#[test]
fn preview_counts_what_the_tombstone_conceals_and_binds_it_into_the_hash() {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-forget-curated-secret").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let db =
        StateStore::open_encrypted(home.path().join("state.sqlite3"), KEY, &gate, lease).unwrap();
    let owner = "a".repeat(64);
    db.issue_client("client:v1:owner", "Owner", &owner, &[Cap::Admin])
        .unwrap();
    let src = register(&db, "forgotten");
    let shared = register(&db, "shared");
    let unrelated = register(&db, "unrelated");
    let topic = db
        .create_topic(&NewTopic {
            id: "topic:forget-impact",
            slug: "forget-impact",
            name: "Forget impact",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let (cites_src, shared_1, shared_2) = (
        "forget-impact/fact/cites-src",
        "forget-impact/fact/shared-1",
        "forget-impact/fact/shared-2",
    );
    publish(
        &db,
        &topic.id,
        "gen:impact-1",
        &[
            (
                "shard-a",
                vec![
                    upsert(cites_src, &src, 0),
                    upsert(shared_1, &shared, 0),
                    upsert(shared_2, &shared, 1),
                ],
            ),
            (
                "reconcile",
                vec![
                    // Concealed through its endpoint, not through its own evidence.
                    link(cites_src, CuratedEdgeRel::About, shared_1, &shared, 2),
                    // Concealed by its own evidence; both endpoints are clean.
                    link(shared_1, CuratedEdgeRel::RelatedTo, shared_2, &src, 1),
                    // Control: nothing about this edge touches the forgotten source.
                    link(shared_2, CuratedEdgeRel::Mentions, shared_1, &shared, 3),
                ],
            ),
        ],
    );
    let node_id = db.get_curated_node(cites_src).unwrap().unwrap().id;
    let user = AssertionSource::User;
    member(
        &db,
        &topic.id,
        "tmem:source",
        TopicMemberKind::Source,
        &src,
        user,
        None,
    );
    member(
        &db,
        &topic.id,
        "tmem:node",
        TopicMemberKind::CuratedNode,
        &node_id,
        user,
        None,
    );
    // A different member whose provenance cites the forgotten source.
    member(
        &db,
        &topic.id,
        "tmem:evidence",
        TopicMemberKind::Source,
        &shared,
        AssertionSource::Model,
        Some(&src),
    );
    // Control: unrelated member, unrelated provenance.
    member(
        &db,
        &topic.id,
        "tmem:control",
        TopicMemberKind::Source,
        &unrelated,
        user,
        None,
    );

    let visible = |db: &StateStore| {
        (
            db.list_topic_curated_nodes(&topic.id, true, 50)
                .unwrap()
                .len() as u64,
            db.list_topic_curated_edges(&topic.id, true, 50)
                .unwrap()
                .len() as u64,
            db.list_topic_memberships(&topic.id, true, 50)
                .unwrap()
                .len() as u64,
        )
    };
    assert_eq!(visible(&db), (3, 3, 4));

    // A source that nothing curated cites has no curated impact.
    let quiet = db
        .preview_source_forget(&owner, &unrelated, "none")
        .unwrap();
    assert_eq!(quiet.curated_impact.nodes, 0);
    assert_eq!(quiet.curated_impact.edges, 0);
    // Its own membership is the only curated record that names it.
    assert_eq!(quiet.curated_impact.topic_memberships, 1);

    let preview = db.preview_source_forget(&owner, &src, "forget").unwrap();
    assert_eq!(
        preview.curated_impact,
        CuratedForgetImpact {
            nodes: 1,
            edges: 2,
            topic_memberships: 3,
        }
    );

    // Curated state that changes between preview and confirm is refused: the
    // preview was bound to a different set of concealed records.
    publish(
        &db,
        &topic.id,
        "gen:impact-2",
        &[("shard-a", vec![upsert("forget-impact/fact/late", &src, 2)])],
    );
    assert!(matches!(
        db.confirm_source_forget(
            &owner,
            &src,
            &preview.one_time_token,
            &preview.preview_sha256
        ),
        Err(StateError::MemoryDenied)
    ));
    assert!(!db.source_is_redacted(&src).unwrap());

    let preview = db.preview_source_forget(&owner, &src, "forget").unwrap();
    assert_eq!(preview.curated_impact.nodes, 2);
    let (nodes_before, edges_before, memberships_before) = visible(&db);
    db.confirm_source_forget(
        &owner,
        &src,
        &preview.one_time_token,
        &preview.preview_sha256,
    )
    .unwrap();
    let (nodes_after, edges_after, memberships_after) = visible(&db);
    // The previewed numbers are exactly what disappears from the readers.
    assert_eq!(nodes_before - nodes_after, preview.curated_impact.nodes);
    assert_eq!(edges_before - edges_after, preview.curated_impact.edges);
    assert_eq!(
        memberships_before - memberships_after,
        preview.curated_impact.topic_memberships
    );
    assert_eq!((nodes_after, edges_after, memberships_after), (2, 1, 1));
}
