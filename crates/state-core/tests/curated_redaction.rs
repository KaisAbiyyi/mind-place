#![cfg(feature = "sqlcipher-preview")]
//! MP-R1-WP03-F2: curated edge/node reads conceal everything tied to a
//! redacted source. Redaction is refused on plaintext state, so this runs on a
//! SQLCipher vault with synthetic keys (CI: `SQLCipher / ubuntu-24.04` and
//! `SQLCipher / windows-2022`).
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, AttrValue, ClientCapability as Cap, CnfRecord, CuratedEdgeRel,
    CuratedNodeKind, CurationProfile, EvidenceSpan, NewCurationGeneration, NewTopic,
    SourceDescriptor, SourceKey, StateStore,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;

fn span(src: &str, tag: &str) -> EvidenceSpan {
    let digest = format!("{:x}", Sha256::digest(tag.as_bytes()));
    EvidenceSpan {
        src: src.to_owned(),
        msg: 0,
        span: [0, 8],
        sha: format!("b3:{digest}"),
        quote: None,
    }
}

fn fact(key: &str, src: &str) -> CnfRecord {
    CnfRecord::Upsert {
        key: key.into(),
        kind: CuratedNodeKind::Fact,
        title: key.into(),
        summary: format!("Summary of {key}"),
        body: None,
        attrs: BTreeMap::<String, AttrValue>::new(),
        aliases: vec![],
        evidence: vec![span(src, key)],
        confidence: None,
        base_rev: 0,
    }
}

fn link(from: &str, to: &str, src: &str) -> CnfRecord {
    CnfRecord::Link {
        from: from.into(),
        rel: CuratedEdgeRel::RelatedTo,
        to: to.into(),
        evidence: vec![span(src, &format!("{from}->{to}"))],
        confidence: None,
    }
}

fn stage_publish(db: &StateStore, topic_id: &str, id: &str, records: &[CnfRecord]) {
    db.create_staged_generation(&NewCurationGeneration {
        id,
        topic_id,
        run_id: id,
        profile: CurationProfile::Detailed,
        asserted_by: AssertionSource::User,
        model_id: None,
        base_generation_id: None,
    })
    .unwrap();
    db.append_staged_ops(id, "shard-0", records).unwrap();
    db.publish_generation(id).unwrap();
}

#[test]
fn edge_list_conceals_edges_tied_to_a_redacted_source() {
    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    fs::create_dir_all(&vault_root).unwrap();
    fs::write(vault_root.join("vault-v1.json"), b"{}").unwrap();
    let db_path = vault_root.join("state.sqlite3");
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic curated redaction secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let db = StateStore::open_encrypted(&db_path, [0x37u8; 32], &gate, lease).unwrap();

    let secret = db
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "redaction",
            source_kind: "conversation",
            key: SourceKey::External("secret"),
        })
        .unwrap();
    let clean = db
        .register_source(&SourceDescriptor {
            provider: "claude",
            source_namespace: "redaction",
            source_kind: "conversation",
            key: SourceKey::External("clean"),
        })
        .unwrap();
    let topic = db
        .create_topic(&NewTopic {
            id: "topic:redaction",
            slug: "redaction",
            name: "Redaction",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();

    // Nodes: `tainted` cites the secret source; `old-secret` cites it only in
    // its FIRST revision (the latest revision is clean); the rest are clean.
    stage_publish(
        &db,
        &topic.id,
        "gen:nodes",
        &[
            fact("redaction/fact/tainted", &secret),
            fact("redaction/fact/old-secret", &secret),
            fact("redaction/fact/clean-a", &clean),
            fact("redaction/fact/clean-b", &clean),
            fact("redaction/fact/clean-c", &clean),
        ],
    );
    stage_publish(
        &db,
        &topic.id,
        "gen:patch",
        &[CnfRecord::Patch {
            key: "redaction/fact/old-secret".into(),
            title: None,
            summary: Some("Now sourced from a clean conversation".into()),
            body: None,
            clear_body: false,
            attrs: None,
            aliases: None,
            evidence: vec![span(&clean, "old-secret-rev2")],
            confidence: None,
            base_rev: 1,
        }],
    );
    // Edges (all but `visible` must disappear after redaction):
    //  - own evidence cites the secret source (both ends clean);
    //  - clean evidence, `from` node cites the secret source;
    //  - clean evidence, `to` node cites the secret source;
    //  - clean evidence, `to` node cited the secret source only in an old revision;
    //  - control: clean evidence and clean ends.
    stage_publish(
        &db,
        &topic.id,
        "gen:edges",
        &[
            link("redaction/fact/clean-a", "redaction/fact/clean-b", &secret),
            link("redaction/fact/tainted", "redaction/fact/clean-b", &clean),
            link("redaction/fact/clean-c", "redaction/fact/tainted", &clean),
            link(
                "redaction/fact/clean-c",
                "redaction/fact/old-secret",
                &clean,
            ),
            link("redaction/fact/clean-a", "redaction/fact/clean-c", &clean),
        ],
    );

    let before = db.list_topic_curated_edges(&topic.id, true, 50).unwrap();
    assert_eq!(before.len(), 5);
    assert_eq!(
        db.list_topic_curated_nodes(&topic.id, true, 50)
            .unwrap()
            .len(),
        5
    );

    let owner_token = "b".repeat(64);
    db.issue_client("client:v1:owner", "Owner", &owner_token, &[Cap::Admin])
        .unwrap();
    db.redact_source(&owner_token, &secret, "Privacy request")
        .unwrap();

    let after = db.list_topic_curated_edges(&topic.id, true, 50).unwrap();
    assert_eq!(
        after.len(),
        1,
        "only the clean control edge may stay visible: {after:?}"
    );
    assert_eq!(after[0].from_key, "redaction/fact/clean-a");
    assert_eq!(after[0].to_key, "redaction/fact/clean-c");
    // No visible edge, node or revision history leaks the secret source.
    for edge in &after {
        assert!(edge.evidence.iter().all(|e| e.src != secret));
    }
    assert!(db
        .get_curated_node("redaction/fact/tainted")
        .unwrap()
        .is_none());
    assert!(db
        .get_curated_node("redaction/fact/old-secret")
        .unwrap()
        .is_none());
    assert!(db
        .curated_node_revisions("redaction/fact/old-secret")
        .unwrap()
        .is_empty());
    let visible: Vec<String> = db
        .list_topic_curated_nodes(&topic.id, true, 50)
        .unwrap()
        .into_iter()
        .map(|n| n.canonical_key)
        .collect();
    assert_eq!(
        visible,
        vec![
            "redaction/fact/clean-a".to_owned(),
            "redaction/fact/clean-b".to_owned(),
            "redaction/fact/clean-c".to_owned()
        ]
    );
    // Concealment is read-time only: the immutable curated state is intact.
    assert!(db.verify_curated_integrity().unwrap().is_consistent());
}
