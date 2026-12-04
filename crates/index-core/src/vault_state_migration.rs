//! Owner-consented migration of the encrypted authoritative state
//! (MP-R1-WP03-F1).
//!
//! `StateStore::open_encrypted` deliberately refuses to upgrade an existing
//! encrypted state database (`MP_STATE_MIGRATION_REQUIRED`): an ordinary
//! snapshot would leak plaintext, and an upgrade must be backed up first. This
//! module is the one sanctioned path forward. It reads the schema position
//! without changing anything, and migrates only when the caller names a fresh
//! backup destination outside the vault. The consent itself (fresh owner
//! re-authentication, serialization with Lock) is the desktop command's job;
//! this layer owns path safety and the truthfulness of the receipt.
//!
//! The backup covers `state.sqlite3` only. It is still encrypted under the
//! vault-derived state key, so it is restorable only with the same vault; it
//! is NOT a vault backup (use the online backup for that) and it does not copy
//! the archive, index or document databases.
use crate::{vault_archive::VaultCaptureStore, IndexError, Result};
use mind_place_state::{EncryptedSchemaStatus, StateError, StateStore};
use serde::Serialize;
use std::{
    fs,
    path::{Component, Path},
};
use zeroize::Zeroize;

const STATE_KEY_DOMAIN: &[u8] = b"state/sqlcipher/v1";

/// What a migration did. Never contains a path or key material.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct StateMigrationReceipt {
    pub from_version: i64,
    pub to_version: i64,
    /// True only when the encrypted backup file exists after this call. A
    /// vault that was already current writes no backup and reports false.
    pub backup_written: bool,
}

fn unsafe_path() -> IndexError {
    IndexError::State(StateError::UnsafePath)
}

/// The backup must be a NEW file in an existing directory outside the vault.
///
/// `starts_with` on the caller's string is not enough: `..` segments or a
/// differently-cased spelling would pass a lexical test while still landing
/// inside the vault, so containment is decided on canonical parents. The
/// original spelling is what gets used afterwards, so state-core's own
/// symlink and reparse-point refusal still applies at the moment of use.
fn check_backup_destination(root: &Path, destination: &Path) -> Result<()> {
    if !destination.is_absolute()
        || destination
            .components()
            .any(|part| matches!(part, Component::CurDir | Component::ParentDir))
        || destination.file_name().is_none()
    {
        return Err(unsafe_path());
    }
    let parent = destination.parent().ok_or_else(unsafe_path)?;
    let parent = fs::canonicalize(parent).map_err(|_| unsafe_path())?;
    let root = fs::canonicalize(root).map_err(|_| unsafe_path())?;
    if !parent.is_dir() || parent.starts_with(&root) {
        return Err(unsafe_path());
    }
    // Never overwrite or adopt an existing file; the owner picks a new name.
    if fs::symlink_metadata(destination).is_ok() {
        return Err(IndexError::Io(std::io::Error::from(
            std::io::ErrorKind::AlreadyExists,
        )));
    }
    Ok(())
}

impl VaultCaptureStore {
    /// Read-only schema position of this vault's authoritative state.
    /// `Ok(None)`: no state database yet, so there is nothing to migrate (the
    /// first ordinary open creates it at the current schema).
    pub fn state_migration_status(&self) -> Result<Option<EncryptedSchemaStatus>> {
        let mut key = self.derived_sqlcipher_key(STATE_KEY_DOMAIN)?;
        let status = StateStore::encrypted_schema_status(
            self.root.join("state.sqlite3"),
            key,
            &self.gate,
            self.lease,
        );
        key.zeroize();
        Ok(status?)
    }

    /// Migrates the encrypted state forward after writing a verified,
    /// still-encrypted backup of it to `backup_destination` (absolute, new
    /// file, outside the vault). An already-current state is a no-op that
    /// writes no backup. A failure after the backup file was created leaves it
    /// in place for the owner to dispose of; nothing is deleted here.
    ///
    /// The caller MUST have obtained fresh owner consent and be serialized
    /// with Lock; this method does neither.
    pub fn migrate_state_with_backup(
        &self,
        backup_destination: &Path,
    ) -> Result<StateMigrationReceipt> {
        let before = self
            .state_migration_status()?
            .ok_or(IndexError::State(StateError::InvalidValue))?;
        if !before.migration_required() {
            return Ok(StateMigrationReceipt {
                from_version: before.current_version,
                to_version: before.current_version,
                backup_written: false,
            });
        }
        check_backup_destination(&self.root, backup_destination)?;
        let mut key = self.derived_sqlcipher_key(STATE_KEY_DOMAIN)?;
        let migrated = StateStore::migrate_encrypted_with_backup(
            self.root.join("state.sqlite3"),
            key,
            &self.gate,
            self.lease,
            backup_destination,
        );
        key.zeroize();
        drop(migrated?);
        // Do not trust the call's own success: re-read the stored version.
        let after = self
            .state_migration_status()?
            .ok_or(IndexError::State(StateError::Corrupt))?;
        if after.migration_required() {
            return Err(IndexError::State(StateError::Corrupt));
        }
        Ok(StateMigrationReceipt {
            from_version: before.current_version,
            to_version: after.current_version,
            backup_written: fs::symlink_metadata(backup_destination).is_ok(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mind_place_security::{vault::CryptoVault, SecurityGate, UnlockLease};
    use mind_place_state::{APPLICATION_ID, SCHEMA_VERSION};
    use rusqlite::{Connection, OpenFlags};
    use sha2::{Digest, Sha256};
    use std::path::PathBuf;

    struct Fixture {
        home: tempfile::TempDir,
        gate: SecurityGate,
        lease: UnlockLease,
        store: VaultCaptureStore,
    }

    impl Fixture {
        fn root(&self) -> PathBuf {
            self.home.path().join("vault")
        }
        fn state_path(&self) -> PathBuf {
            self.root().join("state.sqlite3")
        }
    }

    fn fixture() -> Fixture {
        let home = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic-state-migration-password")
            .unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, _recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let root = home.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
        Fixture {
            home,
            gate,
            lease,
            store,
        }
    }

    /// An encrypted v9 state database keyed exactly as the vault keys it.
    fn seed_v9(fx: &Fixture) {
        let key = fx.store.derived_sqlcipher_key(STATE_KEY_DOMAIN).unwrap();
        let db = Connection::open_with_flags(
            fx.state_path(),
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )
        .unwrap();
        let hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
        db.execute_batch(&format!("PRAGMA key = \"x'{hex}'\";"))
            .unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        for (version, sql) in [
            (1, include_str!("../../state-core/src/schema_v1.sql")),
            (2, include_str!("../../state-core/src/schema_v2.sql")),
            (3, include_str!("../../state-core/src/schema_v3.sql")),
            (4, include_str!("../../state-core/src/schema_v4.sql")),
            (5, include_str!("../../state-core/src/schema_v5.sql")),
            (6, include_str!("../../state-core/src/schema_v6.sql")),
            (7, include_str!("../../state-core/src/schema_v7.sql")),
            (8, include_str!("../../state-core/src/schema_v8.sql")),
            (9, include_str!("../../state-core/src/schema_v9.sql")),
        ] {
            db.execute_batch(sql).unwrap();
            db.execute(
                "INSERT INTO schema_migrations(version,checksum) VALUES(?1,?2)",
                rusqlite::params![version, format!("{:x}", Sha256::digest(sql.as_bytes()))],
            )
            .unwrap();
        }
        db.execute(
            "INSERT INTO projects(id,name) VALUES('proj:vault','Vault Project')",
            [],
        )
        .unwrap();
        db.pragma_update(None, "user_version", 9).unwrap();
    }

    #[test]
    fn status_is_none_without_a_database_and_reports_v9_without_changing_it() {
        let fx = fixture();
        assert_eq!(fx.store.state_migration_status().unwrap(), None);
        // A status read creates nothing.
        assert!(!fx.state_path().exists());

        seed_v9(&fx);
        let status = fx.store.state_migration_status().unwrap().unwrap();
        assert_eq!(status.current_version, 9);
        assert_eq!(status.target_version, SCHEMA_VERSION);
        assert!(status.migration_required());
        // Reading twice is stable: it never migrates as a side effect.
        assert_eq!(fx.store.state_migration_status().unwrap(), Some(status));
        // The ordinary open path still refuses, with the stable code.
        assert_eq!(
            fx.store.open_state_store().unwrap_err().code(),
            "MP_STATE_MIGRATION_REQUIRED"
        );
    }

    #[test]
    fn migration_writes_an_encrypted_backup_outside_the_vault_then_opens_normally() {
        let fx = fixture();
        seed_v9(&fx);
        let backup = fx.home.path().join("state-v9-backup.sqlite3");
        let receipt = fx.store.migrate_state_with_backup(&backup).unwrap();
        assert_eq!(
            receipt,
            StateMigrationReceipt {
                from_version: 9,
                to_version: SCHEMA_VERSION,
                backup_written: true,
            }
        );
        let bytes = fs::read(&backup).unwrap();
        assert!(!bytes.starts_with(b"SQLite format 3\0"));
        assert!(!bytes
            .windows(b"Vault Project".len())
            .any(|w| w == b"Vault Project"));
        // Ordinary encrypted open now works and the project survived.
        let state = fx.store.open_state_store().unwrap();
        assert_eq!(
            state.get_project("proj:vault").unwrap().unwrap().name,
            "Vault Project"
        );
        assert!(!fx
            .store
            .state_migration_status()
            .unwrap()
            .unwrap()
            .migration_required());
    }

    #[test]
    fn an_already_current_vault_is_a_no_op_that_writes_no_backup() {
        let fx = fixture();
        drop(fx.store.open_state_store().unwrap());
        let backup = fx.home.path().join("not-needed.sqlite3");
        let receipt = fx.store.migrate_state_with_backup(&backup).unwrap();
        assert_eq!(receipt.from_version, SCHEMA_VERSION);
        assert_eq!(receipt.to_version, SCHEMA_VERSION);
        assert!(!receipt.backup_written);
        assert!(!backup.exists());
    }

    #[test]
    fn no_database_means_nothing_to_migrate_and_an_error_not_a_receipt() {
        let fx = fixture();
        let backup = fx.home.path().join("never.sqlite3");
        assert!(matches!(
            fx.store.migrate_state_with_backup(&backup),
            Err(IndexError::State(StateError::InvalidValue))
        ));
        assert!(!backup.exists());
        assert!(!fx.state_path().exists());
    }

    #[test]
    fn unsafe_backup_destinations_are_refused_before_anything_is_written() {
        let fx = fixture();
        seed_v9(&fx);
        let is_unsafe = |path: PathBuf| {
            matches!(
                fx.store.migrate_state_with_backup(&path),
                Err(IndexError::State(StateError::UnsafePath))
            )
        };
        // Relative.
        assert!(is_unsafe(PathBuf::from("relative-backup.sqlite3")));
        // Inside the vault, plainly and through a `..` detour.
        assert!(is_unsafe(fx.root().join("inside.sqlite3")));
        assert!(is_unsafe(
            fx.root().join("..").join("vault").join("detour.sqlite3")
        ));
        // A differently cased spelling of the vault root: on a case-insensitive
        // filesystem it is the same directory (so canonical containment must
        // catch it); elsewhere it does not exist. Refused either way.
        assert!(is_unsafe(
            PathBuf::from(fx.root().to_string_lossy().to_uppercase()).join("cased.sqlite3")
        ));
        // Parent directory does not exist.
        assert!(is_unsafe(
            fx.home.path().join("missing-dir").join("b.sqlite3")
        ));
        // A pre-existing file is never overwritten or adopted.
        let existing = fx.home.path().join("existing.sqlite3");
        fs::write(&existing, b"owner data").unwrap();
        assert!(matches!(
            fx.store.migrate_state_with_backup(&existing),
            Err(IndexError::Io(_))
        ));
        assert_eq!(fs::read(&existing).unwrap(), b"owner data");
        // Nothing migrated, no stray backup inside the vault.
        assert!(fx
            .store
            .state_migration_status()
            .unwrap()
            .unwrap()
            .migration_required());
        assert!(!fx.root().join("state-backups").exists());
    }

    #[test]
    fn a_locked_vault_cannot_read_status_or_migrate() {
        let fx = fixture();
        seed_v9(&fx);
        fx.gate.lock();
        let backup = fx.home.path().join("locked.sqlite3");
        assert!(fx.store.state_migration_status().is_err());
        assert!(fx.store.migrate_state_with_backup(&backup).is_err());
        assert!(!backup.exists());
        let _ = fx.lease;
    }
}
