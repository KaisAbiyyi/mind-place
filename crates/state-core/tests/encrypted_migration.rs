#![cfg(feature = "sqlcipher-preview")]
//! MP-R1-WP03: Encrypted fixture-vault v9 -> v10 forward migration with
//! verified encrypted backup outside the vault root.
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability as Cap, CnfRecord, CuratedNodeKind, CurationProfile,
    EvidenceSpan, NewCurationGeneration, NewTopic, NewTopicMembership, SourceDescriptor, SourceKey,
    StateError, StateStore, TopicMemberKind, TopicMemberRole, APPLICATION_ID, SCHEMA_VERSION,
};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fs;

/// An encrypted v9 state database, written directly with the given key.
fn seed_encrypted_v9(db_path: &std::path::Path, key: &[u8; 32]) {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .unwrap();
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .unwrap();
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    for (version, sql) in [
        (1, include_str!("../src/schema_v1.sql")),
        (2, include_str!("../src/schema_v2.sql")),
        (3, include_str!("../src/schema_v3.sql")),
        (4, include_str!("../src/schema_v4.sql")),
        (5, include_str!("../src/schema_v5.sql")),
        (6, include_str!("../src/schema_v6.sql")),
        (7, include_str!("../src/schema_v7.sql")),
        (8, include_str!("../src/schema_v8.sql")),
        (9, include_str!("../src/schema_v9.sql")),
    ] {
        conn.execute_batch(sql).unwrap();
        let checksum = format!("{:x}", Sha256::digest(sql.as_bytes()));
        conn.execute(
            "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
            rusqlite::params![version, checksum],
        )
        .unwrap();
    }
    conn.execute(
        "INSERT INTO projects(id,name) VALUES('proj:vault','Vault Project')",
        [],
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 9).unwrap();
}

/// MP-R1-WP03-F1: callers can ask whether a migration is needed (read-only)
/// instead of discovering it from a failed open, and the answer never changes
/// the database.
#[test]
fn encrypted_schema_status_reports_position_without_migrating() {
    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    fs::create_dir_all(&vault_root).unwrap();
    let db_path = vault_root.join("state.sqlite3");
    let key = [0x43u8; 32];
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic schema status secret").unwrap();
    let lease = gate.require_unlocked().unwrap();

    // No database: nothing to migrate, and nothing is created by asking.
    assert_eq!(
        StateStore::encrypted_schema_status(&db_path, key, &gate, lease).unwrap(),
        None
    );
    assert!(!db_path.exists());

    seed_encrypted_v9(&db_path, &key);
    let status = StateStore::encrypted_schema_status(&db_path, key, &gate, lease)
        .unwrap()
        .unwrap();
    assert_eq!((status.current_version, status.target_version), (9, 11));
    assert!(status.migration_required());
    // Idempotent and non-mutating: still v9, ordinary open still refuses.
    assert_eq!(
        StateStore::encrypted_schema_status(&db_path, key, &gate, lease).unwrap(),
        Some(status)
    );
    assert!(matches!(
        StateStore::open_encrypted(&db_path, key, &gate, lease),
        Err(StateError::MigrationRequired { .. })
    ));

    // A wrong key is an error, never "no migration needed".
    assert!(StateStore::encrypted_schema_status(&db_path, [0x44u8; 32], &gate, lease).is_err());

    let backup = dir.path().join("status-backup.sqlite3");
    StateStore::migrate_encrypted_with_backup(&db_path, key, &gate, lease, &backup).unwrap();
    let after = StateStore::encrypted_schema_status(&db_path, key, &gate, lease)
        .unwrap()
        .unwrap();
    assert_eq!(after.current_version, SCHEMA_VERSION);
    assert!(!after.migration_required());
}

#[test]
fn encrypted_fixture_vault_migrates_v9_to_v10_with_encrypted_backup_only() {
    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    fs::create_dir_all(&vault_root).unwrap();
    fs::write(vault_root.join("vault-v1.json"), b"{}").unwrap();
    let db_path = vault_root.join("state.sqlite3");
    let key = [0x42u8; 32];

    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic encrypted migration secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();

    seed_encrypted_v9(&db_path, &key);

    // Ordinary `open_encrypted` refuses silent upgrade and surfaces explicit migration-required code.
    let err = StateStore::open_encrypted(&db_path, key, &gate, lease).unwrap_err();
    assert!(matches!(
        err,
        StateError::MigrationRequired {
            current: 9,
            target: 11
        }
    ));
    assert_eq!(err.code(), "MP_STATE_MIGRATION_REQUIRED");
    assert!(!vault_root.join("state-backups").exists());

    // Backup inside vault root is refused to preserve vault backup inventory rules.
    assert!(matches!(
        StateStore::migrate_encrypted_with_backup(
            &db_path,
            key,
            &gate,
            lease,
            vault_root.join("backup-inside.sqlite3"),
        ),
        Err(StateError::UnsafePath)
    ));

    let backup_path = dir.path().join("state-v9-encrypted-backup.sqlite3");
    let upgraded =
        StateStore::migrate_encrypted_with_backup(&db_path, key, &gate, lease, &backup_path)
            .unwrap();
    assert_eq!(SCHEMA_VERSION, 11);
    assert!(!vault_root.join("state-backups").exists());

    let backup_bytes = fs::read(&backup_path).unwrap();
    assert!(!backup_bytes.starts_with(b"SQLite format 3\0"));
    assert!(!backup_bytes
        .windows(b"Vault Project".len())
        .any(|w| w == b"Vault Project"));

    assert_eq!(
        upgraded.get_project("proj:vault").unwrap().unwrap().name,
        "Vault Project"
    );
    assert!(
        upgraded
            .get_topic("proj:vault")
            .unwrap()
            .unwrap()
            .is_project
    );

    let reopened = StateStore::open_encrypted(&db_path, key, &gate, lease).unwrap();
    let src = reopened
        .register_source(&SourceDescriptor {
            provider: "claude",
            source_namespace: "vault",
            source_kind: "conversation",
            key: SourceKey::External("vault-conv"),
        })
        .unwrap();
    let topic = reopened
        .create_topic(&NewTopic {
            id: "topic:vault-notes",
            slug: "vault-notes",
            name: "Vault Notes",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    let gen = reopened
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:vault-1",
            topic_id: &topic.id,
            run_id: "run:vault-1",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-haiku-5.5"),
            base_generation_id: None,
        })
        .unwrap();
    reopened
        .append_staged_ops(
            &gen.id,
            "shard-0",
            &[CnfRecord::Upsert {
                key: "vault-notes/fact/encrypted-ok".into(),
                kind: CuratedNodeKind::Fact,
                title: "Encrypted OK".into(),
                summary: "Curated state works inside encrypted vault.".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: src.clone(),
                    msg: 0,
                    span: [0, 8],
                    sha: format!("b3:{}", "c".repeat(64)),
                    quote: None,
                }],
                confidence: Some(0.9),
                base_rev: 0,
            }],
        )
        .unwrap();
    reopened.publish_generation(&gen.id).unwrap();
    assert!(reopened
        .export_topic_markdown("vault-notes")
        .unwrap()
        .markdown
        .contains("Encrypted OK"));

    // Pending staged generation referencing a source before redaction.
    let pending = reopened
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:vault-pending",
            topic_id: &topic.id,
            run_id: "run:vault-pending",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-haiku-5.5"),
            base_generation_id: Some(&gen.id),
        })
        .unwrap();
    reopened
        .append_staged_ops(
            &pending.id,
            "shard-0",
            &[CnfRecord::Upsert {
                key: "vault-notes/fact/pending-before-redaction".into(),
                kind: CuratedNodeKind::Fact,
                title: "Pending secret".into(),
                summary: "Should fail publish after source redaction.".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: src.clone(),
                    msg: 0,
                    span: [0, 8],
                    sha: format!("b3:{}", "c".repeat(64)),
                    quote: None,
                }],
                confidence: Some(0.9),
                base_rev: 0,
            }],
        )
        .unwrap();

    // Also attach topic membership before redaction so concealment can be verified.
    reopened
        .add_topic_membership(&NewTopicMembership {
            id: "tmem:vault-src",
            topic_id: &topic.id,
            member_kind: TopicMemberKind::Source,
            member_id: &src,
            role: TopicMemberRole::Primary,
            asserted_by: AssertionSource::User,
            epistemic_origin: "explicit",
            evidence_source_ref: Some(&src),
            evidence_locator: Some("msg 0"),
            confidence: None,
        })
        .unwrap();

    let owner_token = "a".repeat(64);
    reopened
        .issue_client("client:v1:owner", "Owner", &owner_token, &[Cap::Admin])
        .unwrap();
    reopened
        .redact_source(&owner_token, &src, "Privacy request")
        .unwrap();

    // Redacted source cannot be cited in new staged ops, published, or linked in memberships.
    let after = reopened
        .create_staged_generation(&NewCurationGeneration {
            id: "gen:vault-after-redact",
            topic_id: &topic.id,
            run_id: "run:vault-after-redact",
            profile: CurationProfile::Brief,
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-haiku-5.5"),
            base_generation_id: Some(&gen.id),
        })
        .unwrap();
    assert!(matches!(
        reopened.append_staged_ops(
            &after.id,
            "shard-0",
            &[CnfRecord::Upsert {
                key: "vault-notes/fact/post-redaction".into(),
                kind: CuratedNodeKind::Fact,
                title: "Blocked".into(),
                summary: "Should be denied.".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: src.clone(),
                    msg: 0,
                    span: [0, 8],
                    sha: format!("b3:{}", "c".repeat(64)),
                    quote: None,
                }],
                confidence: Some(0.8),
                base_rev: 0,
            }],
        ),
        Err(StateError::MemoryDenied)
    ));
    assert!(matches!(
        reopened.publish_generation(&pending.id),
        Err(StateError::MemoryDenied)
    ));
    assert!(matches!(
        reopened.add_topic_membership(&NewTopicMembership {
            id: "tmem:vault-src-blocked",
            topic_id: &topic.id,
            member_kind: TopicMemberKind::Source,
            member_id: &src,
            role: TopicMemberRole::Member,
            asserted_by: AssertionSource::User,
            epistemic_origin: "explicit",
            evidence_source_ref: Some(&src),
            evidence_locator: None,
            confidence: None,
        }),
        Err(StateError::MemoryDenied)
    ));

    // Read & Markdown export surfaces conceal already-accepted records tied to the redacted source.
    assert!(reopened
        .get_curated_node("vault-notes/fact/encrypted-ok")
        .unwrap()
        .is_none());
    assert!(reopened
        .list_topic_curated_nodes(&topic.id, true, 50)
        .unwrap()
        .is_empty());
    assert!(reopened
        .curated_node_revisions("vault-notes/fact/encrypted-ok")
        .unwrap()
        .is_empty());
    assert!(reopened
        .list_topic_memberships(&topic.id, true, 50)
        .unwrap()
        .is_empty());
    let exported = reopened.export_topic_markdown("vault-notes").unwrap();
    assert_eq!(exported.accepted_node_count, 0);
    assert!(!exported.markdown.contains("Encrypted OK"));
}

fn seed_encrypted_v10_rich(db_path: &std::path::Path, key: &[u8; 32]) {
    let conn = Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .unwrap();
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    conn.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .unwrap();
    conn.pragma_update(None, "application_id", APPLICATION_ID)
        .unwrap();
    conn.pragma_update(None, "foreign_keys", "ON").unwrap();
    for (version, sql) in [
        (1, include_str!("../src/schema_v1.sql")),
        (2, include_str!("../src/schema_v2.sql")),
        (3, include_str!("../src/schema_v3.sql")),
        (4, include_str!("../src/schema_v4.sql")),
        (5, include_str!("../src/schema_v5.sql")),
        (6, include_str!("../src/schema_v6.sql")),
        (7, include_str!("../src/schema_v7.sql")),
        (8, include_str!("../src/schema_v8.sql")),
        (9, include_str!("../src/schema_v9.sql")),
        (10, include_str!("../src/schema_v10.sql")),
    ] {
        conn.execute_batch(sql).unwrap();
        let checksum = format!("{:x}", Sha256::digest(sql.as_bytes()));
        conn.execute(
            "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
            rusqlite::params![version, checksum],
        )
        .unwrap();
    }
    let src_1 = mind_place_state::canonical_source_id(&SourceDescriptor {
        provider: "chatgpt",
        source_namespace: "ns",
        source_kind: "conversation",
        key: SourceKey::External("c1"),
    })
    .unwrap();
    let src_2 = mind_place_state::canonical_source_id(&SourceDescriptor {
        provider: "chatgpt",
        source_namespace: "ns",
        source_kind: "conversation",
        key: SourceKey::External("c2"),
    })
    .unwrap();
    let src_3 = mind_place_state::canonical_source_id(&SourceDescriptor {
        provider: "chatgpt",
        source_namespace: "ns",
        source_kind: "conversation",
        key: SourceKey::External("c3"),
    })
    .unwrap();
    conn.execute(
        "INSERT INTO source_identities(id,provider,source_namespace,source_kind,key_type,source_key)
         VALUES(?1,'chatgpt','ns','conversation','external','c1'),
               (?2,'chatgpt','ns','conversation','external','c2'),
               (?3,'chatgpt','ns','conversation','external','c3')",
        rusqlite::params![src_1, src_2, src_3],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO topics(id,slug,name,is_project,created_at,updated_at)
         VALUES('topic:v1:existing','existing','Existing Topic',0,1,1)",
        [],
    )
    .unwrap();
    // Active, superseded (self-FK), and retracted memberships across topic_memberships rebuild.
    conn.execute(
        "INSERT INTO topic_memberships(id,topic_id,member_kind,member_id,source_ref,role,asserted_by,epistemic_origin,evidence_source_ref,status,superseded_by,valid_from_ms,valid_until_ms,recorded_at_ms)
         VALUES('tm:active-1','topic:v1:existing','source',?1,?1,'primary','user','explicit',?1,'active',NULL,3,NULL,3)",
        rusqlite::params![src_1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO topic_memberships(id,topic_id,member_kind,member_id,source_ref,role,asserted_by,epistemic_origin,evidence_source_ref,status,superseded_by,valid_from_ms,valid_until_ms,recorded_at_ms)
         VALUES('tm:old-sup','topic:v1:existing','source',?1,?1,'member','user','explicit',?1,'superseded','tm:active-1',1,2,1)",
        rusqlite::params![src_1],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO topic_memberships(id,topic_id,member_kind,member_id,source_ref,role,asserted_by,epistemic_origin,evidence_source_ref,status,superseded_by,valid_from_ms,valid_until_ms,recorded_at_ms)
         VALUES('tm:retracted-1','topic:v1:existing','source',?1,?1,'member','user','explicit',?1,'retracted',NULL,1,4,1)",
        rusqlite::params![src_2],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO curation_generations(id,topic_id,run_id,profile,asserted_by,model_id,status,created_at_ms)
         VALUES('gen:v1:v10-staged','topic:v1:existing','run:v1:v10-staged','brief','model','worker','staged',10)",
        [],
    )
    .unwrap();
    conn.pragma_update(None, "user_version", 10).unwrap();
}

#[test]
fn p9_encrypted_v10_to_v11_upgrade_with_backup_preserves_memberships_and_refuses_v12() {
    let dir = tempfile::tempdir().unwrap();
    let vault_root = dir.path().join("vault");
    fs::create_dir_all(&vault_root).unwrap();
    let db_path = vault_root.join("state.sqlite3");
    let key = [0x61u8; 32];
    let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic p9 v10 encrypted secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();

    seed_encrypted_v10_rich(&db_path, &key);

    let status = StateStore::encrypted_schema_status(&db_path, key, &gate, lease)
        .unwrap()
        .unwrap();
    assert_eq!((status.current_version, status.target_version), (10, 11));
    assert!(status.migration_required());
    assert!(matches!(
        StateStore::open_encrypted(&db_path, key, &gate, lease),
        Err(StateError::MigrationRequired {
            current: 10,
            target: 11
        })
    ));

    let backup = dir.path().join("v10-backup.sqlite3");
    StateStore::migrate_encrypted_with_backup(&db_path, key, &gate, lease, &backup).unwrap();

    // Backup holds the intact encrypted v10 schema.
    let backup_status = StateStore::encrypted_schema_status(&backup, key, &gate, lease)
        .unwrap()
        .unwrap();
    assert_eq!(
        (backup_status.current_version, backup_status.target_version),
        (10, 11)
    );

    // Reopen upgraded v11 vault and verify all rows survived the topic_memberships rebuild.
    let store = StateStore::open_encrypted(&db_path, key, &gate, lease).unwrap();
    assert_eq!(
        store.get_topic("topic:v1:existing").unwrap().unwrap().slug,
        "existing"
    );
    let active_only = store
        .list_topic_memberships("topic:v1:existing", false, 50)
        .unwrap();
    assert_eq!(active_only.len(), 1);
    assert_eq!(active_only[0].id, "tm:active-1");
    let all_mems = store
        .list_topic_memberships("topic:v1:existing", true, 50)
        .unwrap();
    assert_eq!(all_mems.len(), 3);

    let extra_src = store
        .register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: "ns",
            source_kind: "conversation",
            key: SourceKey::External("c-extra"),
        })
        .unwrap();
    store
        .append_staged_ops(
            "gen:v1:v10-staged",
            "shard:1",
            &[CnfRecord::Upsert {
                key: "existing/entity/v10-item".into(),
                kind: CuratedNodeKind::Entity,
                title: "V10 Item".into(),
                summary: "V10 item summary".into(),
                body: None,
                attrs: BTreeMap::new(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: extra_src,
                    msg: 0,
                    span: [0, 5],
                    sha: format!("b3:{}", "a".repeat(64)),
                    quote: None,
                }],
                confidence: Some(0.9),
                base_rev: 0,
            }],
        )
        .unwrap();

    // Pre-v11 staged draft has NULL owner and stays reviewable/publishable.
    assert!(store
        .curation_generation_staged_by("gen:v1:v10-staged")
        .unwrap()
        .is_none());
    let detail = store.review_staged_generation("gen:v1:v10-staged").unwrap();
    assert_eq!(detail.staged_by_display_name, None);
    store.publish_generation("gen:v1:v10-staged").unwrap();

    // Close and reopen again to verify durability, plus rebuild_curated_store.
    drop(store);
    let reopened = StateStore::open_encrypted(&db_path, key, &gate, lease).unwrap();
    reopened.rebuild_curated_store().unwrap();
    drop(reopened);

    // A future schema v12 database must fail closed.
    let raw = Connection::open(&db_path).unwrap();
    let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    raw.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
        .unwrap();
    raw.pragma_update(None, "user_version", 12).unwrap();
    drop(raw);
    assert!(matches!(
        StateStore::open_encrypted(&db_path, key, &gate, lease),
        Err(StateError::FutureSchema(12))
    ));
}
