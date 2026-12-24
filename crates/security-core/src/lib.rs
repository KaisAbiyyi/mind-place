pub mod vault;
pub mod vault_backup;
pub mod vault_fence;
pub mod vault_first_run;
pub mod vault_fs;
pub mod vault_import_auth;
pub mod vault_migration;
mod vault_password;
/// Passwords for tests are made at run time, never written in the source.
#[cfg(test)]
pub(crate) mod test_secrets {
    fn random(length: usize) -> Vec<u8> {
        let mut bytes = vec![0u8; length];
        getrandom::fill(&mut bytes).unwrap();
        bytes
    }

    /// `length` random ASCII letters.
    pub(crate) fn letters(length: usize) -> Vec<u8> {
        random(length).iter().map(|byte| b'a' + byte % 26).collect()
    }

    /// `length` random accented letters, two UTF-8 bytes each.
    pub(crate) fn accented(length: usize) -> Vec<u8> {
        let text: String = random(length)
            .iter()
            .map(|byte| char::from(0xE0 + byte % 23))
            .collect();
        text.into_bytes()
    }
}
pub mod vault_spool;
pub mod vault_storage;

pub use vault_import_auth::{ImportAuthorizationCapability, OwnerReauthentication};

use argon2::{
    password_hash::{PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Algorithm, Argon2, Params, Version,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex, MutexGuard,
    },
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const SCHEMA_VERSION: u32 = 1;
const MAX_CONFIG_BYTES: usize = 16 * 1024;
const MIN_SECRET_BYTES: usize = 8;
/// MP-SEC-13: a program on this computer can try passwords offline, so new
/// ones are longer. Existing shorter ones still unlock.
pub const MIN_NEW_SECRET_CHARS: usize = 12;
const MAX_SECRET_BYTES: usize = 256;
const ARGON2_MEMORY_KIB: u32 = 65_536;
const ARGON2_ITERATIONS: u32 = 3;
const ARGON2_PARALLELISM: u32 = 1;
const FAILURE_DELAY_START: u32 = 3;
const MAX_FAILURE_DELAY_SECS: u64 = 60;

pub type Result<T> = std::result::Result<T, SecurityError>;

#[derive(Debug, thiserror::Error)]
pub enum SecurityError {
    #[error("Mind Place security state is unavailable")]
    Io(#[from] std::io::Error),
    #[error("Mind Place security state is invalid")]
    InvalidConfig,
    #[error("Mind Place security state uses an unsupported schema")]
    UnsupportedSchema,
    #[error("Mind Place security state is already configured")]
    AlreadyConfigured,
    #[error("Mind Place security state is not configured")]
    NotConfigured,
    #[error("A new password needs 12 characters or more, at most 256 bytes, and cannot be whitespace-only")]
    WeakSecret,
    #[error("Unlock secret is incorrect")]
    InvalidCredentials,
    #[error("Unlock is temporarily rate limited")]
    RateLimited { retry_after_ms: u64 },
    #[error("Mind Place is locked")]
    Locked,
    #[error("Security path cannot be a symbolic link or reparse point")]
    UnsafePath,
    #[error("Cryptographic operation failed")]
    Crypto,
    #[error("The vault file is older than one already seen here")]
    VaultDowngrade,
    #[error("The password change is saved and will finish at the next unlock")]
    ChangePending,
}

impl SecurityError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "MP_SECURITY_IO",
            Self::InvalidConfig => "MP_SECURITY_INVALID_CONFIG",
            Self::UnsupportedSchema => "MP_SECURITY_UNSUPPORTED_SCHEMA",
            Self::AlreadyConfigured => "MP_SECURITY_ALREADY_CONFIGURED",
            Self::NotConfigured => "MP_SECURITY_NOT_CONFIGURED",
            Self::WeakSecret => "MP_SECURITY_WEAK_SECRET",
            Self::InvalidCredentials => "MP_SECURITY_INVALID_CREDENTIALS",
            Self::RateLimited { .. } => "MP_SECURITY_RATE_LIMITED",
            Self::Locked => "MP_LOCKED",
            Self::UnsafePath => "MP_SECURITY_UNSAFE_PATH",
            Self::Crypto => "MP_SECURITY_CRYPTO",
            Self::VaultDowngrade => "MP_SECURITY_VAULT_DOWNGRADE",
            Self::ChangePending => "MP_SECURITY_CHANGE_PENDING",
        }
    }

    pub fn retry_after_ms(&self) -> Option<u64> {
        match self {
            Self::RateLimited { retry_after_ms } => Some(*retry_after_ms),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct SecurityStatus {
    pub configured: bool,
    pub locked: bool,
    pub epoch: u64,
    pub retry_after_ms: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct UnlockLease {
    epoch: u64,
}

impl UnlockLease {
    pub fn epoch(self) -> u64 {
        self.epoch
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KdfConfig {
    algorithm: String,
    version: u32,
    memory_kib: u32,
    iterations: u32,
    parallelism: u32,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSecurityConfig {
    schema_version: u32,
    kdf: KdfConfig,
    password_hash: String,
    /// Newest vault file format seen with this password check. An older file
    /// is refused from then on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    vault_format: Option<u32>,
}

#[derive(Clone, Debug)]
pub struct ActiveImportRecord {
    pub token: [u8; 32],
    pub job_id: String,
    pub provider: String,
    pub canonical_source_root: PathBuf,
    pub manifest_hash: [u8; 32],
    pub lease_epoch: u64,
    pub created_at: Instant,
    pub ttl: Duration,
    pub revoked: bool,
    pub usage_count: u64,
    pub last_verified_at: Option<Instant>,
}

#[derive(Debug)]
pub(crate) struct RuntimeState {
    pub(crate) configured: bool,
    pub(crate) locked: bool,
    pub(crate) epoch: u64,
    pub(crate) failed_attempts: u32,
    pub(crate) blocked_until: Option<Instant>,
    /// Last use by the person, a browser save or a connected agent.
    pub(crate) last_use: Instant,
    pub(crate) active_imports: HashMap<[u8; 32], ActiveImportRecord>,
}

#[derive(Debug)]
pub(crate) struct Inner {
    pub(crate) config_path: PathBuf,
    pub(crate) instance_id: [u8; 16],
    pub(crate) state: Mutex<RuntimeState>,
    /// Databases whose full health scan passed: path -> (unlock epoch, damage
    /// reports seen when the scan began). See `database_scan_passed`.
    pub(crate) scanned: Mutex<HashMap<PathBuf, (u64, u64)>>,
}

/// Damage reports in this process, from any database. Every report makes every
/// earlier scan result worthless: the next open of each database scans again.
static DAMAGE_REPORTS: AtomicU64 = AtomicU64::new(0);

/// A database read failed in a way that can mean damage, or a check failed.
pub fn report_database_damage() {
    DAMAGE_REPORTS.fetch_add(1, Ordering::SeqCst);
}

/// Take this BEFORE a scan, so damage found meanwhile is never overlooked.
pub fn database_damage_reports() -> u64 {
    DAMAGE_REPORTS.load(Ordering::SeqCst)
}

#[derive(Clone, Debug)]
pub struct SecurityGate {
    pub(crate) inner: Arc<Inner>,
}

impl SecurityGate {
    pub fn open(config_path: impl AsRef<Path>) -> Result<Self> {
        let config_path = config_path.as_ref().to_owned();
        validate_path(&config_path)?;
        let configured = if config_path.exists() {
            let config = read_config(&config_path)?;
            validate_config(&config)?;
            true
        } else {
            false
        };
        let mut instance_id = [0u8; 16];
        getrandom::fill(&mut instance_id).map_err(|_| SecurityError::Crypto)?;
        Ok(Self {
            inner: Arc::new(Inner {
                config_path,
                instance_id,
                state: Mutex::new(RuntimeState {
                    configured,
                    locked: true,
                    epoch: 0,
                    failed_attempts: 0,
                    blocked_until: None,
                    last_use: Instant::now(),
                    active_imports: HashMap::new(),
                }),
                scanned: Mutex::new(HashMap::new()),
            }),
        })
    }

    pub fn status(&self) -> SecurityStatus {
        let state = self.lock_state();
        SecurityStatus {
            configured: state.configured,
            locked: state.locked,
            epoch: state.epoch,
            retry_after_ms: retry_after_ms(&state),
        }
    }

    pub fn initialize(&self, secret: &[u8]) -> Result<SecurityStatus> {
        validate_new_secret(secret)?;
        let mut state = self.lock_state();
        if state.configured || self.inner.config_path.exists() {
            return Err(SecurityError::AlreadyConfigured);
        }

        write_config_once(&self.inner.config_path, &new_config(secret)?)?;
        state.configured = true;
        state.locked = false;
        state.failed_attempts = 0;
        state.blocked_until = None;
        state.last_use = Instant::now();
        advance_epoch(&mut state);
        Ok(status_from(&state))
    }

    pub fn unlock(&self, secret: &[u8]) -> Result<SecurityStatus> {
        validate_secret(secret)?;
        let mut state = self.lock_state();
        if !state.configured {
            return Err(SecurityError::NotConfigured);
        }
        if let Some(remaining) = remaining_block(&state) {
            return Err(SecurityError::RateLimited {
                retry_after_ms: duration_ms_ceil(remaining),
            });
        }

        let config = read_config(&self.inner.config_path)?;
        validate_config(&config)?;
        if verify_secret(secret, &config.password_hash).is_err() {
            // A failed reauthentication cannot revoke an authorized owner.
            // Failure backoff still applies to further password attempts.
            count_failure(&mut state);
            return Err(SecurityError::InvalidCredentials);
        }

        let was_locked = state.locked;
        state.locked = false;
        state.failed_attempts = 0;
        state.blocked_until = None;
        // An authenticated duplicate cannot invalidate an active receiver.
        if was_locked {
            advance_epoch(&mut state);
        }
        state.last_use = Instant::now();
        Ok(status_from(&state))
    }

    pub fn lock(&self) -> SecurityStatus {
        let mut state = self.lock_state();
        state.locked = true;
        advance_epoch(&mut state);
        status_from(&state)
    }

    /// Only a worker still owning this exact unlock epoch may revoke it.
    pub fn lock_if_lease(&self, lease: UnlockLease) -> bool {
        let mut state = self.lock_state();
        if !state.configured || state.locked || state.epoch != lease.epoch {
            return false;
        }
        state.locked = true;
        advance_epoch(&mut state);
        true
    }

    /// Check the current password again inside an unlocked session. It never
    /// unlocks, and a wrong one counts against the wrong-attempt limit.
    pub fn reauthenticate(&self, lease: UnlockLease, secret: &[u8]) -> Result<()> {
        validate_secret(secret)?;
        let mut state = self.lock_state();
        if state.locked || !state.configured || state.epoch != lease.epoch {
            return Err(SecurityError::Locked);
        }
        if let Some(remaining) = remaining_block(&state) {
            return Err(SecurityError::RateLimited {
                retry_after_ms: duration_ms_ceil(remaining),
            });
        }
        let config = read_config(&self.inner.config_path)?;
        validate_config(&config)?;
        if verify_secret(secret, &config.password_hash).is_err() {
            count_failure(&mut state);
            return Err(SecurityError::InvalidCredentials);
        }
        state.failed_attempts = 0;
        state.blocked_until = None;
        Ok(())
    }

    pub(crate) fn record_failed_attempt(&self) {
        count_failure(&mut self.lock_state());
    }

    pub(crate) fn clear_failed_attempts(&self) {
        let mut state = self.lock_state();
        state.failed_attempts = 0;
        state.blocked_until = None;
    }

    /// Someone, or something the owner connected, is using the open archive.
    /// It only postpones the idle lock; it grants nothing.
    pub fn note_use(&self) {
        self.lock_state().last_use = Instant::now();
    }

    /// Time without use while unlocked; `None` while locked.
    pub fn idle_for(&self, now: Instant) -> Option<Duration> {
        let state = self.lock_state();
        (!state.locked && state.configured).then(|| now.saturating_duration_since(state.last_use))
    }

    pub fn require_unlocked(&self) -> Result<UnlockLease> {
        let state = self.lock_state();
        if !state.configured || state.locked {
            return Err(SecurityError::Locked);
        }
        Ok(UnlockLease { epoch: state.epoch })
    }

    pub fn validate_lease(&self, lease: UnlockLease) -> Result<()> {
        let state = self.lock_state();
        if state.locked || !state.configured || state.epoch != lease.epoch {
            return Err(SecurityError::Locked);
        }
        Ok(())
    }

    /// True when the full health scan of `path` already passed under this same
    /// unlock and nothing has reported damage since. This only avoids repeating
    /// a scan: it grants no access, and the caller still validates the lease,
    /// the key and the identity of the database on every open. The result lives
    /// in memory, so a crash or a restart always means a new scan.
    pub fn database_scan_passed(&self, lease: UnlockLease, path: &Path) -> bool {
        if self.validate_lease(lease).is_err() {
            return false;
        }
        let scanned = self
            .inner
            .scanned
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        scanned.get(path) == Some(&(lease.epoch, database_damage_reports()))
    }

    /// Record a passed scan. `reports_before` was read before it started.
    pub fn record_database_scan(&self, lease: UnlockLease, path: &Path, reports_before: u64) {
        let mut scanned = self
            .inner
            .scanned
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        scanned.retain(|_, (epoch, _)| *epoch == lease.epoch);
        scanned.insert(path.to_owned(), (lease.epoch, reports_before));
    }

    /// Run `publish` as one operation with respect to Lock/Unlock.
    ///
    /// The live unlock epoch is validated and `publish` runs while the gate
    /// state mutex is held, so `lock`, `lock_if_lease`, `unlock` and every
    /// other gate transition either complete before this validation (and the
    /// publication is denied with `Locked`) or wait until `publish` has
    /// returned. Staging and integrity verification must happen *before* this
    /// call; `publish` must be short (an atomic no-replace rename) and must
    /// not call back into this gate, which would deadlock.
    pub fn publish_under_lease<T>(
        &self,
        lease: UnlockLease,
        publish: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let state = self.lock_state();
        if state.locked || !state.configured || state.epoch != lease.epoch {
            return Err(SecurityError::Locked);
        }
        let outcome = publish();
        drop(state);
        outcome
    }

    pub fn instance_id(&self) -> [u8; 16] {
        self.inner.instance_id
    }

    pub fn config_path(&self) -> &Path {
        &self.inner.config_path
    }

    pub(crate) fn lock_state(&self) -> MutexGuard<'_, RuntimeState> {
        self.inner
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn status_from(state: &RuntimeState) -> SecurityStatus {
    SecurityStatus {
        configured: state.configured,
        locked: state.locked,
        epoch: state.epoch,
        retry_after_ms: retry_after_ms(state),
    }
}

fn advance_epoch(state: &mut RuntimeState) {
    state.epoch = state.epoch.wrapping_add(1);
    if state.epoch == 0 {
        state.epoch = 1;
    }
    state.active_imports.clear();
}

pub(crate) fn validate_secret(secret: &[u8]) -> Result<()> {
    if secret.len() < MIN_SECRET_BYTES
        || secret.len() > MAX_SECRET_BYTES
        || secret.iter().all(u8::is_ascii_whitespace)
    {
        return Err(SecurityError::WeakSecret);
    }
    Ok(())
}

pub(crate) fn validate_new_secret(secret: &[u8]) -> Result<()> {
    validate_secret(secret)?;
    match std::str::from_utf8(secret) {
        Ok(text) if text.chars().count() >= MIN_NEW_SECRET_CHARS => Ok(()),
        _ => Err(SecurityError::WeakSecret),
    }
}

fn count_failure(state: &mut RuntimeState) {
    state.failed_attempts = state.failed_attempts.saturating_add(1);
    let delay = failure_delay(state.failed_attempts);
    state.blocked_until = (!delay.is_zero()).then(|| Instant::now() + delay);
}

pub(crate) fn new_config(secret: &[u8]) -> Result<StoredSecurityConfig> {
    Ok(StoredSecurityConfig {
        schema_version: SCHEMA_VERSION,
        kdf: KdfConfig {
            algorithm: "argon2id".into(),
            version: 19,
            memory_kib: ARGON2_MEMORY_KIB,
            iterations: ARGON2_ITERATIONS,
            parallelism: ARGON2_PARALLELISM,
        },
        password_hash: hash_secret(secret)?,
        vault_format: None,
    })
}

fn argon2() -> Result<Argon2<'static>> {
    let params = Params::new(
        ARGON2_MEMORY_KIB,
        ARGON2_ITERATIONS,
        ARGON2_PARALLELISM,
        None,
    )
    .map_err(|_| SecurityError::Crypto)?;
    Ok(Argon2::new(Algorithm::Argon2id, Version::V0x13, params))
}

fn hash_secret(secret: &[u8]) -> Result<String> {
    let mut salt_bytes = [0u8; 16];
    getrandom::fill(&mut salt_bytes).map_err(|_| SecurityError::Crypto)?;
    let salt = SaltString::encode_b64(&salt_bytes).map_err(|_| SecurityError::Crypto)?;
    argon2()?
        .hash_password(secret, &salt)
        .map(|hash| hash.to_string())
        .map_err(|_| SecurityError::Crypto)
}

pub(crate) fn verify_secret(secret: &[u8], encoded: &str) -> Result<()> {
    let parsed = PasswordHash::new(encoded).map_err(|_| SecurityError::InvalidConfig)?;
    Argon2::default()
        .verify_password(secret, &parsed)
        .map_err(|_| SecurityError::InvalidCredentials)
}

pub(crate) fn validate_config(config: &StoredSecurityConfig) -> Result<()> {
    if config.schema_version != SCHEMA_VERSION {
        return Err(SecurityError::UnsupportedSchema);
    }
    if config.kdf.algorithm != "argon2id"
        || config.kdf.version != 19
        || config.kdf.memory_kib < 19_456
        || config.kdf.iterations < 2
        || config.kdf.parallelism == 0
    {
        return Err(SecurityError::InvalidConfig);
    }
    if !matches!(config.vault_format, None | Some(vault::FORMAT_VERSION)) {
        return Err(SecurityError::UnsupportedSchema);
    }
    let parsed =
        PasswordHash::new(&config.password_hash).map_err(|_| SecurityError::InvalidConfig)?;
    if parsed.algorithm.as_str() != "argon2id" {
        return Err(SecurityError::InvalidConfig);
    }
    Ok(())
}

pub(crate) fn remaining_block(state: &RuntimeState) -> Option<Duration> {
    state
        .blocked_until
        .and_then(|deadline| deadline.checked_duration_since(Instant::now()))
}

pub(crate) fn retry_after_ms(state: &RuntimeState) -> u64 {
    remaining_block(state).map(duration_ms_ceil).unwrap_or(0)
}

pub(crate) fn duration_ms_ceil(duration: Duration) -> u64 {
    duration.as_millis().saturating_add(1).min(u64::MAX as u128) as u64
}

pub(crate) fn failure_delay(failed_attempts: u32) -> Duration {
    if failed_attempts < FAILURE_DELAY_START {
        return Duration::ZERO;
    }
    let exponent = failed_attempts.saturating_sub(FAILURE_DELAY_START).min(6);
    Duration::from_secs((1u64 << exponent).min(MAX_FAILURE_DELAY_SECS))
}

pub(crate) fn read_config(path: &Path) -> Result<StoredSecurityConfig> {
    validate_path(path)?;
    let file = File::open(path)?;
    if file.metadata()?.len() > MAX_CONFIG_BYTES as u64 {
        return Err(SecurityError::InvalidConfig);
    }
    let mut bytes = Vec::new();
    file.take(MAX_CONFIG_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > MAX_CONFIG_BYTES {
        return Err(SecurityError::InvalidConfig);
    }
    serde_json::from_slice(&bytes).map_err(|_| SecurityError::InvalidConfig)
}

fn write_config_once(path: &Path, config: &StoredSecurityConfig) -> Result<()> {
    let parent = path.parent().ok_or(SecurityError::UnsafePath)?;
    validate_path(parent)?;
    fs::create_dir_all(parent)?;
    validate_path(parent)?;
    validate_path(path)?;

    let bytes = Zeroizing::new(
        serde_json::to_vec_pretty(config).map_err(|_| SecurityError::InvalidConfig)?,
    );
    let mut file = tempfile::NamedTempFile::new_in(parent)?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    file.persist_noclobber(path).map_err(|error| error.error)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
        File::open(parent)?.sync_all()?;
    }
    Ok(())
}

fn validate_path(path: &Path) -> Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        if metadata.file_type().is_symlink() {
            return Err(SecurityError::UnsafePath);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(SecurityError::UnsafePath);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gate() -> (tempfile::TempDir, SecurityGate) {
        let dir = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(dir.path().join("security-v1.json")).unwrap();
        (dir, gate)
    }

    #[test]
    fn starts_locked_and_unconfigured() {
        let (_dir, gate) = gate();
        assert_eq!(
            gate.status(),
            SecurityStatus {
                configured: false,
                locked: true,
                epoch: 0,
                retry_after_ms: 0,
            }
        );
        assert!(matches!(
            gate.require_unlocked(),
            Err(SecurityError::Locked)
        ));
    }

    #[test]
    fn initialize_lock_unlock_and_restart_are_fail_closed() {
        let (dir, gate) = gate();
        let status = gate.initialize(b"correct horse battery staple").unwrap();
        assert!(status.configured);
        assert!(!status.locked);
        let lease = gate.require_unlocked().unwrap();
        assert!(gate.validate_lease(lease).is_ok());

        gate.lock();
        assert!(matches!(
            gate.validate_lease(lease),
            Err(SecurityError::Locked)
        ));
        assert!(gate.unlock(b"correct horse battery staple").is_ok());

        let restarted = SecurityGate::open(dir.path().join("security-v1.json")).unwrap();
        assert!(restarted.status().configured);
        assert!(restarted.status().locked);
        assert!(matches!(
            restarted.require_unlocked(),
            Err(SecurityError::Locked)
        ));
    }

    #[test]
    fn weak_secret_is_rejected_without_creating_config() {
        let (_dir, gate) = gate();
        assert!(matches!(
            gate.initialize(b"1234567"),
            Err(SecurityError::WeakSecret)
        ));
        assert!(!gate.config_path().exists());
    }

    #[test]
    fn wrong_secret_triggers_backoff_without_unlocking() {
        let (_dir, gate) = gate();
        gate.initialize(b"correct horse battery staple").unwrap();
        gate.lock();
        for _ in 0..3 {
            assert!(matches!(
                gate.unlock(b"definitely wrong"),
                Err(SecurityError::InvalidCredentials)
            ));
        }
        assert!(gate.status().locked);
        assert!(gate.status().retry_after_ms > 0);
        gate.lock();
        assert!(gate.status().retry_after_ms > 0);
        assert!(matches!(
            gate.unlock(b"correct horse battery staple"),
            Err(SecurityError::RateLimited { .. })
        ));
    }

    #[test]
    fn duplicate_and_wrong_password_do_not_revoke_a_live_owner() {
        let (_dir, gate) = gate();
        gate.initialize(b"correct horse battery staple").unwrap();
        let owner = gate.require_unlocked().unwrap();
        let duplicate = gate.unlock(b"correct horse battery staple").unwrap();
        assert_eq!(duplicate.epoch, owner.epoch());
        assert!(gate.validate_lease(owner).is_ok());
        for _ in 0..3 {
            assert!(matches!(
                gate.unlock(b"synthetic wrong password"),
                Err(SecurityError::InvalidCredentials)
            ));
            assert!(gate.validate_lease(owner).is_ok());
        }
        assert!(gate.status().retry_after_ms > 0);
        assert!(matches!(
            gate.unlock(b"correct horse battery staple"),
            Err(SecurityError::RateLimited { .. })
        ));
        assert!(gate.validate_lease(owner).is_ok());
        assert!(gate.lock().locked);
        assert!(gate.validate_lease(owner).is_err());
    }

    #[test]
    fn publish_under_lease_is_atomic_with_lock() {
        use std::sync::mpsc::channel;
        let (_dir, gate) = gate();
        gate.initialize(b"correct horse battery staple").unwrap();
        let lease = gate.require_unlocked().unwrap();
        // Ordering 1: a commit owning the fence finishes before Lock returns.
        let (entered_tx, entered_rx) = channel::<()>();
        let (done_tx, done_rx) = channel::<bool>();
        let published = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let locker = {
            let gate = gate.clone();
            let published = published.clone();
            std::thread::spawn(move || {
                entered_rx.recv().unwrap();
                gate.lock();
                done_tx
                    .send(published.load(std::sync::atomic::Ordering::SeqCst))
                    .unwrap();
            })
        };
        gate.publish_under_lease(lease, || {
            entered_tx.send(()).unwrap();
            assert!(done_rx.try_recv().is_err());
            published.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .unwrap();
        assert!(done_rx.recv().unwrap());
        locker.join().unwrap();
        // Ordering 2: revoked before the commit denies it without running it.
        let mut ran = false;
        assert!(matches!(
            gate.publish_under_lease(lease, || {
                ran = true;
                Ok(())
            }),
            Err(SecurityError::Locked)
        ));
        assert!(!ran);
        gate.unlock(b"correct horse battery staple").unwrap();
        assert!(matches!(
            gate.publish_under_lease(lease, || Ok(())),
            Err(SecurityError::Locked)
        ));
    }

    #[test]
    fn stale_worker_cannot_revoke_newer_epoch() {
        let (_dir, gate) = gate();
        gate.initialize(b"correct horse battery staple").unwrap();
        let stale = gate.require_unlocked().unwrap();
        gate.lock();
        gate.unlock(b"correct horse battery staple").unwrap();
        let newer = gate.require_unlocked().unwrap();
        assert_ne!(stale.epoch(), newer.epoch());
        assert!(!gate.lock_if_lease(stale));
        assert!(gate.validate_lease(newer).is_ok());
        assert!(gate.lock_if_lease(newer));
        assert!(gate.validate_lease(newer).is_err());
    }

    #[test]
    fn malformed_or_downgraded_config_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("security-v1.json");
        fs::write(
            &path,
            br#"{"schema_version":1,"kdf":{"algorithm":"argon2id","version":19,"memory_kib":1,"iterations":1,"parallelism":1},"password_hash":"bad"}"#,
        )
        .unwrap();
        assert!(matches!(
            SecurityGate::open(path),
            Err(SecurityError::InvalidConfig)
        ));
    }
}
