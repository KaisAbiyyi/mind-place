//! Version 1 raw document bytes. Internal trusted API: callers authorize their
//! source handles before supplying a reader and revalidate unlock/source state
//! in the guard. Guards must only validate: never mutate StateStore or acquire
//! writer transactions, because they also run inside an authority transaction.
//! Virtual URIs never become source filesystem paths here.
use crate::{
    document_write_scope::{DocumentWriteScope, StepClock},
    safe_path, user_version, DocumentReadScope, Result, StateError, StateStore,
    VirtualDocumentPath,
};
use mind_place_security::{
    vault::{ContentKind, CryptoVault},
    vault_storage::ImmutableVaultStorage,
    SecurityGate, UnlockLease,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub const MAX_DOCUMENT_OBJECT_BYTES: u64 = 64 * 1024 * 1024;
const BUFFER_BYTES: usize = 64 * 1024;
/// Plaintext bytes held in memory before spilling to a temporary object file.
/// Small sources whose object already exists never touch the filesystem.
const SPOOL_BYTES: usize = 1024 * 1024;

/// Opaque metadata observed on an authorized source handle. Equality is an
/// admission optimization, not proof of byte equality or filesystem authority.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DocumentMetadata {
    pub file_identity: String,
    pub byte_length: u64,
    pub modified_ns: u64,
    pub changed_ns: u64,
}
impl DocumentMetadata {
    fn encode(&self, limit: u64) -> Result<String> {
        if self.byte_length > limit {
            return Err(StateError::DocumentLimit);
        }
        if self.file_identity.is_empty()
            || self.file_identity.len() > 256
            || self.file_identity.chars().any(char::is_control)
        {
            return Err(StateError::InvalidValue);
        }
        serde_json::to_string(self).map_err(|_| StateError::InvalidValue)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct DocumentVersion {
    pub id: String,
    pub uri: String,
    pub content_hash: String,
    pub byte_length: u64,
}
#[derive(Clone, Debug, Serialize)]
pub struct DocumentPreserveReceipt {
    pub version: DocumentVersion,
    pub new_version: bool,
    pub reused_object: bool,
}
#[derive(Clone)]
pub struct DocumentObjectStore {
    state: StateStore,
    objects: PathBuf,
    limit: u64,
    vault: Option<VaultDocumentContext>,
}
#[derive(Clone)]
struct VaultDocumentContext {
    root: PathBuf,
    vault: Arc<CryptoVault>,
    gate: SecurityGate,
    lease: UnlockLease,
}
impl std::fmt::Debug for DocumentObjectStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DocumentObjectStore([redacted])")
    }
}

fn valid_hash(hash: &str) -> Result<()> {
    if hash.len() != 64
        || !hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StateError::ObjectCorrupt);
    }
    Ok(())
}
fn version_id(uri: &str, hash: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(b"mind-place/document-version/v1\0");
    for part in [uri, hash] {
        digest.update((part.len() as u64).to_be_bytes());
        digest.update(part.as_bytes());
    }
    format!("docver:v1:{:x}", digest.finalize())
}
fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<DocumentVersion> {
    Ok(DocumentVersion {
        id: row.get(0)?,
        uri: row.get(1)?,
        content_hash: row.get(2)?,
        byte_length: u64::from(row.get::<_, u32>(3)?),
    })
}
fn validate_version(version: &DocumentVersion) -> Result<()> {
    valid_hash(&version.content_hash)?;
    VirtualDocumentPath::parse(&version.uri).map_err(|_| StateError::ObjectCorrupt)?;
    if version.id != version_id(&version.uri, &version.content_hash)
        || version.byte_length > MAX_DOCUMENT_OBJECT_BYTES
    {
        return Err(StateError::ObjectCorrupt);
    }
    Ok(())
}
fn sync_dir(path: &Path) -> Result<()> {
    #[cfg(unix)]
    File::open(path)?.sync_all()?;
    // Windows file sync + atomic no-clobber publication is exercised by cloud
    // Windows CI. Power-loss directory-entry durability needs native qualification.
    #[cfg(not(unix))]
    let _ = path;
    Ok(())
}
fn ensure_dir(path: &Path) -> Result<()> {
    safe_path(path)?;
    if !path.exists() {
        let parent = path.parent().ok_or(StateError::UnsafePath)?;
        ensure_dir(parent)?;
        match fs::create_dir(path) {
            Ok(()) => {
                sync_dir(parent)?;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => (),
            Err(e) => return Err(e.into()),
        }
    }
    safe_path(path)?;
    if !fs::metadata(path)?.is_dir() {
        return Err(StateError::UnsafePath);
    }
    Ok(())
}
/// Advisory probe: only a regular file (not followed through a reparse point,
/// per `symlink_metadata`) counts as a present object. Anything else takes the
/// publish path, where `persist_noclobber` and `check_file` fail closed.
fn object_present(path: &Path) -> Result<bool> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.is_file()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(e.into()),
    }
}
/// Recheck under the same immediate SQLite transaction that registers evidence.
/// Revocation cannot interleave with the authority commit.
pub(crate) fn active_in_transaction(db: &Connection, root: &str) -> Result<()> {
    let active: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM document_root_registry d
         JOIN source_roots r ON r.id=d.root_id
         JOIN document_root_authorizations a ON a.root_id=d.root_id
         WHERE d.root_id=?1 AND r.approval_state='approved'
         AND NOT EXISTS(SELECT 1 FROM root_tombstones t WHERE t.root_id=d.root_id))",
        [root],
        |r| r.get(0),
    )?;
    if !active {
        return Err(StateError::DocumentDenied);
    }
    Ok(())
}

impl DocumentObjectStore {
    /// No I/O or disclosure on construction. Operations require an unlock guard.
    pub fn open(state: StateStore) -> Result<Self> {
        Self::with_limit(state, MAX_DOCUMENT_OBJECT_BYTES)
    }
    pub fn with_limit(state: StateStore, limit: u64) -> Result<Self> {
        // This legacy object store writes raw source bytes into
        // document-objects/v1/sha256. An encrypted SQLCipher authority must
        // never authorize that cleartext path. The production adapter must
        // use ImmutableVaultStorage before enabling encrypted documents.
        if state.cipher_key.is_some() {
            return Err(StateError::ObjectCorrupt);
        }
        if limit == 0 || limit > MAX_DOCUMENT_OBJECT_BYTES {
            return Err(StateError::DocumentLimit);
        }
        let objects = state
            .path()
            .parent()
            .ok_or(StateError::UnsafePath)?
            .join("document-objects/v1/sha256");
        Ok(Self {
            state,
            objects,
            limit,
            vault: None,
        })
    }
    /// Vault objects require both keyed SQLCipher authority and the matching
    /// AEAD vault. Never serialize raw source bytes to a temporary file.
    pub fn open_encrypted(
        state: StateStore,
        root: impl AsRef<Path>,
        vault: Arc<CryptoVault>,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<Self> {
        let root = root.as_ref();
        if state.cipher_key.is_none() || state.path().parent() != Some(root) {
            return Err(StateError::ObjectCorrupt);
        }
        ImmutableVaultStorage::new(root, &vault, gate, lease)
            .map_err(|_| StateError::ObjectCorrupt)?;
        Ok(Self {
            state,
            objects: root.join("document-objects"),
            limit: MAX_DOCUMENT_OBJECT_BYTES,
            vault: Some(VaultDocumentContext {
                root: root.to_owned(),
                vault,
                gate: gate.clone(),
                lease,
            }),
        })
    }

    fn encrypted_storage(&self) -> Result<Option<ImmutableVaultStorage<'_>>> {
        match &self.vault {
            None => Ok(None),
            Some(context) => {
                context
                    .gate
                    .validate_lease(context.lease)
                    .map_err(|_| StateError::DocumentDenied)?;
                Ok(Some(
                    ImmutableVaultStorage::new(
                        &context.root,
                        &context.vault,
                        &context.gate,
                        context.lease,
                    )
                    .map_err(|_| StateError::ObjectCorrupt)?,
                ))
            }
        }
    }

    fn authorize(
        &self,
        scope: Option<&DocumentReadScope>,
        uri: &str,
        guard: &mut impl FnMut() -> Result<()>,
    ) -> Result<String> {
        guard()?;
        let checked = match scope {
            Some(scope) => scope.require_approved_document_uri(uri),
            None => self.state.require_approved_document_uri(uri),
        };
        let (_, path) = checked.map_err(|e| match e {
            StateError::InvalidValue => StateError::DocumentDenied,
            other => other,
        })?;
        Ok(path.root_id().to_owned())
    }
    /// Durable temporary copy of spooled plaintext, ready for no-clobber publish.
    fn durable_temp(&self, spool: &[u8]) -> Result<tempfile::NamedTempFile> {
        let mut temp = tempfile::NamedTempFile::new_in(&self.objects)?;
        temp.write_all(spool)?;
        temp.as_file().sync_all()?;
        Ok(temp)
    }
    fn object_path(&self, hash: &str) -> Result<PathBuf> {
        valid_hash(hash)?;
        Ok(self.objects.join(&hash[..2]).join(hash))
    }
    fn check_file(&self, path: &Path, size: u64) -> Result<()> {
        safe_path(path)?;
        let meta = fs::metadata(path).map_err(|e| {
            if e.kind() == std::io::ErrorKind::NotFound {
                StateError::ObjectCorrupt
            } else {
                e.into()
            }
        })?;
        if !meta.is_file() || meta.len() != size {
            return Err(StateError::ObjectCorrupt);
        }
        Ok(())
    }
    /// Hash and size verification is mandatory before byte disclosure or reuse.
    fn verified_bytes(
        &self,
        hash: &str,
        size: u64,
        guard: &mut impl FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        if size > self.limit {
            return Err(StateError::DocumentLimit);
        }
        if let Some(storage) = self.encrypted_storage()? {
            guard()?;
            let context = self.vault.as_ref().ok_or(StateError::ObjectCorrupt)?;
            let identity = format!("document/{hash}");
            let bytes = storage
                .read(
                    &context.gate,
                    context.lease,
                    ContentKind::DocumentObject,
                    identity.as_bytes(),
                )
                .map_err(|_| StateError::ObjectCorrupt)?;
            if bytes.len() as u64 != size
                || format!("{:x}", Sha256::digest(bytes.as_slice())) != hash
            {
                return Err(StateError::ObjectCorrupt);
            }
            guard()?;
            return Ok(bytes.to_vec());
        }
        let path = self.object_path(hash)?;
        self.check_file(&path, size)?;
        let mut file = File::open(&path)?;
        let mut bytes = Vec::new();
        let mut digest = Sha256::new();
        let mut buf = [0; BUFFER_BYTES];
        loop {
            guard()?;
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if bytes.len() as u64 + n as u64 > size {
                return Err(StateError::ObjectCorrupt);
            }
            digest.update(&buf[..n]);
            bytes.extend_from_slice(&buf[..n]);
        }
        if bytes.len() as u64 != size || format!("{:x}", digest.finalize()) != hash {
            return Err(StateError::ObjectCorrupt);
        }
        Ok(bytes)
    }
    /// Always hashes the supplied reader, even when metadata is unchanged.
    /// Guard must revalidate the unlock lease and, before committing, any source
    /// handle stability requirements. No partially read evidence is registered.
    pub fn preserve(
        &self,
        uri: &str,
        metadata: &DocumentMetadata,
        reader: impl Read,
        guard: impl FnMut() -> Result<()>,
    ) -> Result<DocumentPreserveReceipt> {
        self.preserve_in(
            &mut DocumentWriteScope::new(),
            None,
            uri,
            metadata,
            reader,
            guard,
        )
    }
    /// `ensure_dir` once per folder and write scope.
    fn ensure_dir_once(&self, writer: &mut DocumentWriteScope, path: &Path) -> Result<()> {
        if !writer.verified_dirs.contains(path) {
            ensure_dir(path)?;
            writer.verified_dirs.insert(path.to_owned());
        }
        Ok(())
    }
    /// `preserve` with grant checks on a caller-owned scoped authority reader
    /// and a caller-owned scoped writer. See `DocumentWriteScope`.
    pub(crate) fn preserve_in(
        &self,
        writer: &mut DocumentWriteScope,
        scope: Option<&DocumentReadScope>,
        uri: &str,
        metadata: &DocumentMetadata,
        mut reader: impl Read,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<DocumentPreserveReceipt> {
        let mut clock = StepClock::start();
        // Any early return below drops this connection and leaves the scope closed.
        let reused_db = writer.take()?;
        let root = self.authorize(scope, uri, &mut guard)?;
        let signature = metadata.encode(self.limit)?;
        clock.lap(&mut writer.timings.permission_checks_ns);
        if self.vault.is_none() {
            self.ensure_dir_once(writer, &self.objects)?;
        }
        clock.lap(&mut writer.timings.folder_checks_ns);
        // Plaintext: spool up to SPOOL_BYTES in memory and spill larger sources
        // to a temporary file in the object directory (bounded memory).
        let mut temp: Option<tempfile::NamedTempFile> = None;
        let mut spool = Zeroizing::new(Vec::new());
        let mut vault_plaintext = Zeroizing::new(Vec::new());
        let mut digest = Sha256::new();
        let mut length = 0u64;
        let mut buffer = [0; BUFFER_BYTES];
        loop {
            guard()?;
            clock.lap(&mut writer.timings.permission_checks_ns);
            let n = reader.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            length += n as u64;
            if length > self.limit {
                return Err(StateError::DocumentLimit);
            }
            if length > metadata.byte_length {
                return Err(StateError::DocumentChanged);
            }
            digest.update(&buffer[..n]);
            if self.vault.is_some() {
                vault_plaintext.extend_from_slice(&buffer[..n]);
            } else if let Some(temp) = temp.as_mut() {
                temp.write_all(&buffer[..n])?;
            } else if spool.len() + n > SPOOL_BYTES {
                // The object path is not known yet: check the folder itself.
                safe_path(&self.objects)?;
                let mut spilled = tempfile::NamedTempFile::new_in(&self.objects)?;
                spilled.write_all(&spool)?;
                spilled.write_all(&buffer[..n])?;
                spool.clear();
                temp = Some(spilled);
            } else {
                spool.extend_from_slice(&buffer[..n]);
            }
            clock.lap(&mut writer.timings.read_and_hash_ns);
        }
        if length != metadata.byte_length {
            return Err(StateError::DocumentChanged);
        }
        let hash = format!("{:x}", digest.finalize());
        clock.lap(&mut writer.timings.read_and_hash_ns);
        self.authorize(scope, uri, &mut guard)?;
        clock.lap(&mut writer.timings.permission_checks_ns);
        let path = if self.vault.is_none() {
            let path = self.object_path(&hash)?;
            self.ensure_dir_once(writer, path.parent().ok_or(StateError::UnsafePath)?)?;
            // Never skipped: walks every ancestor, so a storage folder swapped
            // for a link after its first check still stops this file.
            safe_path(&path)?;
            clock.lap(&mut writer.timings.folder_checks_ns);
            // Advisory only: an existing object is still fully re-hashed under
            // the authority transaction below. Absent object: durable temp now.
            if temp.is_none() && !object_present(&path)? {
                temp = Some(self.durable_temp(&spool)?);
            } else if let Some(temp) = temp.as_ref() {
                temp.as_file().sync_all()?;
            }
            Some(path)
        } else {
            None
        };
        clock.lap(&mut writer.timings.object_write_ns);
        // Hold the authority transaction during publication, never during source
        // reads. Nonmutating guards fence lock/source changes across SQLite waits
        // and publication. Evidence may be orphaned on rollback; never GC.
        let mut db = match reused_db {
            Some(db) => db,
            None => self.state.connection()?,
        };
        clock.lap(&mut writer.timings.open_state_ns);
        self.state.require_live_epoch()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if user_version(&tx)? != crate::SCHEMA_VERSION {
            return Err(StateError::Corrupt);
        }
        clock.lap(&mut writer.timings.begin_ns);
        guard()?;
        active_in_transaction(&tx, &root)?;
        clock.lap(&mut writer.timings.permission_checks_ns);
        let reused_object = if let Some(storage) = self.encrypted_storage()? {
            let context = self.vault.as_ref().ok_or(StateError::ObjectCorrupt)?;
            let identity = format!("document/{hash}");
            if vault_plaintext.len() as u64 != length {
                return Err(StateError::ObjectCorrupt);
            }
            // Authenticated immutable ciphertext is published within the vault
            // writer fence, before committing the keyed state metadata.
            storage
                .write_immutable(
                    &context.gate,
                    context.lease,
                    ContentKind::DocumentObject,
                    identity.as_bytes(),
                    vault_plaintext.as_slice(),
                )
                .map_err(|_| StateError::ObjectCorrupt)?;
            // The encryption adapter never infers object reuse from an
            // untrusted filesystem pathname.
            false
        } else {
            let path = path.as_ref().ok_or(StateError::UnsafePath)?;
            let temp = match temp {
                Some(temp) => Some(temp),
                // The object was present before the transaction but has since
                // disappeared: publish it from the spooled bytes instead.
                None if !object_present(path)? => Some(self.durable_temp(&spool)?),
                None => None,
            };
            let reused = match temp {
                None => {
                    self.verified_bytes(&hash, length, &mut || Ok(()))?;
                    true
                }
                Some(temp) => match temp.persist_noclobber(path) {
                    Ok(file) => {
                        file.sync_all()?;
                        false
                    }
                    Err(error) if error.error.kind() == std::io::ErrorKind::AlreadyExists => {
                        self.verified_bytes(&hash, length, &mut || Ok(()))?;
                        true
                    }
                    Err(error) => return Err(error.error.into()),
                },
            };
            if !reused {
                sync_dir(path.parent().ok_or(StateError::UnsafePath)?)?;
            }
            reused
        };
        clock.lap(&mut writer.timings.object_write_ns);
        tx.execute(
            "INSERT INTO document_objects(content_hash,format_version,byte_length)
            VALUES(?1,1,?2) ON CONFLICT(content_hash) DO NOTHING",
            params![hash, length as i64],
        )?;
        let saved: (i64, i64) = tx.query_row(
            "SELECT byte_length,format_version FROM document_objects WHERE content_hash=?1",
            [&hash],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if saved != (length as i64, 1) {
            return Err(StateError::ObjectCorrupt);
        }
        tx.execute(
            "INSERT INTO documents(uri,root_id) VALUES(?1,?2) ON CONFLICT(uri) DO NOTHING",
            params![uri, root],
        )?;
        let saved_root: String =
            tx.query_row("SELECT root_id FROM documents WHERE uri=?1", [uri], |r| {
                r.get(0)
            })?;
        if saved_root != root {
            return Err(StateError::ObjectCorrupt);
        }
        let id = version_id(uri, &hash);
        let new_version = tx.execute(
            "INSERT INTO document_versions(id,uri,content_hash,first_metadata_json)
            VALUES(?1,?2,?3,?4) ON CONFLICT(uri,content_hash) DO NOTHING",
            params![id, uri, hash, signature],
        )? == 1;
        let saved_id: String = tx.query_row(
            "SELECT id FROM document_versions WHERE uri=?1 AND content_hash=?2",
            params![uri, hash],
            |r| r.get(0),
        )?;
        if saved_id != id {
            return Err(StateError::ObjectCorrupt);
        }
        tx.execute("INSERT INTO document_heads(uri,version_id,metadata_json) VALUES(?1,?2,?3)
            ON CONFLICT(uri) DO UPDATE SET version_id=excluded.version_id,metadata_json=excluded.metadata_json,last_seen=unixepoch()",params![uri,id,signature])?;
        clock.lap(&mut writer.timings.state_write_ns);
        guard()?;
        active_in_transaction(&tx, &root)?;
        clock.lap(&mut writer.timings.permission_checks_ns);
        tx.commit()?;
        clock.lap(&mut writer.timings.commit_ns);
        self.authorize(scope, uri, &mut guard)?;
        writer.put_back(db);
        clock.lap(&mut writer.timings.permission_checks_ns);
        Ok(DocumentPreserveReceipt {
            version: DocumentVersion {
                id,
                uri: uri.to_owned(),
                content_hash: hash,
                byte_length: length,
            },
            new_version,
            reused_object,
        })
    }
    /// Advisory no-content-read probe. Corrupt/missing object metadata is an
    /// error, never an unchanged success. Use preserve/read_version to hash.
    pub fn unchanged(
        &self,
        uri: &str,
        metadata: &DocumentMetadata,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Option<DocumentVersion>> {
        self.authorize(None, uri, &mut guard)?;
        let signature = metadata.encode(self.limit)?;
        let db = self.state.connection()?;
        let saved = db
            .query_row(
                "SELECT v.id,v.uri,v.content_hash,o.byte_length,h.metadata_json
            FROM document_heads h JOIN document_versions v ON v.id=h.version_id AND v.uri=h.uri
            JOIN document_objects o ON o.content_hash=v.content_hash
            WHERE h.uri=?1",
                [uri],
                |r| Ok((read_row(r)?, r.get::<_, String>(4)?)),
            )
            .optional()?;
        let result = match saved {
            Some((v, stored)) => {
                validate_version(&v)?;
                if stored == signature {
                    if v.byte_length != metadata.byte_length {
                        return Err(StateError::ObjectCorrupt);
                    }
                    if self.vault.is_some() {
                        self.verified_bytes(&v.content_hash, v.byte_length, &mut guard)?;
                    } else {
                        self.check_file(&self.object_path(&v.content_hash)?, v.byte_length)?;
                    }
                    Some(v)
                } else {
                    None
                }
            }
            None => None,
        };
        self.authorize(None, uri, &mut guard)?;
        Ok(result)
    }
    /// Authoritative current head; immutable historical versions are not search-current.
    /// Every caller supplies the live session guard; approval is rechecked after read.
    pub fn current_version(
        &self,
        uri: &str,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Option<DocumentVersion>> {
        self.authorize(None, uri, &mut guard)?;
        let db = self.state.connection()?;
        let value = db
            .query_row(
                "SELECT v.id,v.uri,v.content_hash,o.byte_length
             FROM document_heads h JOIN document_versions v ON v.id=h.version_id AND v.uri=h.uri
             JOIN document_objects o ON o.content_hash=v.content_hash
             WHERE h.uri=?1",
                [uri],
                read_row,
            )
            .optional()?;
        if let Some(ref version) = value {
            validate_version(version)?;
        }
        self.authorize(None, uri, &mut guard)?;
        Ok(value)
    }

    /// `current_version` on a caller-owned scoped authority reader: the same
    /// grant checks before and after, the head read on the reused connection.
    pub fn current_version_in(
        &self,
        scope: &DocumentReadScope,
        uri: &str,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Option<DocumentVersion>> {
        self.authorize(Some(scope), uri, &mut guard)?;
        let value = scope.read(|db| {
            Ok(db
                .prepare_cached(
                    "SELECT v.id,v.uri,v.content_hash,o.byte_length
             FROM document_heads h JOIN document_versions v ON v.id=h.version_id AND v.uri=h.uri
             JOIN document_objects o ON o.content_hash=v.content_hash
             WHERE h.uri=?1",
                )?
                .query_row([uri], read_row)
                .optional()?)
        })?;
        if let Some(ref version) = value {
            validate_version(version)?;
        }
        self.authorize(Some(scope), uri, &mut guard)?;
        Ok(value)
    }

    /// Bounded, stable-ID pagination. No object-hash lookup API is exposed.
    pub fn versions(
        &self,
        uri: &str,
        after: Option<&str>,
        limit: usize,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Vec<DocumentVersion>> {
        self.authorize(None, uri, &mut guard)?;
        if limit == 0 || limit > 1000 {
            return Err(StateError::DocumentLimit);
        }
        if let Some(id) = after {
            crate::valid_id(id)?;
        }
        let db = self.state.connection()?;
        let mut stmt = db.prepare(
            "SELECT v.id,v.uri,v.content_hash,o.byte_length
            FROM document_versions v JOIN document_objects o ON o.content_hash=v.content_hash
            WHERE v.uri=?1 AND v.id>?2 ORDER BY v.id LIMIT ?3",
        )?;
        let rows = stmt.query_map(params![uri, after.unwrap_or(""), limit as i64], read_row)?;
        let mut versions = Vec::new();
        for row in rows {
            let v = row?;
            validate_version(&v)?;
            versions.push(v);
        }
        self.authorize(None, uri, &mut guard)?;
        Ok(versions)
    }
    pub fn read_version(
        &self,
        uri: &str,
        id: &str,
        mut guard: impl FnMut() -> Result<()>,
    ) -> Result<Vec<u8>> {
        self.authorize(None, uri, &mut guard)?;
        crate::valid_id(id)?;
        let db = self.state.connection()?;
        let version = db
            .query_row(
                "SELECT v.id,v.uri,v.content_hash,o.byte_length
            FROM document_versions v JOIN document_objects o ON o.content_hash=v.content_hash
            WHERE v.uri=?1 AND v.id=?2",
                params![uri, id],
                read_row,
            )
            .optional()?
            .ok_or(StateError::InvalidValue)?;
        validate_version(&version)?;
        let bytes = self.verified_bytes(&version.content_hash, version.byte_length, &mut guard)?;
        self.authorize(None, uri, &mut guard)?;
        Ok(bytes)
    }
}
