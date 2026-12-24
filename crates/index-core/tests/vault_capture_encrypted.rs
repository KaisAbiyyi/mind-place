#![cfg(feature = "sqlcipher-preview")]
//! Synthetic-only MP-9B encrypted capture fidelity and at-rest regression.
use mind_place_archive::Capture;
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_security::{
    vault::{ContentKind, CryptoVault},
    vault_storage::ImmutableVaultStorage,
    SecurityGate, UnlockLease,
};
use mind_place_state::CipherKey;
use rusqlite::Connection;
use std::fs;

fn capture(at: &str) -> Capture {
    serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "provider": "chatgpt",
        "conversation_id": "123e4567-e89b-12d3-a456-426614174000",
        "source_url": "https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000",
        "title": "Synthetic MP-9B Capture",
        "captured_at": at,
        "capture_method": "manual-dom",
        "completeness": "partial",
        "warnings": ["synthetic DOM fixture"],
        "messages": [{
            "id": "synthetic-1",
            "role": "user",
            "text": "This is entirely synthetic evidence.",
            "format": "plain",
            "attachments": []
        }]
    }))
    .unwrap()
}

#[test]
fn encrypted_archive_roundtrip_deduplicates_and_fails_closed_after_lock() {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-encrypted-archive-secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();

    let first = store.save(capture("2026-10-26T03:00:00Z")).unwrap();
    assert!(!first.unchanged);
    let second = store.save(capture("2026-10-26T03:00:01Z")).unwrap();
    assert!(second.unchanged);
    assert_eq!(first.id, second.id);
    assert_eq!(first.snapshot_id, second.snapshot_id);
    assert_eq!(store.snapshots(&first.id).unwrap().len(), 1);
    let loaded = store.read(&first.id, Some(&first.snapshot_id)).unwrap();
    assert_eq!(
        loaded.capture.messages[0].text,
        "This is entirely synthetic evidence."
    );
    assert_eq!(loaded.summary.snapshot_count, 1);
    let exported = store.export_markdown(&first.id, None).unwrap();
    assert!(
        exported.path.is_empty(),
        "vault must not silently publish plaintext exports"
    );
    assert!(exported
        .markdown
        .contains("This is entirely synthetic evidence."));
    assert!(!root.join("exports").exists());

    let authority = store.open_state_store().unwrap();
    let index = store.open_index_store().unwrap();
    let indexed = index
        .sync_vault_with_check(&store, &authority, || Ok(()))
        .unwrap();
    assert!(
        indexed.chunks > 0,
        "encrypted capture must become searchable"
    );
    let matches = index.search("entirely", false, 20).unwrap();
    assert!(!matches.is_empty());
    assert_eq!(matches[0].archive_id, first.id);
    assert!(!fs::read(root.join("index.sqlite3"))
        .unwrap()
        .starts_with(b"SQLite format 3\0"));

    let bytes = fs::read(root.join("archive-index.sqlite3")).unwrap();
    assert!(!bytes.starts_with(b"SQLite format 3\0"));
    let archives = root.join("archive");
    let shards = fs::read_dir(&archives).unwrap().count();
    assert!(shards > 0);
    gate.lock();
    assert!(store.read(&first.id, None).is_err());
    assert!(store.export_markdown(&first.id, None).is_err());
    assert!(index.search("entirely", false, 20).is_err());
    assert!(store.save(capture("2026-10-26T03:00:02Z")).is_err());
}

/// MP-R1-WP01 phase 2: the vault store uses the shared archive-core identity functions, and the
/// ids are exactly what the earlier inline vault formula produced (golden values).
#[test]
fn vault_store_ids_match_the_shared_identity_golden_values() {
    use sha2::{Digest, Sha256};
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-identity-golden").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    let mut validated = capture("2026-10-26T03:00:00Z");
    mind_place_archive::validate_live_capture(&mut validated).unwrap();
    let receipt = store.save(capture("2026-10-26T03:00:00Z")).unwrap();
    // The pre-phase-2 inline vault formula, kept here as an independent replica.
    let old_id = format!(
        "{:x}",
        Sha256::digest(format!("{}:{}", validated.provider, validated.conversation_id).as_bytes())
    );
    let mut normalized = validated.clone();
    normalized.captured_at.clear();
    let old_snapshot = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&normalized).unwrap())
    );
    assert_eq!(
        receipt.id,
        "ef9e5c9d3760f7fb4396e7fca0d86df9bdbd057e7dbb91d6e55d592b512d6aae"
    );
    assert_eq!(
        receipt.snapshot_id,
        "78eef310f85d994fd6fd65b2f2dda9bd3bc061378afe8fc3eb931ec18568716f"
    );
    assert_eq!(
        (receipt.id.as_str(), receipt.snapshot_id.as_str()),
        (old_id.as_str(), old_snapshot.as_str())
    );
    assert_eq!(
        receipt.id,
        mind_place_archive::archive_id(&validated.provider, &validated.conversation_id)
    );
    assert_eq!(
        receipt.snapshot_id,
        mind_place_archive::snapshot_identity(&validated).unwrap()
    );
}

#[test]
fn unmarked_vault_cannot_create_encrypted_capture_index() {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-encrypted-archive-secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, _, _) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    fs::create_dir(&root).unwrap();
    assert!(VaultCaptureStore::open(&root, vault, &gate, lease).is_err());
    assert!(!root.join("archive-index.sqlite3").exists());
}

fn catalog_key(
    vault: &CryptoVault,
    gate: &SecurityGate,
    lease: UnlockLease,
) -> std::sync::Arc<CipherKey> {
    let key = vault
        .derived_key(gate, lease, b"archive-index/sqlcipher/v1")
        .unwrap();
    let mut raw = [0u8; 32];
    raw.copy_from_slice(key.as_ref());
    CipherKey::new(raw, gate, lease)
}

#[test]
fn interrupted_capture_publication_reuses_only_matching_authenticated_evidence() {
    for mismatched in [true, false] {
        let home = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic-interrupted-capture").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let root = home.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
        let first = store.save(capture("2026-10-26T03:00:00Z")).unwrap();
        drop(store);

        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let key = catalog_key(&vault, &gate, lease);
        {
            let mut db = Connection::open(root.join("archive-index.sqlite3")).unwrap();
            key.unlock(&db).unwrap();
            // The exact durable state after object publication but before the
            // catalog transaction commits: no catalog row was committed.
            // Remove the capture, its current pointer and (schema v3) its
            // origin row atomically; keep the authenticated immutable object.
            let tx = db.transaction().unwrap();
            tx.execute(
                "DELETE FROM vault_current_snapshots
                 WHERE archive_id=?1 AND snapshot_id=?2",
                (&first.id, &first.snapshot_id),
            )
            .unwrap();
            tx.execute(
                "DELETE FROM vault_capture_origin
                 WHERE archive_id=?1 AND snapshot_id=?2",
                (&first.id, &first.snapshot_id),
            )
            .unwrap();
            tx.execute(
                "DELETE FROM vault_captures
                 WHERE archive_id=?1 AND snapshot_id=?2",
                (&first.id, &first.snapshot_id),
            )
            .unwrap();
            tx.commit().unwrap();
        }
        let identity = format!("capture/{}/{}", first.id, first.snapshot_id);
        let storage = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        let mut original = capture("2026-10-26T03:00:00Z");
        mind_place_archive::validate_capture(&mut original).unwrap();
        let object = storage
            .write_immutable(
                &gate,
                lease,
                ContentKind::Archive,
                identity.as_bytes(),
                &serde_json::to_vec(&original).unwrap(),
            )
            .unwrap();
        if mismatched {
            fs::remove_file(&object).unwrap();
            let mut wrong = capture("2026-10-26T03:00:00Z");
            wrong.title = "Different authenticated evidence".into();
            storage
                .write_immutable(
                    &gate,
                    lease,
                    ContentKind::Archive,
                    identity.as_bytes(),
                    &serde_json::to_vec(&wrong).unwrap(),
                )
                .unwrap();
        }
        let ciphertext = fs::read(&object).unwrap();
        drop(storage);
        drop(key);
        drop(vault);
        gate.lock();
        gate.unlock(b"synthetic-interrupted-capture").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
        let result = store.save(capture("2026-10-26T03:00:01Z"));
        if mismatched {
            assert!(result.is_err());
            assert!(store.snapshots(&first.id).unwrap().is_empty());
        } else {
            let recovered = result.unwrap();
            assert_eq!(recovered.snapshot_id, first.snapshot_id);
            assert_eq!(store.snapshots(&first.id).unwrap().len(), 1);
            assert_eq!(
                store.read(&first.id, None).unwrap().capture.captured_at,
                "2026-10-26T03:00:00Z"
            );
            assert!(
                store
                    .save(capture("2026-10-26T03:00:02Z"))
                    .unwrap()
                    .unchanged
            );
        }
        drop(store);
        let audit_vault =
            CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let audit_key = catalog_key(&audit_vault, &gate, lease);
        let db = Connection::open(root.join("archive-index.sqlite3")).unwrap();
        audit_key.unlock(&db).unwrap();
        let capture_rows: i64 = db
            .query_row("SELECT count(*) FROM vault_captures", [], |row| row.get(0))
            .unwrap();
        let pointer_rows: i64 = db
            .query_row("SELECT count(*) FROM vault_current_snapshots", [], |row| {
                row.get(0)
            })
            .unwrap();
        let orphaned_pointers: i64 = db
            .query_row(
                "SELECT count(*) FROM vault_current_snapshots current
                 WHERE NOT EXISTS (
                     SELECT 1 FROM vault_captures capture
                     WHERE capture.archive_id=current.archive_id
                       AND capture.snapshot_id=current.snapshot_id
                 )",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let missing_current_pointers: i64 = db
            .query_row(
                "SELECT count(*) FROM (
                     SELECT DISTINCT archive_id FROM vault_captures
                 ) captures
                 LEFT JOIN vault_current_snapshots current
                   ON current.archive_id=captures.archive_id
                 WHERE current.archive_id IS NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(orphaned_pointers, 0);
        assert_eq!(missing_current_pointers, 0);
        if mismatched {
            assert_eq!(capture_rows, 0);
            assert_eq!(pointer_rows, 0);
        } else {
            assert_eq!(capture_rows, 1);
            assert_eq!(pointer_rows, 1);
            let selected: String = db
                .query_row(
                    "SELECT snapshot_id FROM vault_current_snapshots WHERE archive_id=?1",
                    (&first.id,),
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(selected, first.snapshot_id);
        }
        assert_eq!(fs::read(&object).unwrap(), ciphertext);
    }
}

#[test]
fn failed_catalog_initialization_rolls_back_its_partial_schema() {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-catalog-rollback").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let key = catalog_key(&vault, &gate, lease);
    {
        let db = Connection::open(root.join("archive-index.sqlite3")).unwrap();
        key.unlock(&db).unwrap();
        db.execute_batch(
            "CREATE TABLE collision(value INTEGER);
             CREATE INDEX vault_capture_recent ON collision(value);",
        )
        .unwrap();
    }
    assert!(VaultCaptureStore::open(&root, vault, &gate, lease).is_err());
    let db = Connection::open(root.join("archive-index.sqlite3")).unwrap();
    key.unlock(&db).unwrap();
    let created: i64 = db
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name='vault_captures'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        created, 0,
        "failed initialization must not publish a partial schema"
    );
}

/// MP-IMPORT-FIX-01 (P1-1): the encrypted vault's ordinary `save` is live-capture-only. Historical
/// and generic methods reach the vault only through `import_legacy_consented`, which requires
/// an `ExplicitMigrationConsent` and re-validates previously stored evidence.
#[test]
fn ordinary_vault_save_rejects_every_historical_and_generic_method() {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-encrypted-archive-secret")
        .unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();

    for (provider, method) in [
        ("chatgpt", "export-import"),
        ("claude", "export-import"),
        ("chatgpt", "legacy-import"),
        ("gemini", "takeout-import"),
        ("generic", "generic-import"),
    ] {
        let mut historical = capture("2026-10-26T03:00:00Z");
        historical.provider = provider.into();
        historical.capture_method = method.into();
        assert!(
            store.save(historical).is_err(),
            "{provider}/{method} must be refused by ordinary vault save"
        );
    }
    // Control: a genuine live capture is still accepted.
    assert!(store.save(capture("2026-10-26T03:00:00Z")).is_ok());
}

const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

fn parity_capture(provider: &str, at: &str, data_url: Option<&str>) -> Capture {
    let (conversation_id, source_url) = match provider {
        "claude" => (
            "123e4567-e89b-12d3-a456-426614174001",
            "https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174001",
        ),
        _ => (
            "AbCd1234efGh5678",
            "https://gemini.google.com/app/AbCd1234efGh5678",
        ),
    };
    serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "provider": provider,
        "conversation_id": conversation_id,
        "source_url": source_url,
        "title": "Synthetic parity capture",
        "captured_at": at,
        "capture_method": "automatic-dom",
        "completeness": "partial",
        "warnings": [],
        "messages": [{
            "id": format!("{provider}:user:fp-0000abcd"),
            "role": "user",
            "text": format!("synthetic {provider} parityneedle question"),
            "format": "plain",
            "attachments": [{
                "id": "attachment-1",
                "name": "diagram.png",
                "mime_type": "image/png",
                "data_url": data_url,
            }]
        }, {
            "id": format!("{provider}:assistant:fp-0000beef"),
            "role": "assistant",
            "text": "Synthetic **answer**",
            "format": "markdown",
            "attachments": []
        }]
    }))
    .unwrap()
}

fn fresh_vault(
    secret: &[u8],
) -> (
    tempfile::TempDir,
    SecurityGate,
    UnlockLease,
    CryptoVault,
    mind_place_security::vault::RecoverySecret,
    mind_place_security::vault::VaultManifest,
    std::path::PathBuf,
) {
    let home = tempfile::tempdir().unwrap();
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(secret).unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    (home, gate, lease, vault, recovery, manifest, root)
}

/// MP-R1-WP09.5 Part E: Claude and Gemini automatic-dom captures keep their
/// safe inline PNG as an encrypted, content-addressed vault asset that the
/// reader can decrypt; nothing about the image is stored in plaintext, a
/// browser-supplied archive path or unsafe media is refused with no write, the
/// online backup's exact object-tree check accepts the asset, and Lock fails
/// closed.
#[test]
fn claude_and_gemini_automatic_dom_inline_png_becomes_an_encrypted_vault_asset() {
    let png = format!("data:image/png;base64,{PNG_1X1}");
    let (home, gate, lease, vault, recovery, manifest, root) =
        fresh_vault(b"synthetic-wp09-5-asset-secret");
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    let mut saved = Vec::new();
    for provider in ["claude", "gemini"] {
        let receipt = store
            .save(parity_capture(provider, "2026-12-15T03:00:00Z", Some(&png)))
            .unwrap();
        assert!(!receipt.unchanged);
        // Re-observing the same loaded DOM later is the same revision.
        let again = store
            .save(parity_capture(provider, "2026-12-15T03:05:00Z", Some(&png)))
            .unwrap();
        assert!(again.unchanged, "{provider}");
        assert_eq!(again.snapshot_id, receipt.snapshot_id);
        let loaded = store.read(&receipt.id, None).unwrap();
        assert_eq!(loaded.capture.capture_method, "automatic-dom");
        let attachment = &loaded.capture.messages[0].attachments[0];
        assert!(attachment.data_url.is_none(), "{provider}");
        let name = attachment.asset_path.clone().unwrap();
        assert!(name.ends_with(".png") && name.len() == 68, "{name}");
        let asset = store.asset(&receipt.id, &name).unwrap();
        assert_eq!(asset.mime_type, "image/png");
        assert_eq!(asset.data_url, png);
        // Wrong conversation or a forged name never discloses the image.
        assert!(store.asset(&"0".repeat(64), &name).is_err());
        assert!(store
            .asset(&receipt.id, &format!("{}.png", "a".repeat(64)))
            .is_err());
        saved.push((receipt, name));
    }
    // Same bytes in two conversations are two conversation-bound objects.
    assert_eq!(saved[0].1, saved[1].1);

    // At rest: no plaintext PNG signature or base64 payload anywhere.
    let mut stack = vec![root.clone()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                let bytes = fs::read(&path).unwrap();
                assert!(
                    !bytes.windows(8).any(|w| w == b"\x89PNG\r\n\x1a\n"),
                    "plaintext PNG in {}",
                    path.display()
                );
                assert!(!bytes
                    .windows(PNG_1X1.len())
                    .any(|w| w == PNG_1X1.as_bytes()));
            }
        }
    }

    // Refusals write nothing: SVG data, mismatched type, and a browser path.
    let objects = |root: &std::path::Path| {
        let mut count = 0;
        let mut stack = vec![root.join("archive")];
        while let Some(dir) = stack.pop() {
            for entry in fs::read_dir(&dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    stack.push(path);
                } else {
                    count += 1;
                }
            }
        }
        count
    };
    let before = objects(&root);
    let mut svg = parity_capture("claude", "2026-12-15T04:00:00Z", None);
    svg.messages[0].attachments[0].mime_type = "image/svg+xml".into();
    svg.messages[0].attachments[0].data_url = Some("data:image/svg+xml;base64,PHN2Zy8+".into());
    assert!(store.save(svg).is_err());
    let mut mismatched = parity_capture("gemini", "2026-12-15T04:00:00Z", Some(&png));
    mismatched.messages[0].attachments[0].mime_type = "image/jpeg".into();
    assert!(store.save(mismatched).is_err());
    let mut forged = parity_capture("gemini", "2026-12-15T04:00:00Z", None);
    forged.messages[0].attachments[0].asset_path = Some(saved[1].1.clone());
    assert!(store.save(forged).is_err());
    assert_eq!(objects(&root), before);

    // The exact object-tree check of the online backup admits the assets and
    // the restored vault still decrypts them.
    let state = store.open_state_store().unwrap();
    let index = store.open_index_store().unwrap();
    index
        .sync_vault_with_check(&store, &state, || Ok(()))
        .unwrap();
    assert_eq!(index.search("parityneedle", false, 10).unwrap().len(), 2);
    drop(state);
    let verified = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
    let backup = home.path().join("portable-bundle");
    mind_place_index::vault_online_backup::VaultOnlineBackup::create(
        &gate, lease, &verified, &root, &backup, 1,
    )
    .unwrap();
    let destination = home.path().join("restored-vault");
    mind_place_index::vault_online_backup::VaultOnlineBackup::restore(
        &gate,
        lease,
        &backup,
        &destination,
        &recovery,
    )
    .unwrap();
    let rebuilt = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
    let restored = VaultCaptureStore::open(&destination, rebuilt, &gate, lease).unwrap();
    for (receipt, name) in &saved {
        assert_eq!(restored.asset(&receipt.id, name).unwrap().data_url, png);
    }

    gate.lock();
    for (receipt, name) in &saved {
        assert!(store.asset(&receipt.id, name).is_err());
    }
    assert!(store
        .save(parity_capture("claude", "2026-12-15T05:00:00Z", Some(&png)))
        .is_err());
}

/// An unreferenced asset object planted in the archive tree is still refused
/// by the online backup's exact inverse-correspondence check.
#[test]
fn an_unreferenced_vault_asset_object_still_fails_the_backup_tree_check() {
    let png = format!("data:image/png;base64,{PNG_1X1}");
    let (home, gate, lease, vault, _recovery, manifest, root) =
        fresh_vault(b"synthetic-wp09-5-orphan-secret");
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    store
        .save(parity_capture("claude", "2026-12-15T03:00:00Z", Some(&png)))
        .unwrap();
    let state = store.open_state_store().unwrap();
    drop(state);
    let verified = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &_recovery).unwrap();
    let storage = ImmutableVaultStorage::new(&root, &verified, &gate, lease).unwrap();
    storage
        .write_immutable(
            &gate,
            lease,
            ContentKind::Archive,
            format!("asset/{}/{}.png", "0".repeat(64), "1".repeat(64)).as_bytes(),
            b"synthetic orphan asset",
        )
        .unwrap();
    assert!(
        mind_place_index::vault_online_backup::VaultOnlineBackup::create(
            &gate,
            lease,
            &verified,
            &root,
            &home.path().join("bundle"),
            1,
        )
        .is_err()
    );
}

/// MP-R1-WP09.5 IR P1-2: a live capture owns its image objects, so the online
/// backup's catalog verification must reject a vault whose referenced
/// live-capture asset object is (a) missing or (b) has modified ciphertext,
/// instead of silently producing an incomplete or corrupt backup.
#[test]
fn backup_verification_fails_when_a_live_capture_asset_is_missing_or_corrupted() {
    let png = format!("data:image/png;base64,{PNG_1X1}");
    for damage in ["missing", "corrupted"] {
        let (home, gate, lease, vault, recovery, manifest, root) =
            fresh_vault(b"synthetic-wp09-5-asset-damage-secret");
        let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
        let receipt = store
            .save(parity_capture("claude", "2026-12-15T03:00:00Z", Some(&png)))
            .unwrap();
        let name = store.read(&receipt.id, None).unwrap().capture.messages[0].attachments[0]
            .asset_path
            .clone()
            .unwrap();
        let verified =
            CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let object = verified
            .storage_name(
                &gate,
                lease,
                ContentKind::Archive,
                format!("asset/{}/{name}", receipt.id).as_bytes(),
            )
            .unwrap();
        let path = root.join("archive").join(&object[..2]).join(&object);
        assert!(
            path.is_file(),
            "{damage}: the asset object must exist first"
        );
        // Baseline: the undamaged vault backs up.
        mind_place_index::vault_online_backup::VaultOnlineBackup::create(
            &gate,
            lease,
            &verified,
            &root,
            &home.path().join("baseline-bundle"),
            1,
        )
        .unwrap();
        match damage {
            "missing" => fs::remove_file(&path).unwrap(),
            _ => {
                let mut bytes = fs::read(&path).unwrap();
                let last = bytes.len() - 1;
                bytes[last] ^= 0x01;
                fs::write(&path, bytes).unwrap();
            }
        }
        assert!(
            mind_place_index::vault_online_backup::VaultOnlineBackup::create(
                &gate,
                lease,
                &verified,
                &root,
                &home.path().join("damaged-bundle"),
                1,
            )
            .is_err(),
            "{damage} live-capture asset must fail backup verification"
        );
    }
}

/// MP-R1-WP09.8 U3: a chat with a picture exports its text, and says where the
/// picture was left out. The picture itself stays in the vault.
#[test]
fn a_chat_with_a_picture_exports_text_that_says_the_picture_was_left_out() {
    let png = format!("data:image/png;base64,{PNG_1X1}");
    let (_home, gate, lease, vault, _recovery, _manifest, root) =
        fresh_vault(b"synthetic-wp09-8-export-secret");
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    let saved = store
        .save(parity_capture("claude", "2026-12-15T03:00:00Z", Some(&png)))
        .unwrap();
    let text = store.export_markdown(&saved.id, None).unwrap().markdown;
    assert!(text.contains("synthetic claude parityneedle question"));
    assert!(text.contains("Synthetic **answer**"));
    assert!(text.contains("Attachment: diagram.png"));
    assert!(text.contains("picture left out of this file"));
    // No link to a file that is not there, and no picture data.
    assert!(!text.contains("assets/") && !text.contains("base64"));
    let kept = store.read(&saved.id, None).unwrap();
    let name = kept.capture.messages[0].attachments[0]
        .asset_path
        .clone()
        .unwrap();
    assert!(store.asset(&saved.id, &name).is_ok());
    // MP-R1-WP09.8 PERF-3: another chat that exists cannot open this picture.
    let other = store
        .save(parity_capture("gemini", "2026-12-15T04:00:00Z", None))
        .unwrap();
    assert_ne!(other.id, saved.id);
    assert!(store.asset(&other.id, &name).is_err());
}
