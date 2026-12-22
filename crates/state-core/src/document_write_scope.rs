//! Scoped writer for one folder refresh (MP-CI-100K-02).
use crate::{FencedStateConnection, Result, StateError, StateStore};
use serde::Serialize;
use std::{collections::BTreeSet, path::PathBuf, time::Instant};

/// Elapsed nanoseconds per step, summed over the files of one refresh.
/// Numbers only: never paths, hashes, URIs or document text.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub struct DocumentStepTimings {
    pub open_state_ns: u64,
    pub open_source_ns: u64,
    pub permission_checks_ns: u64,
    pub folder_checks_ns: u64,
    pub read_and_hash_ns: u64,
    pub object_write_ns: u64,
    pub begin_ns: u64,
    pub state_write_ns: u64,
    pub commit_ns: u64,
}

/// Attributes the time since the previous lap to one step.
#[derive(Debug)]
pub struct StepClock(Instant);
impl StepClock {
    pub fn start() -> Self {
        Self(Instant::now())
    }
    pub fn lap(&mut self, step: &mut u64) {
        let now = Instant::now();
        let elapsed = now.duration_since(self.0).as_nanos();
        *step = step.saturating_add(u64::try_from(elapsed).unwrap_or(u64::MAX));
        self.0 = now;
    }
}

enum Writer {
    Unopened,
    Idle(FencedStateConnection),
    Closed,
}

/// Reuses ONE write connection, and one check per object storage folder, for
/// the files of a single bounded refresh. Invariants:
/// - No transaction outlives one file: every file begins and commits its own.
/// - The live unlock epoch is validated before every transaction (encrypted
///   state); the plaintext path relies on the caller guard as before.
/// - `take` leaves the scope closed. Only a fully successful file puts the
///   connection back, so any error or denial drops it and later files of the
///   same scope fail closed.
/// - No cached grant: permission rows are re-read inside every transaction.
/// - A remembered folder only skips `ensure_dir`. The full object path,
///   ancestors included, is still checked for links before publication.
/// - Created per operation, never stored.
pub(crate) struct DocumentWriteScope {
    writer: Writer,
    pub(crate) verified_dirs: BTreeSet<PathBuf>,
    pub(crate) timings: DocumentStepTimings,
}

impl DocumentWriteScope {
    pub(crate) fn new() -> Self {
        Self {
            writer: Writer::Unopened,
            verified_dirs: BTreeSet::new(),
            timings: DocumentStepTimings::default(),
        }
    }

    /// Moves the writer out for one file. `None` means not opened yet.
    pub(crate) fn take(&mut self) -> Result<Option<FencedStateConnection>> {
        match std::mem::replace(&mut self.writer, Writer::Closed) {
            Writer::Unopened => Ok(None),
            Writer::Idle(db) => Ok(Some(db)),
            Writer::Closed => Err(StateError::DocumentDenied),
        }
    }

    /// Returns the writer after a file was fully committed and re-authorized.
    pub(crate) fn put_back(&mut self, db: FencedStateConnection) {
        self.writer = Writer::Idle(db);
    }
}

impl StateStore {
    /// Must run before every transaction on a reused connection: a fresh open
    /// checks the unlock epoch itself, a reused one does not.
    pub(crate) fn require_live_epoch(&self) -> Result<()> {
        match self.cipher_key.as_ref() {
            Some(key) if !key.validate_lease() => Err(StateError::DocumentDenied),
            _ => Ok(()),
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use crate::{DocumentMetadata, DocumentObjectStore, VirtualDocumentPath};
    use std::fs;

    struct Fixture {
        dir: tempfile::TempDir,
        state: StateStore,
        root: String,
    }
    impl Fixture {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let state = StateStore::open(dir.path().join("authority/state.sqlite3")).unwrap();
            let folder = dir.path().join("approved");
            fs::create_dir(&folder).unwrap();
            let root = state.register_document_root(&folder).unwrap().id;
            state.approve_document_root(&root).unwrap();
            Self { dir, state, root }
        }
        fn uri(&self, name: &str) -> String {
            VirtualDocumentPath::from_segments(&self.root, &[name.into()])
                .unwrap()
                .to_uri()
        }
        fn preserve(
            &self,
            writer: &mut DocumentWriteScope,
            name: &str,
            bytes: &[u8],
            guard: impl FnMut() -> Result<()>,
        ) -> Result<crate::DocumentPreserveReceipt> {
            let metadata = DocumentMetadata {
                file_identity: name.into(),
                byte_length: bytes.len() as u64,
                modified_ns: 0,
                changed_ns: 0,
            };
            let objects = DocumentObjectStore::open(self.state.clone())?;
            objects.preserve_in(writer, None, &self.uri(name), &metadata, bytes, guard)
        }
        fn versions(&self) -> i64 {
            rusqlite::Connection::open(self.state.path())
                .unwrap()
                .query_row("SELECT COUNT(*) FROM document_versions", [], |r| r.get(0))
                .unwrap()
        }
    }

    #[test]
    fn one_connection_serves_many_files_and_each_file_commits_alone() {
        let f = Fixture::new();
        let mut writer = DocumentWriteScope::new();
        for (count, name) in ["a.md", "b.md", "c.md"].iter().enumerate() {
            f.preserve(&mut writer, name, name.as_bytes(), || Ok(()))
                .unwrap();
            // Another connection sees the file at once: no transaction is left open.
            assert_eq!(f.versions(), count as i64 + 1);
            assert!(matches!(writer.writer, Writer::Idle(_)));
        }
        assert!(writer.timings.commit_ns > 0);
    }

    #[test]
    fn any_error_drops_the_connection_and_closes_the_scope() {
        let f = Fixture::new();
        // Fail at every guard call of the second file, before and inside its
        // transaction, and check that a third file can never use the scope.
        let mut total = 0;
        let mut probe = DocumentWriteScope::new();
        f.preserve(&mut probe, "probe.md", b"probe", || {
            total += 1;
            Ok(())
        })
        .unwrap();
        drop(probe);
        for fail_at in 1..=total {
            let mut writer = DocumentWriteScope::new();
            let first = format!("first-{fail_at}.md");
            f.preserve(&mut writer, &first, first.as_bytes(), || Ok(()))
                .unwrap();
            let before = f.versions();
            let second = format!("second-{fail_at}.md");
            let mut calls = 0;
            let failed = f.preserve(&mut writer, &second, second.as_bytes(), || {
                calls += 1;
                if calls == fail_at {
                    return Err(StateError::DocumentDenied);
                }
                Ok(())
            });
            assert!(failed.is_err(), "guard {fail_at} was ignored");
            assert!(matches!(writer.writer, Writer::Closed));
            // Only the check after the commit may leave this file committed.
            assert_eq!(f.versions(), before + i64::from(fail_at == total));
            let after = f.versions();
            assert!(matches!(
                f.preserve(&mut writer, "third.md", b"third", || Ok(())),
                Err(StateError::DocumentDenied)
            ));
            assert_eq!(f.versions(), after);
        }
    }

    #[test]
    fn a_revoked_root_is_refused_inside_the_reused_transaction() {
        let f = Fixture::new();
        let mut writer = DocumentWriteScope::new();
        f.preserve(&mut writer, "a.md", b"a", || Ok(())).unwrap();
        f.state.revoke_document_root(&f.root).unwrap();
        // Straight to the transaction check on the connection that was open
        // before the revocation.
        let db = writer.take().unwrap().unwrap();
        assert!(matches!(
            crate::document_objects::active_in_transaction(&db, &f.root),
            Err(StateError::DocumentDenied)
        ));
        assert!(f.preserve(&mut writer, "b.md", b"b", || Ok(())).is_err());
        assert_eq!(f.versions(), 1);
        drop(f.dir);
    }

    #[cfg(feature = "sqlcipher-preview")]
    #[test]
    fn a_reused_encrypted_connection_checks_the_unlock_epoch() {
        let dir = tempfile::tempdir().unwrap();
        let gate =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        let secret = b"synthetic full-length secret";
        gate.initialize(secret).unwrap();
        let lease = gate.require_unlocked().unwrap();
        let state = StateStore::open_encrypted(dir.path().join("s.sqlite3"), [7; 32], &gate, lease)
            .unwrap();
        assert!(state.require_live_epoch().is_ok());
        gate.lock();
        assert!(state.require_live_epoch().is_err());
        gate.unlock(secret).unwrap();
        assert!(
            state.require_live_epoch().is_err(),
            "a new unlock must not revive the old epoch"
        );
    }
}
