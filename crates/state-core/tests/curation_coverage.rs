use mind_place_state::SourceScope;
use mind_place_state::{
    AssertionSource, AttrValue, CnfRecord, CuratedEdgeRel, CuratedNodeKind, CuratedNodeStatus,
    CurationProfile, EvidenceSpan, NewCurationGeneration, NewTopic, NewTopicMembership,
    SourceDescriptor, SourceKey, StateStore, TopicIndexRequest, TopicMemberKind, TopicMemberRole,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::collections::BTreeSet;

fn setup_store() -> (tempfile::TempDir, StateStore) {
    let dir = tempfile::tempdir().unwrap();
    let store = StateStore::open(&dir.path().join("state.sqlite3")).unwrap();
    (dir, store)
}

fn sha_hex(text: &str) -> String {
    format!("sha256:{:x}", Sha256::digest(text.as_bytes()))
}

#[test]
fn coverage_counts_distinguish_staged_published_retired_and_edges() {
    let (_dir, store) = setup_store();
    let topic = store
        .create_topic(&NewTopic {
            id: "topic:v1:alpha",
            slug: "alpha",
            name: "Alpha Project",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();

    let s1 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("conv-1"),
        })
        .unwrap();
    let s2 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("conv-2"),
        })
        .unwrap();
    let s3 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("conv-3"),
        })
        .unwrap();

    for (idx, src) in [&s1, &s2, &s3].into_iter().enumerate() {
        store
            .add_topic_membership(&NewTopicMembership {
                id: &format!("tm:v1:{idx}"),
                topic_id: &topic.id,
                member_kind: TopicMemberKind::Source,
                member_id: src,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(src),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
    }

    // Initially all 3 sources are uncovered.
    let initial = store.topic_coverage("alpha").unwrap();
    assert_eq!(initial.total_sources, 3);
    assert_eq!(initial.covered_sources, 0);
    assert_eq!(initial.uncovered_sources, 3);
    assert_eq!(initial.published_nodes, 0);

    // Stage one generation covering s1 + s2 via node & edge. Staged work must NOT count yet.
    let gen1 = store
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:v1:1",
            topic_id: &topic.id,
            run_id: "run-1",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet"),
            base_generation_id: None,
        })
        .unwrap();
    store
        .append_staged_ops(
            &gen1.id,
            "shard-1",
            &[
                CnfRecord::Upsert {
                    key: "alpha/entity/service-a".into(),
                    kind: CuratedNodeKind::Entity,
                    title: "Service A".into(),
                    summary: "Core service".into(),
                    body: None,
                    attrs: BTreeMap::from([("tier".into(), AttrValue::Integer(1))]),
                    aliases: vec!["SvcA".into()],
                    evidence: vec![EvidenceSpan {
                        src: s1.clone(),
                        msg: 0,
                        span: [0, 9],
                        sha: sha_hex("Service A"),
                        quote: Some("Service A".into()),
                    }],
                    confidence: Some(0.95),
                    base_rev: 0,
                },
                CnfRecord::Upsert {
                    key: "alpha/decision/use-sqlcipher".into(),
                    kind: CuratedNodeKind::Decision,
                    title: "Use SQLCipher".into(),
                    summary: "Encrypt state".into(),
                    body: None,
                    attrs: BTreeMap::new(),
                    aliases: vec![],
                    evidence: vec![EvidenceSpan {
                        src: s2.clone(),
                        msg: 1,
                        span: [0, 13],
                        sha: sha_hex("Use SQLCipher"),
                        quote: Some("Use SQLCipher".into()),
                    }],
                    confidence: Some(0.9),
                    base_rev: 0,
                },
                CnfRecord::Link {
                    from: "alpha/entity/service-a".into(),
                    rel: CuratedEdgeRel::Supports,
                    to: "alpha/decision/use-sqlcipher".into(),
                    evidence: vec![EvidenceSpan {
                        src: s2.clone(),
                        msg: 1,
                        span: [0, 13],
                        sha: sha_hex("Use SQLCipher"),
                        quote: None,
                    }],
                    confidence: Some(0.85),
                },
            ],
        )
        .unwrap();

    let still_staged = store.topic_coverage(&topic.id).unwrap();
    assert_eq!(still_staged.covered_sources, 0);
    assert_eq!(still_staged.uncovered_sources, 3);

    store.publish_generation(&gen1.id).unwrap();

    let published = store.topic_coverage("alpha").unwrap();
    assert_eq!(published.total_sources, 3);
    assert_eq!(published.covered_sources, 2);
    assert_eq!(published.uncovered_sources, 1);
    assert_eq!(published.published_nodes, 2);
    assert_eq!(published.active_edges, 1);
    let covered_map: BTreeMap<_, _> = published
        .members
        .iter()
        .map(|m| (m.source_id.clone(), m.covered))
        .collect();
    assert_eq!(covered_map[&s1], true);
    assert_eq!(covered_map[&s2], true);
    assert_eq!(covered_map[&s3], false);

    // Compact index obeys include_summaries & pagination & hides evidence quotes.
    let page1 = store
        .topic_index(
            &TopicIndexRequest {
                topic: "alpha".into(),
                include_summaries: false,
                include_superseded: false,
                kind: None,
                offset: 0,
                limit: 1,
            },
            SourceScope::All,
        )
        .unwrap();
    assert_eq!(page1.total_nodes, 2);
    assert_eq!(page1.returned_nodes, 1);
    assert_eq!(page1.next_offset, Some(1));
    assert_eq!(page1.nodes[0].canonical_key, "alpha/decision/use-sqlcipher");
    assert_eq!(page1.nodes[0].summary, None);

    let page2 = store
        .topic_index(
            &TopicIndexRequest {
                topic: "alpha".into(),
                include_summaries: true,
                include_superseded: false,
                kind: Some(CuratedNodeKind::Entity),
                offset: 0,
                limit: 10,
            },
            SourceScope::All,
        )
        .unwrap();
    assert_eq!(page2.total_nodes, 1);
    assert_eq!(page2.next_offset, None);
    assert_eq!(page2.nodes[0].summary.as_deref(), Some("Core service"));
    assert_eq!(page2.nodes[0].aliases, vec!["SvcA".to_string()]);
    assert_eq!(page2.nodes[0].status, CuratedNodeStatus::Active);
}

#[test]
fn topic_index_and_coverage_hide_out_of_scope_sources_and_load_snapshot() {
    let (_dir, store) = setup_store();
    let topic = store
        .create_topic(&NewTopic {
            id: "topic:v1:beta",
            slug: "beta",
            name: "Beta",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let other_topic = store
        .create_topic(&NewTopic {
            id: "topic:v1:gamma",
            slug: "gamma",
            name: "Gamma",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let s1 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("c-visible"),
        })
        .unwrap();
    let s2 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("c-secret"),
        })
        .unwrap();
    for (idx, src) in [&s1, &s2].into_iter().enumerate() {
        store
            .add_topic_membership(&NewTopicMembership {
                id: &format!("tm:v1:b-{idx}"),
                topic_id: &topic.id,
                member_kind: TopicMemberKind::Source,
                member_id: src,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(src),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
    }

    let gen1 = store
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:v1:beta",
            topic_id: &topic.id,
            run_id: "run-b",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet"),
            base_generation_id: None,
        })
        .unwrap();
    store
        .append_staged_ops(
            &gen1.id,
            "shard-1",
            &[
                CnfRecord::Upsert {
                    key: "beta/fact/visible".into(),
                    kind: CuratedNodeKind::Fact,
                    title: "Visible fact".into(),
                    summary: "From s1".into(),
                    body: None,
                    attrs: BTreeMap::new(),
                    aliases: vec!["VisFact".into()],
                    evidence: vec![EvidenceSpan {
                        src: s1.clone(),
                        msg: 0,
                        span: [0, 7],
                        sha: sha_hex("Visible"),
                        quote: None,
                    }],
                    confidence: None,
                    base_rev: 0,
                },
                CnfRecord::Upsert {
                    key: "beta/fact/secret".into(),
                    kind: CuratedNodeKind::Fact,
                    title: "Secret fact".into(),
                    summary: "From s2".into(),
                    body: None,
                    attrs: BTreeMap::new(),
                    aliases: vec![],
                    evidence: vec![EvidenceSpan {
                        src: s2.clone(),
                        msg: 0,
                        span: [0, 6],
                        sha: sha_hex("Secret"),
                        quote: None,
                    }],
                    confidence: None,
                    base_rev: 0,
                },
            ],
        )
        .unwrap();
    store.publish_generation(&gen1.id).unwrap();

    let gen_gamma = store
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:v1:gamma",
            topic_id: &other_topic.id,
            run_id: "run-g",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet"),
            base_generation_id: None,
        })
        .unwrap();
    store
        .append_staged_ops(
            &gen_gamma.id,
            "shard-1",
            &[CnfRecord::Upsert {
                key: "gamma/fact/other".into(),
                kind: CuratedNodeKind::Fact,
                title: "Other fact".into(),
                summary: "Gamma only".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: s1.clone(),
                    msg: 0,
                    span: [0, 5],
                    sha: sha_hex("Other"),
                    quote: None,
                }],
                confidence: None,
                base_rev: 0,
            }],
        )
        .unwrap();
    store.publish_generation(&gen_gamma.id).unwrap();

    // Scoped to [s1] sees ONLY s1 & visible node.
    let scoped = store
        .topic_index(
            &TopicIndexRequest {
                topic: "beta".into(),
                include_summaries: true,
                include_superseded: false,
                kind: None,
                offset: 0,
                limit: 50,
            },
            SourceScope::Only(&BTreeSet::from([s1.clone()])),
        )
        .unwrap();
    assert_eq!(scoped.coverage.total_sources, 1);
    assert_eq!(scoped.coverage.covered_sources, 1);
    assert_eq!(scoped.coverage.published_nodes, 1);
    assert_eq!(scoped.nodes.len(), 1);
    assert_eq!(scoped.nodes[0].canonical_key, "beta/fact/visible");
    assert_eq!(scoped.nodes[0].source_ids, vec![s1.clone()]);

    let snapshot = store.published_topic_curation_snapshot("beta").unwrap();
    assert_eq!(snapshot.active_source_ids.len(), 2);
    assert!(snapshot.nodes_by_key.contains_key("beta/fact/visible"));
    assert!(snapshot.other_topic_keys.contains("gamma/fact/other"));
}

#[cfg(feature = "sqlcipher-preview")]
#[test]
fn topic_index_and_coverage_hide_redacted_sources_in_vault() {
    let dir = tempfile::tempdir().unwrap();
    let security =
        mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
    security.initialize(b"synthetic-coverage-test").unwrap();
    let lease = security.require_unlocked().unwrap();
    let store = StateStore::open_encrypted(
        &dir.path().join("state.sqlite3"),
        [0x52; 32],
        &security,
        lease,
    )
    .unwrap();
    let topic = store
        .create_topic(&NewTopic {
            id: "topic:v1:vault",
            slug: "vault",
            name: "Vault Topic",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let s1 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("v-vis"),
        })
        .unwrap();
    let s2 = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "mind-place-chatgpt-archive-v1",
            source_kind: "conversation",
            key: SourceKey::External("v-sec"),
        })
        .unwrap();
    for (idx, src) in [&s1, &s2].into_iter().enumerate() {
        store
            .add_topic_membership(&NewTopicMembership {
                id: &format!("tm:v1:v-{idx}"),
                topic_id: &topic.id,
                member_kind: TopicMemberKind::Source,
                member_id: src,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(src),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
    }
    let gen1 = store
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:v1:vault",
            topic_id: &topic.id,
            run_id: "run-v",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet"),
            base_generation_id: None,
        })
        .unwrap();
    store
        .append_staged_ops(
            &gen1.id,
            "shard-1",
            &[
                CnfRecord::Upsert {
                    key: "vault/fact/visible".into(),
                    kind: CuratedNodeKind::Fact,
                    title: "Visible".into(),
                    summary: "s1".into(),
                    body: None,
                    attrs: BTreeMap::new(),
                    aliases: vec![],
                    evidence: vec![EvidenceSpan {
                        src: s1.clone(),
                        msg: 0,
                        span: [0, 7],
                        sha: sha_hex("Visible"),
                        quote: None,
                    }],
                    confidence: None,
                    base_rev: 0,
                },
                CnfRecord::Upsert {
                    key: "vault/fact/secret".into(),
                    kind: CuratedNodeKind::Fact,
                    title: "Secret".into(),
                    summary: "s2".into(),
                    body: None,
                    attrs: BTreeMap::new(),
                    aliases: vec![],
                    evidence: vec![EvidenceSpan {
                        src: s2.clone(),
                        msg: 0,
                        span: [0, 6],
                        sha: sha_hex("Secret"),
                        quote: None,
                    }],
                    confidence: None,
                    base_rev: 0,
                },
            ],
        )
        .unwrap();
    store.publish_generation(&gen1.id).unwrap();

    let admin_secret = "b".repeat(64);
    store
        .issue_client(
            "client:v1:admin",
            "Owner Admin",
            &admin_secret,
            &[mind_place_state::ClientCapability::Admin],
        )
        .unwrap();
    store
        .redact_source(&admin_secret, &s2, "owner redaction test")
        .unwrap();

    let after_redact = store.topic_coverage("vault").unwrap();
    assert_eq!(after_redact.total_sources, 1);
    assert_eq!(after_redact.covered_sources, 1);
    assert_eq!(after_redact.published_nodes, 1);
    assert_eq!(after_redact.members.len(), 1);
    assert_eq!(after_redact.members[0].source_id, s1);

    let index_after = store
        .topic_index(
            &TopicIndexRequest {
                topic: "vault".into(),
                include_summaries: false,
                include_superseded: false,
                kind: None,
                offset: 0,
                limit: 50,
            },
            SourceScope::All,
        )
        .unwrap();
    assert_eq!(index_after.nodes.len(), 1);
    assert_eq!(index_after.nodes[0].canonical_key, "vault/fact/visible");
}

#[test]
fn plan_mac_key_generates_once_persists_across_reopen_and_fails_closed_on_tamper() {
    let dir = tempfile::tempdir().unwrap();
    let db_path = dir.path().join("state.sqlite3");
    let first_key = {
        let store = StateStore::open(&db_path).unwrap();
        assert!(store.read_plan_mac_key().unwrap().is_none());
        let generated = store.plan_mac_key().unwrap();
        assert_eq!(
            store.plan_mac_key().unwrap().as_slice(),
            generated.as_slice()
        );
        *generated
    };

    let reopened = StateStore::open(&db_path).unwrap();
    assert_eq!(
        reopened.read_plan_mac_key().unwrap().unwrap().as_slice(),
        first_key.as_slice()
    );

    let raw = rusqlite::Connection::open(&db_path).unwrap();
    raw.execute(
        "UPDATE settings SET value_json='\"not-valid-hex\"' WHERE key='curation:plan-mac-key:v1'",
        [],
    )
    .unwrap();
    drop(raw);
    assert!(reopened.read_plan_mac_key().is_err());
}
