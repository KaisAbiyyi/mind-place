//! MP-9B isolated vault primitive. No automatic legacy migration or app-data access.
//! The caller must carry a live SecurityGate lease for every disclosure.
//!
//! MP-SEC-13 vault file, format 2 (still named `vault-v1.json`):
//! - `recovery_*`: the vault key (DEK) sealed with the offline recovery secret.
//! - `password_wrap`: the DEK sealed (AES-256-GCM) under an Argon2id key of the
//!   owner password with its own random salt, and that ciphertext protected by
//!   Windows DPAPI. Neither layer alone yields the key.
//!
//! Format 1 (DPAPI alone) is only ever read to re-wrap it at the next unlock.
use super::{Result, SecurityError, SecurityGate, UnlockLease};
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine as _,
};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use zeroize::Zeroizing;

pub(crate) const LEGACY_FORMAT_VERSION: u32 = 1;
pub(crate) const FORMAT_VERSION: u32 = 2;
/// Parameter bounds, all checked on read before any Argon2 work. The floor is
/// the cost used today, so a file cannot ask for a cheaper derivation.
const KDF_NAME: &str = "argon2id";
const KDF_VERSION: u32 = 19;
const KDF_MEMORY_KIB: std::ops::RangeInclusive<u32> = 65_536..=262_144;
const KDF_ITERATIONS: std::ops::RangeInclusive<u32> = 3..=8;
const KDF_PARALLELISM: u32 = 1;
const SALT_BYTES: usize = 16;
/// AES-256-GCM output for a 32-byte key.
const SEALED_DEK_BYTES: usize = 48;
const MAX_PROTECTED_B64: usize = 8192;
const ENVELOPE_PREFIX: &[u8; 5] = b"MPVE\x01";
const MAX_MANIFEST_BYTES: u64 = 16 * 1024;
const MAX_PAYLOAD_BYTES: usize = 32 * 1024 * 1024;
const MAX_ID_BYTES: usize = 4096;
const RECOVERY_CODE_PREFIX: &str = "MP-RECOVERY-1-";

/// Independently generated 256-bit offline recovery secret; NOT a PIN or verifier.
/// A caller must explicitly display/export this once and verify secure retention.
pub struct RecoverySecret(Zeroizing<[u8; 32]>);
impl RecoverySecret {
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
    pub fn from_exported_bytes(bytes: [u8; 32]) -> Self {
        Self(Zeroizing::new(bytes))
    }

    /// Explicit one-time offline export; callers must never log, persist in
    /// plaintext, or automatically copy this code into telemetry/clipboard.
    pub fn export_code(&self) -> Zeroizing<String> {
        let code = URL_SAFE_NO_PAD.encode(self.0.as_ref());
        let digest = Sha256::digest(self.0.as_ref());
        let check = URL_SAFE_NO_PAD.encode(&digest[..4]);
        Zeroizing::new(format!("{RECOVERY_CODE_PREFIX}{code}.{check}"))
    }

    /// Strict typed, versioned recovery input. AEAD verification of the
    /// wrapped DEK still provides the actual cryptographic authorization.
    pub fn from_export_code(input: &str) -> Result<Self> {
        let encoded = input
            .strip_prefix(RECOVERY_CODE_PREFIX)
            .ok_or(SecurityError::InvalidConfig)?;
        let (key, check) = encoded
            .split_once('.')
            .ok_or(SecurityError::InvalidConfig)?;
        if key.len() != 43 || check.len() != 6 {
            return Err(SecurityError::InvalidConfig);
        }
        let decoded = URL_SAFE_NO_PAD
            .decode(key)
            .map_err(|_| SecurityError::InvalidConfig)?;
        let raw: [u8; 32] = decoded
            .try_into()
            .map_err(|_| SecurityError::InvalidConfig)?;
        let checksum = Sha256::digest(raw);
        if URL_SAFE_NO_PAD.encode(&checksum[..4]) != check {
            return Err(SecurityError::InvalidConfig);
        }
        Ok(Self(Zeroizing::new(raw)))
    }
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultManifest {
    pub format_version: u32,
    pub vault_id_b64: String,
    pub recovery_nonce_b64: String,
    pub recovery_wrapped_dek_b64: String,
    /// Format 1 only: the DEK under DPAPI alone. Never written any more.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub windows_dpapi_wrapped_dek_b64: Option<String>,
    /// Format 2 only. Absent in backups, which carry the recovery wrap alone.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password_wrap: Option<PasswordWrap>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PasswordWrap {
    pub kdf: String,
    pub kdf_version: u32,
    pub memory_kib: u32,
    pub iterations: u32,
    pub parallelism: u32,
    pub salt_b64: String,
    pub nonce_b64: String,
    /// `DPAPI(AES-256-GCM(Argon2id(password), DEK))`. Outside Windows there is
    /// no DPAPI layer and this is the AES-256-GCM output itself.
    pub protected_dek_b64: String,
}
impl PasswordWrap {
    fn validate(&self) -> Result<()> {
        if self.kdf != KDF_NAME
            || self.kdf_version != KDF_VERSION
            || !KDF_MEMORY_KIB.contains(&self.memory_kib)
            || !KDF_ITERATIONS.contains(&self.iterations)
            || self.parallelism != KDF_PARALLELISM
            || self.protected_dek_b64.len() > MAX_PROTECTED_B64
        {
            return Err(SecurityError::InvalidConfig);
        }
        fixed::<SALT_BYTES>(&self.salt_b64)?;
        fixed::<12>(&self.nonce_b64)?;
        if STANDARD
            .decode(&self.protected_dek_b64)
            .map_err(|_| SecurityError::InvalidConfig)?
            .len()
            < SEALED_DEK_BYTES
        {
            return Err(SecurityError::InvalidConfig);
        }
        Ok(())
    }

    /// Everything that decides how the key is derived is authenticated.
    fn associated(&self, vault_id: &[u8; 16]) -> Result<Vec<u8>> {
        let mut parameters = Vec::with_capacity(64);
        for value in [
            FORMAT_VERSION,
            self.kdf_version,
            self.memory_kib,
            self.iterations,
            self.parallelism,
        ] {
            parameters.extend_from_slice(&value.to_be_bytes());
        }
        parameters.extend_from_slice(&fixed::<SALT_BYTES>(&self.salt_b64)?);
        parameters.extend_from_slice(self.kdf.as_bytes());
        associated(vault_id, b"password-dek", &parameters)
    }

    fn derive(&self, password: &[u8]) -> Result<Zeroizing<[u8; 32]>> {
        let params = Params::new(self.memory_kib, self.iterations, self.parallelism, Some(32))
            .map_err(|_| SecurityError::InvalidConfig)?;
        let salt = fixed::<SALT_BYTES>(&self.salt_b64)?;
        let mut key = Zeroizing::new([0u8; 32]);
        Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
            .hash_password_into(password, &salt, &mut key[..])
            .map_err(|_| SecurityError::Crypto)?;
        Ok(key)
    }
}
pub struct CryptoVault {
    vault_id: [u8; 16],
    dek: Zeroizing<[u8; 32]>,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentKind {
    Archive,
    DocumentObject,
    Backup,
    MigrationJournal,
    /// Immutable exact source bytes of one provider-export record (MP-R1-WP01 phase 2).
    ImportRaw,
    /// Immutable source-facts-only evidence record of one provider-export record.
    ImportEvidence,
    /// Mutable, ciphertext-only import staging spool. Used for keyed folder naming and AAD
    /// separation only; never admitted to the immutable object namespace.
    ImportSpool,
}
impl ContentKind {
    pub(crate) fn label(self) -> &'static [u8] {
        match self {
            Self::Archive => b"archive",
            Self::DocumentObject => b"document-object",
            Self::Backup => b"portable-backup",
            Self::MigrationJournal => b"migration-journal/v2",
            Self::ImportRaw => b"import-raw/v1",
            Self::ImportEvidence => b"import-evidence/v1",
            Self::ImportSpool => b"import-spool/v1",
        }
    }
}
fn random<const N: usize>() -> Result<[u8; N]> {
    let mut value = [0u8; N];
    getrandom::fill(&mut value).map_err(|_| SecurityError::Crypto)?;
    Ok(value)
}
fn fixed<const N: usize>(value: &str) -> Result<[u8; N]> {
    let decoded = STANDARD
        .decode(value)
        .map_err(|_| SecurityError::InvalidConfig)?;
    decoded.try_into().map_err(|_| SecurityError::InvalidConfig)
}
fn key_from(clear: Vec<u8>) -> Result<Zeroizing<[u8; 32]>> {
    let clear = Zeroizing::new(clear);
    if clear.len() != 32 {
        return Err(SecurityError::Crypto);
    }
    let mut key = Zeroizing::new([0u8; 32]);
    key.copy_from_slice(&clear);
    Ok(key)
}
fn guarded_path(path: &Path) -> Result<()> {
    for part in path.ancestors() {
        if !part.as_os_str().is_empty() {
            super::validate_path(part)?;
        }
    }
    Ok(())
}
fn cipher(key: &[u8; 32]) -> Result<Aes256Gcm> {
    Aes256Gcm::new_from_slice(key).map_err(|_| SecurityError::Crypto)
}
fn associated(vault_id: &[u8; 16], domain: &[u8], identity: &[u8]) -> Result<Vec<u8>> {
    if identity.len() > MAX_ID_BYTES {
        return Err(SecurityError::InvalidConfig);
    }
    let mut aad = Vec::with_capacity(40 + domain.len() + identity.len());
    aad.extend_from_slice(b"mind-place/vault/1");
    aad.extend_from_slice(vault_id);
    aad.extend_from_slice(&(domain.len() as u32).to_be_bytes());
    aad.extend_from_slice(domain);
    aad.extend_from_slice(&(identity.len() as u32).to_be_bytes());
    aad.extend_from_slice(identity);
    Ok(aad)
}
impl CryptoVault {
    /// New, isolated vault only. The legacy SecurityGate verifier is *never* key material.
    pub fn provision(
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<(Self, RecoverySecret, VaultManifest)> {
        gate.validate_lease(lease)?;
        let vault_id = random::<16>()?;
        let dek = Zeroizing::new(random::<32>()?);
        let recovery = RecoverySecret(Zeroizing::new(random::<32>()?));
        let nonce = random::<12>()?;
        let aad = associated(&vault_id, b"recovery-dek", b"v1")?;
        let encrypted = cipher(&recovery.0)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: dek.as_ref(),
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        gate.validate_lease(lease)?;
        // No local way in yet: `bind_password` adds it.
        let manifest = VaultManifest {
            format_version: FORMAT_VERSION,
            vault_id_b64: STANDARD.encode(vault_id),
            recovery_nonce_b64: STANDARD.encode(nonce),
            recovery_wrapped_dek_b64: STANDARD.encode(encrypted),
            windows_dpapi_wrapped_dek_b64: None,
            password_wrap: None,
        };
        Ok((Self { vault_id, dek }, recovery, manifest))
    }

    /// The same vault file with the key wrapped under `password`, with a fresh
    /// salt. The recovery wrap is carried over unchanged.
    pub fn bind_password(
        &self,
        manifest: &VaultManifest,
        password: &[u8],
    ) -> Result<VaultManifest> {
        if manifest.validate()? != self.vault_id {
            return Err(SecurityError::Crypto);
        }
        super::validate_secret(password)?;
        let nonce = random::<12>()?;
        let mut wrap = PasswordWrap {
            kdf: KDF_NAME.into(),
            kdf_version: KDF_VERSION,
            memory_kib: *KDF_MEMORY_KIB.start(),
            iterations: *KDF_ITERATIONS.start(),
            parallelism: KDF_PARALLELISM,
            salt_b64: STANDARD.encode(random::<SALT_BYTES>()?),
            nonce_b64: STANDARD.encode(nonce),
            protected_dek_b64: String::new(),
        };
        let aad = wrap.associated(&self.vault_id)?;
        let key = wrap.derive(password)?;
        let sealed = cipher(&key)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: self.dek.as_ref(),
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        let protected = dpapi::protect(&sealed, &self.vault_id)?.unwrap_or(sealed);
        wrap.protected_dek_b64 = STANDARD.encode(protected);
        let mut next = manifest.portable();
        next.password_wrap = Some(wrap);
        next.validate()?;
        Ok(next)
    }

    pub fn restore_with_recovery(
        gate: &SecurityGate,
        lease: UnlockLease,
        manifest: &VaultManifest,
        recovery: &RecoverySecret,
    ) -> Result<Self> {
        gate.validate_lease(lease)?;
        let vault = Self::unwrap_recovery(manifest, recovery)?;
        gate.validate_lease(lease)?;
        Ok(vault)
    }

    /// Recovery wrap only, for the password reset on the locked gate. The
    /// caller must not use the key to disclose anything.
    pub(crate) fn unwrap_recovery(
        manifest: &VaultManifest,
        recovery: &RecoverySecret,
    ) -> Result<Self> {
        let vault_id = manifest.validate()?;
        let nonce = fixed::<12>(&manifest.recovery_nonce_b64)?;
        let encrypted = STANDARD
            .decode(&manifest.recovery_wrapped_dek_b64)
            .map_err(|_| SecurityError::InvalidConfig)?;
        let aad = associated(&vault_id, b"recovery-dek", b"v1")?;
        let plain = cipher(&recovery.0)?
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &encrypted,
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        Ok(Self {
            vault_id,
            dek: key_from(plain)?,
        })
    }

    /// Needs the password and, on Windows, this Windows account.
    pub fn restore_with_password(
        gate: &SecurityGate,
        lease: UnlockLease,
        manifest: &VaultManifest,
        password: &[u8],
    ) -> Result<Self> {
        gate.validate_lease(lease)?;
        let vault = Self::unwrap_password(manifest, password)?;
        gate.validate_lease(lease)?;
        Ok(vault)
    }

    /// The unwrap itself, for checking a new file before it replaces the old.
    pub(crate) fn unwrap_password(manifest: &VaultManifest, password: &[u8]) -> Result<Self> {
        let vault_id = manifest.validate()?;
        let wrap = manifest
            .password_wrap
            .as_ref()
            .ok_or(SecurityError::Crypto)?;
        let protected = STANDARD
            .decode(&wrap.protected_dek_b64)
            .map_err(|_| SecurityError::InvalidConfig)?;
        let sealed = match dpapi::unprotect(&protected, &vault_id)? {
            Some(sealed) => sealed,
            None => protected,
        };
        let aad = wrap.associated(&vault_id)?;
        let key = wrap.derive(password)?;
        let plain = cipher(&key)?
            .decrypt(
                Nonce::from_slice(&fixed::<12>(&wrap.nonce_b64)?),
                Payload {
                    msg: &sealed,
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        Ok(Self {
            vault_id,
            dek: key_from(plain)?,
        })
    }

    pub(crate) fn same_key(&self, other: &Self) -> bool {
        self.vault_id == other.vault_id && self.dek == other.dek
    }

    /// Format 1, for the one-time re-wrap. Nothing else may open a vault so.
    pub(crate) fn restore_legacy_dpapi(
        gate: &SecurityGate,
        lease: UnlockLease,
        manifest: &VaultManifest,
    ) -> Result<Self> {
        gate.validate_lease(lease)?;
        let vault_id = manifest.validate()?;
        let wrapped = manifest
            .windows_dpapi_wrapped_dek_b64
            .as_deref()
            .ok_or(SecurityError::Crypto)?;
        let decoded = STANDARD
            .decode(wrapped)
            .map_err(|_| SecurityError::InvalidConfig)?;
        let clear = dpapi::unprotect(&decoded, &vault_id)?.ok_or(SecurityError::Crypto)?;
        let dek = key_from(clear)?;
        gate.validate_lease(lease)?;
        Ok(Self { vault_id, dek })
    }

    pub fn id(&self) -> [u8; 16] {
        self.vault_id
    }

    /// Domain-separated HMAC-SHA256 on high-entropy, per-vault secret material.
    pub fn derived_key(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        domain: &[u8],
    ) -> Result<Zeroizing<[u8; 32]>> {
        gate.validate_lease(lease)?;
        if domain.is_empty() || domain.len() > 128 {
            return Err(SecurityError::InvalidConfig);
        }
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(self.dek.as_ref())
            .map_err(|_| SecurityError::Crypto)?;
        mac.update(b"mind-place/key-derivation/v1");
        mac.update(&self.vault_id);
        mac.update(&(domain.len() as u32).to_be_bytes());
        mac.update(domain);
        let digest = mac.finalize().into_bytes();
        let mut derived = Zeroizing::new([0u8; 32]);
        derived.copy_from_slice(&digest);
        gate.validate_lease(lease)?;
        Ok(derived)
    }

    /// Opaque dedup name for immutable objects; never use unsalted public SHA256.
    pub fn storage_name(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
    ) -> Result<String> {
        if identity.is_empty() || identity.len() > 3500 {
            return Err(SecurityError::InvalidConfig);
        }
        let key = self.derived_key(gate, lease, b"object-filename/v1")?;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key.as_ref())
            .map_err(|_| SecurityError::Crypto)?;
        mac.update(kind.label());
        mac.update(&(identity.len() as u32).to_be_bytes());
        mac.update(identity);
        let digest = mac.finalize().into_bytes();
        gate.validate_lease(lease)?;
        Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
    }

    /// Envelopes are versioned and AEAD-bound to vault, kind and canonical identity.
    /// Nonces are randomized using the system CSPRNG for each immutable write.
    pub fn seal(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
        payload: &[u8],
    ) -> Result<Vec<u8>> {
        gate.validate_lease(lease)?;
        if payload.len() > MAX_PAYLOAD_BYTES {
            return Err(SecurityError::InvalidConfig);
        }
        let aad = associated(&self.vault_id, kind.label(), identity)?;
        let nonce = random::<12>()?;
        let encrypted = cipher(&self.dek)?
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: payload,
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        gate.validate_lease(lease)?;
        let mut data = Vec::with_capacity(ENVELOPE_PREFIX.len() + nonce.len() + encrypted.len());
        data.extend_from_slice(ENVELOPE_PREFIX);
        data.extend_from_slice(&nonce);
        data.extend_from_slice(&encrypted);
        Ok(data)
    }

    pub fn unseal(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
        envelope: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        gate.validate_lease(lease)?;
        if envelope.len() < 5 + 12 + 16
            || envelope.len() > MAX_PAYLOAD_BYTES + 5 + 12 + 16
            || &envelope[..5] != ENVELOPE_PREFIX
        {
            return Err(SecurityError::Crypto);
        }
        let aad = associated(&self.vault_id, kind.label(), identity)?;
        let plain = cipher(&self.dek)?
            .decrypt(
                Nonce::from_slice(&envelope[5..17]),
                Payload {
                    msg: &envelope[17..],
                    aad: &aad,
                },
            )
            .map_err(|_| SecurityError::Crypto)?;
        gate.validate_lease(lease)?;
        Ok(Zeroizing::new(plain))
    }
}
impl VaultManifest {
    pub fn validate(&self) -> Result<[u8; 16]> {
        match self.format_version {
            LEGACY_FORMAT_VERSION if self.password_wrap.is_none() => {}
            FORMAT_VERSION if self.windows_dpapi_wrapped_dek_b64.is_none() => {
                if let Some(wrap) = &self.password_wrap {
                    wrap.validate()?;
                }
            }
            LEGACY_FORMAT_VERSION | FORMAT_VERSION => return Err(SecurityError::InvalidConfig),
            _ => return Err(SecurityError::UnsupportedSchema),
        }
        let id = fixed::<16>(&self.vault_id_b64)?;
        fixed::<12>(&self.recovery_nonce_b64)?;
        let wrapped = STANDARD
            .decode(&self.recovery_wrapped_dek_b64)
            .map_err(|_| SecurityError::InvalidConfig)?;
        if wrapped.len() != 48 {
            return Err(SecurityError::InvalidConfig);
        }
        if let Some(dpapi) = &self.windows_dpapi_wrapped_dek_b64 {
            if dpapi.len() > 8192
                || STANDARD
                    .decode(dpapi)
                    .map_err(|_| SecurityError::InvalidConfig)?
                    .is_empty()
            {
                return Err(SecurityError::InvalidConfig);
            }
        }
        Ok(id)
    }
    /// The copy that may leave this vault (backups and restores): the recovery
    /// wrap alone, so no local key wrap travels.
    pub fn portable(&self) -> Self {
        Self {
            format_version: FORMAT_VERSION,
            vault_id_b64: self.vault_id_b64.clone(),
            recovery_nonce_b64: self.recovery_nonce_b64.clone(),
            recovery_wrapped_dek_b64: self.recovery_wrapped_dek_b64.clone(),
            windows_dpapi_wrapped_dek_b64: None,
            password_wrap: None,
        }
    }
    /// Create only, not an update/migration. Existing directories are rejected.
    /// A crash can leave an incomplete empty vault directory, never overwrite legacy bytes.
    pub fn persist_new(&self, root: &Path) -> Result<()> {
        self.validate()?;
        guarded_path(root)?;
        let parent = root.parent().ok_or(SecurityError::UnsafePath)?;
        guarded_path(parent)?;
        let json = serde_json::to_vec(self).map_err(|_| SecurityError::InvalidConfig)?;
        if json.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(SecurityError::InvalidConfig);
        }
        fs::create_dir(root)?;
        let path = root.join("vault-v1.json");
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)?;
        file.write_all(&json)?;
        file.sync_all()?;
        Ok(())
    }
    pub fn read(root: &Path) -> Result<Self> {
        guarded_path(root)?;
        let path = root.join("vault-v1.json");
        guarded_path(&path)?;
        let file = OpenOptions::new().read(true).open(&path)?;
        let mut json = Vec::new();
        file.take(MAX_MANIFEST_BYTES + 1).read_to_end(&mut json)?;
        if json.len() as u64 > MAX_MANIFEST_BYTES {
            return Err(SecurityError::InvalidConfig);
        }
        let manifest: Self =
            serde_json::from_slice(&json).map_err(|_| SecurityError::InvalidConfig)?;
        manifest.validate()?;
        Ok(manifest)
    }
}
#[cfg(windows)]
mod dpapi {
    use super::{Result, SecurityError};
    use std::{ffi::c_void, ptr};
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    #[link(name = "Crypt32")]
    extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *const c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *const c_void,
            prompt: *const c_void,
            flags: u32,
            output: *mut Blob,
        ) -> i32;
    }
    #[link(name = "Kernel32")]
    extern "system" {
        fn LocalFree(ptr: *mut c_void) -> *mut c_void;
    }
    fn process(input: &[u8], entropy: &[u8; 16], protect: bool) -> Result<Vec<u8>> {
        let src = Blob {
            len: input.len().try_into().map_err(|_| SecurityError::Crypto)?,
            data: input.as_ptr() as *mut u8,
        };
        let extra = Blob {
            len: 16,
            data: entropy.as_ptr() as *mut u8,
        };
        let mut out = Blob {
            len: 0,
            data: ptr::null_mut(),
        };
        // UI forbidden: background unlock must never cause a credential prompt.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &src,
                    ptr::null(),
                    &extra,
                    ptr::null(),
                    ptr::null(),
                    1,
                    &mut out,
                )
            } else {
                CryptUnprotectData(
                    &src,
                    ptr::null_mut(),
                    &extra,
                    ptr::null(),
                    ptr::null(),
                    1,
                    &mut out,
                )
            }
        };
        if ok == 0 {
            return Err(SecurityError::Crypto);
        }
        if out.data.is_null() || out.len == 0 {
            return Err(SecurityError::Crypto);
        }
        let result = unsafe {
            let mut data = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
            ptr::write_bytes(out.data, 0, out.len as usize);
            LocalFree(out.data.cast());
            std::mem::take(&mut data)
        };
        Ok(result)
    }
    pub fn protect(bytes: &[u8], entropy: &[u8; 16]) -> Result<Option<Vec<u8>>> {
        process(bytes, entropy, true).map(Some)
    }
    pub fn unprotect(blob: &[u8], entropy: &[u8; 16]) -> Result<Option<Vec<u8>>> {
        process(blob, entropy, false).map(Some)
    }
}
#[cfg(not(windows))]
mod dpapi {
    use super::Result;
    pub fn protect(_: &[u8], _: &[u8; 16]) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
    pub fn unprotect(_: &[u8], _: &[u8; 16]) -> Result<Option<Vec<u8>>> {
        Ok(None)
    }
}
/// A format 1 file as Mind Place wrote it before MP-SEC-13. Tests only.
#[cfg(test)]
pub(crate) fn legacy_manifest(vault: &CryptoVault, manifest: &VaultManifest) -> VaultManifest {
    let mut old = manifest.portable();
    old.format_version = LEGACY_FORMAT_VERSION;
    let wrapped = dpapi::protect(vault.dek.as_ref(), &vault.vault_id)
        .unwrap()
        .unwrap_or_else(|| vault.dek.to_vec());
    old.windows_dpapi_wrapped_dek_b64 = Some(STANDARD.encode(wrapped));
    old
}
#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (tempfile::TempDir, SecurityGate, UnlockLease) {
        let dir = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(dir.path().join("verifier.json")).unwrap();
        gate.initialize(b"fixture-only-unlock-secret").unwrap();
        let lease = gate.require_unlocked().unwrap();
        (dir, gate, lease)
    }
    #[test]
    fn recovery_roundtrip_and_authentication_boundaries() {
        let (_, gate, lease) = fixture();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let reopened =
            CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let bytes = vault
            .seal(
                &gate,
                lease,
                ContentKind::Archive,
                b"snapshot-v1",
                b"raw synthetic archive",
            )
            .unwrap();
        assert_eq!(
            &*reopened
                .unseal(&gate, lease, ContentKind::Archive, b"snapshot-v1", &bytes)
                .unwrap(),
            b"raw synthetic archive"
        );
        assert!(reopened
            .unseal(
                &gate,
                lease,
                ContentKind::DocumentObject,
                b"snapshot-v1",
                &bytes
            )
            .is_err());
        assert!(reopened
            .unseal(&gate, lease, ContentKind::Archive, b"wrong-id", &bytes)
            .is_err());
        let mut tampered = bytes.clone();
        *tampered.last_mut().unwrap() ^= 1;
        assert!(reopened
            .unseal(
                &gate,
                lease,
                ContentKind::Archive,
                b"snapshot-v1",
                &tampered
            )
            .is_err());
        let bad = RecoverySecret::from_exported_bytes([9u8; 32]);
        assert!(CryptoVault::restore_with_recovery(&gate, lease, &manifest, &bad).is_err());
        let other = CryptoVault::provision(&gate, lease).unwrap().0;
        assert!(other
            .unseal(&gate, lease, ContentKind::Archive, b"snapshot-v1", &bytes)
            .is_err());
    }
    #[test]
    fn lease_revocation_blocks_plaintext_and_new_ciphertext() {
        let (_, gate, lease) = fixture();
        let (vault, _, _) = CryptoVault::provision(&gate, lease).unwrap();
        let sealed = vault
            .seal(&gate, lease, ContentKind::Backup, b"b1", b"synthetic")
            .unwrap();
        gate.lock();
        assert!(matches!(
            vault.unseal(&gate, lease, ContentKind::Backup, b"b1", &sealed),
            Err(SecurityError::Locked)
        ));
        assert!(matches!(
            vault.seal(&gate, lease, ContentKind::Backup, b"b1", b"synthetic"),
            Err(SecurityError::Locked)
        ));
    }
    #[test]
    fn legacy_vault_paths_are_not_adopted_or_modified() {
        let (dir, gate, lease) = fixture();
        let (_, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let existing = dir.path().join("legacy");
        fs::create_dir(&existing).unwrap();
        fs::write(existing.join("archive.jsonl"), b"leave me alone").unwrap();
        assert!(manifest.persist_new(&existing).is_err());
        assert_eq!(
            fs::read(existing.join("archive.jsonl")).unwrap(),
            b"leave me alone"
        );
        let fresh = dir.path().join("new-vault");
        manifest.persist_new(&fresh).unwrap();
        assert!(manifest.persist_new(&fresh).is_err());
        assert_eq!(
            VaultManifest::read(&fresh).unwrap().vault_id_b64,
            manifest.vault_id_b64
        );
    }
    #[test]
    fn portable_recovery_code_is_versioned_and_rejects_transcription_errors() {
        let (_, gate, lease) = fixture();
        let (vault, secret, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let export = secret.export_code();
        assert!(export.starts_with("MP-RECOVERY-1-"));
        assert!(!export.contains('='));
        let recovered = RecoverySecret::from_export_code(&export).unwrap();
        let reopened =
            CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovered).unwrap();
        assert_eq!(reopened.id(), vault.id());
        assert!(RecoverySecret::from_export_code(
            &export.replace("MP-RECOVERY-1-", "MP-RECOVERY-2-")
        )
        .is_err());
        let mut typo = export.as_bytes().to_vec();
        let pos = RECOVERY_CODE_PREFIX.len() + 8;
        typo[pos] = if typo[pos] == b'A' { b'B' } else { b'A' };
        assert!(RecoverySecret::from_export_code(&String::from_utf8(typo).unwrap()).is_err());
        assert!(RecoverySecret::from_export_code(&format!("{} ", export.as_str())).is_err());
    }
    #[test]
    fn malformed_metadata_and_replay_are_rejected() {
        let (_, gate, lease) = fixture();
        let (vault, recovery, mut manifest) = CryptoVault::provision(&gate, lease).unwrap();
        manifest.format_version = 3;
        assert!(matches!(
            CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery),
            Err(SecurityError::UnsupportedSchema)
        ));
        let sealed = vault
            .seal(
                &gate,
                lease,
                ContentKind::Backup,
                b"generation-1",
                b"backup",
            )
            .unwrap();
        assert!(vault
            .unseal(&gate, lease, ContentKind::Backup, b"generation-2", &sealed)
            .is_err());
        let mut malformed = sealed.clone();
        malformed[0] = 0;
        assert!(vault
            .unseal(
                &gate,
                lease,
                ContentKind::Backup,
                b"generation-1",
                &malformed
            )
            .is_err());
    }
    #[cfg(unix)]
    #[test]
    fn ancestor_symlink_is_rejected() {
        use std::os::unix::fs::symlink;
        let (dir, gate, lease) = fixture();
        let (_, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let actual = dir.path().join("actual");
        fs::create_dir(&actual).unwrap();
        let alias = dir.path().join("alias");
        symlink(&actual, &alias).unwrap();
        assert!(matches!(
            manifest.persist_new(&alias.join("new-vault")),
            Err(SecurityError::UnsafePath)
        ));
    }

    #[test]
    fn password_wrap_opens_only_with_the_password() {
        let password = crate::test_secrets::letters(24);
        let (_, gate, lease) = fixture();
        let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        // A new vault has no local way in until a password is bound.
        assert!(manifest.password_wrap.is_none());
        assert!(manifest.windows_dpapi_wrapped_dek_b64.is_none());
        assert!(CryptoVault::restore_with_password(&gate, lease, &manifest, &password).is_err());
        let bound = vault.bind_password(&manifest, &password).unwrap();
        let opened = CryptoVault::restore_with_password(&gate, lease, &bound, &password).unwrap();
        assert_eq!(opened.dek.as_ref(), vault.dek.as_ref());
        assert!(matches!(
            CryptoVault::restore_with_password(
                &gate,
                lease,
                &bound,
                &crate::test_secrets::letters(24)
            ),
            Err(SecurityError::Crypto)
        ));
    }

    #[test]
    fn dpapi_alone_never_yields_the_vault_key() {
        let password = crate::test_secrets::letters(24);
        let (_, gate, lease) = fixture();
        let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let bound = vault.bind_password(&manifest, &password).unwrap();
        let wrap = bound.password_wrap.as_ref().unwrap();
        let protected = STANDARD.decode(&wrap.protected_dek_b64).unwrap();
        // What any program of this Windows account can get out of DPAPI.
        let inner = dpapi::unprotect(&protected, &vault.vault_id)
            .unwrap()
            .unwrap_or_else(|| protected.clone());
        assert_eq!(inner.len(), SEALED_DEK_BYTES);
        assert!(!inner.windows(32).any(|part| part == vault.dek.as_ref()));
        let json = serde_json::to_string(&bound).unwrap();
        assert!(!json.contains("windows_dpapi"));
        assert!(!json.contains(&STANDARD.encode(vault.dek.as_ref())));
    }

    #[test]
    fn changed_parameters_swapped_salt_and_downgrade_fail_closed() {
        let password = crate::test_secrets::letters(24);
        let (dir, gate, lease) = fixture();
        let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let bound = vault.bind_password(&manifest, &password).unwrap();
        let other = vault.bind_password(&manifest, &password).unwrap();
        let open = |changed: &VaultManifest| {
            CryptoVault::restore_with_password(&gate, lease, changed, &password).map(|_| ())
        };
        let with = |change: &dyn Fn(&mut PasswordWrap)| {
            let mut changed = bound.clone();
            change(changed.password_wrap.as_mut().unwrap());
            changed
        };
        // Within bounds: refused by authentication.
        assert!(open(&with(&|w| w.iterations = 4)).is_err());
        assert!(open(&with(&|w| w.memory_kib = 65_537)).is_err());
        let swapped = other.password_wrap.as_ref().unwrap().salt_b64.clone();
        assert!(open(&with(&|w| w.salt_b64 = swapped.clone())).is_err());
        // Out of bounds: refused on read, before any Argon2 work.
        for changed in [
            with(&|w| w.memory_kib = u32::MAX),
            with(&|w| w.memory_kib = 1024),
            with(&|w| w.iterations = u32::MAX),
            with(&|w| w.iterations = 2),
            with(&|w| w.parallelism = 2),
            with(&|w| w.kdf = "argon2i".into()),
            with(&|w| w.kdf_version = 16),
            with(&|w| w.salt_b64 = STANDARD.encode([0u8; 8])),
            with(&|w| w.nonce_b64 = STANDARD.encode([0u8; 8])),
            with(&|w| w.protected_dek_b64 = STANDARD.encode([0u8; 16])),
            with(&|w| w.protected_dek_b64 = "A".repeat(MAX_PROTECTED_B64 + 4)),
        ] {
            assert!(matches!(
                changed.validate(),
                Err(SecurityError::InvalidConfig)
            ));
        }
        // Claiming the old format does not make the new wrap readable.
        let mut downgraded = bound.clone();
        downgraded.format_version = LEGACY_FORMAT_VERSION;
        assert!(downgraded.validate().is_err());
        downgraded.windows_dpapi_wrapped_dek_b64 =
            Some(downgraded.password_wrap.take().unwrap().protected_dek_b64);
        assert!(CryptoVault::restore_legacy_dpapi(&gate, lease, &downgraded).is_err());
        // A truncated file is never read.
        let root = dir.path().join("vault");
        bound.persist_new(&root).unwrap();
        let path = root.join("vault-v1.json");
        let bytes = fs::read(&path).unwrap();
        for length in [0, bytes.len() / 2, bytes.len() - 1] {
            fs::write(&path, &bytes[..length]).unwrap();
            assert!(VaultManifest::read(&root).is_err());
        }
    }

    #[test]
    fn portable_copy_carries_the_recovery_wrap_and_no_local_wrap() {
        let password = crate::test_secrets::letters(24);
        let (_, gate, lease) = fixture();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let bound = vault.bind_password(&manifest, &password).unwrap();
        for source in [bound, legacy_manifest(&vault, &manifest)] {
            let json = serde_json::to_string(&source.portable()).unwrap();
            assert!(!json.contains("dpapi") && !json.contains("password_wrap"));
            // Another computer: only the recovery code opens it.
            let copy: VaultManifest = serde_json::from_str(&json).unwrap();
            let opened =
                CryptoVault::restore_with_recovery(&gate, lease, &copy, &recovery).unwrap();
            assert_eq!(opened.dek.as_ref(), vault.dek.as_ref());
        }
    }
}
