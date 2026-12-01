//! Cross-process advisory writer fence for the MP-9B encrypted vault.
//!
//! Writers must hold a shared lock through ciphertext publication. A portable
//! snapshot takes the exclusive lock for its entire inventory/copy/verify/publish
//! cycle. Encrypted state/index connections, immutable storage, capture commit
//! and complete approved-root document generations participate. MCP/IPC use
//! those adapters. Plaintext legacy runtime is outside this protocol; migration
//! requires explicit offline owner maintenance. Future writers must join it.
use crate::{Result, SecurityError};
use fs2::FileExt;
use sha2::{Digest, Sha256};
use std::{
    cell::RefCell,
    collections::HashMap,
    fs::{self, File, OpenOptions},
    io::ErrorKind,
    marker::PhantomData,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, Weak},
};

type SharedWriterSlot = Arc<Mutex<Option<(usize, File)>>>;

static HELD_SHARED_WRITERS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<Option<(usize, File)>>>>>> =
    OnceLock::new();

thread_local! {
    /// Privacy disclosure fences held by THIS thread, per lock file. A
    /// disclosure that spans a whole command (query -> response) nests the
    /// archive's own read fence; re-entry is counted here instead of asking
    /// the OS for a second shared lock, so nesting never depends on platform
    /// lock fairness and can never queue behind a waiting redaction.
    /// The OS lock file lives here, so it is released only when the LAST
    /// guard on this thread drops, whatever order nested guards drop in.
    static HELD_PRIVACY_READERS: RefCell<HashMap<PathBuf, (usize, File)>> = RefCell::new(HashMap::new());
}

/// Shared privacy disclosure guard. Thread-bound (`!Send`): it must be
/// released on the thread that acquired it, because re-entry is tracked per
/// thread. While any guard for a vault is alive on any thread, a source
/// redaction (exclusive `privacy`) for that vault cannot commit.
pub struct PrivacyReadGuard {
    path: PathBuf,
    _thread_bound: PhantomData<*const ()>,
}

impl Drop for PrivacyReadGuard {
    fn drop(&mut self) {
        let released = HELD_PRIVACY_READERS.with(|held| {
            let mut held = held.borrow_mut();
            let last = match held.get_mut(&self.path) {
                Some((count, _)) => {
                    *count -= 1;
                    *count == 0
                }
                None => false,
            };
            if last {
                held.remove(&self.path)
            } else {
                None
            }
        });
        // Dropping the File of the last guard releases the shared OS lock.
        drop(released);
    }
}

fn holds_privacy_reader(path: &Path) -> bool {
    HELD_PRIVACY_READERS.with(|held| held.borrow().contains_key(path))
}

pub const WRITER_LOCK_NAME: &str = ".vault-writer.lock";
/// Independent privacy serialization: capture and source redaction acquire
/// this EXCLUSIVE lock before any nested shared writer/SQLite connection.
// Advisory sentinel lives outside the vault and, for the fixed app child,
// outside the legacy profile too. It contains no authority or user data.
pub const PRIVACY_LOCK_NAME: &str = ".vault-privacy.lock";

pub struct VaultWriterFence {
    _exclusive: Option<File>,
    shared: Option<SharedWriterSlot>,
}

impl Drop for VaultWriterFence {
    fn drop(&mut self) {
        let Some(slot) = self.shared.take() else {
            return;
        };
        let released = {
            let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
            match held.as_mut() {
                Some((count, _)) if *count > 1 => {
                    *count -= 1;
                    None
                }
                Some(_) => held.take(),
                None => None,
            }
        };
        drop(released);
    }
}

fn validate_writer_lock_target(vault_root: &Path) -> Result<PathBuf> {
    for ancestor in vault_root.ancestors() {
        if !ancestor.as_os_str().is_empty() {
            crate::validate_path(ancestor)?;
        }
    }
    if !vault_root.is_dir() {
        return Err(SecurityError::InvalidConfig);
    }
    let path = vault_root.join(WRITER_LOCK_NAME);
    crate::validate_path(&path)?;
    match fs::symlink_metadata(&path) {
        Ok(meta) => {
            if !meta.is_file() || meta.len() != 0 {
                return Err(SecurityError::InvalidConfig);
            }
        }
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => return Err(SecurityError::Io(error)),
    }
    Ok(fs::canonicalize(vault_root)?.join(WRITER_LOCK_NAME))
}

impl VaultWriterFence {
    /// Shared writer fence (`WRITER_LOCK_NAME`).
    ///
    /// Re-entrant within the same process: while any shared writer lock for a
    /// vault root is held in this process, nested acquisitions reuse that held
    /// OS handle instead of issuing a second `lock_shared` request (which on
    /// Windows would queue behind a concurrent exclusive `snapshot` lock and
    /// deadlock the thread trying to release the outer writer fence).
    pub fn writer(vault_root: &Path) -> Result<Self> {
        let key = validate_writer_lock_target(vault_root)?;
        let slot = {
            let map = HELD_SHARED_WRITERS.get_or_init(|| Mutex::new(HashMap::new()));
            let mut map = map.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
                existing
            } else {
                map.retain(|_, weak| weak.strong_count() > 0);
                let created = Arc::new(Mutex::new(None));
                map.insert(key, Arc::downgrade(&created));
                created
            }
        };
        let mut held = slot.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((count, _)) = held.as_mut() {
            *count += 1;
        } else {
            let file = open_lock(vault_root, WRITER_LOCK_NAME)?;
            FileExt::lock_shared(&file)?;
            *held = Some((1, file));
        }
        drop(held);
        Ok(Self {
            _exclusive: None,
            shared: Some(slot),
        })
    }

    pub fn snapshot(vault_root: &Path) -> Result<Self> {
        let file = open_lock(vault_root, WRITER_LOCK_NAME)?;
        FileExt::lock_exclusive(&file)?;
        Ok(Self {
            _exclusive: Some(file),
            shared: None,
        })
    }

    /// Shared disclosure fence. A source-redaction commit holds the matching
    /// EXCLUSIVE fence, so a reader which checked visibility cannot overlap a
    /// committed tombstone. Acquire before opening state or writer connections.
    /// Re-entrant on the same thread (see `PrivacyReadGuard`).
    pub fn privacy_reader(vault_root: &Path) -> Result<PrivacyReadGuard> {
        let path = privacy_path(vault_root)?;
        let nested = HELD_PRIVACY_READERS.with(|held| {
            let mut held = held.borrow_mut();
            match held.get_mut(&path) {
                Some((count, _)) => {
                    *count += 1;
                    true
                }
                None => false,
            }
        });
        if !nested {
            let file = privacy_file(vault_root)?;
            FileExt::lock_shared(&file)?;
            HELD_PRIVACY_READERS.with(|held| held.borrow_mut().insert(path.clone(), (1, file)));
        }
        Ok(PrivacyReadGuard {
            path,
            _thread_bound: PhantomData,
        })
    }

    /// Exclusive source mutation fence; always acquire before shared writer,
    /// SQLCipher and immutable storage locks (never upgrade a shared lock).
    /// A thread that still holds a disclosure guard for this vault would
    /// deadlock on itself; that is refused instead.
    pub fn privacy(vault_root: &Path) -> Result<Self> {
        if holds_privacy_reader(&privacy_path(vault_root)?) {
            return Err(SecurityError::InvalidConfig);
        }
        let file = privacy_file(vault_root)?;
        FileExt::lock_exclusive(&file)?;
        Ok(Self {
            _exclusive: Some(file),
            shared: None,
        })
    }
}

fn privacy_path(vault_root: &Path) -> Result<PathBuf> {
    coordination_path(vault_root, "privacy.lock", PRIVACY_LOCK_NAME)
}

/// Sibling sentinel name of the cross-process import job lock for a vault
/// root that is not the fixed app child (tests, explicit owner roots).
pub const IMPORT_JOBS_LOCK_NAME: &str = ".vault-import-jobs.lock";

/// Path of the cross-process import job lock (MP-R1-WP01 phase 2, §4.4).
/// Derived exactly like the privacy lock: for the fixed app child it lives
/// outside the ENTIRE profile (`.mp9c-<hash>.import-jobs.lock`), so it is in
/// neither the vault inventories nor the strict legacy migration inventory.
/// Creates nothing on disk.
pub fn import_jobs_lock_path(vault_root: &Path) -> Result<PathBuf> {
    coordination_path(vault_root, "import-jobs.lock", IMPORT_JOBS_LOCK_NAME)
}

/// Exclusive cross-process import job lock. One import job per vault at a
/// time, across app instances. Never held across a wait: a second instance
/// gets `None` instead of blocking. Contains no authority or user data.
pub struct ImportJobsLock {
    _file: File,
}

impl ImportJobsLock {
    pub fn try_acquire(vault_root: &Path) -> Result<Option<Self>> {
        let path = import_jobs_lock_path(vault_root)?;
        let parent = path.parent().ok_or(SecurityError::InvalidConfig)?;
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or(SecurityError::InvalidConfig)?;
        let file = open_lock(parent, name)?;
        match FileExt::try_lock_exclusive(&file) {
            Ok(()) => Ok(Some(Self { _file: file })),
            Err(error) if error.kind() == fs2::lock_contended_error().kind() => Ok(None),
            Err(error) => Err(SecurityError::Io(error)),
        }
    }
}

/// For a DISPOSABLE vault only (the owner-run qualification harness): removes
/// this vault's privacy and import-job lock sentinels, which by design live
/// outside the vault (outside the whole profile for the app child), so that
/// deleting the disposable directory leaves nothing behind. A sentinel is
/// removed only when it is a regular, empty file that no handle holds
/// (a non-blocking exclusive lock succeeds); anything else is left untouched.
/// Returns how many were removed. Never call this for the owner's vault.
pub fn remove_idle_disposable_vault_locks(vault_root: &Path) -> Result<usize> {
    let mut removed = 0;
    for path in [
        privacy_path(vault_root)?,
        import_jobs_lock_path(vault_root)?,
    ] {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(SecurityError::Io(error)),
        };
        crate::validate_path(&path)?;
        if !metadata.is_file() || metadata.len() != 0 {
            continue;
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        let opened = file.metadata()?;
        if !opened.is_file() || opened.len() != 0 {
            continue;
        }
        if FileExt::try_lock_exclusive(&file).is_err() {
            continue;
        }
        // Released and closed before deletion (Windows cannot delete an open
        // file); a holder that appears in between keeps its open handle.
        let _ = FileExt::unlock(&file);
        drop(file);
        match fs::remove_file(&path) {
            Ok(()) => removed += 1,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(_) => {}
        }
    }
    Ok(removed)
}

fn coordination_path(vault_root: &Path, app_child_suffix: &str, sibling: &str) -> Result<PathBuf> {
    for ancestor in vault_root.ancestors() {
        if !ancestor.as_os_str().is_empty() {
            crate::validate_path(ancestor)?;
        }
    }
    if !vault_root.is_dir() {
        return Err(SecurityError::InvalidConfig);
    }
    // Canonical identity is shared by nested guards and separate processes.
    let root = vault_root.canonicalize()?;
    let parent = root.parent().ok_or(SecurityError::InvalidConfig)?;
    let name = root.file_name().and_then(|name| name.to_str());
    let app_child = name.is_some_and(|name| {
        if cfg!(windows) {
            name.eq_ignore_ascii_case("encrypted-vault-v1")
        } else {
            name == "encrypted-vault-v1"
        }
    });
    if app_child {
        // Offline migration publishes this fixed child beneath its immutable
        // legacy source. A sibling sentinel there would contaminate the strict
        // source inventory on the first post-publication disclosure. Keep it
        // outside the ENTIRE profile, like migration's existing work artifacts.
        // Never delete/adopt an old in-profile sentinel or relax an inventory.
        let outside = parent.parent().ok_or(SecurityError::InvalidConfig)?;
        let identity = Sha256::digest(root.as_os_str().as_encoded_bytes());
        return Ok(outside.join(format!(".mp9c-{identity:x}.{app_child_suffix}")));
    }
    Ok(parent.join(sibling))
}

/// Returns the lock path coordinating privacy-deletion fences for `vault_root`
/// without creating or mutating any files on disk.
pub fn privacy_lock_path(vault_root: &Path) -> Result<PathBuf> {
    privacy_path(vault_root)
}

/// Non-blockingly acquires exclusive locks on any coordination lock files that
/// already exist for `vault_root` (`.vault-writer.lock`, `.state-schema.lock`,
/// and the privacy fence) without creating missing files.
pub fn acquire_existing_vault_fences(vault_root: &Path) -> Result<Vec<File>> {
    for ancestor in vault_root.ancestors() {
        if !ancestor.as_os_str().is_empty() {
            crate::validate_path(ancestor)?;
        }
    }
    if !fs::symlink_metadata(vault_root)?.is_dir() {
        return Err(SecurityError::UnsafePath);
    }
    let candidates = [
        vault_root.join(WRITER_LOCK_NAME),
        vault_root.join(".state-schema.lock"),
        privacy_path(vault_root)?,
    ];
    let mut guards = Vec::new();
    for path in candidates {
        for ancestor in path.ancestors() {
            if !ancestor.as_os_str().is_empty() {
                crate::validate_path(ancestor)?;
            }
        }
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(error) if error.kind() == ErrorKind::NotFound => continue,
            Err(error) => return Err(SecurityError::Io(error)),
        };
        if !meta.is_file() || meta.len() != 0 {
            return Err(SecurityError::InvalidConfig);
        }
        let file = OpenOptions::new().read(true).write(true).open(&path)?;
        let opened = file.metadata()?;
        if !opened.is_file() || opened.len() != 0 {
            return Err(SecurityError::InvalidConfig);
        }
        FileExt::try_lock_exclusive(&file)?;
        guards.push(file);
    }
    Ok(guards)
}

/// Verifies that no writer, schema lock, or privacy fence is currently active
/// on `vault_root`, releasing any probed locks immediately.
pub fn ensure_existing_vault_fences_idle(vault_root: &Path) -> Result<()> {
    let guards = acquire_existing_vault_fences(vault_root)?;
    for guard in guards {
        let _ = FileExt::unlock(&guard);
    }
    Ok(())
}

fn privacy_file(vault_root: &Path) -> Result<File> {
    let path = privacy_path(vault_root)?;
    let parent = path.parent().ok_or(SecurityError::InvalidConfig)?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or(SecurityError::InvalidConfig)?;
    // Outside the portable-backup inventory: coordination is never authority.
    open_lock(parent, name)
}

fn open_lock(vault_root: &Path, name: &str) -> Result<File> {
    for ancestor in vault_root.ancestors() {
        if !ancestor.as_os_str().is_empty() {
            crate::validate_path(ancestor)?;
        }
    }
    if !vault_root.is_dir() {
        return Err(SecurityError::InvalidConfig);
    }
    let path = vault_root.join(name);
    crate::validate_path(&path)?;
    let file = match OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
    {
        Ok(file) => file,
        Err(error) if error.kind() == ErrorKind::AlreadyExists => {
            crate::validate_path(&path)?;
            OpenOptions::new().read(true).write(true).open(&path)?
        }
        Err(error) => return Err(SecurityError::Io(error)),
    };
    let meta = fs::symlink_metadata(&path)?;
    if !meta.is_file() || meta.len() != 0 {
        return Err(SecurityError::InvalidConfig);
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Serializes child-process spawning against the tests that assert a lock
    /// is free the moment its last guard drops.
    ///
    /// Root cause (Linux CI): `flock` locks belong to the open file
    /// description. Every lock file here is opened with `O_CLOEXEC` (Rust's
    /// `File` always sets it), so a spawned process never keeps a descriptor
    /// past `exec`. But between `fork` and `exec` the child holds a duplicate
    /// of every descriptor of this test process, so a lock released by a
    /// concurrently running test stays held for that window and an immediate
    /// `try_lock_exclusive` fails. In production that window can only delay a
    /// later acquisition; it never weakens exclusion. Tests that assert
    /// release take the shared side; the only spawning test takes the
    /// exclusive side, so no fork happens while a release is asserted.
    static CHILD_SPAWN: std::sync::RwLock<()> = std::sync::RwLock::new(());

    fn no_concurrent_spawn() -> std::sync::RwLockReadGuard<'static, ()> {
        CHILD_SPAWN
            .read()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    #[test]
    fn app_child_disclosure_does_not_change_the_strict_legacy_inventory() {
        let _serial = no_concurrent_spawn();
        use crate::vault_migration::LegacyMigrationPreflight;
        let home = tempfile::tempdir().unwrap();
        let legacy = home.path().join("app");
        fs::create_dir(&legacy).unwrap();
        fs::write(legacy.join("state.sqlite3"), b"SQLite format 3\0synthetic").unwrap();
        let root = legacy.join("encrypted-vault-v1");
        let before: Vec<_> = fs::read_dir(&legacy)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        LegacyMigrationPreflight::inspect(&legacy, &root).unwrap();
        fs::create_dir(&root).unwrap();
        let read = VaultWriterFence::privacy_reader(&root).unwrap();
        drop(read);
        // MP-R1-WP01 phase 2 §4.4: the import job lock is derived exactly like
        // the privacy lock, so it also stays outside the whole profile.
        let jobs = ImportJobsLock::try_acquire(&root).unwrap().unwrap();
        let jobs_path = import_jobs_lock_path(&root).unwrap();
        let privacy = privacy_lock_path(&root).unwrap();
        assert!(!jobs_path.starts_with(&legacy));
        assert!(!privacy.starts_with(&legacy));
        assert_eq!(jobs_path.parent(), privacy.parent());
        assert_ne!(jobs_path, privacy);
        let jobs_name = jobs_path.file_name().unwrap().to_str().unwrap();
        assert!(jobs_name.starts_with(".mp9c-") && jobs_name.ends_with(".import-jobs.lock"));
        assert!(jobs_path.is_file());
        // A second instance does not block; it is told the lock is taken.
        assert!(ImportJobsLock::try_acquire(&root).unwrap().is_none());
        drop(jobs);
        // Released: free immediately.
        drop(ImportJobsLock::try_acquire(&root).unwrap().unwrap());
        let recovery = LegacyMigrationPreflight::recovery_authorization_root(&legacy, &root);
        let mut after: Vec<_> = fs::read_dir(&legacy)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .filter(|name| name != "encrypted-vault-v1")
            .collect();
        after.sort();
        eprintln!(
            "synthetic legacy entries: {after:?}; recovery accepted: {}",
            recovery.is_ok()
        );
        assert!(
            recovery.is_ok(),
            "a disclosure contaminated the legacy inventory"
        );
        assert_eq!(
            after, before,
            "privacy coordination must not modify the source root"
        );
        assert_eq!(
            fs::read(legacy.join("state.sqlite3")).unwrap(),
            b"SQLite format 3\0synthetic"
        );
    }

    #[test]
    fn app_child_nested_aliases_keep_one_fence_until_the_last_guard_drops() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("app/encrypted-vault-v1");
        fs::create_dir_all(&root).unwrap();
        let outer = VaultWriterFence::privacy_reader(&root).unwrap();
        let inner = VaultWriterFence::privacy_reader(&root.join(".")).unwrap();
        assert_eq!(outer.path, inner.path);
        assert!(!outer.path.starts_with(root.parent().unwrap()));
        assert_eq!(
            import_jobs_lock_path(&root).unwrap(),
            import_jobs_lock_path(&root.join(".")).unwrap()
        );
        assert!(!import_jobs_lock_path(&root)
            .unwrap()
            .starts_with(root.parent().unwrap()));
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(&outer.path)
            .unwrap();
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        assert!(VaultWriterFence::privacy(&root.join(".")).is_err());
        drop(outer);
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(inner);
        FileExt::try_lock_exclusive(&competing).unwrap();
        FileExt::unlock(&competing).unwrap();
        let _exclusive = VaultWriterFence::privacy(&root).unwrap();
    }

    #[test]
    fn app_child_rejects_nonempty_or_directory_sentinel_without_repair() {
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("app/encrypted-vault-v1");
        fs::create_dir_all(&root).unwrap();
        let path = privacy_path(&root).unwrap();
        fs::write(&path, b"synthetic-unknown").unwrap();
        assert!(VaultWriterFence::privacy_reader(&root).is_err());
        assert!(VaultWriterFence::privacy(&root).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"synthetic-unknown");

        let other = home.path().join("other/encrypted-vault-v1");
        fs::create_dir_all(&other).unwrap();
        let directory = privacy_path(&other).unwrap();
        fs::create_dir(&directory).unwrap();
        assert!(VaultWriterFence::privacy_reader(&other).is_err());
        assert!(VaultWriterFence::privacy(&other).is_err());
        assert!(directory.is_dir());
    }

    #[test]
    fn old_in_profile_sentinel_is_still_rejected_by_migration_and_never_removed() {
        use crate::vault_migration::LegacyMigrationPreflight;
        let home = tempfile::tempdir().unwrap();
        let legacy = home.path().join("app");
        let root = legacy.join("encrypted-vault-v1");
        fs::create_dir_all(&root).unwrap();
        fs::write(legacy.join("state.sqlite3"), b"SQLite format 3\0synthetic").unwrap();
        let old = legacy.join(PRIVACY_LOCK_NAME);
        fs::write(&old, b"").unwrap();
        let _reader = VaultWriterFence::privacy_reader(&root).unwrap();
        assert!(matches!(
            LegacyMigrationPreflight::recovery_authorization_root(&legacy, &root),
            Err(SecurityError::InvalidConfig)
        ));
        assert_eq!(fs::read(&old).unwrap(), b"");
    }

    #[test]
    fn app_child_privacy_process_probe() {
        let Some(root) = std::env::var_os("MP9C_SYNTHETIC_FENCE_PROBE") else {
            return;
        };
        let file = privacy_file(Path::new(&root)).unwrap();
        assert!(
            FileExt::try_lock_exclusive(&file).is_err(),
            "another process bypassed the reader"
        );
    }

    #[test]
    fn app_child_privacy_reader_excludes_a_separate_process() {
        let _spawning = CHILD_SPAWN
            .write()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("app/encrypted-vault-v1");
        fs::create_dir_all(&root).unwrap();
        let _reader = VaultWriterFence::privacy_reader(&root).unwrap();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "vault_fence::tests::app_child_privacy_process_probe",
                "--nocapture",
            ])
            .env("MP9C_SYNTHETIC_FENCE_PROBE", &root)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn disposable_vault_lock_sentinels_are_removed_only_when_idle_and_empty() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("run-1/encrypted-vault-v1");
        fs::create_dir_all(&root).unwrap();
        drop(VaultWriterFence::privacy_reader(&root).unwrap());
        let jobs = ImportJobsLock::try_acquire(&root).unwrap().unwrap();
        let privacy = privacy_lock_path(&root).unwrap();
        let jobs_path = import_jobs_lock_path(&root).unwrap();
        assert!(privacy.is_file() && jobs_path.is_file());
        // Held: never removed; the idle privacy sentinel is.
        assert_eq!(remove_idle_disposable_vault_locks(&root).unwrap(), 1);
        assert!(jobs_path.is_file(), "a held lock was removed");
        assert!(!privacy.exists());
        drop(jobs);
        // Released: removed at once.
        assert_eq!(remove_idle_disposable_vault_locks(&root).unwrap(), 1);
        assert!(!jobs_path.exists());
        // A non-empty file at a sentinel path is never touched.
        fs::write(&jobs_path, b"not a sentinel").unwrap();
        assert_eq!(remove_idle_disposable_vault_locks(&root).unwrap(), 0);
        assert_eq!(fs::read(&jobs_path).unwrap(), b"not a sentinel");
        // Nothing outside the two sentinels is ever removed.
        assert!(root.is_dir());
    }

    #[test]
    fn import_jobs_lock_of_an_explicit_root_is_a_sibling_sentinel() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("vault");
        fs::create_dir(&root).unwrap();
        let path = import_jobs_lock_path(&root).unwrap();
        assert_eq!(
            path,
            home.path()
                .canonicalize()
                .unwrap()
                .join(IMPORT_JOBS_LOCK_NAME)
        );
        assert!(!path.exists(), "deriving the path creates nothing");
        let held = ImportJobsLock::try_acquire(&root).unwrap().unwrap();
        assert!(ImportJobsLock::try_acquire(&root).unwrap().is_none());
        // Independent of the privacy and writer fences.
        let _privacy = VaultWriterFence::privacy(&root).unwrap();
        let _writer = VaultWriterFence::writer(&root).unwrap();
        drop(held);
        drop(ImportJobsLock::try_acquire(&root).unwrap().unwrap());
        fs::write(&path, b"tampered").unwrap();
        assert!(ImportJobsLock::try_acquire(&root).is_err());
    }

    #[test]
    fn multiple_writers_block_snapshot_until_both_release() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let one = VaultWriterFence::writer(home.path()).unwrap();
        let two = VaultWriterFence::writer(home.path()).unwrap();
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(home.path().join(WRITER_LOCK_NAME))
            .unwrap();
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(one);
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(two);
        FileExt::try_lock_exclusive(&competing).unwrap();
        FileExt::unlock(&competing).unwrap();
        let _snapshot = VaultWriterFence::snapshot(home.path()).unwrap();
    }

    #[test]
    fn privacy_exclusive_is_separate_from_shared_writer_and_snapshot_lock() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("vault");
        fs::create_dir(&root).unwrap();
        let _writer = VaultWriterFence::writer(&root).unwrap();
        let _privacy = VaultWriterFence::privacy(&root).unwrap();
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(home.path().join(PRIVACY_LOCK_NAME))
            .unwrap();
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        // The shared writer and privacy locks can coexist, avoiding a
        // self-deadlock in nested encrypted SQLite/object writes.
    }

    #[test]
    fn shared_disclosure_fence_blocks_exclusive_redaction_transition() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("vault");
        fs::create_dir(&root).unwrap();
        let _read1 = VaultWriterFence::privacy_reader(&root).unwrap();
        let _read2 = VaultWriterFence::privacy_reader(&root).unwrap();
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(home.path().join(PRIVACY_LOCK_NAME))
            .unwrap();
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(_read1);
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(_read2);
        FileExt::try_lock_exclusive(&competing).unwrap();
        FileExt::unlock(&competing).unwrap();
        let _privacy = VaultWriterFence::privacy(&root).unwrap();
    }

    #[test]
    fn nested_disclosure_guard_is_reentrant_and_blocks_redaction_until_outermost_drop() {
        let _serial = no_concurrent_spawn();
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("vault");
        fs::create_dir(&root).unwrap();
        let outer = VaultWriterFence::privacy_reader(&root).unwrap();
        let inner = VaultWriterFence::privacy_reader(&root).unwrap();
        let competing = OpenOptions::new()
            .read(true)
            .write(true)
            .open(home.path().join(PRIVACY_LOCK_NAME))
            .unwrap();
        // Same-thread exclusive acquisition is refused, not self-deadlocked.
        assert!(VaultWriterFence::privacy(&root).is_err());
        drop(inner);
        assert!(FileExt::try_lock_exclusive(&competing).is_err());
        drop(outer);
        FileExt::try_lock_exclusive(&competing).unwrap();
        FileExt::unlock(&competing).unwrap();
        let _privacy = VaultWriterFence::privacy(&root).unwrap();
    }

    #[test]
    fn redaction_on_another_thread_waits_for_the_outermost_disclosure_guard() {
        let _serial = no_concurrent_spawn();
        use std::{sync::mpsc, thread, time::Duration};
        let home = tempfile::tempdir().unwrap();
        let root = home.path().join("vault");
        fs::create_dir(&root).unwrap();
        let outer = VaultWriterFence::privacy_reader(&root).unwrap();
        let inner = VaultWriterFence::privacy_reader(&root).unwrap();
        let (tx, rx) = mpsc::channel();
        let redactor_root = root.clone();
        let redactor = thread::spawn(move || {
            let _exclusive = VaultWriterFence::privacy(&redactor_root).unwrap();
            tx.send(()).unwrap();
        });
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        drop(inner);
        assert!(rx.recv_timeout(Duration::from_millis(150)).is_err());
        drop(outer);
        rx.recv_timeout(Duration::from_secs(10)).unwrap();
        redactor.join().unwrap();
    }

    #[test]
    fn refuse_nonzero_or_nonfile_lock_before_writing() {
        let home = tempfile::tempdir().unwrap();
        let lock = home.path().join(WRITER_LOCK_NAME);
        fs::write(&lock, b"tampered").unwrap();
        assert!(VaultWriterFence::writer(home.path()).is_err());
        assert!(VaultWriterFence::snapshot(home.path()).is_err());
    }

    #[test]
    fn nested_writer_does_not_deadlock_behind_concurrent_snapshot() {
        let _serial = no_concurrent_spawn();
        use std::{sync::mpsc, thread, time::Duration};
        let home = tempfile::tempdir().unwrap();
        let outer = VaultWriterFence::writer(home.path()).unwrap();
        let (started_tx, started_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let snap_root = home.path().to_path_buf();
        let snapshot_thread = thread::spawn(move || {
            started_tx.send(()).unwrap();
            let _snap = VaultWriterFence::snapshot(&snap_root).unwrap();
            done_tx.send(()).unwrap();
        });
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // Give the snapshot thread time to queue its exclusive OS lock on Windows.
        thread::sleep(Duration::from_millis(120));
        assert!(done_rx.try_recv().is_err());

        // Re-acquiring the writer fence on this process must not queue behind snapshot.
        let inner = VaultWriterFence::writer(home.path()).unwrap();
        assert!(done_rx.try_recv().is_err());
        drop(inner);
        assert!(done_rx.try_recv().is_err());
        drop(outer);
        done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        snapshot_thread.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_lock_is_not_accepted() {
        use std::os::unix::fs::symlink;
        let home = tempfile::tempdir().unwrap();
        let secret = home.path().join("outside");
        fs::write(&secret, b"do not touch").unwrap();
        symlink(&secret, home.path().join(WRITER_LOCK_NAME)).unwrap();
        assert!(VaultWriterFence::snapshot(home.path()).is_err());
        assert_eq!(fs::read(secret).unwrap(), b"do not touch");
    }
}
