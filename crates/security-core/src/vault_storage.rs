//! Durable immutable AEAD storage for new vaults. All temporary files contain
//! ciphertext only. Existing plaintext archives are NEVER adopted or migrated.
use crate::vault::{ContentKind, CryptoVault, VaultManifest};
use crate::vault_fence::VaultWriterFence;
use crate::{Result, SecurityError, SecurityGate, UnlockLease};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use hmac::{Hmac, Mac};
use sha2::Sha256;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

const CHUNK: usize = 1024 * 1024;
const MAX_TOTAL: usize = 64 * CHUNK;
const HEADER_LEN: usize = 49;
const MAGIC: &[u8; 5] = b"MPOS\x01";
const OVERHEAD_PER_CHUNK: usize = 5 + 12 + 16 + 4;

/// Category folder of `ContentKind::ImportRaw` objects under the vault root.
pub const IMPORT_RAW_DIR: &str = "import-raw";
/// Category folder of `ContentKind::ImportEvidence` objects under the vault root.
pub const IMPORT_EVIDENCE_DIR: &str = "import-evidence";

pub struct ImmutableVaultStorage<'a> {
    root: PathBuf,
    vault: &'a CryptoVault,
}
impl<'a> ImmutableVaultStorage<'a> {
    /// Verify the standalone manifest before storing any encrypted bytes.
    pub fn new(
        root: impl AsRef<Path>,
        vault: &'a CryptoVault,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<Self> {
        gate.validate_lease(lease)?;
        let root = root.as_ref();
        safe_ancestors(root)?;
        let manifest = VaultManifest::read(root)?;
        let id = STANDARD.encode(vault.id());
        if manifest.vault_id_b64 != id {
            return Err(SecurityError::Crypto);
        }
        Ok(Self {
            root: root.to_owned(),
            vault,
        })
    }

    /// A keyed plaintext commitment prevents cross-vault equality leaks that
    /// would occur if the immutable file header contained a bare SHA-256.
    fn commitment(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        input: &[u8],
    ) -> Result<[u8; 32]> {
        let key = self
            .vault
            .derived_key(gate, lease, b"object-content-commitment/v1")?;
        let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(key.as_ref())
            .map_err(|_| SecurityError::Crypto)?;
        mac.update(input);
        let digest = mac.finalize().into_bytes();
        let mut out = [0u8; 32];
        out.copy_from_slice(&digest);
        gate.validate_lease(lease)?;
        Ok(out)
    }
    fn location(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
    ) -> Result<PathBuf> {
        let category = match kind {
            ContentKind::Archive => "archive",
            ContentKind::DocumentObject => "document-objects",
            ContentKind::Backup => "backups",
            ContentKind::ImportRaw => IMPORT_RAW_DIR,
            ContentKind::ImportEvidence => IMPORT_EVIDENCE_DIR,
            // Mutable migration journals and the import spool have their own
            // path-bound atomic protocols; never admit them to the immutable
            // object namespace.
            ContentKind::MigrationJournal | ContentKind::ImportSpool => {
                return Err(SecurityError::InvalidConfig)
            }
        };
        let name = self.vault.storage_name(gate, lease, kind, identity)?;
        Ok(self.root.join(category).join(&name[..2]).join(name))
    }

    pub fn write_immutable(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
        payload: &[u8],
    ) -> Result<PathBuf> {
        gate.validate_lease(lease)?;
        // Cooperating native/desktop writers must hold the same shared fence
        // through immutable object publication and directory sync.
        let _writer_fence = VaultWriterFence::writer(&self.root)?;
        if payload.len() > MAX_TOTAL {
            return Err(SecurityError::InvalidConfig);
        }
        let path = self.location(gate, lease, kind, identity)?;
        let parent = path.parent().ok_or(SecurityError::UnsafePath)?;
        safe_ancestors(parent)?;
        // Existence first: an object that is already published (for example
        // adopted after a crash, or deduplicated import evidence) is read and
        // compared before any temporary file is created or encrypted. A
        // difference is never repaired or replaced.
        match fs::symlink_metadata(&path) {
            Ok(_) => return self.adopt_identical(gate, lease, kind, identity, payload, path),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(SecurityError::Io(error)),
        }
        // Never use a name derived from untrusted input to escape the vault.
        fs::create_dir_all(parent)?;
        safe_ancestors(parent)?;
        #[cfg(test)]
        tests::TEMP_FILES_CREATED.with(|count| count.set(count.get() + 1));
        let mut file = tempfile::NamedTempFile::new_in(parent)?;
        let chunks = (payload.len().saturating_add(CHUNK - 1) / CHUNK).max(1);
        let mut header = [0u8; HEADER_LEN];
        header[0..5].copy_from_slice(MAGIC);
        header[5..13].copy_from_slice(&(payload.len() as u64).to_be_bytes());
        header[13..17].copy_from_slice(&(chunks as u32).to_be_bytes());
        header[17..49].copy_from_slice(&self.commitment(gate, lease, payload)?);
        file.write_all(&header)?;
        for i in 0..chunks {
            gate.validate_lease(lease)?;
            let offset = i * CHUNK;
            let end = payload.len().min(offset + CHUNK);
            let mut aad_id = Vec::with_capacity(identity.len() + HEADER_LEN + 16);
            aad_id.extend_from_slice(b"chunk/");
            aad_id.extend_from_slice(identity);
            aad_id.extend_from_slice(&header);
            aad_id.extend_from_slice(&(i as u32).to_be_bytes());
            let encrypted = self
                .vault
                .seal(gate, lease, kind, &aad_id, &payload[offset..end])?;
            file.write_all(&(encrypted.len() as u32).to_be_bytes())?;
            file.write_all(&encrypted)?;
        }
        file.as_file().sync_all()?;
        gate.validate_lease(lease)?;
        // Never replace an immutable evidence object, even after a crash or a
        // concurrent writer that published between the check above and here.
        if path.exists() {
            drop(file);
            return self.adopt_identical(gate, lease, kind, identity, payload, path);
        }
        file.persist_noclobber(&path).map_err(|e| e.error)?;
        sync_parent(parent)?;
        gate.validate_lease(lease)?;
        Ok(path)
    }

    /// Whether the object of `identity` is present as a regular file (no
    /// decryption). Used to check that a finished import still has its objects.
    pub fn contains(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
    ) -> Result<bool> {
        gate.validate_lease(lease)?;
        let path = self.location(gate, lease, kind, identity)?;
        safe_ancestors(&path)?;
        match fs::symlink_metadata(&path) {
            Ok(metadata) => Ok(metadata.is_file()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(error) => Err(SecurityError::Io(error)),
        }
    }

    /// Removes stale temporary files (`.tmp` + 6 characters, regular files
    /// only) that a killed writer left in the shard folders of `kinds`, and in
    /// every import spool folder. Takes the EXCLUSIVE writer fence, so no live
    /// writer owns a temporary file while the sweep runs (import preflight,
    /// design §5.1). Links and reparse points are refused, never followed.
    pub fn sweep_stale_temporaries(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kinds: &[ContentKind],
    ) -> Result<usize> {
        gate.validate_lease(lease)?;
        let _exclusive = VaultWriterFence::snapshot(&self.root)?;
        let mut folders = Vec::new();
        for kind in kinds {
            let category = match kind {
                ContentKind::Archive => "archive",
                ContentKind::DocumentObject => "document-objects",
                ContentKind::Backup => "backups",
                ContentKind::ImportRaw => IMPORT_RAW_DIR,
                ContentKind::ImportEvidence => IMPORT_EVIDENCE_DIR,
                ContentKind::MigrationJournal | ContentKind::ImportSpool => {
                    return Err(SecurityError::InvalidConfig)
                }
            };
            folders.extend(child_dirs(&self.root.join(category))?);
        }
        folders.extend(child_dirs(
            &self.root.join(crate::vault_spool::IMPORT_SPOOL_DIR),
        )?);
        let mut removed = 0;
        for folder in folders {
            gate.validate_lease(lease)?;
            for entry in fs::read_dir(&folder)? {
                let path = entry?.path();
                let metadata = fs::symlink_metadata(&path)?;
                let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
                let temporary = name.len() == 10
                    && name.starts_with(".tmp")
                    && name[4..].bytes().all(|b| b.is_ascii_alphanumeric());
                if temporary && metadata.is_file() {
                    super::validate_path(&path)?;
                    fs::remove_file(&path)?;
                    removed += 1;
                }
            }
        }
        Ok(removed)
    }

    /// An existing immutable object is accepted only when it authenticates
    /// and its plaintext equals `payload` exactly; otherwise `Crypto`.
    fn adopt_identical(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
        payload: &[u8],
        path: PathBuf,
    ) -> Result<PathBuf> {
        let previous = self.read(gate, lease, kind, identity)?;
        if previous.as_slice() == payload {
            gate.validate_lease(lease)?;
            return Ok(path);
        }
        Err(SecurityError::Crypto)
    }

    pub fn read(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        kind: ContentKind,
        identity: &[u8],
    ) -> Result<Zeroizing<Vec<u8>>> {
        gate.validate_lease(lease)?;
        let path = self.location(gate, lease, kind, identity)?;
        safe_ancestors(&path)?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file()
            || metadata.len() > (MAX_TOTAL + 64 * OVERHEAD_PER_CHUNK + HEADER_LEN) as u64
        {
            return Err(SecurityError::Crypto);
        }
        let mut file = File::open(&path)?;
        let mut header = [0u8; HEADER_LEN];
        file.read_exact(&mut header)?;
        if &header[0..5] != MAGIC {
            return Err(SecurityError::Crypto);
        }
        let total = u64::from_be_bytes(
            header[5..13]
                .try_into()
                .map_err(|_| SecurityError::Crypto)?,
        ) as usize;
        let chunks = u32::from_be_bytes(
            header[13..17]
                .try_into()
                .map_err(|_| SecurityError::Crypto)?,
        ) as usize;
        let expected_chunks = (total.saturating_add(CHUNK - 1) / CHUNK).max(1);
        if total > MAX_TOTAL || chunks != expected_chunks {
            return Err(SecurityError::Crypto);
        }
        let mut assembled = Zeroizing::new(Vec::with_capacity(total));
        for i in 0..chunks {
            gate.validate_lease(lease)?;
            let mut len = [0u8; 4];
            file.read_exact(&mut len)?;
            let encrypted_len = u32::from_be_bytes(len) as usize;
            if !(33..=CHUNK + OVERHEAD_PER_CHUNK).contains(&encrypted_len) {
                return Err(SecurityError::Crypto);
            }
            let mut encrypted = vec![0u8; encrypted_len];
            file.read_exact(&mut encrypted)?;
            let mut aad_id = Vec::with_capacity(identity.len() + HEADER_LEN + 16);
            aad_id.extend_from_slice(b"chunk/");
            aad_id.extend_from_slice(identity);
            aad_id.extend_from_slice(&header);
            aad_id.extend_from_slice(&(i as u32).to_be_bytes());
            let plaintext = self.vault.unseal(gate, lease, kind, &aad_id, &encrypted)?;
            let expected_len = (total - assembled.len()).min(CHUNK);
            if plaintext.len() != expected_len {
                return Err(SecurityError::Crypto);
            }
            assembled.extend_from_slice(&plaintext);
            encrypted.zeroize();
        }
        let mut trailing = [0u8; 1];
        if file.read(&mut trailing)? != 0
            || assembled.len() != total
            || self
                .commitment(gate, lease, assembled.as_slice())?
                .as_slice()
                != &header[17..49]
        {
            return Err(SecurityError::Crypto);
        }
        gate.validate_lease(lease)?;
        Ok(assembled)
    }
}
/// Real child directories of `parent` (missing parent: none). A link or
/// reparse point anywhere is refused.
fn child_dirs(parent: &Path) -> Result<Vec<PathBuf>> {
    safe_ancestors(parent)?;
    let entries = match fs::read_dir(parent) {
        Ok(entries) => entries,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(SecurityError::Io(error)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let path = entry?.path();
        super::validate_path(&path)?;
        if fs::symlink_metadata(&path)?.is_dir() {
            out.push(path);
        }
    }
    Ok(out)
}

pub(crate) fn safe_ancestors(path: &Path) -> Result<()> {
    for component in path.ancestors() {
        if !component.as_os_str().is_empty() {
            super::validate_path(component)?;
        }
    }
    Ok(())
}
pub(crate) fn sync_parent(parent: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(parent)?.sync_all()?;
    #[cfg(not(unix))]
    let _ = parent;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::Digest;

    thread_local! {
        /// Temporary object files created by `write_immutable` on this thread.
        pub(super) static TEMP_FILES_CREATED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn temp_files_created() -> usize {
        TEMP_FILES_CREATED.with(|count| count.get())
    }

    #[test]
    fn existence_first_adopts_identical_objects_without_a_temporary_file() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let store = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        for (kind, folder) in [
            (ContentKind::ImportRaw, IMPORT_RAW_DIR),
            (ContentKind::ImportEvidence, IMPORT_EVIDENCE_DIR),
        ] {
            let before = temp_files_created();
            let path = store
                .write_immutable(&gate, lease, kind, b"synthetic-id", b"synthetic payload")
                .unwrap();
            assert_eq!(temp_files_created(), before + 1);
            assert!(path.starts_with(root.join(folder)));
            let ciphertext = fs::read(&path).unwrap();

            // Identical payload: adopted, no temporary file is even created.
            let again = store
                .write_immutable(&gate, lease, kind, b"synthetic-id", b"synthetic payload")
                .unwrap();
            assert_eq!(again, path);
            assert_eq!(temp_files_created(), before + 1);

            // Different payload: refused before any temporary file, never replaced.
            assert!(matches!(
                store.write_immutable(&gate, lease, kind, b"synthetic-id", b"other payload"),
                Err(SecurityError::Crypto)
            ));
            assert_eq!(temp_files_created(), before + 1);
            assert_eq!(fs::read(&path).unwrap(), ciphertext);
            let parent = path.parent().unwrap();
            assert_eq!(
                fs::read_dir(parent).unwrap().count(),
                1,
                "no temporary file left"
            );

            // A corrupt existing object is refused, not repaired.
            let mut corrupt = ciphertext.clone();
            *corrupt.last_mut().unwrap() ^= 1;
            fs::write(&path, &corrupt).unwrap();
            assert!(store
                .write_immutable(&gate, lease, kind, b"synthetic-id", b"synthetic payload")
                .is_err());
            assert_eq!(temp_files_created(), before + 1);
            assert_eq!(fs::read(&path).unwrap(), corrupt);
        }
    }

    #[test]
    fn import_kinds_are_separated_from_each_other_and_from_archive() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let store = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        let raw = store
            .write_immutable(&gate, lease, ContentKind::ImportRaw, b"id", b"raw bytes")
            .unwrap();
        let evidence = store
            .write_immutable(&gate, lease, ContentKind::ImportEvidence, b"id", b"facts")
            .unwrap();
        assert_ne!(raw.file_name(), evidence.file_name());
        assert_eq!(
            store
                .read(&gate, lease, ContentKind::ImportRaw, b"id")
                .unwrap()
                .as_slice(),
            b"raw bytes"
        );
        // A raw object moved into the evidence name fails authentication.
        fs::copy(&raw, &evidence).unwrap();
        assert!(store
            .read(&gate, lease, ContentKind::ImportEvidence, b"id")
            .is_err());
        assert!(store
            .read(&gate, lease, ContentKind::Archive, b"id")
            .is_err());
        // 64 MiB cap, like the parsers' record limit.
        assert!(matches!(
            store.write_immutable(
                &gate,
                lease,
                ContentKind::ImportRaw,
                b"too-big",
                &vec![0u8; MAX_TOTAL + 1]
            ),
            Err(SecurityError::InvalidConfig)
        ));
    }

    fn fixture() -> (tempfile::TempDir, SecurityGate, UnlockLease, CryptoVault) {
        let dir = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security
            .initialize(b"synthetic fixture unlock secret")
            .unwrap();
        let lease = security.require_unlocked().unwrap();
        let (vault, _, manifest) = CryptoVault::provision(&security, lease).unwrap();
        manifest.persist_new(&dir.path().join("vault")).unwrap();
        (dir, security, lease, vault)
    }
    #[test]
    fn encrypted_archive_and_document_readback_no_plaintext() {
        let (dir, gate, lease, vault) = fixture();
        let store =
            ImmutableVaultStorage::new(dir.path().join("vault"), &vault, &gate, lease).unwrap();
        let content = vec![0x54; 2 * CHUNK + 17];
        let p = store
            .write_immutable(
                &gate,
                lease,
                ContentKind::DocumentObject,
                b"source-1",
                &content,
            )
            .unwrap();
        let bytes = fs::read(&p).unwrap();
        // Public SHA256 of plaintext must never be exposed in ciphertext headers.
        assert_ne!(&bytes[17..49], sha2::Sha256::digest(&content).as_slice());
        assert!(!bytes
            .windows(24)
            .any(|part| part.iter().all(|b| *b == 0x54)));
        let restored = store
            .read(&gate, lease, ContentKind::DocumentObject, b"source-1")
            .unwrap();
        assert_eq!(restored.as_slice(), &content);
        assert_eq!(
            store
                .write_immutable(
                    &gate,
                    lease,
                    ContentKind::DocumentObject,
                    b"source-1",
                    &content
                )
                .unwrap(),
            p
        );
        assert!(store
            .read(&gate, lease, ContentKind::Archive, b"source-1")
            .is_err());
    }
    #[test]
    fn corruption_and_stale_lease_fail_closed() {
        let (dir, gate, lease, vault) = fixture();
        let store =
            ImmutableVaultStorage::new(dir.path().join("vault"), &vault, &gate, lease).unwrap();
        let p = store
            .write_immutable(
                &gate,
                lease,
                ContentKind::Archive,
                b"version-3",
                b"synthetic text",
            )
            .unwrap();
        let mut corrupted = fs::read(&p).unwrap();
        *corrupted.last_mut().unwrap() ^= 0x55;
        fs::write(&p, corrupted).unwrap();
        assert!(store
            .read(&gate, lease, ContentKind::Archive, b"version-3")
            .is_err());
        gate.lock();
        assert!(matches!(
            store.read(&gate, lease, ContentKind::Archive, b"version-3"),
            Err(SecurityError::Locked)
        ));
    }
    #[test]
    fn cross_vault_and_different_source_are_rejected() {
        let (dir, gate, lease, vault) = fixture();
        let store =
            ImmutableVaultStorage::new(dir.path().join("vault"), &vault, &gate, lease).unwrap();
        store
            .write_immutable(&gate, lease, ContentKind::Archive, b"source-A", b"A")
            .unwrap();
        assert!(store
            .read(&gate, lease, ContentKind::Archive, b"source-B")
            .is_err());
        let (another, _, _) = CryptoVault::provision(&gate, lease).unwrap();
        assert!(
            ImmutableVaultStorage::new(dir.path().join("vault"), &another, &gate, lease).is_err()
        );
    }
}
