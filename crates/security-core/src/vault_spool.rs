//! Ciphertext-only, mutable import staging spool for the encrypted vault
//! (MP-R1-WP01 phase 2, design §4.2).
//!
//! - Folder: `<vault root>/import-spool/<storage_name(ImportSpool, job_key)>/`.
//!   The folder name is keyed, never the bare (unkeyed) job key, so someone
//!   holding the same export cannot recognise a paused job.
//! - Files: `<seq:016x>.item` / `<seq:016x>.raw`, written with temp + rename.
//!   Names are derived from integers only. Temporary files hold ciphertext only.
//! - Framing: a mutable variant of the MPOS chunked framing with 1 MiB chunks
//!   and no 32 MiB cap. Header: magic, total length (u64 BE), chunk count
//!   (u32 BE). Each chunk is an AEAD envelope under the vault DEK with kind
//!   label `import-spool/v1` and the per-chunk identity
//!   `job_key (32 B) ‖ seq (u64 BE) ‖ role (1 B) ‖ stage_nonce (16 B) ‖
//!   header (total length, chunk count) ‖ chunk index (u32 BE)`; the label is
//!   bound by the vault's framed associated data, exactly as the immutable
//!   storage binds its kind label. Reordering, truncating, extending, swapping
//!   files between seq/role/job/staging runs, or editing the header therefore
//!   fails authentication.
//! - Reading is chunk by chunk; a whole-file plaintext SHA-256 and length are
//!   returned so the job can check them against its catalog row.
use crate::vault::{ContentKind, CryptoVault, VaultManifest};
use crate::vault_fence::VaultWriterFence;
use crate::vault_storage::{safe_ancestors, sync_parent};
use crate::{Result, SecurityError, SecurityGate, UnlockLease};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};
use zeroize::{Zeroize, Zeroizing};

/// Folder under the vault root that holds every job's spool folder.
pub const IMPORT_SPOOL_DIR: &str = "import-spool";
/// Plaintext bytes per chunk.
pub const SPOOL_CHUNK: usize = 1024 * 1024;
const MAGIC: &[u8; 5] = b"MPSP\x01";
const HEADER_LEN: usize = 5 + 8 + 4;
/// MPVE envelope prefix + nonce + tag.
const ENVELOPE_OVERHEAD: usize = 5 + 12 + 16;
const AAD_LEN: usize = 32 + 8 + 1 + 16 + HEADER_LEN + 4;

/// Which staged file of an item this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpoolRole {
    /// The staged item (envelope, disposition, validated projection).
    Item,
    /// The staged raw payload.
    Raw,
}

impl SpoolRole {
    fn byte(self) -> u8 {
        match self {
            Self::Item => 1,
            Self::Raw => 2,
        }
    }
    fn extension(self) -> &'static str {
        match self {
            Self::Item => "item",
            Self::Raw => "raw",
        }
    }
}

/// Plaintext SHA-256 and length of one spool file, for the catalog check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpoolDigest {
    pub sha256: [u8; 32],
    pub bytes: u64,
}

/// One job's spool folder. Construction verifies the vault manifest, like
/// `ImmutableVaultStorage::new`; it creates nothing on disk.
pub struct ImportSpool<'a> {
    root: PathBuf,
    dir: PathBuf,
    vault: &'a CryptoVault,
    job_key: [u8; 32],
}

impl<'a> ImportSpool<'a> {
    pub fn open(
        root: impl AsRef<Path>,
        vault: &'a CryptoVault,
        gate: &SecurityGate,
        lease: UnlockLease,
        job_key: [u8; 32],
    ) -> Result<Self> {
        gate.validate_lease(lease)?;
        let root = root.as_ref();
        safe_ancestors(root)?;
        let manifest = VaultManifest::read(root)?;
        if manifest.vault_id_b64 != STANDARD.encode(vault.id()) {
            return Err(SecurityError::Crypto);
        }
        let name = vault.storage_name(gate, lease, ContentKind::ImportSpool, &job_key)?;
        let dir = root.join(IMPORT_SPOOL_DIR).join(name);
        safe_ancestors(&dir)?;
        Ok(Self {
            root: root.to_owned(),
            dir,
            vault,
            job_key,
        })
    }

    /// A fresh random nonce for one staging run (stored in `import_jobs`).
    pub fn new_stage_nonce() -> Result<[u8; 16]> {
        let mut nonce = [0u8; 16];
        getrandom::fill(&mut nonce).map_err(|_| SecurityError::Crypto)?;
        Ok(nonce)
    }

    /// The keyed spool folder of this job.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn file_path(&self, seq: u64, role: SpoolRole) -> PathBuf {
        self.dir.join(format!("{seq:016x}.{}", role.extension()))
    }

    fn aad(
        &self,
        seq: u64,
        role: SpoolRole,
        stage_nonce: &[u8; 16],
        header: &[u8; HEADER_LEN],
        index: u32,
    ) -> [u8; AAD_LEN] {
        let mut aad = [0u8; AAD_LEN];
        let mut at = 0;
        for part in [
            self.job_key.as_slice(),
            &seq.to_be_bytes(),
            &[role.byte()],
            stage_nonce.as_slice(),
            header.as_slice(),
            &index.to_be_bytes(),
        ] {
            aad[at..at + part.len()].copy_from_slice(part);
            at += part.len();
        }
        debug_assert_eq!(at, AAD_LEN);
        aad
    }

    /// Write (or replace) one spool file with temp + rename. Only ciphertext
    /// ever reaches the disk. Returns the plaintext digest for the catalog.
    pub fn write(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        seq: u64,
        role: SpoolRole,
        stage_nonce: &[u8; 16],
        payload: &[u8],
    ) -> Result<SpoolDigest> {
        gate.validate_lease(lease)?;
        let _writer_fence = VaultWriterFence::writer(&self.root)?;
        let total = payload.len() as u64;
        let chunks = expected_chunks(total)?;
        let header = header_for(total, chunks);
        let spool_root = self.root.join(IMPORT_SPOOL_DIR);
        safe_ancestors(&spool_root)?;
        fs::create_dir_all(&self.dir)?;
        safe_ancestors(&self.dir)?;
        let mut file = tempfile::NamedTempFile::new_in(&self.dir)?;
        file.write_all(&header)?;
        let mut hasher = Sha256::new();
        for index in 0..chunks {
            gate.validate_lease(lease)?;
            let start = index as usize * SPOOL_CHUNK;
            let end = payload.len().min(start + SPOOL_CHUNK);
            let plain = &payload[start..end];
            hasher.update(plain);
            let aad = self.aad(seq, role, stage_nonce, &header, index);
            let sealed = self
                .vault
                .seal(gate, lease, ContentKind::ImportSpool, &aad, plain)?;
            file.write_all(&(sealed.len() as u32).to_be_bytes())?;
            file.write_all(&sealed)?;
        }
        file.as_file().sync_all()?;
        gate.validate_lease(lease)?;
        let path = self.file_path(seq, role);
        safe_ancestors(&path)?;
        file.persist(&path).map_err(|e| e.error)?;
        sync_parent(&self.dir)?;
        gate.validate_lease(lease)?;
        Ok(SpoolDigest {
            sha256: hasher.finalize().into(),
            bytes: total,
        })
    }

    /// Open one spool file for chunk-by-chunk reading. A header that claims
    /// more than `max_total` plaintext bytes is refused before any decryption.
    pub fn reader(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        seq: u64,
        role: SpoolRole,
        stage_nonce: &[u8; 16],
        max_total: u64,
    ) -> Result<SpoolReader<'_, 'a>> {
        gate.validate_lease(lease)?;
        let path = self.file_path(seq, role);
        safe_ancestors(&path)?;
        let metadata = fs::symlink_metadata(&path)?;
        if !metadata.is_file() {
            return Err(SecurityError::Crypto);
        }
        let mut file = File::open(&path)?;
        let mut header = [0u8; HEADER_LEN];
        file.read_exact(&mut header).map_err(corrupt)?;
        if &header[0..5] != MAGIC {
            return Err(SecurityError::Crypto);
        }
        let total = u64::from_be_bytes(
            header[5..13]
                .try_into()
                .map_err(|_| SecurityError::Crypto)?,
        );
        let chunks = u32::from_be_bytes(
            header[13..17]
                .try_into()
                .map_err(|_| SecurityError::Crypto)?,
        );
        if total > max_total || expected_chunks(total)? != chunks {
            return Err(SecurityError::Crypto);
        }
        // The framing is fully determined by the plaintext length, so a
        // truncated or extended file is refused before any decryption.
        let expected_file_len =
            HEADER_LEN as u64 + u64::from(chunks) * (4 + ENVELOPE_OVERHEAD as u64) + total;
        if metadata.len() != expected_file_len || file.metadata()?.len() != expected_file_len {
            return Err(SecurityError::Crypto);
        }
        Ok(SpoolReader {
            spool: self,
            file,
            seq,
            role,
            stage_nonce: *stage_nonce,
            header,
            total,
            chunks,
            next: 0,
            consumed: 0,
            hasher: Sha256::new(),
        })
    }

    /// Read a whole spool file and require the catalog's digest.
    pub fn read_verified(
        &self,
        gate: &SecurityGate,
        lease: UnlockLease,
        seq: u64,
        role: SpoolRole,
        stage_nonce: &[u8; 16],
        expected: &SpoolDigest,
    ) -> Result<Zeroizing<Vec<u8>>> {
        let mut reader = self.reader(gate, lease, seq, role, stage_nonce, expected.bytes)?;
        if reader.total_len() != expected.bytes {
            return Err(SecurityError::Crypto);
        }
        let capacity = usize::try_from(expected.bytes).map_err(|_| SecurityError::Crypto)?;
        let mut assembled = Zeroizing::new(Vec::with_capacity(capacity));
        while let Some(chunk) = reader.next_chunk(gate, lease)? {
            assembled.extend_from_slice(&chunk);
        }
        if reader.finish()? != *expected {
            return Err(SecurityError::Crypto);
        }
        Ok(assembled)
    }

    /// Delete this job's whole spool folder. Missing is not an error. The
    /// folder (and its ancestors) must not be a link or reparse point.
    pub fn delete(&self, gate: &SecurityGate, lease: UnlockLease) -> Result<()> {
        gate.validate_lease(lease)?;
        let _writer_fence = VaultWriterFence::writer(&self.root)?;
        safe_ancestors(&self.dir)?;
        match fs::symlink_metadata(&self.dir) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(_) => return Err(SecurityError::UnsafePath),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(SecurityError::Io(error)),
        }
        fs::remove_dir_all(&self.dir)?;
        sync_parent(&self.root.join(IMPORT_SPOOL_DIR))?;
        Ok(())
    }
}

/// Deletes every job's spool folder under `root` (after a source forget,
/// design §7). Returns how many folders were removed. Missing is not an error;
/// a link or reparse point is refused, never followed.
pub fn delete_all_spools(root: &Path, gate: &SecurityGate, lease: UnlockLease) -> Result<usize> {
    gate.validate_lease(lease)?;
    let _writer_fence = VaultWriterFence::writer(root)?;
    let spools = root.join(IMPORT_SPOOL_DIR);
    safe_ancestors(&spools)?;
    let entries = match fs::read_dir(&spools) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(0),
        Err(error) => return Err(SecurityError::Io(error)),
    };
    let mut removed = 0;
    for entry in entries {
        gate.validate_lease(lease)?;
        let path = entry?.path();
        safe_ancestors(&path)?;
        if fs::symlink_metadata(&path)?.is_dir() {
            fs::remove_dir_all(&path)?;
            removed += 1;
        } else {
            return Err(SecurityError::UnsafePath);
        }
    }
    sync_parent(&spools)?;
    Ok(removed)
}

/// Streaming reader over one spool file. Each call to `next_chunk`
/// authenticates and returns at most one 1 MiB plaintext chunk.
pub struct SpoolReader<'s, 'a> {
    spool: &'s ImportSpool<'a>,
    file: File,
    seq: u64,
    role: SpoolRole,
    stage_nonce: [u8; 16],
    header: [u8; HEADER_LEN],
    total: u64,
    chunks: u32,
    next: u32,
    consumed: u64,
    hasher: Sha256,
}

impl SpoolReader<'_, '_> {
    /// Plaintext length declared by the authenticated header.
    pub fn total_len(&self) -> u64 {
        self.total
    }

    pub fn next_chunk(
        &mut self,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<Option<Zeroizing<Vec<u8>>>> {
        gate.validate_lease(lease)?;
        if self.next == self.chunks {
            return Ok(None);
        }
        let expected_plain = (self.total - self.consumed).min(SPOOL_CHUNK as u64) as usize;
        let mut len = [0u8; 4];
        self.file.read_exact(&mut len).map_err(corrupt)?;
        if u32::from_be_bytes(len) as usize != expected_plain + ENVELOPE_OVERHEAD {
            return Err(SecurityError::Crypto);
        }
        let mut sealed = vec![0u8; expected_plain + ENVELOPE_OVERHEAD];
        self.file.read_exact(&mut sealed).map_err(corrupt)?;
        let aad = self.spool.aad(
            self.seq,
            self.role,
            &self.stage_nonce,
            &self.header,
            self.next,
        );
        let plain = self
            .spool
            .vault
            .unseal(gate, lease, ContentKind::ImportSpool, &aad, &sealed);
        sealed.zeroize();
        let plain = plain?;
        if plain.len() != expected_plain {
            return Err(SecurityError::Crypto);
        }
        self.hasher.update(plain.as_slice());
        self.consumed += expected_plain as u64;
        self.next += 1;
        Ok(Some(plain))
    }

    /// Require that every chunk was consumed and nothing trails the last one.
    pub fn finish(mut self) -> Result<SpoolDigest> {
        let mut trailing = [0u8; 1];
        if self.next != self.chunks
            || self.consumed != self.total
            || self.file.read(&mut trailing)? != 0
        {
            return Err(SecurityError::Crypto);
        }
        Ok(SpoolDigest {
            sha256: self.hasher.finalize().into(),
            bytes: self.total,
        })
    }
}

fn expected_chunks(total: u64) -> Result<u32> {
    let chunks = total.div_ceil(SPOOL_CHUNK as u64).max(1);
    u32::try_from(chunks).map_err(|_| SecurityError::InvalidConfig)
}

fn header_for(total: u64, chunks: u32) -> [u8; HEADER_LEN] {
    let mut header = [0u8; HEADER_LEN];
    header[0..5].copy_from_slice(MAGIC);
    header[5..13].copy_from_slice(&total.to_be_bytes());
    header[13..17].copy_from_slice(&chunks.to_be_bytes());
    header
}

/// A short read inside an authenticated frame is corruption, not an I/O fault.
fn corrupt(error: std::io::Error) -> SecurityError {
    if error.kind() == ErrorKind::UnexpectedEof {
        SecurityError::Crypto
    } else {
        SecurityError::Io(error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIB: usize = 1024 * 1024;
    const JOB: [u8; 32] = [0x11; 32];

    fn fixture() -> (tempfile::TempDir, SecurityGate, UnlockLease, CryptoVault) {
        let dir = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic spool fixture secret").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, _, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        manifest.persist_new(&dir.path().join("vault")).unwrap();
        (dir, gate, lease, vault)
    }

    /// Deterministic, non-repeating synthetic bytes (no runs that ciphertext
    /// could be confused with).
    fn synthetic(len: usize) -> Vec<u8> {
        let mut out = Vec::with_capacity(len);
        let mut block = Sha256::digest(b"synthetic spool payload");
        while out.len() < len {
            out.extend_from_slice(&block);
            block = Sha256::digest(block);
        }
        out.truncate(len);
        out
    }

    fn all_files(root: &Path) -> Vec<PathBuf> {
        let mut out = Vec::new();
        let mut pending = vec![root.to_owned()];
        while let Some(dir) = pending.pop() {
            for entry in fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    pending.push(path);
                } else {
                    out.push(path);
                }
            }
        }
        out
    }

    #[test]
    fn round_trip_at_chunk_boundaries_and_large_sizes() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let spool = ImportSpool::open(&root, &vault, &gate, lease, JOB).unwrap();
        let nonce = ImportSpool::new_stage_nonce().unwrap();
        for (seq, size) in [0, 1, MIB, MIB + 1, 40 * MIB].into_iter().enumerate() {
            let payload = synthetic(size);
            // Debug-build AEAD is slow; the 40 MiB case runs for one role.
            let roles: &[SpoolRole] = if size > 2 * MIB {
                &[SpoolRole::Raw]
            } else {
                &[SpoolRole::Item, SpoolRole::Raw]
            };
            for &role in roles {
                let digest = spool
                    .write(&gate, lease, seq as u64, role, &nonce, &payload)
                    .unwrap();
                assert_eq!(digest.bytes, size as u64);
                assert_eq!(digest.sha256, <[u8; 32]>::from(Sha256::digest(&payload)));
                let back = spool
                    .read_verified(&gate, lease, seq as u64, role, &nonce, &digest)
                    .unwrap();
                assert!(back.as_slice() == payload.as_slice(), "size {size}");
                // Streaming read: at most one chunk at a time.
                let mut reader = spool
                    .reader(&gate, lease, seq as u64, role, &nonce, u64::MAX)
                    .unwrap();
                assert_eq!(reader.total_len(), size as u64);
                let mut chunks = 0;
                while let Some(chunk) = reader.next_chunk(&gate, lease).unwrap() {
                    assert!(chunk.len() <= SPOOL_CHUNK);
                    chunks += 1;
                }
                assert_eq!(chunks, size.div_ceil(SPOOL_CHUNK).max(1));
                assert_eq!(reader.finish().unwrap(), digest);
            }
        }
        // The folder name is keyed, not the bare job key.
        let name = spool
            .dir()
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .to_owned();
        assert_eq!(name.len(), 64);
        assert_ne!(name, "11".repeat(32));
        assert_ne!(name, format!("{:x}", Sha256::digest(JOB)));
        assert!(spool.dir().starts_with(root.join(IMPORT_SPOOL_DIR)));
    }

    #[test]
    fn no_plaintext_or_temporary_files_remain() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let spool = ImportSpool::open(&root, &vault, &gate, lease, JOB).unwrap();
        let nonce = ImportSpool::new_stage_nonce().unwrap();
        let marker = b"SYNTHETIC-PLAINTEXT-MARKER-0123456789";
        let mut payload = Vec::new();
        while payload.len() < 3 * MIB {
            payload.extend_from_slice(marker);
        }
        spool
            .write(&gate, lease, 7, SpoolRole::Raw, &nonce, &payload)
            .unwrap();
        // Replacing a file (restage) goes through temp + rename as well.
        spool
            .write(&gate, lease, 7, SpoolRole::Raw, &nonce, &payload)
            .unwrap();
        let files = all_files(&root.join(IMPORT_SPOOL_DIR));
        assert_eq!(files.len(), 1, "only the published spool file remains");
        assert_eq!(
            files[0].file_name().unwrap().to_str().unwrap(),
            "0000000000000007.raw"
        );
        for file in all_files(dir.path()) {
            let bytes = fs::read(&file).unwrap();
            assert!(
                !bytes.windows(marker.len()).any(|w| w == marker),
                "plaintext found in {}",
                file.display()
            );
        }
    }

    #[test]
    fn tampering_and_swaps_fail_closed() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let spool = ImportSpool::open(&root, &vault, &gate, lease, JOB).unwrap();
        let nonce = ImportSpool::new_stage_nonce().unwrap();
        let payload = synthetic(2 * MIB + 5);
        let d1 = spool
            .write(&gate, lease, 1, SpoolRole::Item, &nonce, &payload)
            .unwrap();
        let d2 = spool
            .write(&gate, lease, 2, SpoolRole::Item, &nonce, &payload)
            .unwrap();
        let draw = spool
            .write(&gate, lease, 1, SpoolRole::Raw, &nonce, &payload)
            .unwrap();
        assert_eq!(d1, d2);
        assert_eq!(d1, draw);
        let p1 = spool.dir().join("0000000000000001.item");
        let p2 = spool.dir().join("0000000000000002.item");
        let praw = spool.dir().join("0000000000000001.raw");
        let original = fs::read(&p1).unwrap();
        let read1 = |spool: &ImportSpool<'_>| {
            spool.read_verified(&gate, lease, 1, SpoolRole::Item, &nonce, &d1)
        };
        assert!(read1(&spool).is_ok());

        // A flipped byte in a chunk (first, middle and last chunk).
        for offset in [HEADER_LEN + 40, HEADER_LEN + MIB + 100, original.len() - 1] {
            let mut bad = original.clone();
            bad[offset] ^= 0x01;
            fs::write(&p1, &bad).unwrap();
            assert!(matches!(read1(&spool), Err(SecurityError::Crypto)));
        }
        // Header: magic, total length, chunk count.
        for offset in [0, 12, 16] {
            let mut bad = original.clone();
            bad[offset] ^= 0x01;
            fs::write(&p1, &bad).unwrap();
            assert!(read1(&spool).is_err());
        }
        // A header rewritten consistently (fewer bytes, matching chunk count
        // and a truncated file) still fails: the header is bound into the AAD.
        {
            let total = MIB as u64 + 1;
            let header = header_for(total, 2);
            let mut bad = header.to_vec();
            let first_frame = 4 + MIB + ENVELOPE_OVERHEAD;
            bad.extend_from_slice(&original[HEADER_LEN..HEADER_LEN + first_frame]);
            bad.extend_from_slice(&(1 + ENVELOPE_OVERHEAD as u32).to_be_bytes());
            bad.extend_from_slice(
                &original[HEADER_LEN + first_frame + 4..][..1 + ENVELOPE_OVERHEAD],
            );
            fs::write(&p1, &bad).unwrap();
            assert!(spool
                .reader(&gate, lease, 1, SpoolRole::Item, &nonce, u64::MAX)
                .and_then(|mut r| {
                    while r.next_chunk(&gate, lease)?.is_some() {}
                    r.finish()
                })
                .is_err());
        }
        // Truncation and extension.
        fs::write(&p1, &original[..original.len() - 10]).unwrap();
        assert!(read1(&spool).is_err());
        let mut longer = original.clone();
        longer.push(0);
        fs::write(&p1, &longer).unwrap();
        assert!(read1(&spool).is_err());
        // Chunk reorder (swap the first two frames).
        {
            let frame = 4 + MIB + ENVELOPE_OVERHEAD;
            let mut swapped = original[..HEADER_LEN].to_vec();
            swapped.extend_from_slice(&original[HEADER_LEN + frame..HEADER_LEN + 2 * frame]);
            swapped.extend_from_slice(&original[HEADER_LEN..HEADER_LEN + frame]);
            swapped.extend_from_slice(&original[HEADER_LEN + 2 * frame..]);
            fs::write(&p1, &swapped).unwrap();
            assert!(matches!(read1(&spool), Err(SecurityError::Crypto)));
        }
        fs::write(&p1, &original).unwrap();
        assert!(read1(&spool).is_ok());

        // Swapped files: another seq, another role.
        fs::copy(&p2, &p1).unwrap();
        assert!(matches!(read1(&spool), Err(SecurityError::Crypto)));
        fs::copy(&praw, &p1).unwrap();
        assert!(matches!(read1(&spool), Err(SecurityError::Crypto)));
        fs::write(&p1, &original).unwrap();

        // AAD fields: another staging run, another job, another vault.
        let other_nonce = ImportSpool::new_stage_nonce().unwrap();
        assert!(spool
            .read_verified(&gate, lease, 1, SpoolRole::Item, &other_nonce, &d1)
            .is_err());
        let other_job = ImportSpool::open(&root, &vault, &gate, lease, [0x22; 32]).unwrap();
        fs::create_dir_all(other_job.dir()).unwrap();
        fs::copy(&p1, other_job.dir().join("0000000000000001.item")).unwrap();
        assert!(matches!(
            other_job.read_verified(&gate, lease, 1, SpoolRole::Item, &nonce, &d1),
            Err(SecurityError::Crypto)
        ));
        let (other_vault, _, _) = CryptoVault::provision(&gate, lease).unwrap();
        assert!(ImportSpool::open(&root, &other_vault, &gate, lease, JOB).is_err());

        // A digest that differs from the catalog row.
        let mut wrong = d1;
        wrong.sha256[0] ^= 1;
        assert!(spool
            .read_verified(&gate, lease, 1, SpoolRole::Item, &nonce, &wrong)
            .is_err());
        // A header claiming more than the caller's bound is refused.
        assert!(spool
            .reader(&gate, lease, 1, SpoolRole::Item, &nonce, d1.bytes - 1)
            .is_err());
        // A partially consumed reader cannot finish.
        let mut partial = spool
            .reader(&gate, lease, 1, SpoolRole::Item, &nonce, u64::MAX)
            .unwrap();
        partial.next_chunk(&gate, lease).unwrap().unwrap();
        assert!(partial.finish().is_err());
        assert!(read1(&spool).is_ok());
    }

    #[test]
    fn lock_stops_spool_io_and_delete_removes_only_this_job() {
        let (dir, gate, lease, vault) = fixture();
        let root = dir.path().join("vault");
        let spool = ImportSpool::open(&root, &vault, &gate, lease, JOB).unwrap();
        let other = ImportSpool::open(&root, &vault, &gate, lease, [0x33; 32]).unwrap();
        let nonce = ImportSpool::new_stage_nonce().unwrap();
        let digest = spool
            .write(&gate, lease, 0, SpoolRole::Item, &nonce, b"synthetic")
            .unwrap();
        other
            .write(&gate, lease, 0, SpoolRole::Item, &nonce, b"synthetic")
            .unwrap();
        spool.delete(&gate, lease).unwrap();
        assert!(!spool.dir().exists());
        assert!(other.dir().exists());
        spool.delete(&gate, lease).unwrap();
        other
            .write(&gate, lease, 1, SpoolRole::Raw, &nonce, b"synthetic")
            .unwrap();
        gate.lock();
        assert!(matches!(
            other.write(&gate, lease, 2, SpoolRole::Raw, &nonce, b"synthetic"),
            Err(SecurityError::Locked)
        ));
        assert!(matches!(
            other.read_verified(&gate, lease, 0, SpoolRole::Item, &nonce, &digest),
            Err(SecurityError::Locked)
        ));
        assert!(matches!(
            other.delete(&gate, lease),
            Err(SecurityError::Locked)
        ));
        assert!(other.dir().exists());
    }

    #[test]
    fn spool_kind_is_refused_by_the_immutable_namespace() {
        let (dir, gate, lease, vault) = fixture();
        let storage = crate::vault_storage::ImmutableVaultStorage::new(
            dir.path().join("vault"),
            &vault,
            &gate,
            lease,
        )
        .unwrap();
        assert!(matches!(
            storage.write_immutable(&gate, lease, ContentKind::ImportSpool, &JOB, b"x"),
            Err(SecurityError::InvalidConfig)
        ));
        assert!(matches!(
            storage.read(&gate, lease, ContentKind::ImportSpool, &JOB),
            Err(SecurityError::InvalidConfig)
        ));
    }
}
