//! MP-R1-WP03-F1 owner-consented migration of the encrypted authoritative
//! state (desktop only; never MCP).
//!
//! An encrypted vault whose state database is older than this build keeps
//! unlocking, but every state-backed command stops with
//! `MP_STATE_MIGRATION_REQUIRED` by design: an ordinary open must never
//! rewrite an encrypted database without a backup. These two commands are the
//! sanctioned way forward:
//!   * `get_vault_state_migration_status` is a read-only check; and
//!   * `migrate_vault_state_with_backup` migrates once the owner has
//!     re-entered the unlock secret AND named a new backup file outside the
//!     vault. The secret is consumed by this call only; nothing is remembered.
//!
//! The migration commits under `document_authority_gate`, the same gate Lock
//! uses (see `forget_commands`), so exactly one ordering exists: Lock first ->
//! nothing is written and the error says so; migration first -> Lock waits and
//! the command reports the committed result. The gate is held for the backup
//! and schema upgrade of one small SQLite file, so a Lock pressed meanwhile is
//! delayed until that finishes; it is never skipped.
//!
//! The backup is `state.sqlite3` only, still encrypted under the vault-derived
//! state key. It is not a vault backup and it does not copy the archive,
//! index or document databases.
use crate::forget_commands::{commit_serialized_with_lock, index_error, Hooks, LockAuthority};
use crate::{begin_unlocked, finish_unlocked, owner_vault, security_error, AppState};
use mind_place_index::{
    vault_archive::VaultCaptureStore, vault_state_migration::StateMigrationReceipt, IndexError,
};
use serde::Serialize;
use std::{path::Path, sync::Arc};
use tauri::State;
use zeroize::Zeroizing;

const VAULT_NOT_READY: &str = "MP_VAULT_NOT_READY:encrypted vault is not unlocked";
const ABSOLUTE_REQUIRED: &str = "MP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED";
const WORKER_FAILED: &str = "MP_STATE_MIGRATION_WORKER:state migration worker failed";

/// What the renderer may see. No path, key or secret ever appears here.
#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct StateMigrationStatus {
    pub current_version: i64,
    pub target_version: i64,
    pub migration_required: bool,
}

fn migration_error(error: IndexError) -> String {
    match &error {
        // The backup must be a new file; say so instead of a generic I/O error.
        IndexError::Io(io) if io.kind() == std::io::ErrorKind::AlreadyExists => {
            "MP_VAULT_BACKUP_DESTINATION_EXISTS:choose a backup file that does not exist yet"
                .to_owned()
        }
        _ => index_error(error),
    }
}

/// `Ok(None)`: the vault has no state database yet, so there is nothing to
/// migrate.
pub(crate) fn owner_status(
    vault: &VaultCaptureStore,
) -> Result<Option<StateMigrationStatus>, String> {
    Ok(vault
        .state_migration_status()
        .map_err(migration_error)?
        .map(|status| StateMigrationStatus {
            current_version: status.current_version,
            target_version: status.target_version,
            migration_required: status.migration_required(),
        }))
}

/// Re-authenticates the owner, then migrates serialized with Lock. A wrong
/// secret or a relative path is refused before anything is touched.
pub(crate) fn owner_migrate(
    vault: &VaultCaptureStore,
    authority: &LockAuthority<'_>,
    hooks: &Hooks,
    destination: &Path,
    secret: &[u8],
) -> Result<StateMigrationReceipt, String> {
    if !destination.is_absolute() {
        return Err(ABSOLUTE_REQUIRED.to_owned());
    }
    // Consent: a fresh proof of the unlock secret bound to this lease. It
    // shares the unlock failure backoff, and is not reused by any later call.
    let _consent = authority
        .security
        .reauthenticate_owner(authority.lease, secret)
        .map_err(security_error)?;
    if let Some(hook) = &hooks.after_connect {
        hook();
    }
    commit_serialized_with_lock(authority, hooks, || {
        vault
            .migrate_state_with_backup(destination)
            .map_err(migration_error)
    })
}

/// Read-only: where this vault's encrypted state sits relative to this build.
#[tauri::command]
pub(super) async fn get_vault_state_migration_status(
    state: State<'_, AppState>,
) -> Result<Option<StateMigrationStatus>, String> {
    let vault = owner_vault(&state).ok_or_else(|| VAULT_NOT_READY.to_owned())?;
    let lease = begin_unlocked(&state)?;
    let status = tauri::async_runtime::spawn_blocking(move || owner_status(&vault))
        .await
        .map_err(|_| WORKER_FAILED.to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(status)
}

/// Owner-only. Requires the unlock secret again and an absolute path for a NEW
/// backup file outside the vault. Writes a verified encrypted backup of the
/// state database, then migrates it. An already-current vault is a no-op that
/// writes no backup.
#[tauri::command]
pub(super) async fn migrate_vault_state_with_backup(
    state: State<'_, AppState>,
    destination: String,
    secret: String,
) -> Result<StateMigrationReceipt, String> {
    let secret = Zeroizing::new(secret);
    let vault: Arc<VaultCaptureStore> =
        owner_vault(&state).ok_or_else(|| VAULT_NOT_READY.to_owned())?;
    let lease = begin_unlocked(&state)?;
    let security = state.security.clone();
    let gate = state.document_authority_gate.clone();
    let ready = state.authority_ready.clone();
    // The outcome is decided under the Lock gate, so no trailing
    // `finish_unlocked` is applied (it could misreport a committed migration).
    tauri::async_runtime::spawn_blocking(move || {
        let _busy = crate::auto_lock::hold_idle_lock();
        let authority = LockAuthority {
            gate: &gate,
            ready: &ready,
            security: &security,
            lease,
        };
        owner_migrate(
            &vault,
            &authority,
            &Hooks::default(),
            Path::new(&destination),
            secret.as_bytes(),
        )
    })
    .await
    .map_err(|_| WORKER_FAILED.to_owned())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock_document_authority;
    use mind_place_security::{vault::CryptoVault, SecurityGate, UnlockLease};
    use mind_place_state::{APPLICATION_ID, SCHEMA_VERSION};
    use rusqlite::{Connection, OpenFlags};
    use sha2::{Digest, Sha256};
    use std::{
        fs,
        path::PathBuf,
        sync::{atomic::AtomicBool, mpsc, Mutex},
        thread,
        time::Duration,
    };

    const SECRET: &[u8] = b"synthetic-state-migration-secret";

    struct Rig {
        home: tempfile::TempDir,
        security: SecurityGate,
        vault: VaultCaptureStore,
        lease: UnlockLease,
        gate: Mutex<()>,
        ready: AtomicBool,
        key_hex: String,
    }

    impl Rig {
        fn authority(&self) -> LockAuthority<'_> {
            LockAuthority {
                gate: &self.gate,
                ready: &self.ready,
                security: &self.security,
                lease: self.lease,
            }
        }
        fn state_path(&self) -> PathBuf {
            self.home.path().join("vault").join("state.sqlite3")
        }
        fn backup(&self, name: &str) -> PathBuf {
            self.home.path().join(name)
        }
        /// Durable schema version read with a raw keyed connection, so it
        /// works even after Lock has revoked this rig's lease.
        fn stored_version(&self) -> i64 {
            let db = Connection::open_with_flags(
                self.state_path(),
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )
            .unwrap();
            db.execute_batch(&format!("PRAGMA key = \"x'{}'\";", self.key_hex))
                .unwrap();
            db.query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap()
        }
    }

    /// A provisioned vault whose state database is an encrypted v9 file, keyed
    /// exactly like the vault keys it (`state/sqlcipher/v1`).
    fn rig() -> Rig {
        let home = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(home.path().join("security.json")).unwrap();
        security.initialize(SECRET).unwrap();
        let lease = security.require_unlocked().unwrap();
        let (crypto, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
        let root = home.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let derived = crypto
            .derived_key(&security, lease, b"state/sqlcipher/v1")
            .unwrap();
        let vault = VaultCaptureStore::open(&root, crypto, &security, lease).unwrap();
        let db = Connection::open_with_flags(
            root.join("state.sqlite3"),
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap();
        let bytes: &[u8] = derived.as_ref();
        let hex: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        db.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
            .unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        for (version, sql) in [
            (1, include_str!("../../crates/state-core/src/schema_v1.sql")),
            (2, include_str!("../../crates/state-core/src/schema_v2.sql")),
            (3, include_str!("../../crates/state-core/src/schema_v3.sql")),
            (4, include_str!("../../crates/state-core/src/schema_v4.sql")),
            (5, include_str!("../../crates/state-core/src/schema_v5.sql")),
            (6, include_str!("../../crates/state-core/src/schema_v6.sql")),
            (7, include_str!("../../crates/state-core/src/schema_v7.sql")),
            (8, include_str!("../../crates/state-core/src/schema_v8.sql")),
            (9, include_str!("../../crates/state-core/src/schema_v9.sql")),
        ] {
            db.execute_batch(sql).unwrap();
            db.execute(
                "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
                rusqlite::params![version, format!("{:x}", Sha256::digest(sql.as_bytes()))],
            )
            .unwrap();
        }
        db.pragma_update(None, "user_version", 9).unwrap();
        drop(db);
        Rig {
            home,
            security,
            vault,
            lease,
            gate: Mutex::new(()),
            ready: AtomicBool::new(true),
            key_hex: hex,
        }
    }

    fn pending(r: &Rig) -> bool {
        owner_status(&r.vault).unwrap().unwrap().migration_required
    }

    #[test]
    fn status_reports_a_pending_migration_and_the_normal_open_still_refuses() {
        let r = rig();
        let status = owner_status(&r.vault).unwrap().unwrap();
        assert_eq!(
            status,
            StateMigrationStatus {
                current_version: 9,
                target_version: SCHEMA_VERSION,
                migration_required: true,
            }
        );
        assert_eq!(
            r.vault.open_state_store().unwrap_err().code(),
            "MP_STATE_MIGRATION_REQUIRED"
        );
        let json = serde_json::to_string(&status).unwrap();
        assert!(!json.contains("path") && !json.contains("key"));
    }

    #[test]
    fn a_wrong_secret_or_relative_path_changes_nothing() {
        let r = rig();
        let backup = r.backup("refused.sqlite3");
        let hooks = Hooks::default();
        assert_eq!(
            owner_migrate(
                &r.vault,
                &r.authority(),
                &hooks,
                Path::new("relative.sqlite3"),
                SECRET
            )
            .unwrap_err(),
            ABSOLUTE_REQUIRED
        );
        assert!(
            owner_migrate(&r.vault, &r.authority(), &hooks, &backup, b"wrong-secret")
                .unwrap_err()
                .starts_with("MP_SECURITY_INVALID_CREDENTIALS")
        );
        assert!(!backup.exists());
        assert_eq!(r.stored_version(), 9);
    }

    #[test]
    fn consented_migration_writes_an_encrypted_backup_and_unblocks_state_commands() {
        let r = rig();
        let backup = r.backup("v9-backup.sqlite3");
        let receipt =
            owner_migrate(&r.vault, &r.authority(), &Hooks::default(), &backup, SECRET).unwrap();
        assert_eq!(receipt.from_version, 9);
        assert_eq!(receipt.to_version, SCHEMA_VERSION);
        assert!(receipt.backup_written);
        assert!(!fs::read(&backup).unwrap().starts_with(b"SQLite format 3\0"));
        assert!(!pending(&r));
        assert_eq!(r.stored_version(), SCHEMA_VERSION);
        // The command that used to stop on MP_STATE_MIGRATION_REQUIRED works.
        assert!(r.vault.open_state_store().is_ok());
        // Receipt carries no path.
        assert!(!serde_json::to_string(&receipt)
            .unwrap()
            .contains("v9-backup"));
        // Running it again is a no-op that writes no second backup.
        thread::sleep(Duration::from_millis(1100));
        let again = r.backup("second.sqlite3");
        let receipt =
            owner_migrate(&r.vault, &r.authority(), &Hooks::default(), &again, SECRET).unwrap();
        assert!(!receipt.backup_written);
        assert!(!again.exists());
    }

    #[test]
    fn an_existing_backup_file_is_never_overwritten_and_the_error_says_so() {
        let r = rig();
        let existing = r.backup("keep-me.sqlite3");
        fs::write(&existing, b"owner data").unwrap();
        let error = owner_migrate(
            &r.vault,
            &r.authority(),
            &Hooks::default(),
            &existing,
            SECRET,
        )
        .unwrap_err();
        assert!(
            error.starts_with("MP_VAULT_BACKUP_DESTINATION_EXISTS:"),
            "{error}"
        );
        assert_eq!(fs::read(&existing).unwrap(), b"owner data");
        assert_eq!(r.stored_version(), 9);
    }

    #[test]
    fn a_destination_inside_the_vault_is_refused_with_a_sanitized_error() {
        let r = rig();
        let inside = r.home.path().join("vault").join("inside.sqlite3");
        let error = owner_migrate(&r.vault, &r.authority(), &Hooks::default(), &inside, SECRET)
            .unwrap_err();
        // index-core reports state-layer failures under its authority code.
        assert_eq!(error, "MP_INDEX_AUTHORITY:unsafe state path");
        assert!(!error.contains(&*r.home.path().to_string_lossy()));
        assert!(!inside.exists());
        assert_eq!(r.stored_version(), 9);
    }

    /// Lock lands after re-authentication, before the commit. The in-gate check
    /// refuses; nothing is migrated and no backup is written.
    #[test]
    fn lock_before_the_commit_refuses_the_migration_without_mutation() {
        let r = rig();
        let backup = r.backup("locked.sqlite3");
        let (arrived_tx, arrived_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (arrived_tx, release_rx) = (Mutex::new(arrived_tx), Mutex::new(release_rx));
        let hooks = Hooks {
            after_connect: Some(Box::new(move || {
                arrived_tx.lock().unwrap().send(()).unwrap();
                let _ = release_rx
                    .lock()
                    .unwrap()
                    .recv_timeout(Duration::from_secs(20));
            })),
            before_commit: None,
        };
        let outcome = thread::scope(|scope| {
            let worker =
                scope.spawn(|| owner_migrate(&r.vault, &r.authority(), &hooks, &backup, SECRET));
            arrived_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            lock_document_authority(&r.gate, &r.ready, &r.security);
            release_tx.send(()).unwrap();
            worker.join().unwrap()
        });
        assert!(outcome.is_err(), "post-Lock migration reported success");
        assert!(!backup.exists());
        assert_eq!(
            r.stored_version(),
            9,
            "a refused migration changed the schema"
        );
    }
}
