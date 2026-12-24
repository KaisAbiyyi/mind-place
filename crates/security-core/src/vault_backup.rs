//! Owner-triggered, generation-tagged portable encrypted backup (no automatic
//! retention, deletion, root reauthorization or legacy migration).
//! Source state must have already been quiesced and checkpointed by caller.
use crate::vault::{ContentKind, CryptoVault, VaultManifest};
use crate::vault_fence::{VaultWriterFence, WRITER_LOCK_NAME};
use crate::{Result, SecurityError, SecurityGate, UnlockLease};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Component, Path, PathBuf},
};

const VERSION: u32 = 2;
const MAX_FILES: usize = 100_000;
// Keep the historical file cap while bounding combined enumeration and
// directory-only fan-out independently.
const MAX_TOTAL_ENTRIES: usize = 200_000;
const MAX_DIRECTORIES: usize = 100_000;
const MAX_DIRECTORY_DEPTH: usize = 5;
const MAX_MANIFEST: usize = 24 * 1024 * 1024;

#[derive(Clone, Copy)]
struct InventoryLimits {
    max_entries: usize,
    max_directories: usize,
    max_files: usize,
    max_depth: usize,
}

const PRODUCTION_INVENTORY_LIMITS: InventoryLimits = InventoryLimits {
    max_entries: MAX_TOTAL_ENTRIES,
    max_directories: MAX_DIRECTORIES,
    max_files: MAX_FILES,
    max_depth: MAX_DIRECTORY_DEPTH,
};

struct InventoryBudget {
    limits: InventoryLimits,
    entries: usize,
    directories: usize,
    files: usize,
}

impl InventoryBudget {
    fn new(limits: InventoryLimits) -> Self {
        Self {
            limits,
            entries: 0,
            directories: 0,
            files: 0,
        }
    }

    fn record_entry(&mut self) -> Result<()> {
        self.entries = self
            .entries
            .checked_add(1)
            .ok_or(SecurityError::InvalidConfig)?;
        if self.entries > self.limits.max_entries {
            return Err(SecurityError::InvalidConfig);
        }
        Ok(())
    }

    fn record_directory(&mut self, depth: usize) -> Result<()> {
        self.directories = self
            .directories
            .checked_add(1)
            .ok_or(SecurityError::InvalidConfig)?;
        if self.directories > self.limits.max_directories || depth > self.limits.max_depth {
            return Err(SecurityError::InvalidConfig);
        }
        Ok(())
    }

    fn record_payload_file(&mut self) -> Result<()> {
        self.files = self
            .files
            .checked_add(1)
            .ok_or(SecurityError::InvalidConfig)?;
        if self.files > self.limits.max_files {
            return Err(SecurityError::InvalidConfig);
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BackupCheckpoint {
    PackageStagingCreated,
    PayloadCopyChunk,
    ManifestPartiallyWritten,
    BeforeBackupPublish,
    InsideBackupPublishFence,
    RestoreStagingCreated,
    RestorePayloadCopyChunk,
    BeforeRestorePublish,
    InsideRestorePublishFence,
}
const MAX_FILE_SIZE: u64 = 8 * 1024 * 1024 * 1024;
const MAX_TOTAL_SIZE: u64 = 512 * 1024 * 1024 * 1024;
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileReceipt {
    path: String,
    length: u64,
    sha256: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PackageManifest {
    version: u32,
    vault_id_b64: String,
    generation: u64,
    files: Vec<FileReceipt>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BackupMetadata {
    pub version: u32,
    pub vault_id_b64: String,
    pub generation: u64,
    pub count: usize,
}
pub struct PortableBackup;
impl PortableBackup {
    /// Caller chooses destination and retention; NEVER reads external approved roots.
    /// State must be a consistent encrypted SQLCipher snapshot (no open WAL).
    pub fn create(
        gate: &SecurityGate,
        lease: UnlockLease,
        vault: &CryptoVault,
        vault_root: &Path,
        destination: &Path,
        generation: u64,
    ) -> Result<BackupMetadata> {
        Self::create_with_checkpoint(
            gate,
            lease,
            vault,
            vault_root,
            destination,
            generation,
            |_, _| Ok(()),
        )
    }

    fn create_with_checkpoint(
        gate: &SecurityGate,
        lease: UnlockLease,
        vault: &CryptoVault,
        vault_root: &Path,
        destination: &Path,
        generation: u64,
        mut checkpoint: impl FnMut(BackupCheckpoint, &Path) -> Result<()>,
    ) -> Result<BackupMetadata> {
        gate.validate_lease(lease)?;
        safe(vault_root)?;
        safe(destination)?;
        let resolved = crate::vault_fs::checked_new_destination(vault_root, destination)?;
        let destination = resolved.as_path();
        // Hold an exclusive cross-process writer fence throughout inventory,
        // copy, source recheck and backup publication. Product writer coverage
        // is inventoried in docs/implementation-plan/2026-10-28-mp9b-owner-runtime-and-writers.md.
        // MP-R1-WP01 phase 2 (§8, reviewer decision 6): never back up while a
        // vault import job runs; hold the job lock so none starts meanwhile.
        let _no_import = import_job_idle(vault_root)?;
        let _snapshot_fence = VaultWriterFence::snapshot(vault_root)?;
        if destination.starts_with(vault_root) || vault_root.starts_with(destination) {
            return Err(SecurityError::UnsafePath);
        }
        let original = VaultManifest::read(vault_root)?;
        if original.vault_id_b64 != STANDARD.encode(vault.id()) {
            return Err(SecurityError::Crypto);
        }
        if destination.exists() {
            return Err(SecurityError::AlreadyConfigured);
        }
        // Conservative offline inventory: refuse unexpected app-owned files
        // rather than silently produce an incomplete "full" backup.
        let files = inventory(vault_root)?;
        let staging = destination.with_extension("mp9b-partial");
        if staging.exists() {
            return Err(SecurityError::AlreadyConfigured);
        }
        let parent = destination.parent().ok_or(SecurityError::UnsafePath)?;
        safe(parent)?;
        // Persist and flush the wrapped recovery key before any publication.
        original.portable().persist_new(&staging)?;
        checkpoint(BackupCheckpoint::PackageStagingCreated, &staging)?;
        // On errors the staging folder is intentionally left for explicit
        // owner disposition; never auto-delete snapshots on catch/rollback.
        let expected_files = files.clone();
        let mut receipts = Vec::with_capacity(files.len());
        let mut cumulative = 0u64;
        for rel in files {
            gate.validate_lease(lease)?;
            valid_relative(&rel)?;
            let source = vault_root.join(&rel);
            safe(&source)?;
            let meta = fs::metadata(&source)?;
            if !meta.is_file() || meta.len() > MAX_FILE_SIZE {
                return Err(SecurityError::InvalidConfig);
            }
            cumulative = cumulative
                .checked_add(meta.len())
                .ok_or(SecurityError::InvalidConfig)?;
            if cumulative > MAX_TOTAL_SIZE {
                return Err(SecurityError::InvalidConfig);
            }
            if !matches!(
                rel.as_path(),
                p if p == Path::new("state.sqlite3")
                    || p == Path::new("index.sqlite3")
                    || p == Path::new("document-index.sqlite3")
                    || p == Path::new("archive-index.sqlite3")
            ) && !starts_with(&source, b"MPOS\x01")?
            {
                return Err(SecurityError::Crypto);
            }
            let target = staging.join("payload").join(&rel);
            fs::create_dir_all(target.parent().ok_or(SecurityError::UnsafePath)?)?;
            let mut input = File::open(&source)?;
            let mut output = OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&target)?;
            let (size, digest) = copy_digest_with_checkpoint(&mut input, &mut output, || {
                checkpoint(BackupCheckpoint::PayloadCopyChunk, &target)
            })?;
            output.sync_all()?;
            if size != meta.len() {
                return Err(SecurityError::Crypto);
            }
            let relative = rel
                .to_str()
                .ok_or(SecurityError::InvalidConfig)?
                .replace('\\', "/");
            receipts.push(FileReceipt {
                path: relative,
                length: size,
                sha256: digest,
            });
        }
        // Detect source changes or newly added immutable objects before publish.
        // This is a fail-closed offline verification, NOT an online snapshot
        // coordinator. Writers must still be stopped by the caller.
        verify_quiescent_sources(vault_root, &expected_files, &receipts)?;
        gate.validate_lease(lease)?;
        let manifest = PackageManifest {
            version: VERSION,
            vault_id_b64: STANDARD.encode(vault.id()),
            generation,
            files: receipts,
        };
        let body = serde_json::to_vec(&manifest).map_err(|_| SecurityError::Crypto)?;
        if body.len() > MAX_MANIFEST {
            return Err(SecurityError::InvalidConfig);
        }
        let ciphertext = vault.seal(
            gate,
            lease,
            ContentKind::Backup,
            &generation.to_be_bytes(),
            &body,
        )?;
        let manifest_path = staging.join("manifest.enc");
        let mut encrypted_manifest = File::create_new(&manifest_path)?;
        let split = (ciphertext.len() / 2).max(1);
        encrypted_manifest.write_all(&ciphertext[..split])?;
        checkpoint(BackupCheckpoint::ManifestPartiallyWritten, &manifest_path)?;
        encrypted_manifest.write_all(&ciphertext[split..])?;
        encrypted_manifest.sync_all()?;
        let meta = BackupMetadata {
            version: VERSION,
            vault_id_b64: manifest.vault_id_b64,
            generation,
            count: manifest.files.len(),
        };
        let mut metadata_file = File::create_new(staging.join("bundle.json"))?;
        metadata_file.write_all(&serde_json::to_vec(&meta).map_err(|_| SecurityError::Crypto)?)?;
        metadata_file.sync_all()?;
        // Windows denies renaming directories containing files whose open
        // handles do not share DELETE. Finish and close *all* staging writers
        // before publishing the complete snapshot via atomic rename.
        drop(metadata_file);
        drop(encrypted_manifest);
        // An authenticated manifest alone must not excuse unlisted ciphertext
        // appearing inside the staged package (or missing payload files).
        let expected = manifest
            .files
            .iter()
            .map(|file| file.path.clone())
            .collect();
        verify_package_inventory(&staging, &expected)?;
        // File sync alone does not persist freshly created parent-directory
        // entries on POSIX. Sync nested dirs before the nonreplacing rename.
        let mut sync_budget = InventoryBudget::new(PRODUCTION_INVENTORY_LIMITS);
        sync_directory_tree(&staging, &staging.join("payload"), &mut sync_budget)?;
        // Recheck after directory sync so entries added during the sync walk
        // cannot be published outside the authenticated inventory.
        verify_package_inventory(&staging, &expected)?;
        gate.validate_lease(lease)?;
        checkpoint(BackupCheckpoint::BeforeBackupPublish, destination)?;
        // Lease validation and the no-replace rename are one operation with
        // respect to Lock: staging/verification above stays outside the fence.
        gate.publish_under_lease(lease, || {
            checkpoint(BackupCheckpoint::InsideBackupPublishFence, destination)?;
            crate::vault_fs::publish_new_directory(&staging, destination)
        })?;
        Ok(meta)
    }

    /// Recovery is independent of the original Windows user/machine DPAPI blob.
    /// Only a new output path is accepted; no overwrite or external root grant.
    pub fn restore(
        gate: &SecurityGate,
        lease: UnlockLease,
        backup_root: &Path,
        destination: &Path,
        recovery: &crate::vault::RecoverySecret,
    ) -> Result<BackupMetadata> {
        Self::restore_with_limits_and_checkpoint(
            gate,
            lease,
            backup_root,
            destination,
            recovery,
            PRODUCTION_INVENTORY_LIMITS,
            |_, _| Ok(()),
        )
    }

    fn restore_with_limits_and_checkpoint(
        gate: &SecurityGate,
        lease: UnlockLease,
        backup_root: &Path,
        destination: &Path,
        recovery: &crate::vault::RecoverySecret,
        limits: InventoryLimits,
        mut checkpoint: impl FnMut(BackupCheckpoint, &Path) -> Result<()>,
    ) -> Result<BackupMetadata> {
        gate.validate_lease(lease)?;
        safe(backup_root)?;
        safe(destination)?;
        let resolved = crate::vault_fs::checked_new_destination(backup_root, destination)?;
        let destination = resolved.as_path();
        if backup_root.starts_with(destination) || destination.starts_with(backup_root) {
            return Err(SecurityError::UnsafePath);
        }
        if destination.exists() {
            return Err(SecurityError::AlreadyConfigured);
        }
        let original = VaultManifest::read(backup_root)?;
        let vault = CryptoVault::restore_with_recovery(gate, lease, &original, recovery)?;
        let meta: BackupMetadata =
            serde_json::from_slice(&bounded(&backup_root.join("bundle.json"), 4096)?)
                .map_err(|_| SecurityError::InvalidConfig)?;
        if meta.version != VERSION || meta.vault_id_b64 != STANDARD.encode(vault.id()) {
            return Err(SecurityError::Crypto);
        }
        let bytes = bounded(&backup_root.join("manifest.enc"), MAX_MANIFEST + 100)?;
        let clear = vault.unseal(
            gate,
            lease,
            ContentKind::Backup,
            &meta.generation.to_be_bytes(),
            &bytes,
        )?;
        let manifest: PackageManifest =
            serde_json::from_slice(&clear).map_err(|_| SecurityError::Crypto)?;
        if manifest.version != VERSION
            || manifest.vault_id_b64 != meta.vault_id_b64
            || manifest.generation != meta.generation
            || manifest.files.len() != meta.count
            || manifest.files.len() > MAX_FILES
        {
            return Err(SecurityError::Crypto);
        }
        // Verify everything before creating even the staging destination.
        let mut seen = std::collections::HashSet::new();
        let mut total = 0u64;
        for receipt in &manifest.files {
            gate.validate_lease(lease)?;
            let relative = Path::new(&receipt.path);
            valid_relative(relative)?;
            if !allowed(relative)
                || !seen.insert(receipt.path.clone())
                || receipt.length > MAX_FILE_SIZE
            {
                return Err(SecurityError::Crypto);
            }
            total = total
                .checked_add(receipt.length)
                .ok_or(SecurityError::Crypto)?;
            if total > MAX_TOTAL_SIZE {
                return Err(SecurityError::Crypto);
            }
            let source = backup_root.join("payload").join(relative);
            safe(&source)?;
            let mut input = File::open(source)?;
            let (length, digest) = digest_file(&mut input)?;
            if length != receipt.length || digest != receipt.sha256 {
                return Err(SecurityError::Crypto);
            }
        }
        if !seen.contains("state.sqlite3") {
            return Err(SecurityError::Crypto);
        }
        // Reject unmanifested files, hidden payload additions, unexpected
        // package metadata or unsafe entries before creating a restore root.
        verify_package_inventory_with_limits(backup_root, &seen, limits)?;
        let staging = destination.with_extension("mp9b-restore-partial");
        if staging.exists() {
            return Err(SecurityError::AlreadyConfigured);
        }
        fs::create_dir(&staging)?;
        checkpoint(BackupCheckpoint::RestoreStagingCreated, &staging)?;
        let mut config = File::create_new(staging.join("vault-v1.json"))?;
        config.write_all(
            &serde_json::to_vec(&original.portable()).map_err(|_| SecurityError::Crypto)?,
        )?;
        config.sync_all()?;
        for receipt in &manifest.files {
            gate.validate_lease(lease)?;
            let relative = Path::new(&receipt.path);
            let path = staging.join(relative);
            fs::create_dir_all(path.parent().ok_or(SecurityError::UnsafePath)?)?;
            let mut out = File::create_new(&path)?;
            let mut input = File::open(backup_root.join("payload").join(relative))?;
            let (length, digest) = copy_digest_with_checkpoint(&mut input, &mut out, || {
                checkpoint(BackupCheckpoint::RestorePayloadCopyChunk, &path)
            })?;
            out.sync_all()?;
            if length != receipt.length || digest != receipt.sha256 {
                return Err(SecurityError::Crypto);
            }
        }
        // Recheck the source package after copying; a changed or newly-added
        // entry must not be adopted after the bounded preflight.
        verify_package_inventory_with_limits(backup_root, &seen, limits)?;
        let restored_files = inventory_with_limits(&staging, limits)?;
        let restored: std::collections::HashSet<String> = restored_files
            .iter()
            .map(|path| {
                path.to_str()
                    .map(|value| value.replace('\\', "/"))
                    .ok_or(SecurityError::Crypto)
            })
            .collect::<Result<_>>()?;
        if restored != seen {
            return Err(SecurityError::Crypto);
        }
        // Close the restored manifest handle before directory publication.
        // Otherwise Windows reports ERROR_ACCESS_DENIED on the rename.
        drop(config);
        let mut sync_budget = InventoryBudget::new(PRODUCTION_INVENTORY_LIMITS);
        sync_directory_tree(&staging, &staging, &mut sync_budget)?;
        gate.validate_lease(lease)?;
        checkpoint(BackupCheckpoint::BeforeRestorePublish, destination)?;
        gate.publish_under_lease(lease, || {
            checkpoint(BackupCheckpoint::InsideRestorePublishFence, destination)?;
            crate::vault_fs::publish_new_directory(&staging, destination)
        })?;
        Ok(meta)
    }
}
/// Verify that every backed-up byte belongs to the authenticated file list.
/// A digest match for every declared receipt alone is insufficient: a
/// portable bundle may otherwise smuggle unlisted files that will be ignored
/// by one reader and accidentally adopted by another.
fn verify_package_inventory(
    root: &Path,
    expected: &std::collections::HashSet<String>,
) -> Result<()> {
    verify_package_inventory_with_limits(root, expected, PRODUCTION_INVENTORY_LIMITS)
}

fn verify_package_inventory_with_limits(
    root: &Path,
    expected: &std::collections::HashSet<String>,
    limits: InventoryLimits,
) -> Result<()> {
    safe(root)?;
    let mut budget = InventoryBudget::new(limits);
    let mut metadata = std::collections::HashSet::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        budget.record_entry()?;
        let path = entry.path();
        safe(&path)?;
        let name = entry
            .file_name()
            .to_str()
            .ok_or(SecurityError::Crypto)?
            .to_owned();
        let kind = fs::symlink_metadata(&path)?;
        match name.as_str() {
            "vault-v1.json" | "bundle.json" | "manifest.enc" if kind.is_file() => {}
            "payload" if kind.is_dir() => budget.record_directory(0)?,
            _ => return Err(SecurityError::Crypto),
        }
        if !metadata.insert(name) {
            return Err(SecurityError::Crypto);
        }
    }
    if metadata.len() != 4 {
        return Err(SecurityError::Crypto);
    }
    let payload = root.join("payload");
    let mut files = Vec::new();
    gather(&payload, &payload, &mut files, &mut budget)?;
    if files.len() != expected.len() {
        return Err(SecurityError::Crypto);
    }
    let mut actual = std::collections::HashSet::new();
    for relative in files {
        valid_relative(&relative)?;
        let normalized = relative
            .to_str()
            .ok_or(SecurityError::Crypto)?
            .replace('\\', "/");
        if !actual.insert(normalized) {
            return Err(SecurityError::Crypto);
        }
    }
    if &actual != expected {
        return Err(SecurityError::Crypto);
    }
    Ok(())
}

/// Persist directory entries bottom-up before publishing a complete new
/// generation. On Windows each file is synced and the final rename uses
/// MoveFileExW WRITE_THROUGH; directory handles cannot be flushed portably.
fn sync_directory_tree(
    directory: &Path,
    data_root: &Path,
    budget: &mut InventoryBudget,
) -> Result<()> {
    safe(directory)?;
    for entry in fs::read_dir(directory)? {
        let entry = entry?;
        budget.record_entry()?;
        let path = entry.path();
        safe(&path)?;
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            let relative = path
                .strip_prefix(data_root)
                .map_err(|_| SecurityError::UnsafePath)?;
            let depth = if path == data_root {
                0
            } else {
                relative.components().count()
            };
            budget.record_directory(depth)?;
            sync_directory_tree(&path, data_root, budget)?;
        } else if metadata.is_file() {
            // Package metadata consumes the entry budget, not the payload-file
            // budget. Enforce the payload cap on this sync walk as well.
            if let Ok(relative) = path.strip_prefix(data_root) {
                if allowed(relative) {
                    budget.record_payload_file()?;
                }
            }
        } else {
            return Err(SecurityError::UnsafePath);
        }
    }
    #[cfg(unix)]
    File::open(directory)?.sync_all()?;
    Ok(())
}

fn allowed(relative: &Path) -> bool {
    let mut components = relative.components();
    match components.next() {
        Some(Component::Normal(first))
            if first == "state.sqlite3"
                || first == "index.sqlite3"
                || first == "document-index.sqlite3"
                || first == "archive-index.sqlite3" =>
        {
            components.next().is_none()
        }
        Some(Component::Normal(first))
            if first == "archive"
                || first == "document-objects"
                || first == "backups"
                || first == crate::vault_storage::IMPORT_RAW_DIR
                || first == crate::vault_storage::IMPORT_EVIDENCE_DIR =>
        {
            components.next().is_some()
        }
        _ => false,
    }
}
/// This rejects obvious archive/index changes during an offline backup.
/// It is not a replacement for an application-wide writer/quiescence gate.
fn verify_quiescent_sources(
    root: &Path,
    expected: &[PathBuf],
    receipts: &[FileReceipt],
) -> Result<()> {
    let current = inventory(root)?;
    if current != expected || expected.len() != receipts.len() {
        return Err(SecurityError::Crypto);
    }
    for (relative, receipt) in expected.iter().zip(receipts) {
        if relative.to_string_lossy().replace('\\', "/") != receipt.path {
            return Err(SecurityError::Crypto);
        }
        let source = root.join(relative);
        safe(&source)?;
        let mut stream = File::open(source)?;
        let (len, digest) = digest_file(&mut stream)?;
        if len != receipt.length || digest != receipt.sha256 {
            return Err(SecurityError::Crypto);
        }
    }
    Ok(())
}
/// Dedicated-vault allowlist. New root layouts MUST update the backup contract
/// before rollout; otherwise partial "complete backups" would silently omit
/// state. Only zero-length schema locks are excluded.
fn inventory(root: &Path) -> Result<Vec<PathBuf>> {
    inventory_with_limits(root, PRODUCTION_INVENTORY_LIMITS)
}

fn inventory_with_limits(root: &Path, limits: InventoryLimits) -> Result<Vec<PathBuf>> {
    safe(root)?;
    let mut budget = InventoryBudget::new(limits);
    let mut files = Vec::new();
    let mut has_state = false;
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        budget.record_entry()?;
        let path = entry.path();
        safe(&path)?;
        let name = entry.file_name();
        let name = name.to_str().ok_or(SecurityError::InvalidConfig)?;
        let meta = fs::symlink_metadata(&path)?;
        match name {
            "vault-v1.json" if meta.is_file() => {}
            ".state-schema.lock" if meta.is_file() && meta.len() == 0 => {}
            WRITER_LOCK_NAME if meta.is_file() && meta.len() == 0 => {}
            "state.sqlite3"
            | "index.sqlite3"
            | "document-index.sqlite3"
            | "archive-index.sqlite3"
                if meta.is_file() =>
            {
                for suffix in ["-wal", "-shm", "-journal"] {
                    if root.join(format!("{name}{suffix}")).exists() {
                        return Err(SecurityError::InvalidConfig);
                    }
                }
                if starts_with(&path, b"SQLite format 3\0")? {
                    return Err(SecurityError::Crypto);
                }
                budget.record_payload_file()?;
                if name == "state.sqlite3" {
                    has_state = true;
                }
                files.push(PathBuf::from(name));
            }
            name if (name == "archive"
                || name == "document-objects"
                || name == "backups"
                || name == crate::vault_storage::IMPORT_RAW_DIR
                || name == crate::vault_storage::IMPORT_EVIDENCE_DIR)
                && meta.is_dir() =>
            {
                budget.record_directory(1)?;
                gather(root, &path, &mut files, &mut budget)?;
            }
            // In-progress staging spool holds ciphertext-only scratch data and is
            // excluded from backups; restored staging/verified jobs become restage_required.
            name if name == crate::vault_spool::IMPORT_SPOOL_DIR && meta.is_dir() => {}
            // Unknown/unmigrated state, WAL, plaintext cache, directory, or
            // unclassified app-owned file makes the backup unsafe/incomplete.
            _ => return Err(SecurityError::InvalidConfig),
        }
    }
    if !has_state {
        return Err(SecurityError::InvalidConfig);
    }
    files.sort();
    Ok(files)
}
fn valid_relative(path: &Path) -> Result<()> {
    if !allowed(path)
        || path
            .components()
            .any(|c| !matches!(c, Component::Normal(_)))
    {
        return Err(SecurityError::UnsafePath);
    }
    Ok(())
}
/// Plain, content-free refusal while a vault import job holds the import job
/// lock. On success the lock is held by the caller for the whole backup.
pub fn import_job_idle(vault_root: &Path) -> Result<crate::vault_fence::ImportJobsLock> {
    crate::vault_fence::ImportJobsLock::try_acquire(vault_root)?.ok_or_else(|| {
        SecurityError::Io(std::io::Error::new(
            std::io::ErrorKind::WouldBlock,
            IMPORT_IN_PROGRESS,
        ))
    })
}

/// Message of the refusal above (shown to the owner as is).
pub const IMPORT_IN_PROGRESS: &str = "An import is in progress; back up after it finishes";

fn safe(path: &Path) -> Result<()> {
    for component in path.ancestors() {
        if !component.as_os_str().is_empty() {
            super::validate_path(component)?;
        }
    }
    Ok(())
}
fn gather(
    root: &Path,
    folder: &Path,
    files: &mut Vec<PathBuf>,
    budget: &mut InventoryBudget,
) -> Result<()> {
    safe(folder)?;
    for item in fs::read_dir(folder)? {
        let item = item?;
        budget.record_entry()?;
        let path = item.path();
        safe(&path)?;
        let metadata = fs::symlink_metadata(&path)?;
        if metadata.is_dir() {
            let relative = path
                .strip_prefix(root)
                .map_err(|_| SecurityError::UnsafePath)?;
            let depth = relative.components().count();
            budget.record_directory(depth)?;
            gather(root, &path, files, budget)?;
        } else if metadata.is_file() {
            budget.record_payload_file()?;
            let relative = path
                .strip_prefix(root)
                .map_err(|_| SecurityError::UnsafePath)?
                .to_owned();
            valid_relative(&relative)?;
            files.push(relative);
        } else {
            return Err(SecurityError::UnsafePath);
        }
    }
    Ok(())
}
fn starts_with(path: &Path, needle: &[u8]) -> Result<bool> {
    let mut file = File::open(path)?;
    let mut prefix = vec![0u8; needle.len()];
    Ok(file.read(&mut prefix)? == needle.len() && prefix == needle)
}
fn bounded(path: &Path, max: usize) -> Result<Vec<u8>> {
    safe(path)?;
    let file = File::open(path)?;
    if file.metadata()?.len() > max as u64 {
        return Err(SecurityError::InvalidConfig);
    }
    let mut out = Vec::new();
    file.take((max + 1) as u64).read_to_end(&mut out)?;
    if out.len() > max {
        return Err(SecurityError::InvalidConfig);
    }
    Ok(out)
}
fn digest_file(src: &mut File) -> Result<(u64, String)> {
    let mut sha = Sha256::new();
    let mut len = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let amount = src.read(&mut buf)?;
        if amount == 0 {
            break;
        }
        len = len
            .checked_add(amount as u64)
            .ok_or(SecurityError::Crypto)?;
        sha.update(&buf[..amount]);
    }
    Ok((len, format!("{:x}", sha.finalize())))
}
fn copy_digest_with_checkpoint(
    src: &mut File,
    dst: &mut File,
    mut checkpoint: impl FnMut() -> Result<()>,
) -> Result<(u64, String)> {
    let mut sha = Sha256::new();
    let mut len = 0u64;
    let mut buf = [0u8; 64 * 1024];
    loop {
        let amount = src.read(&mut buf)?;
        if amount == 0 {
            break;
        }
        len = len
            .checked_add(amount as u64)
            .ok_or(SecurityError::Crypto)?;
        dst.write_all(&buf[..amount])?;
        sha.update(&buf[..amount]);
        checkpoint()?;
    }
    Ok((len, format!("{:x}", sha.finalize())))
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::vault_storage::ImmutableVaultStorage;
    fn fixture() -> (
        tempfile::TempDir,
        SecurityGate,
        UnlockLease,
        CryptoVault,
        crate::vault::RecoverySecret,
    ) {
        let temp = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(temp.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic-mp9b-recovery-secret").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let root = temp.path().join("vault");
        manifest.persist_new(&root).unwrap();
        // Synthetic encrypted-looking state header; production must validate
        // SQLCipher identity/FTS with StateStore before calling create.
        fs::write(
            root.join("state.sqlite3"),
            [b"SQLCIPHER_FAKE_TEST_FIXTURE".as_slice(), &[0x53; 4096]].concat(),
        )
        .unwrap();
        (temp, gate, lease, vault, recovery)
    }
    #[test]
    fn portable_backup_restore_and_tamper_are_fail_closed() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let root = temp.path().join("vault");
        let store = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        store
            .write_immutable(
                &gate,
                lease,
                ContentKind::Archive,
                b"chatgpt:rev:1",
                b"synthetic conversation",
            )
            .unwrap();
        store
            .write_immutable(
                &gate,
                lease,
                ContentKind::DocumentObject,
                b"document:hash:1",
                b"synthetic document",
            )
            .unwrap();
        store
            .write_immutable(
                &gate,
                lease,
                ContentKind::Backup,
                b"prior-generation",
                b"synthetic prior backup object",
            )
            .unwrap();
        // The live vault has a password wrap; neither copy may carry it.
        let manifest = VaultManifest::read(&root).unwrap();
        let bound = vault
            .bind_password(&manifest, &crate::test_secrets::letters(24))
            .unwrap();
        fs::write(
            root.join("vault-v1.json"),
            serde_json::to_vec(&bound).unwrap(),
        )
        .unwrap();
        let backup = temp.path().join("backup");
        let meta = PortableBackup::create(&gate, lease, &vault, &root, &backup, 7).unwrap();
        assert_eq!(meta.count, 4);
        let restore = temp.path().join("restored");
        let restored = PortableBackup::restore(&gate, lease, &backup, &restore, &recovery).unwrap();
        assert_eq!(restored.count, 4);
        let mut folders = vec![backup.clone(), restore.clone()];
        let mut manifests = 0;
        while let Some(folder) = folders.pop() {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    folders.push(path);
                    continue;
                }
                let text = String::from_utf8_lossy(&fs::read(&path).unwrap()).into_owned();
                assert!(!text.contains("dpapi"), "{path:?}");
                assert!(!text.contains("password_wrap"), "{path:?}");
                if text.contains("recovery_wrapped_dek_b64") {
                    manifests += 1;
                }
            }
        }
        assert!(manifests >= 2, "both copies carry the recovery wrap");
        assert_eq!(
            fs::read(restore.join("state.sqlite3")).unwrap(),
            fs::read(root.join("state.sqlite3")).unwrap()
        );
        assert!(PortableBackup::restore(&gate, lease, &backup, &restore, &recovery).is_err());
        let state_in_backup = backup.join("payload/state.sqlite3");
        let mut data = fs::read(&state_in_backup).unwrap();
        data[12] ^= 1;
        fs::write(state_in_backup, data).unwrap();
        assert!(PortableBackup::restore(
            &gate,
            lease,
            &backup,
            &temp.path().join("tampered-restore"),
            &recovery
        )
        .is_err());
    }
    #[test]
    fn backup_covers_encrypted_derived_databases_and_rejects_active_wal() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let root = temp.path().join("vault");
        for name in ["index.sqlite3", "document-index.sqlite3"] {
            fs::write(
                root.join(name),
                [b"ENCRYPTED_INDEX_FIXTURE".as_slice(), &[0x27; 128]].concat(),
            )
            .unwrap();
        }
        let backup = temp.path().join("complete");
        let receipt = PortableBackup::create(&gate, lease, &vault, &root, &backup, 91).unwrap();
        assert_eq!(receipt.count, 3);
        let restored = temp.path().join("complete-restored");
        PortableBackup::restore(&gate, lease, &backup, &restored, &recovery).unwrap();
        for name in ["state.sqlite3", "index.sqlite3", "document-index.sqlite3"] {
            assert_eq!(
                fs::read(root.join(name)).unwrap(),
                fs::read(restored.join(name)).unwrap()
            );
        }
        fs::write(root.join("index.sqlite3-wal"), b"pending page").unwrap();
        let blocked = temp.path().join("unquiesced");
        assert!(PortableBackup::create(&gate, lease, &vault, &root, &blocked, 92).is_err());
        assert!(!blocked.exists());
        fs::remove_file(root.join("index.sqlite3-wal")).unwrap();
        fs::write(
            root.join("document-index.sqlite3"),
            b"SQLite format 3\0plaintext",
        )
        .unwrap();
        let plaintext = temp.path().join("plaintext-index");
        assert!(PortableBackup::create(&gate, lease, &vault, &root, &plaintext, 93).is_err());
        assert!(!plaintext.exists());
    }
    #[test]
    fn quiescent_validator_detects_added_removed_or_changed_files() {
        let (temp, gate, lease, vault, _) = fixture();
        let root = temp.path().join("vault");
        let backup = temp.path().join("initial");
        PortableBackup::create(&gate, lease, &vault, &root, &backup, 17).unwrap();
        let original = fs::read(root.join("state.sqlite3")).unwrap();
        let receipt = FileReceipt {
            path: "state.sqlite3".into(),
            length: original.len() as u64,
            sha256: format!("{:x}", Sha256::digest(&original)),
        };
        let paths = vec![PathBuf::from("state.sqlite3")];
        verify_quiescent_sources(
            &root,
            &paths,
            &[FileReceipt {
                path: receipt.path.clone(),
                length: receipt.length,
                sha256: receipt.sha256.clone(),
            }],
        )
        .unwrap();
        fs::write(root.join("state.sqlite3"), b"modified").unwrap();
        assert!(verify_quiescent_sources(&root, &paths, &[receipt]).is_err());
        fs::write(root.join("state.sqlite3"), original).unwrap();
        fs::write(root.join("index.sqlite3"), b"ENCRYPTED").unwrap();
        let receipts = vec![FileReceipt {
            path: "state.sqlite3".into(),
            length: fs::metadata(root.join("state.sqlite3")).unwrap().len(),
            sha256: format!(
                "{:x}",
                Sha256::digest(fs::read(root.join("state.sqlite3")).unwrap())
            ),
        }];
        assert!(verify_quiescent_sources(&root, &paths, &receipts).is_err());
    }
    #[test]
    fn refuse_unclassified_vault_state_and_nonempty_schema_lock() {
        let (temp, gate, lease, vault, _) = fixture();
        let root = temp.path().join("vault");
        fs::write(
            root.join("unmigrated-preferences.json"),
            b"{\"private\":true}",
        )
        .unwrap();
        let destination = temp.path().join("incomplete-backup");
        assert!(PortableBackup::create(&gate, lease, &vault, &root, &destination, 30).is_err());
        assert!(!destination.exists());
        fs::remove_file(root.join("unmigrated-preferences.json")).unwrap();
        fs::write(root.join(".state-schema.lock"), b"private").unwrap();
        assert!(PortableBackup::create(&gate, lease, &vault, &root, &destination, 31).is_err());
        fs::write(root.join(".state-schema.lock"), b"").unwrap();
        PortableBackup::create(&gate, lease, &vault, &root, &destination, 32).unwrap();
    }

    #[test]
    fn restore_rejects_unlisted_payload_and_unexpected_bundle_files() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("complete-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 104).unwrap();

        let foreign = backup.join("payload/backups/ff/foreign");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        fs::write(&foreign, b"MPOS\\x01unlisted").unwrap();
        let target = temp.path().join("must-not-restore");
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert!(
            !target.exists(),
            "unlisted payload published a recovery root"
        );
        fs::remove_file(&foreign).unwrap();

        let extra = backup.join("unlisted-metadata.json");
        fs::write(&extra, b"{}").unwrap();
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert!(!target.exists(), "unlisted package content was accepted");
        fs::remove_file(&extra).unwrap();

        PortableBackup::restore(&gate, lease, &backup, &target, &recovery).unwrap();
        assert_eq!(
            fs::read(target.join("state.sqlite3")).unwrap(),
            fs::read(source.join("state.sqlite3")).unwrap()
        );
    }

    #[test]
    fn restore_never_replaces_ambiguous_partial_or_existing_destination() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("good-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 105).unwrap();
        let target = temp.path().join("recovery");
        let partial = target.with_extension("mp9b-restore-partial");
        fs::create_dir(&partial).unwrap();
        fs::write(partial.join("owner-kept"), b"keep").unwrap();
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert!(!target.exists());
        assert_eq!(fs::read(partial.join("owner-kept")).unwrap(), b"keep");

        fs::remove_dir_all(&partial).unwrap();
        fs::create_dir(&target).unwrap();
        fs::write(target.join("owner-kept"), b"keep").unwrap();
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert_eq!(fs::read(target.join("owner-kept")).unwrap(), b"keep");
    }

    #[test]
    fn stale_unlock_and_corrupted_authenticated_manifest_never_publish() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("authenticated-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 106).unwrap();
        let manifest_file = backup.join("manifest.enc");
        let mut encrypted = fs::read(&manifest_file).unwrap();
        *encrypted.last_mut().unwrap() ^= 0x01;
        fs::write(&manifest_file, encrypted).unwrap();
        let target = temp.path().join("corrupt-recovery");
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert!(!target.exists());

        gate.lock();
        let denied = temp.path().join("locked-backup");
        assert!(PortableBackup::create(&gate, lease, &vault, &source, &denied, 107).is_err());
        assert!(!denied.exists());
        assert!(!denied.with_extension("mp9b-partial").exists());
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_symlinked_package_payload_without_touching_target() {
        use std::os::unix::fs::symlink;
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("good-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 108).unwrap();
        let untouched = temp.path().join("untouched");
        fs::write(&untouched, b"outside").unwrap();
        let foreign = backup.join("payload/backups/aa/foreign");
        fs::create_dir_all(foreign.parent().unwrap()).unwrap();
        symlink(&untouched, &foreign).unwrap();
        let target = temp.path().join("should-not-restore");
        assert!(PortableBackup::restore(&gate, lease, &backup, &target, &recovery).is_err());
        assert!(!target.exists());
        assert_eq!(fs::read(&untouched).unwrap(), b"outside");
    }

    #[test]
    fn never_mistake_legacy_plaintext_for_an_encrypted_state() {
        let (temp, gate, lease, vault, _) = fixture();
        let root = temp.path().join("vault");
        fs::write(
            root.join("state.sqlite3"),
            b"SQLite format 3\0not-encrypted",
        )
        .unwrap();
        let backup = temp.path().join("backup");
        assert!(PortableBackup::create(&gate, lease, &vault, &root, &backup, 1).is_err());
        assert!(!backup.exists());
    }

    #[test]
    fn directory_sync_enforces_payload_file_limit_at_exact_boundary() {
        let temp = tempfile::tempdir().unwrap();
        let staging = temp.path().join("synthetic-stage");
        let payload = staging.join("payload");
        fs::create_dir_all(&payload).unwrap();
        fs::write(staging.join("vault-v1.json"), b"synthetic metadata").unwrap();
        fs::write(
            payload.join("state.sqlite3"),
            b"synthetic encrypted payload",
        )
        .unwrap();

        let exact = InventoryLimits {
            max_entries: 3,
            max_directories: 1,
            max_files: 1,
            max_depth: 1,
        };
        let mut accepted = InventoryBudget::new(exact);
        sync_directory_tree(&staging, &payload, &mut accepted).unwrap();
        assert_eq!(accepted.entries, 3);
        assert_eq!(accepted.directories, 1);
        assert_eq!(accepted.files, 1, "root metadata must not count as payload");

        let too_few = InventoryLimits {
            max_files: 0,
            ..exact
        };
        let mut rejected = InventoryBudget::new(too_few);
        assert!(sync_directory_tree(&staging, &payload, &mut rejected).is_err());
    }

    #[test]
    fn final_publication_and_restore_checkpoint_faults_preserve_recovery() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let interrupted_backup = temp.path().join("backup-before-publish");
        let backup_staging = interrupted_backup.with_extension("mp9b-partial");
        assert!(PortableBackup::create_with_checkpoint(
            &gate,
            lease,
            &vault,
            &source,
            &interrupted_backup,
            118,
            |point, _| {
                if point == BackupCheckpoint::BeforeBackupPublish {
                    Err(SecurityError::InvalidConfig)
                } else {
                    Ok(())
                }
            },
        )
        .is_err());
        assert!(!interrupted_backup.exists());
        assert!(backup_staging.join("bundle.json").is_file());
        assert!(
            PortableBackup::create(&gate, lease, &vault, &source, &interrupted_backup, 118)
                .is_err(),
            "retry must not adopt prior staging"
        );

        let valid_backup = temp.path().join("valid-published-recovery");
        PortableBackup::create(&gate, lease, &vault, &source, &valid_backup, 119).unwrap();
        for checkpoint in [
            BackupCheckpoint::RestoreStagingCreated,
            BackupCheckpoint::BeforeRestorePublish,
        ] {
            let destination = temp
                .path()
                .join(format!("interrupted-restore-{checkpoint:?}"));
            let staging = destination.with_extension("mp9b-restore-partial");
            assert!(PortableBackup::restore_with_limits_and_checkpoint(
                &gate,
                lease,
                &valid_backup,
                &destination,
                &recovery,
                PRODUCTION_INVENTORY_LIMITS,
                |point, _| {
                    if point == checkpoint {
                        Err(SecurityError::InvalidConfig)
                    } else {
                        Ok(())
                    }
                },
            )
            .is_err());
            assert!(!destination.exists(), "partial generation was published");
            assert!(staging.is_dir(), "interrupted staging was deleted");
            assert!(
                PortableBackup::restore(&gate, lease, &valid_backup, &destination, &recovery)
                    .is_err(),
                "retry adopted existing partial staging"
            );
        }
        let recovered = temp.path().join("fresh-valid-recovery");
        PortableBackup::restore(&gate, lease, &valid_backup, &recovered, &recovery).unwrap();
        assert!(recovered.join("state.sqlite3").is_file());
    }

    #[test]
    fn inventory_limits_accept_exact_boundary_and_reject_directory_fanout() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("bounded-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 109).unwrap();
        let expected = std::collections::HashSet::from(["state.sqlite3".to_owned()]);

        let exact = InventoryLimits {
            max_entries: 5,
            max_directories: 1,
            max_files: 1,
            max_depth: 5,
        };
        verify_package_inventory_with_limits(&backup, &expected, exact)
            .expect("a package exactly at every configured limit remains valid");

        for name in ["empty-a", "empty-b", "empty-c"] {
            fs::create_dir(backup.join("payload").join(name)).unwrap();
        }
        let bounded = InventoryLimits {
            max_entries: 7,
            max_directories: 100,
            max_files: 10,
            max_depth: 5,
        };
        let target = temp.path().join("fanout-must-not-restore");
        let partial = target.with_extension("mp9b-restore-partial");
        assert!(PortableBackup::restore_with_limits_and_checkpoint(
            &gate,
            lease,
            &backup,
            &target,
            &recovery,
            bounded,
            |_, _| Ok(())
        )
        .is_err());
        assert!(
            !target.exists(),
            "fan-out rejection published a restore destination"
        );
        assert!(
            !partial.exists(),
            "preflight rejection created restore staging"
        );
    }

    #[test]
    fn inventory_limits_reject_directory_count_depth_and_mixed_entry_overflow() {
        let (temp, gate, lease, vault, _) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("inventory-limits");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 110).unwrap();
        let expected = std::collections::HashSet::from(["state.sqlite3".to_owned()]);

        fs::create_dir(backup.join("payload/dir-a")).unwrap();
        fs::create_dir(backup.join("payload/dir-b")).unwrap();
        let directory_limit = InventoryLimits {
            max_entries: 100,
            max_directories: 2,
            max_files: 10,
            max_depth: 5,
        };
        assert!(verify_package_inventory_with_limits(&backup, &expected, directory_limit).is_err());
        fs::remove_dir(backup.join("payload/dir-a")).unwrap();
        fs::remove_dir(backup.join("payload/dir-b")).unwrap();

        fs::create_dir_all(backup.join("payload/archive/a/b/c/d/e")).unwrap();
        let depth_limit = InventoryLimits {
            max_entries: 100,
            max_directories: 100,
            max_files: 10,
            max_depth: 5,
        };
        assert!(verify_package_inventory_with_limits(&backup, &expected, depth_limit).is_err());
        fs::remove_dir_all(backup.join("payload/archive")).unwrap();

        let shard = backup.join("payload/archive/shard");
        fs::create_dir_all(&shard).unwrap();
        fs::write(shard.join("one"), b"one").unwrap();
        fs::write(shard.join("two"), b"two").unwrap();
        let mixed_expected = std::collections::HashSet::from([
            "state.sqlite3".to_owned(),
            "archive/shard/one".to_owned(),
            "archive/shard/two".to_owned(),
        ]);
        let total_limit = InventoryLimits {
            max_entries: 8,
            max_directories: 100,
            max_files: 10,
            max_depth: 5,
        };
        assert!(
            verify_package_inventory_with_limits(&backup, &mixed_expected, total_limit).is_err()
        );
    }

    #[test]
    fn interrupted_backup_stages_are_preserved_and_never_published() {
        for interrupted_at in [
            BackupCheckpoint::PackageStagingCreated,
            BackupCheckpoint::PayloadCopyChunk,
            BackupCheckpoint::ManifestPartiallyWritten,
        ] {
            let (temp, gate, lease, vault, _) = fixture();
            let source = temp.path().join("vault");
            if interrupted_at == BackupCheckpoint::PayloadCopyChunk {
                fs::write(source.join("state.sqlite3"), vec![0x53; 128 * 1024]).unwrap();
            }
            let destination = temp.path().join("interrupted-backup");
            let staging = destination.with_extension("mp9b-partial");
            let result = PortableBackup::create_with_checkpoint(
                &gate,
                lease,
                &vault,
                &source,
                &destination,
                111,
                |point, _| {
                    if point == interrupted_at {
                        Err(SecurityError::InvalidConfig)
                    } else {
                        Ok(())
                    }
                },
            );
            assert!(
                result.is_err(),
                "fault at {interrupted_at:?} did not interrupt creation"
            );
            assert!(!destination.exists(), "partial package was published");
            assert!(staging.is_dir(), "failed staging was automatically removed");
            match interrupted_at {
                BackupCheckpoint::PackageStagingCreated => {
                    assert!(staging.join("vault-v1.json").is_file());
                    assert!(!staging.join("payload").exists());
                }
                BackupCheckpoint::PayloadCopyChunk => {
                    assert_eq!(
                        fs::metadata(staging.join("payload/state.sqlite3"))
                            .unwrap()
                            .len(),
                        64 * 1024,
                        "copy fault must leave a deterministic partial payload"
                    );
                }
                BackupCheckpoint::ManifestPartiallyWritten => {
                    assert!(fs::metadata(staging.join("manifest.enc")).unwrap().len() > 0);
                    assert!(!staging.join("bundle.json").exists());
                }
                _ => unreachable!(),
            }
        }
    }

    #[test]
    fn final_backup_rename_collision_preserves_both_owner_paths() {
        let (temp, gate, lease, vault, _) = fixture();
        let source = temp.path().join("vault");
        let destination = temp.path().join("rename-race");
        let staging = destination.with_extension("mp9b-partial");
        let result = PortableBackup::create_with_checkpoint(
            &gate,
            lease,
            &vault,
            &source,
            &destination,
            112,
            |point, path| {
                if point == BackupCheckpoint::BeforeBackupPublish {
                    fs::create_dir(path)?;
                    fs::write(path.join("owner-kept"), b"existing owner data")?;
                }
                Ok(())
            },
        );
        assert!(
            result.is_err(),
            "a destination created during publication was replaced"
        );
        assert_eq!(
            fs::read(destination.join("owner-kept")).unwrap(),
            b"existing owner data"
        );
        assert!(
            staging.is_dir(),
            "failed package staging must remain for owner disposition"
        );

        let collision = temp.path().join("existing-destination");
        fs::create_dir(&collision).unwrap();
        fs::write(collision.join("owner-kept"), b"pre-existing").unwrap();
        assert!(PortableBackup::create(&gate, lease, &vault, &source, &collision, 113).is_err());
        assert_eq!(
            fs::read(collision.join("owner-kept")).unwrap(),
            b"pre-existing"
        );
        assert!(!collision.with_extension("mp9b-partial").exists());
    }

    #[test]
    fn restart_refuses_to_adopt_interrupted_backup_or_restore_staging() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let destination = temp.path().join("restart-backup");
        let staging = destination.with_extension("mp9b-partial");
        assert!(PortableBackup::create_with_checkpoint(
            &gate,
            lease,
            &vault,
            &source,
            &destination,
            114,
            |point, _| {
                if point == BackupCheckpoint::PackageStagingCreated {
                    Err(SecurityError::InvalidConfig)
                } else {
                    Ok(())
                }
            },
        )
        .is_err());
        let preserved_manifest = fs::read(staging.join("vault-v1.json")).unwrap();
        assert!(PortableBackup::create(&gate, lease, &vault, &source, &destination, 114).is_err());
        assert_eq!(
            fs::read(staging.join("vault-v1.json")).unwrap(),
            preserved_manifest
        );
        assert!(!destination.exists());

        let backup = temp.path().join("valid-restart-source");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 115).unwrap();
        let restore_target = temp.path().join("restart-restore");
        let restore_staging = restore_target.with_extension("mp9b-restore-partial");
        fs::create_dir(&restore_staging).unwrap();
        fs::write(restore_staging.join("owner-kept"), b"disposition required").unwrap();
        assert!(
            PortableBackup::restore(&gate, lease, &backup, &restore_target, &recovery).is_err()
        );
        assert!(!restore_target.exists());
        assert_eq!(
            fs::read(restore_staging.join("owner-kept")).unwrap(),
            b"disposition required"
        );
    }

    #[test]
    fn interrupted_restore_payload_copy_preserves_partial_and_original_vault() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        fs::write(source.join("state.sqlite3"), vec![0x53; 128 * 1024]).unwrap();
        let original = fs::read(source.join("state.sqlite3")).unwrap();
        let backup = temp.path().join("restore-copy-source");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 116).unwrap();

        let destination = temp.path().join("restore-copy-interrupted");
        let staging = destination.with_extension("mp9b-restore-partial");
        assert!(PortableBackup::restore_with_limits_and_checkpoint(
            &gate,
            lease,
            &backup,
            &destination,
            &recovery,
            PRODUCTION_INVENTORY_LIMITS,
            |point, _| {
                if point == BackupCheckpoint::RestorePayloadCopyChunk {
                    Err(SecurityError::InvalidConfig)
                } else {
                    Ok(())
                }
            },
        )
        .is_err());
        assert!(!destination.exists());
        assert_eq!(
            fs::metadata(staging.join("state.sqlite3")).unwrap().len(),
            64 * 1024
        );
        assert_eq!(fs::read(source.join("state.sqlite3")).unwrap(), original);
        assert!(PortableBackup::restore(&gate, lease, &backup, &destination, &recovery).is_err());
        assert!(
            staging.is_dir(),
            "restart must not adopt or clean partial restore staging"
        );
    }

    #[cfg(unix)]
    #[test]
    fn restore_rejects_special_file_in_package_inventory_before_staging() {
        use std::os::unix::net::UnixListener;
        let (temp, gate, lease, vault, recovery) = fixture();
        let source = temp.path().join("vault");
        let backup = temp.path().join("special-file-bundle");
        PortableBackup::create(&gate, lease, &vault, &source, &backup, 117).unwrap();
        let socket_path = backup.join("payload/archive/socket");
        fs::create_dir_all(socket_path.parent().unwrap()).unwrap();
        let listener = UnixListener::bind(&socket_path).unwrap();

        let destination = temp.path().join("special-file-must-not-restore");
        let staging = destination.with_extension("mp9b-restore-partial");
        assert!(PortableBackup::restore(&gate, lease, &backup, &destination, &recovery).is_err());
        assert!(!destination.exists());
        assert!(!staging.exists());
        drop(listener);
    }

    /// Revocation before the commit denies publication and leaves nothing
    /// visible; a commit already inside the fence finishes before Lock
    /// completes. Both orderings are driven by deterministic hooks.
    #[test]
    fn unlock_revocation_is_atomic_with_backup_and_restore_publication() {
        use std::sync::mpsc::channel;
        let (temp, gate, lease, vault, _) = fixture();
        let source = temp.path().join("vault");
        let good = temp.path().join("good-generation");
        PortableBackup::create(&gate, lease, &vault, &source, &good, 1).unwrap();
        let good_manifest = fs::read(good.join("bundle.json")).unwrap();

        // (a) revocation lands after verification but before the commit.
        let denied = temp.path().join("denied-backup");
        let result = PortableBackup::create_with_checkpoint(
            &gate,
            lease,
            &vault,
            &source,
            &denied,
            2,
            |point, _| {
                if point == BackupCheckpoint::BeforeBackupPublish {
                    gate.lock();
                }
                Ok(())
            },
        );
        assert!(matches!(result, Err(SecurityError::Locked)));
        assert!(!denied.exists(), "revoked publication became visible");
        assert_eq!(fs::read(good.join("bundle.json")).unwrap(), good_manifest);

        let (temp2, gate2, lease2, vault2, recovery2) = fixture();
        let source2 = temp2.path().join("vault");
        let backup2 = temp2.path().join("backup");
        PortableBackup::create(&gate2, lease2, &vault2, &source2, &backup2, 1).unwrap();
        let denied_restore = temp2.path().join("denied-restore");
        let result = PortableBackup::restore_with_limits_and_checkpoint(
            &gate2,
            lease2,
            &backup2,
            &denied_restore,
            &recovery2,
            PRODUCTION_INVENTORY_LIMITS,
            |point, _| {
                if point == BackupCheckpoint::BeforeRestorePublish {
                    gate2.lock();
                }
                Ok(())
            },
        );
        assert!(matches!(result, Err(SecurityError::Locked)));
        assert!(!denied_restore.exists());
        assert!(backup2.join("bundle.json").is_file());

        // (b) commit already owns the fence; Lock must wait for it.
        let (temp3, gate3, lease3, vault3, _) = fixture();
        let source3 = temp3.path().join("vault");
        let prior = temp3.path().join("prior");
        PortableBackup::create(&gate3, lease3, &vault3, &source3, &prior, 1).unwrap();
        let prior_manifest = fs::read(prior.join("bundle.json")).unwrap();
        let committed = temp3.path().join("committed-backup");
        let (entered_tx, entered_rx) = channel::<()>();
        let (locked_tx, locked_rx) = channel::<bool>();
        let gate_for_lock = gate3.clone();
        let committed_probe = committed.clone();
        let locker = std::thread::spawn(move || {
            entered_rx.recv().unwrap();
            gate_for_lock.lock();
            // Lock completed: the fenced publication must already be visible.
            locked_tx
                .send(committed_probe.join("bundle.json").is_file())
                .unwrap();
        });
        let meta = PortableBackup::create_with_checkpoint(
            &gate3,
            lease3,
            &vault3,
            &source3,
            &committed,
            2,
            |point, _| {
                if point == BackupCheckpoint::InsideBackupPublishFence {
                    entered_tx.send(()).unwrap();
                    // The locker may now be blocked on the gate; it cannot
                    // have completed while this commit owns the fence.
                    assert!(locked_rx.try_recv().is_err());
                }
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(meta.generation, 2);
        assert!(
            locked_rx.recv().unwrap(),
            "Lock completed before publication"
        );
        locker.join().unwrap();
        assert_eq!(fs::read(prior.join("bundle.json")).unwrap(), prior_manifest);
        assert!(gate3.validate_lease(lease3).is_err());

        // Same ordering for portable restore.
        let (temp4, gate4, lease4, vault4, recovery4) = fixture();
        let source4 = temp4.path().join("vault");
        let backup4 = temp4.path().join("backup");
        PortableBackup::create(&gate4, lease4, &vault4, &source4, &backup4, 1).unwrap();
        let restored = temp4.path().join("restored");
        let (entered_tx, entered_rx) = channel::<()>();
        let (locked_tx, locked_rx) = channel::<bool>();
        let gate_for_lock = gate4.clone();
        let restored_probe = restored.clone();
        let locker = std::thread::spawn(move || {
            entered_rx.recv().unwrap();
            gate_for_lock.lock();
            locked_tx.send(restored_probe.is_dir()).unwrap();
        });
        PortableBackup::restore_with_limits_and_checkpoint(
            &gate4,
            lease4,
            &backup4,
            &restored,
            &recovery4,
            PRODUCTION_INVENTORY_LIMITS,
            |point, _| {
                if point == BackupCheckpoint::InsideRestorePublishFence {
                    entered_tx.send(()).unwrap();
                    assert!(locked_rx.try_recv().is_err());
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(
            locked_rx.recv().unwrap(),
            "Lock completed before restore publication"
        );
        locker.join().unwrap();
    }

    #[test]
    fn backup_v2_covers_import_dirs_excludes_spool_and_refuses_other_versions() {
        let (temp, gate, lease, vault, recovery) = fixture();
        let root = temp.path().join("vault");
        let store = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        store
            .write_immutable(
                &gate,
                lease,
                ContentKind::ImportRaw,
                &[0x11; 32],
                b"synthetic raw import object",
            )
            .unwrap();
        store
            .write_immutable(
                &gate,
                lease,
                ContentKind::ImportEvidence,
                &[0x22; 32],
                b"synthetic evidence import object",
            )
            .unwrap();
        // Mutable spool on disk must be excluded from backups.
        fs::create_dir_all(root.join(crate::vault_spool::IMPORT_SPOOL_DIR).join("abcd")).unwrap();
        fs::write(
            root.join(crate::vault_spool::IMPORT_SPOOL_DIR)
                .join("abcd")
                .join("0000000000000000.item"),
            b"synthetic spool ciphertext",
        )
        .unwrap();

        let backup = temp.path().join("backup-v2");
        let meta = PortableBackup::create(&gate, lease, &vault, &root, &backup, 1).unwrap();
        assert_eq!(meta.version, 2);
        assert_eq!(meta.count, 3);
        assert!(!backup
            .join("payload")
            .join(crate::vault_spool::IMPORT_SPOOL_DIR)
            .exists());

        let restored = temp.path().join("restored-v2");
        let restored_meta =
            PortableBackup::restore(&gate, lease, &backup, &restored, &recovery).unwrap();
        assert_eq!(restored_meta.version, 2);
        assert_eq!(restored_meta.count, 3);
        assert!(!restored.join(crate::vault_spool::IMPORT_SPOOL_DIR).exists());

        // Injecting import-spool into a backup payload is refused on restore.
        fs::create_dir_all(
            backup
                .join("payload")
                .join(crate::vault_spool::IMPORT_SPOOL_DIR)
                .join("dead"),
        )
        .unwrap();
        fs::write(
            backup
                .join("payload")
                .join(crate::vault_spool::IMPORT_SPOOL_DIR)
                .join("dead/file"),
            b"x",
        )
        .unwrap();
        assert!(PortableBackup::restore(
            &gate,
            lease,
            &backup,
            &temp.path().join("rejected-spool"),
            &recovery
        )
        .is_err());

        // Clean up injected spool entry and test v1/v3 metadata rejection.
        fs::remove_dir_all(
            backup
                .join("payload")
                .join(crate::vault_spool::IMPORT_SPOOL_DIR),
        )
        .unwrap();
        for bad_version in [1u32, 3u32] {
            let mut m: BackupMetadata =
                serde_json::from_slice(&fs::read(backup.join("bundle.json")).unwrap()).unwrap();
            m.version = bad_version;
            fs::write(backup.join("bundle.json"), serde_json::to_vec(&m).unwrap()).unwrap();
            assert!(PortableBackup::restore(
                &gate,
                lease,
                &backup,
                &temp.path().join(format!("bad-ver-{bad_version}")),
                &recovery
            )
            .is_err());
        }
    }
}
