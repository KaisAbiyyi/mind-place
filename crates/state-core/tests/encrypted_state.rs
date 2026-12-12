#![cfg(feature = "sqlcipher-preview")]
//! MP-9B: prove product StateStore writes encrypted SQLCipher pages, not just an
//! application-layer cipher that leaves SQLite and its WAL in plaintext.
use mind_place_security::SecurityGate;
use mind_place_state::{StateError, StateStore, VirtualDocumentPath};
use std::fs;

#[test]
fn encrypted_state_roundtrip_and_wrong_key_fail_closed() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.sqlite3");
    let key = [0x45u8; 32];
    let gate = SecurityGate::open(temp.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic full-length secret").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let authority =
        StateStore::open_encrypted(&db, key, &gate, lease).expect("SQLCipher must open");
    drop(authority);
    let bytes = fs::read(&db).unwrap();
    assert!(
        !bytes.starts_with(b"SQLite format 3\0"),
        "unencrypted database header"
    );
    assert!(
        !bytes.windows(17).any(|w| w == b"source_identities"),
        "database schema leaked"
    );
    assert!(
        StateStore::open_encrypted(&db, [0x46u8; 32], &gate, lease).is_err(),
        "wrong key adopted vault"
    );
    assert!(
        StateStore::open(&db).is_err(),
        "plain open must not accept ciphertext"
    );
    StateStore::open_encrypted(&db, key, &gate, lease).expect("correct key and schema readback");
    let secured = StateStore::open_encrypted(&db, key, &gate, lease).unwrap();
    gate.lock();
    assert!(
        secured.source("source:v1:invalid").is_err(),
        "stale lease disclosed authority"
    );
}
#[test]
fn plaintext_state_cannot_be_silently_adopted() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("legacy.sqlite3");
    StateStore::open(&db).unwrap();
    let before = fs::read(&db).unwrap();
    assert!(before.starts_with(b"SQLite format 3\0"));
    let gate = SecurityGate::open(temp.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic full-length secret").unwrap();
    let lease = gate.require_unlocked().unwrap();
    assert!(StateStore::open_encrypted(&db, [0x77u8; 32], &gate, lease).is_err());
    assert_eq!(
        fs::read(&db).unwrap(),
        before,
        "failed adoption mutated plaintext state"
    );
}

/// MP-10C review P2: a reused `DocumentReadScope` on encrypted state must check
/// the live unlock epoch before every statement. A lock mid-scope fails the
/// next check closed, and the poisoned scope stays closed after a re-unlock
/// to a new epoch; only a scope from a store with the new lease works.
#[test]
fn encrypted_document_read_scope_fails_closed_on_lock_and_stays_poisoned() {
    let temp = tempfile::tempdir().unwrap();
    let db = temp.path().join("state.sqlite3");
    let key = [0x45u8; 32];
    let secret = b"synthetic full-length secret";
    let gate = SecurityGate::open(temp.path().join("security.json")).unwrap();
    gate.initialize(secret).unwrap();
    let lease = gate.require_unlocked().unwrap();
    let state = StateStore::open_encrypted(&db, key, &gate, lease).unwrap();
    let folder = temp.path().join("approved");
    fs::create_dir(&folder).unwrap();
    let id = state.register_document_root(&folder).unwrap().id;
    state.approve_document_root(&id).unwrap();
    let uri = VirtualDocumentPath::from_segments(&id, &["note.md".into()])
        .unwrap()
        .to_uri();

    let scope = state.document_read_scope().unwrap();
    assert!(scope.require_approved_document_uri(&uri).is_ok());
    assert!(scope.require_approved_document_uri(&uri).is_ok());

    gate.lock();
    assert!(matches!(
        scope.require_approved_document_uri(&uri),
        Err(StateError::DocumentDenied)
    ));

    gate.unlock(secret).unwrap();
    let fresh_lease = gate.require_unlocked().unwrap();
    assert_ne!(fresh_lease, lease, "re-unlock must start a new epoch");
    // The poisoned scope never reopens, even though the gate is unlocked again.
    assert!(matches!(
        scope.require_approved_document_uri(&uri),
        Err(StateError::DocumentDenied)
    ));
    // The old store's lease is stale: it cannot open a new scope either.
    assert!(state.document_read_scope().is_err());
    // A store bound to the new lease works normally.
    let renewed = StateStore::open_encrypted(&db, key, &gate, fresh_lease).unwrap();
    assert!(renewed
        .document_read_scope()
        .unwrap()
        .require_approved_document_uri(&uri)
        .is_ok());
}
