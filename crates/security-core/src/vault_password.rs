//! MP-SEC-13: the stored password check (`security-v1.json`) and the password
//! wrap in the vault file change together.
//!
//! Journal states, in the folder of `security-v1.json`:
//! - absent: both files are as they were; the old password works in both.
//! - present: the change is decided. It holds both complete new files, and
//!   every step after its publication is redone from it until it is removed.
//!   The new password is the only one that will work.
//!
//! Every file is written beside its target folder, flushed, read back and only
//! then renamed into place. Archive data is never touched.
use crate::{
    new_config, read_config, remaining_block, validate_config, validate_new_secret,
    vault::{CryptoVault, RecoverySecret, VaultManifest, FORMAT_VERSION, LEGACY_FORMAT_VERSION},
    verify_secret, Result, SecurityError, SecurityGate, StoredSecurityConfig, UnlockLease,
};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::Duration,
};

const JOURNAL_NAME: &str = "password-journal-v1.json";
const STAGE_PREFIX: &str = ".mp-sec13-stage-";
const VAULT_FILE: &str = "vault-v1.json";
const JOURNAL_VERSION: u32 = 1;
const MAX_JOURNAL_BYTES: u64 = 48 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    format_version: u32,
    security: StoredSecurityConfig,
    vault: VaultManifest,
}

/// Points at which a crash leaves a different state on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    JournalStaged,
    JournalPublished,
    VaultStaged,
    VaultReplaced,
    ConfigStaged,
    ConfigReplaced,
}

type Checkpoint<'a> = &'a mut dyn FnMut(Step) -> Result<()>;

impl SecurityGate {
    fn journal_path(&self) -> PathBuf {
        self.config_path().with_file_name(JOURNAL_NAME)
    }

    fn folder(&self) -> Result<&Path> {
        self.config_path().parent().ok_or(SecurityError::UnsafePath)
    }

    /// Complete a change that was decided before a crash or an error. Call it
    /// before checking a password. Without a journal it only clears leftovers.
    pub fn finish_password_change(&self, vault_root: &Path) -> Result<()> {
        let path = self.journal_path();
        crate::validate_path(&path)?;
        if path.exists() {
            let journal = read_journal(&path)?;
            self.apply(&journal, vault_root, &mut |_| Ok(()))?;
        }
        sweep(self.folder()?);
        Ok(())
    }

    /// Open the vault for an owner who has just unlocked with `password`. A
    /// format 1 vault (DPAPI alone) is re-wrapped first. A format newer than
    /// the file on disk was seen here before fails closed.
    pub fn open_vault(
        &self,
        lease: UnlockLease,
        password: &[u8],
        vault_root: &Path,
    ) -> Result<CryptoVault> {
        self.open_vault_with(lease, password, vault_root, &mut |_| Ok(()))
    }

    fn open_vault_with(
        &self,
        lease: UnlockLease,
        password: &[u8],
        vault_root: &Path,
        checkpoint: Checkpoint,
    ) -> Result<CryptoVault> {
        self.validate_lease(lease)?;
        self.finish_password_change(vault_root)?;
        let mut config = read_config(self.config_path())?;
        validate_config(&config)?;
        let manifest = VaultManifest::read(vault_root)?;
        refuse_downgrade(&config, &manifest)?;
        if manifest.format_version == LEGACY_FORMAT_VERSION {
            // The wrap must never disagree with the stored password check.
            verify_secret(password, &config.password_hash)?;
            let vault = CryptoVault::restore_legacy_dpapi(self, lease, &manifest)?;
            let next = vault.bind_password(&manifest, password)?;
            config.vault_format = Some(FORMAT_VERSION);
            let journal = Journal {
                format_version: JOURNAL_VERSION,
                security: config,
                vault: next,
            };
            self.commit(&journal, password, &vault, vault_root, checkpoint)?;
            let reopened = VaultManifest::read(vault_root)?;
            return CryptoVault::restore_with_password(self, lease, &reopened, password);
        }
        let vault = CryptoVault::restore_with_password(self, lease, &manifest, password)?;
        if config.vault_format.is_none() {
            config.vault_format = Some(FORMAT_VERSION);
            self.replace_config(&config, checkpoint)?;
        }
        Ok(vault)
    }

    /// Change the password of the unlocked owner. `vault_root` is `None` for
    /// an older, unencrypted profile, where only the password check exists.
    pub fn change_password(
        &self,
        lease: UnlockLease,
        current: &[u8],
        new: &[u8],
        vault_root: Option<&Path>,
    ) -> Result<()> {
        self.healed(vault_root, |checkpoint| {
            self.change_password_with(lease, current, new, vault_root, checkpoint)
        })
    }

    fn change_password_with(
        &self,
        lease: UnlockLease,
        current: &[u8],
        new: &[u8],
        vault_root: Option<&Path>,
        checkpoint: Checkpoint,
    ) -> Result<()> {
        self.validate_lease(lease)?;
        validate_new_secret(new)?;
        self.reauthenticate(lease, current)?;
        let Some(vault_root) = vault_root else {
            let mut config = new_config(new)?;
            config.vault_format = read_config(self.config_path())?.vault_format;
            return self.replace_config(&config, checkpoint);
        };
        self.finish_password_change(vault_root)?;
        let manifest = VaultManifest::read(vault_root)?;
        let vault = CryptoVault::restore_with_password(self, lease, &manifest, current)?;
        let journal = Journal {
            format_version: JOURNAL_VERSION,
            security: encrypted_config(new)?,
            vault: vault.bind_password(&manifest, new)?,
        };
        self.validate_lease(lease)?;
        self.commit(&journal, new, &vault, vault_root, checkpoint)
    }

    /// Set a new password with the offline recovery code, on the locked gate.
    /// It does not unlock. A wrong code changes nothing and counts against the
    /// wrong-attempt limit.
    pub fn reset_password_with_recovery(
        &self,
        recovery: &RecoverySecret,
        new: &[u8],
        vault_root: &Path,
    ) -> Result<()> {
        self.healed(Some(vault_root), |checkpoint| {
            self.reset_password_with(recovery, new, vault_root, checkpoint)
        })
    }

    fn reset_password_with(
        &self,
        recovery: &RecoverySecret,
        new: &[u8],
        vault_root: &Path,
        checkpoint: Checkpoint,
    ) -> Result<()> {
        validate_new_secret(new)?;
        {
            let state = self.lock_state();
            if !state.configured {
                return Err(SecurityError::NotConfigured);
            }
            if let Some(remaining) = remaining_block(&state) {
                return Err(SecurityError::RateLimited {
                    retry_after_ms: crate::duration_ms_ceil(remaining),
                });
            }
        }
        self.finish_password_change(vault_root)?;
        let config = read_config(self.config_path())?;
        validate_config(&config)?;
        let manifest = VaultManifest::read(vault_root)?;
        refuse_downgrade(&config, &manifest)?;
        let vault = match CryptoVault::unwrap_recovery(&manifest, recovery) {
            Ok(vault) => vault,
            Err(SecurityError::Crypto) => {
                self.record_failed_attempt();
                return Err(SecurityError::InvalidCredentials);
            }
            Err(error) => return Err(error),
        };
        let journal = Journal {
            format_version: JOURNAL_VERSION,
            security: encrypted_config(new)?,
            vault: vault.bind_password(&manifest, new)?,
        };
        self.commit(&journal, new, &vault, vault_root, checkpoint)?;
        self.clear_failed_attempts();
        Ok(())
    }

    /// An error after this change published its journal does not undo it:
    /// finish it now, or say plainly that it will finish at the next unlock.
    /// An earlier error stays an error, even though an older journal that is
    /// still pending is finished here too.
    fn healed(
        &self,
        vault_root: Option<&Path>,
        change: impl FnOnce(Checkpoint) -> Result<()>,
    ) -> Result<()> {
        let mut published = false;
        let result = change(&mut |step| {
            published |= step == Step::JournalPublished;
            Ok(())
        });
        match (result, vault_root) {
            (Err(error), Some(root)) if self.journal_path().exists() => {
                let finished = self.finish_password_change(root);
                if published {
                    finished.map_err(|_| SecurityError::ChangePending)
                } else {
                    Err(error)
                }
            }
            (result, _) => result,
        }
    }

    fn commit(
        &self,
        journal: &Journal,
        password: &[u8],
        vault: &CryptoVault,
        vault_root: &Path,
        checkpoint: Checkpoint,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(journal).map_err(|_| SecurityError::InvalidConfig)?;
        // Prove, from the bytes that will be written, that the new password
        // passes both the check and the wrap before anything is replaced.
        let proof = parse_journal(&bytes)?;
        verify_secret(password, &proof.security.password_hash)?;
        if proof.vault.validate()? != vault.id() {
            return Err(SecurityError::Crypto);
        }
        if !CryptoVault::unwrap_password(&proof.vault, password)?.same_key(vault) {
            return Err(SecurityError::Crypto);
        }
        let stage = self.stage(&bytes)?;
        checkpoint(Step::JournalStaged)?;
        stage.publish(&self.journal_path(), false)?;
        checkpoint(Step::JournalPublished)?;
        self.apply(&proof, vault_root, checkpoint)
    }

    fn apply(&self, journal: &Journal, vault_root: &Path, checkpoint: Checkpoint) -> Result<()> {
        let target = vault_root.join(VAULT_FILE);
        crate::validate_path(vault_root)?;
        crate::validate_path(&target)?;
        // A journal never creates a vault or moves one to another identity.
        if VaultManifest::read(vault_root)?.vault_id_b64 != journal.vault.vault_id_b64 {
            return Err(SecurityError::InvalidConfig);
        }
        let bytes = serde_json::to_vec(&journal.vault).map_err(|_| SecurityError::InvalidConfig)?;
        let stage = self.stage(&bytes)?;
        checkpoint(Step::VaultStaged)?;
        stage.publish(&target, true)?;
        checkpoint(Step::VaultReplaced)?;
        self.replace_config(&journal.security, checkpoint)?;
        fs::remove_file(self.journal_path())?;
        Ok(())
    }

    fn replace_config(&self, config: &StoredSecurityConfig, checkpoint: Checkpoint) -> Result<()> {
        validate_config(config)?;
        crate::validate_path(self.config_path())?;
        let bytes = serde_json::to_vec_pretty(config).map_err(|_| SecurityError::InvalidConfig)?;
        let stage = self.stage(&bytes)?;
        checkpoint(Step::ConfigStaged)?;
        stage.publish(self.config_path(), true)?;
        checkpoint(Step::ConfigReplaced)
    }

    /// A flushed, read-back copy of `bytes` next to the security file. The
    /// vault folder itself only ever holds the vault (backups inventory it).
    fn stage(&self, bytes: &[u8]) -> Result<Stage> {
        let folder = self.folder()?;
        crate::validate_path(folder)?;
        let mut random = [0u8; 8];
        getrandom::fill(&mut random).map_err(|_| SecurityError::Crypto)?;
        let name: String = random.iter().map(|b| format!("{b:02x}")).collect();
        let stage = Stage(folder.join(format!("{STAGE_PREFIX}{name}")));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&stage.0)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        if fs::read(&stage.0)? != bytes {
            return Err(SecurityError::Crypto);
        }
        Ok(stage)
    }
}

/// Removed on drop unless it was renamed into place.
struct Stage(PathBuf);

impl Stage {
    fn publish(self, target: &Path, replace: bool) -> Result<()> {
        // A scanner may hold the target for a moment.
        let mut tries = 0;
        loop {
            match crate::vault_fs::rename(&self.0, target, replace) {
                Ok(()) => return Ok(()),
                Err(error)
                    if tries < 20 && error.kind() == std::io::ErrorKind::PermissionDenied =>
                {
                    tries += 1;
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err(error) => return Err(error.into()),
            }
        }
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// Stage files left by a crash. They hold nothing the journal or the files do
/// not, and are never read.
fn sweep(folder: &Path) {
    let Ok(entries) = fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(STAGE_PREFIX));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn encrypted_config(secret: &[u8]) -> Result<StoredSecurityConfig> {
    let mut config = new_config(secret)?;
    config.vault_format = Some(FORMAT_VERSION);
    Ok(config)
}

fn refuse_downgrade(config: &StoredSecurityConfig, manifest: &VaultManifest) -> Result<()> {
    match config.vault_format {
        Some(seen) if manifest.format_version < seen => Err(SecurityError::VaultDowngrade),
        _ => Ok(()),
    }
}

fn parse_journal(bytes: &[u8]) -> Result<Journal> {
    let journal: Journal =
        serde_json::from_slice(bytes).map_err(|_| SecurityError::InvalidConfig)?;
    if journal.format_version != JOURNAL_VERSION {
        return Err(SecurityError::UnsupportedSchema);
    }
    validate_config(&journal.security)?;
    journal.vault.validate()?;
    if journal.security.vault_format != Some(FORMAT_VERSION)
        || journal.vault.format_version != FORMAT_VERSION
        || journal.vault.password_wrap.is_none()
    {
        return Err(SecurityError::InvalidConfig);
    }
    Ok(journal)
}

fn read_journal(path: &Path) -> Result<Journal> {
    let mut bytes = Vec::new();
    File::open(path)?
        .take(MAX_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MAX_JOURNAL_BYTES {
        return Err(SecurityError::InvalidConfig);
    }
    parse_journal(&bytes)
}

#[cfg(test)]
mod tests;
