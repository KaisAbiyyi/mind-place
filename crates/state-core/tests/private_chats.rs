//! MP-R1-WP09.9: the shared private list and the sharing confirmation fail
//! closed, and every change raises the revision of every web app.
use mind_place_state::{ClientCapability, StateError, StateStore, MAX_PRIVATE_SOURCES};
use rusqlite::params;

const HASH_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const HASH_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const HASH_L: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
const WEB_A: &str = "client:v1:cloud:cs:1111111111111111111111111111111111111111";
const WEB_B: &str = "client:v1:cloud:gs:2222222222222222222222222222222222222222";
const LOCAL: &str = "client:v1:333333333333333333333333333333333333333333333333";

fn source(n: usize) -> String {
    format!("src:v1:{n:064x}")
}

fn open() -> (tempfile::TempDir, StateStore) {
    let dir = tempfile::tempdir().unwrap();
    let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
    for (id, hash) in [(WEB_A, HASH_A), (WEB_B, HASH_B), (LOCAL, HASH_L)] {
        state
            .issue_client(id, "App", hash, &[ClientCapability::Read])
            .unwrap();
    }
    (dir, state)
}

fn revision(state: &StateStore, id: &str) -> i64 {
    state.client_policy_revision(id).unwrap().unwrap()
}

#[test]
fn a_change_raises_the_revision_of_every_web_app_and_of_no_local_app() {
    let (_dir, state) = open();
    let before = [WEB_A, WEB_B, LOCAL].map(|id| revision(&state, id));
    let changed = state.set_private_sources(&[source(1)], &[]).unwrap();
    assert_eq!(changed, 1);
    let after = [WEB_A, WEB_B, LOCAL].map(|id| revision(&state, id));
    assert!(after[0] > before[0] && after[1] > before[1]);
    assert_eq!(after[2], before[2]);
    // Nothing changed, nothing bumped.
    assert_eq!(state.set_private_sources(&[source(1)], &[]).unwrap(), 0);
    assert_eq!(revision(&state, WEB_A), after[0]);
    // A confirmation bumps every web app too.
    state.confirm_web_sharing(WEB_A, &[], &[]).unwrap();
    assert!(revision(&state, WEB_B) > after[1]);
    assert!(state.web_sharing_confirmed(WEB_A).unwrap());
    assert!(!state.web_sharing_confirmed(WEB_B).unwrap());
    // Sharing a chat again is a change.
    let held = revision(&state, WEB_A);
    assert_eq!(state.set_private_sources(&[], &[source(1)]).unwrap(), 1);
    assert!(revision(&state, WEB_A) > held);
    assert!(state.private_sources().unwrap().is_empty());
}

#[test]
fn only_a_web_app_that_is_not_revoked_can_be_confirmed() {
    let (_dir, state) = open();
    assert!(matches!(
        state.confirm_web_sharing(LOCAL, &[], &[]),
        Err(StateError::InvalidValue)
    ));
    assert!(state
        .confirm_web_sharing(WEB_A, &["nonsense".into()], &[])
        .is_err());
    assert!(!state.web_sharing_confirmed(WEB_A).unwrap());
    state.revoke_client(WEB_A).unwrap();
    assert!(state.confirm_web_sharing(WEB_A, &[source(1)], &[]).is_err());
    assert!(state.private_sources().unwrap().is_empty());
}

#[test]
fn broken_or_oversized_private_rows_close_web_access_only() {
    for (key, value) in [
        (
            "remote_private:v1:nonsense".to_owned(),
            "{\"private\":true}",
        ),
        (
            format!("remote_private:v1:{}", source(9)),
            "{\"private\":false}",
        ),
        (format!("remote_private:v1:{}", source(9)), "null"),
    ] {
        let (dir, state) = open();
        state.confirm_web_sharing(WEB_A, &[], &[]).unwrap();
        let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
        db.execute(
            "INSERT INTO settings(key,value_json) VALUES(?1,?2)",
            params![key, value],
        )
        .unwrap();
        assert!(matches!(
            state.authorize_client_read_scope(HASH_A),
            Err(StateError::Corrupt)
        ));
        assert!(state.authorize_client_read_scope(HASH_B).is_err());
        assert!(state.private_sources().is_err());
        assert!(state.confirm_web_sharing(WEB_B, &[], &[]).is_err());
        assert!(state.authorize_client_read_scope(HASH_L).unwrap().is_some());
    }

    let (dir, state) = open();
    let full: Vec<String> = (0..MAX_PRIVATE_SOURCES).map(source).collect();
    state.set_private_sources(&full, &[]).unwrap();
    assert!(state.authorize_client_read_scope(HASH_A).unwrap().is_some());
    // The owner cannot pass the cap, and nothing of the refused change stays.
    assert!(matches!(
        state.set_private_sources(&[source(MAX_PRIVATE_SOURCES)], &[]),
        Err(StateError::InvalidValue)
    ));
    assert_eq!(state.private_sources().unwrap().len(), MAX_PRIVATE_SOURCES);
    let db = rusqlite::Connection::open(dir.path().join("state.sqlite3")).unwrap();
    db.execute(
        "INSERT INTO settings(key,value_json) VALUES(?1,'{\"private\":true}')",
        [format!("remote_private:v1:{}", source(MAX_PRIVATE_SOURCES))],
    )
    .unwrap();
    assert!(matches!(
        state.authorize_client_read_scope(HASH_A),
        Err(StateError::Corrupt)
    ));
}
