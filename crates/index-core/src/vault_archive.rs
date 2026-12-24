//! Owner-session encrypted capture writer/reader. No legacy raw archive files.
//! This adapter is independent from production routing until authenticated
//! native-host IPC and derived search indexing are fully ported and qualified.
use crate::{documents::DocumentIndex, IndexError, IndexStore, Result};
use mind_place_archive::{
    archive_id, markdown, original_conversation_date, snapshot_identity, validate_live_capture,
    validate_stored_capture, AssetResult, Capture, Conversation, ConversationSummary, ExportResult,
    SaveReceipt, SnapshotSummary, MAX_CAPTURE_BYTES,
};
use mind_place_security::{
    vault::{ContentKind, CryptoVault},
    vault_fence::VaultWriterFence,
    vault_storage::{ImmutableVaultStorage, IMPORT_EVIDENCE_DIR, IMPORT_RAW_DIR},
    SecurityError, SecurityGate, UnlockLease,
};
use mind_place_state::{canonical_source_id, CipherKey, SourceDescriptor, SourceKey, StateStore};
use rusqlite::{params, Connection, OpenFlags, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    sync::Arc,
};
use zeroize::Zeroize;

/// A chat's own date and its source, as shown in the library list.
type ChatDate = (Option<String>, Option<String>);

/// How many of a chat's newest stored copies are read to find its date when the
/// newest one carries none (a partial re-save of an older window).
const CHAT_DATE_LOOKBACK: usize = 5;

/// One stored copy of a chat; `date` is `None` until the copy was read once.
struct ChatCopy {
    snapshot_id: String,
    identity: String,
    date: Option<ChatDate>,
}

#[derive(Debug, Default)]
pub(crate) struct BackupCatalogObjects {
    pub archive: std::collections::HashSet<String>,
    pub raw_required: std::collections::HashSet<String>,
    pub raw_optional: std::collections::HashSet<String>,
    pub evidence_required: std::collections::HashSet<String>,
    pub evidence_optional: std::collections::HashSet<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct BackupEvidenceFacts {
    schema_version: u32,
    evidence_id: String,
    manifest_sha256: String,
    member_path: String,
    member_sha256: String,
    offset: u64,
    length: u64,
    payload_sha256: String,
    payload_bytes: u64,
}

const APPLICATION_ID: i64 = 0x4d505641; // MPVA (never legacy MPIX).
/// v3 (MP-R1-WP01 phase 2, design §4.3): vault import tables, capture origin
/// and the publication counter. Older builds refuse a v3 catalog
/// (`InvalidIndex`): they accept only their own exact version.
const SCHEMA_VERSION: i64 = 3;
/// Each stored copy's own chat date (MP-R1-WP09.8, PERF-4). Derived from the
/// immutable copy, so a row is written once and never changes; a missing row
/// only means "not read yet". It is an optional cache next to the v3 tables, not
/// a schema version: a build without it opens the same catalog and ignores it.
const CHAT_DATE_TABLE: &str = "
CREATE TABLE IF NOT EXISTS vault_chat_dates(
    archive_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    chat_date TEXT,
    date_source TEXT,
    PRIMARY KEY(archive_id,snapshot_id)
) WITHOUT ROWID;
";
const SCHEMA: &str = "
CREATE TABLE vault_captures(
    archive_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    identity TEXT NOT NULL,
    provider TEXT NOT NULL,
    conversation_id TEXT NOT NULL,
    title TEXT NOT NULL,
    source_url TEXT NOT NULL,
    captured_at TEXT NOT NULL,
    message_count INTEGER NOT NULL,
    completeness TEXT NOT NULL,
    warnings_json TEXT NOT NULL,
    PRIMARY KEY(archive_id,snapshot_id),
    UNIQUE(identity)
);
CREATE INDEX vault_capture_recent ON vault_captures(archive_id,captured_at DESC);
CREATE TABLE vault_current_snapshots(
    archive_id TEXT NOT NULL PRIMARY KEY,
    snapshot_id TEXT NOT NULL
);
";

/// Tables added by schema v3. Kept separate so the v2 -> v3 migration creates
/// exactly what a fresh v3 catalog contains.
const SCHEMA_V3_TABLES: &str = "
CREATE TABLE import_jobs(
    job_key TEXT NOT NULL PRIMARY KEY CHECK(length(job_key)=64),
    provider TEXT NOT NULL,
    importer_version TEXT NOT NULL,
    importer_version_number INTEGER NOT NULL CHECK(importer_version_number>0),
    manifest_sha256 TEXT NOT NULL CHECK(length(manifest_sha256)=64),
    phase TEXT NOT NULL
        CHECK(phase IN ('staging','verified','complete','restage_required')),
    stage_nonce BLOB NOT NULL CHECK(typeof(stage_nonce)='blob' AND length(stage_nonce)=16),
    item_count INTEGER NOT NULL DEFAULT 0 CHECK(item_count>=0),
    staged_root_sha256 TEXT CHECK(staged_root_sha256 IS NULL OR length(staged_root_sha256)=64),
    published_through INTEGER CHECK(published_through IS NULL OR published_through>=0),
    created_at TEXT NOT NULL,
    completed_at TEXT,
    receipt_json TEXT,
    CHECK(phase<>'complete' OR (completed_at IS NOT NULL AND receipt_json IS NOT NULL))
);
CREATE TABLE import_staged(
    job_key TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>=0),
    role TEXT NOT NULL CHECK(role IN ('item','raw')),
    sha256 TEXT NOT NULL CHECK(length(sha256)=64),
    bytes INTEGER NOT NULL CHECK(bytes>=0),
    PRIMARY KEY(job_key,seq,role)
);
CREATE TABLE import_intents(
    job_key TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>=0),
    evidence_id TEXT NOT NULL CHECK(length(evidence_id)=64),
    payload_sha256 TEXT NOT NULL CHECK(length(payload_sha256)=64),
    PRIMARY KEY(job_key,seq)
);
CREATE TABLE import_evidence(
    evidence_id TEXT NOT NULL PRIMARY KEY CHECK(length(evidence_id)=64),
    payload_sha256 TEXT NOT NULL CHECK(length(payload_sha256)=64),
    payload_bytes INTEGER NOT NULL CHECK(payload_bytes>=0),
    manifest_sha256 TEXT NOT NULL CHECK(length(manifest_sha256)=64),
    member_path TEXT NOT NULL,
    member_sha256 TEXT NOT NULL CHECK(length(member_sha256)=64),
    offset INTEGER NOT NULL CHECK(offset>=0),
    length INTEGER NOT NULL CHECK(length>=0)
);
CREATE TABLE import_dispositions(
    evidence_id TEXT NOT NULL CHECK(length(evidence_id)=64),
    importer_version_number INTEGER NOT NULL CHECK(importer_version_number>0),
    job_key TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>=0),
    outcome TEXT NOT NULL
        CHECK(outcome IN ('projected','raw-only','rejected','source-removed')),
    reason TEXT,
    archive_id TEXT,
    snapshot_id TEXT,
    record_index INTEGER,
    source_identifier TEXT,
    envelope_domain TEXT,
    source_key TEXT,
    metadata_json TEXT,
    PRIMARY KEY(evidence_id,importer_version_number,job_key),
    CHECK(CASE WHEN outcome='projected'
               THEN archive_id IS NOT NULL AND snapshot_id IS NOT NULL
               ELSE archive_id IS NULL AND snapshot_id IS NULL END),
    CHECK(outcome<>'source-removed' OR metadata_json IS NULL)
);
CREATE INDEX import_dispositions_source ON import_dispositions(source_key);
CREATE INDEX import_dispositions_archive ON import_dispositions(archive_id);
CREATE TABLE import_items_done(
    job_key TEXT NOT NULL,
    seq INTEGER NOT NULL CHECK(seq>=0),
    evidence_id TEXT NOT NULL CHECK(length(evidence_id)=64),
    outcome TEXT NOT NULL
        CHECK(outcome IN ('projected','raw-only','rejected','source-removed')),
    PRIMARY KEY(job_key,seq)
);
CREATE TABLE vault_capture_origin(
    archive_id TEXT NOT NULL,
    snapshot_id TEXT NOT NULL,
    origin TEXT NOT NULL CHECK(origin IN ('live','import','migrated','unknown')),
    importer_version_number INTEGER,
    publication_counter INTEGER NOT NULL UNIQUE CHECK(publication_counter>0),
    PRIMARY KEY(archive_id,snapshot_id),
    CHECK((origin='import') = (importer_version_number IS NOT NULL))
);
CREATE TABLE import_superseded(
    archive_id TEXT NOT NULL PRIMARY KEY,
    superseded_since_counter INTEGER NOT NULL CHECK(superseded_since_counter>0)
);
CREATE TABLE catalog_counters(
    name TEXT NOT NULL PRIMARY KEY CHECK(name IN ('publication')),
    value INTEGER NOT NULL CHECK(value>=0)
);
";

/// How many longer copies a live save may open to find the one to show.
const FULLER_COPY_LOOKBACK: i64 = 8;

/// Whether `fuller` holds every message of `part`: same identity, role and
/// normalized content, and no fewer attachments. Only Markdown formatting drift
/// (block prefixes, list markers, table rules/pipes, emphasis/code wrappers,
/// link URLs, backslash escapes, and whitespace) is normalized away; digits,
/// letters, and non-Markdown operators/symbols stay significant.
fn holds_every_message(fuller: &Capture, part: &Capture) -> bool {
    let known: std::collections::HashMap<&str, &mind_place_archive::Message> = fuller
        .messages
        .iter()
        .map(|message| (message.id.as_str(), message))
        .collect();
    part.messages.iter().all(|message| {
        known.get(message.id.as_str()).is_some_and(|stored| {
            stored.role == message.role
                && stored.attachments.len() >= message.attachments.len()
                && (stored.text == message.text
                    || normalize_markdown_for_equivalence(&stored.text)
                        == normalize_markdown_for_equivalence(&message.text))
        })
    })
}

fn is_markdown_rule_or_table_divider(line: &str) -> bool {
    let compact: String = line.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.len() >= 3 {
        let mut chars = compact.chars();
        if let Some(first) = chars.next() {
            if matches!(first, '-' | '*' | '_') && chars.all(|c| c == first) {
                return true;
            }
        }
    }
    compact.contains('|')
        && compact.contains('-')
        && compact.chars().all(|c| matches!(c, '|' | '-' | ':'))
}

fn strip_markdown_block_prefixes(mut line: &str) -> &str {
    loop {
        line = line.trim_start();
        if let Some(fence_char) = line.chars().next().filter(|&c| c == '`' || c == '~') {
            let count = line.chars().take_while(|&c| c == fence_char).count();
            if count >= 3 {
                line = &line[count..];
                continue;
            }
        }
        if let Some(rest) = line.strip_prefix('>') {
            line = rest;
            continue;
        }
        let hashes = line.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let rest = &line[hashes..];
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                line = rest;
                continue;
            }
        }
        if let Some(rest) = line
            .strip_prefix("- ")
            .or_else(|| line.strip_prefix("* "))
            .or_else(|| line.strip_prefix("+ "))
            .or_else(|| line.strip_prefix("-\t"))
            .or_else(|| line.strip_prefix("*\t"))
            .or_else(|| line.strip_prefix("+\t"))
        {
            line = rest;
            continue;
        }
        let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
        if (1..=9).contains(&digits) {
            let rest = &line[digits..];
            if let Some(after_dot) = rest.strip_prefix('.').or_else(|| rest.strip_prefix(')')) {
                if after_dot.starts_with(' ') || after_dot.starts_with('\t') {
                    line = after_dot;
                    continue;
                }
            }
        }
        break;
    }
    line.trim()
}

fn is_markdown_escapable(ch: char) -> bool {
    matches!(
        ch,
        '\\' | '`'
            | '*'
            | '_'
            | '['
            | ']'
            | '<'
            | '>'
            | '~'
            | '|'
            | '#'
            | '+'
            | '-'
            | '.'
            | '!'
            | '('
            | ')'
            | '&'
    )
}

fn find_markdown_link(chars: &[char], start: usize) -> Option<(usize, usize, usize)> {
    // Expects chars[start] == '['. Returns (label_end, url_start, close_paren_index).
    let mut i = start + 1;
    let mut label_end = None;
    while i < chars.len() {
        if chars[i] == '\\' && i + 1 < chars.len() {
            i += 2;
            continue;
        }
        if chars[i] == '[' {
            return None;
        }
        if chars[i] == ']' {
            label_end = Some(i);
            break;
        }
        i += 1;
    }
    let label_end = label_end?;
    if label_end + 1 >= chars.len() || chars[label_end + 1] != '(' {
        return None;
    }
    let url_start = label_end + 2;
    let mut j = url_start;
    while j < chars.len() {
        if chars[j].is_whitespace() {
            return None;
        }
        if chars[j] == ')' {
            return (j > url_start).then_some((label_end, url_start, j));
        }
        j += 1;
    }
    None
}

fn strip_markdown_inline_formatting(line: &str, is_table_row: bool) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::with_capacity(line.len());
    let mut i = 0;
    while i < chars.len() {
        let ch = chars[i];
        if ch == '\\' && i + 1 < chars.len() && is_markdown_escapable(chars[i + 1]) {
            out.push(chars[i + 1]);
            i += 2;
            continue;
        }
        if ch == '[' {
            if let Some((label_end, url_start, close_paren)) = find_markdown_link(&chars, i) {
                let label: String = chars[i + 1..label_end].iter().collect();
                let normalized_label = strip_markdown_inline_formatting(&label, is_table_row);
                if normalized_label.trim().is_empty() {
                    out.extend(&chars[url_start..close_paren]);
                } else {
                    out.push_str(&normalized_label);
                }
                i = close_paren + 1;
                continue;
            }
        }
        if ch == '`' {
            i += 1;
            continue;
        }
        if i + 1 < chars.len()
            && ((ch == '*' && chars[i + 1] == '*')
                || (ch == '_' && chars[i + 1] == '_')
                || (ch == '~' && chars[i + 1] == '~'))
        {
            i += 2;
            continue;
        }
        if ch == '*' || ch == '_' {
            let prev = i.checked_sub(1).map(|idx| chars[idx]);
            let next = chars.get(i + 1).copied();
            let between_alnum =
                prev.is_some_and(char::is_alphanumeric) && next.is_some_and(char::is_alphanumeric);
            let between_space =
                prev.is_none_or(char::is_whitespace) && next.is_none_or(char::is_whitespace);
            if !between_alnum && !between_space {
                i += 1;
                continue;
            }
        }
        if is_table_row && ch == '|' {
            let prev = i.checked_sub(1).map(|idx| chars[idx]);
            let next = chars.get(i + 1).copied();
            if prev != Some('|') && next != Some('|') {
                out.push(' ');
                i += 1;
                continue;
            }
        }
        out.push(ch);
        i += 1;
    }
    out
}

fn normalize_markdown_for_equivalence(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for raw_line in text.lines() {
        let mut line = raw_line.trim();
        if line.is_empty() || is_markdown_rule_or_table_divider(line) {
            continue;
        }
        line = strip_markdown_block_prefixes(line);
        if line.is_empty() {
            continue;
        }
        if let Some(stripped) = line.strip_suffix('\\') {
            if !stripped.ends_with('\\') {
                line = stripped.trim_end();
            }
        }
        let is_table_row = line.starts_with('|') && line.ends_with('|');
        let normalized_line = strip_markdown_inline_formatting(line, is_table_row);
        for word in normalized_line.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(word);
        }
    }
    out
}

/// Where an archived snapshot came from (design §4.3, §6). `Unknown` (an
/// object that could not be read during the v3 migration) is protected like
/// `Live`: it is never displaced as the current revision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CaptureOrigin {
    Live,
    Import,
    Migrated,
    Unknown,
}

impl CaptureOrigin {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Import => "import",
            Self::Migrated => "migrated",
            Self::Unknown => "unknown",
        }
    }

    /// Origin implied by a stored capture's `capture_method`: DOM captures are
    /// live, the historical methods were carried in by migration, anything
    /// else is unknown (and therefore protected like live).
    pub(crate) fn from_capture_method(method: &str) -> Self {
        match method {
            "manual-dom" | "automatic-dom" => Self::Live,
            "export-import" | "takeout-import" | "legacy-import" | "generic-import" => {
                Self::Migrated
            }
            _ => Self::Unknown,
        }
    }
}

pub struct VaultCaptureStore {
    pub(crate) root: PathBuf,
    pub(crate) vault: Arc<CryptoVault>,
    pub(crate) gate: SecurityGate,
    pub(crate) lease: UnlockLease,
    cipher: Arc<CipherKey>,
}

/// A read may open a writable SQLCipher pager for WAL configuration. Keep
/// its entire lifetime inside the same writer fence as backup and capture.
pub(crate) struct VaultConnection {
    db: Connection,
    _writer: VaultWriterFence,
}
impl Deref for VaultConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.db
    }
}
impl DerefMut for VaultConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.db
    }
}

impl VaultCaptureStore {
    pub fn open(
        root: impl AsRef<Path>,
        vault: CryptoVault,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<Self> {
        gate.validate_lease(lease)
            .map_err(|_| IndexError::Revoked)?;
        let root = root.as_ref().to_owned();
        let vault = Arc::new(vault);
        ImmutableVaultStorage::new(&root, &vault, gate, lease)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let catalog_exists = root.join("archive-index.sqlite3").exists();
        if !catalog_exists && Self::archive_objects_present(&root)? {
            return Err(IndexError::InvalidIndex);
        }
        let derived = vault
            .derived_key(gate, lease, b"archive-index/sqlcipher/v1")
            .map_err(|_| IndexError::Revoked)?;
        let mut raw = [0u8; 32];
        raw.copy_from_slice(derived.as_ref());
        let cipher = CipherKey::new(raw, gate, lease);
        raw.zeroize();
        let store = Self {
            root,
            vault,
            gate: gate.clone(),
            lease,
            cipher,
        };
        {
            let _fence =
                VaultWriterFence::writer(&store.root).map_err(|_| IndexError::InvalidEvidence)?;
            let mut db = store.connection()?;
            let storage = store.storage()?;
            // v1/v2 -> v3 backfills each capture's origin from its own
            // authenticated object, with the vault available (design §4.3).
            let mut origin_of = |archive_id: &str, snapshot_id: &str| {
                Self::stored_origin(&storage, gate, lease, archive_id, snapshot_id)
            };
            Self::ensure_schema(&mut db, &store.root, &mut origin_of)?;
            Self::integrity(&db)?;
            db.execute_batch(CHAT_DATE_TABLE)?;
        }
        Ok(store)
    }

    /// Origin of an existing capture object for the v3 backfill. A Lock
    /// aborts the migration (nothing is committed); any other failure to
    /// read or parse the object records `Unknown`, which is never displaced.
    fn stored_origin(
        storage: &ImmutableVaultStorage<'_>,
        gate: &SecurityGate,
        lease: UnlockLease,
        archive_id: &str,
        snapshot_id: &str,
    ) -> Result<CaptureOrigin> {
        #[derive(serde::Deserialize)]
        struct Method {
            capture_method: String,
        }
        let identity = Self::identity(archive_id, snapshot_id);
        let origin = match storage.read(gate, lease, ContentKind::Archive, identity.as_bytes()) {
            Ok(bytes) => serde_json::from_slice::<Method>(&bytes)
                .map(|stored| CaptureOrigin::from_capture_method(&stored.capture_method))
                .unwrap_or(CaptureOrigin::Unknown),
            Err(SecurityError::Locked) => return Err(IndexError::Revoked),
            Err(_) => CaptureOrigin::Unknown,
        };
        gate.validate_lease(lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(origin)
    }

    /// All desktop readers/writers must use vault-derived keys. A legacy
    /// StateStore/IndexStore open on a vault path is never an allowed fallback.
    pub(crate) fn derived_sqlcipher_key(&self, domain: &[u8]) -> Result<[u8; 32]> {
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let key = self
            .vault
            .derived_key(&self.gate, self.lease, domain)
            .map_err(|_| IndexError::Revoked)?;
        let mut raw = [0u8; 32];
        raw.copy_from_slice(key.as_ref());
        Ok(raw)
    }

    /// MP-9C disclosure fence for a whole command (query -> materialized
    /// response): shared with every other reader, exclusive against source
    /// redaction commits. Acquire FIRST, before opening state/index (lock
    /// order: privacy -> writer -> SQLite), and keep it on the same thread
    /// until the response value is complete. Nested archive reads re-enter it.
    pub fn disclosure_fence(&self) -> Result<mind_place_security::vault_fence::PrivacyReadGuard> {
        crate::vault_import::refuse_reentrant_call()?;
        VaultWriterFence::privacy_reader(&self.root).map_err(|_| IndexError::Revoked)
    }

    pub fn open_state_store(&self) -> Result<StateStore> {
        const STATE_OPEN_WAIT: std::time::Duration = std::time::Duration::from_secs(5);
        const STATE_OPEN_POLL: std::time::Duration = std::time::Duration::from_millis(20);
        let key = self.derived_sqlcipher_key(b"state/sqlcipher/v1")?;
        let state_path = self.root.join("state.sqlite3");
        let started = std::time::Instant::now();
        loop {
            self.gate
                .validate_lease(self.lease)
                .map_err(|_| IndexError::Revoked)?;
            match StateStore::open_encrypted(&state_path, key, &self.gate, self.lease) {
                Ok(store) => return Ok(store),
                Err(mind_place_state::StateError::Busy) if started.elapsed() < STATE_OPEN_WAIT => {
                    std::thread::sleep(STATE_OPEN_POLL);
                }
                Err(err) => return Err(err.into()),
            }
        }
    }

    pub fn open_index_store(&self) -> Result<IndexStore> {
        IndexStore::open_encrypted(
            self.root.join("index.sqlite3"),
            self.derived_sqlcipher_key(b"index/sqlcipher/v1")?,
            &self.gate,
            self.lease,
        )
    }

    pub fn open_document_index(&self) -> Result<DocumentIndex> {
        DocumentIndex::open_encrypted_with_objects(
            self.root.join("document-index.sqlite3"),
            self.derived_sqlcipher_key(b"document-index/sqlcipher/v1")?,
            &self.gate,
            self.lease,
            self.vault.clone(),
            &self.root,
        )
    }

    fn db_path(&self) -> PathBuf {
        self.root.join("archive-index.sqlite3")
    }

    /// Whether any catalog-described immutable object exists: captures in
    /// `archive/`, or vault import objects in `import-raw/` and
    /// `import-evidence/`. A lost catalog with any of them fails closed
    /// instead of silently creating an empty catalog.
    pub(crate) fn archive_objects_present(root: &Path) -> Result<bool> {
        for category in ["archive", IMPORT_RAW_DIR, IMPORT_EVIDENCE_DIR] {
            if Self::category_objects_present(&root.join(category))? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn category_objects_present(archive: &Path) -> Result<bool> {
        let archive = archive.to_owned();
        let metadata = match fs::symlink_metadata(&archive) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(error.into()),
        };
        if metadata.file_type().is_symlink() || !metadata.is_dir() {
            return Err(IndexError::InvalidEvidence);
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if metadata.file_attributes() & 0x400 != 0 {
                return Err(IndexError::InvalidEvidence);
            }
        }
        let mut pending = vec![archive];
        while let Some(directory) = pending.pop() {
            for entry in fs::read_dir(directory)? {
                let path = entry?.path();
                let metadata = fs::symlink_metadata(&path)?;
                if metadata.file_type().is_symlink() {
                    return Err(IndexError::InvalidEvidence);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if metadata.file_attributes() & 0x400 != 0 {
                        return Err(IndexError::InvalidEvidence);
                    }
                }
                if metadata.is_file() {
                    return Ok(true);
                }
                if metadata.is_dir() {
                    pending.push(path);
                } else {
                    return Err(IndexError::InvalidEvidence);
                }
            }
        }
        Ok(false)
    }

    /// Create a fresh v3 catalog, or migrate v1/v2 forward to v3 in ONE
    /// immediate transaction (re-checked inside it, so two openers cannot both
    /// migrate). Any other version or application id fails closed.
    /// `origin_of(archive_id, snapshot_id)` reads an existing capture object
    /// for the origin backfill; its error aborts and rolls back the migration.
    fn ensure_schema(
        db: &mut Connection,
        root: &Path,
        origin_of: &mut dyn FnMut(&str, &str) -> Result<CaptureOrigin>,
    ) -> Result<()> {
        let (current, app) = Self::catalog_version(db)?;
        if current == SCHEMA_VERSION && app == APPLICATION_ID {
            return Ok(());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (current, app) = Self::catalog_version(&tx)?;
        if current == 0 && app == 0 {
            if Self::archive_objects_present(root)? {
                return Err(IndexError::InvalidIndex);
            }
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(SCHEMA_V3_TABLES)?;
            tx.execute(
                "INSERT INTO catalog_counters(name,value) VALUES('publication',0)",
                [],
            )?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
        } else if matches!(current, 1 | 2) && app == APPLICATION_ID {
            if current == 1 {
                Self::migrate_v1_to_v2(&tx)?;
            }
            Self::migrate_v2_to_v3(&tx, origin_of)?;
        } else if current != SCHEMA_VERSION || app != APPLICATION_ID {
            return Err(IndexError::InvalidIndex);
        }
        tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        tx.commit()?;
        Ok(())
    }

    fn catalog_version(db: &Connection) -> Result<(i64, i64)> {
        let current: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
        let app: i64 = db.query_row("PRAGMA application_id", [], |row| row.get(0))?;
        Ok((current, app))
    }

    fn migrate_v1_to_v2(tx: &Connection) -> Result<()> {
        tx.execute_batch(
            "CREATE TABLE vault_current_snapshots(
                archive_id TEXT NOT NULL PRIMARY KEY,
                snapshot_id TEXT NOT NULL
             );",
        )?;
        tx.execute(
            "INSERT INTO vault_current_snapshots(archive_id,snapshot_id)
             SELECT c.archive_id,c.snapshot_id
             FROM vault_captures c
             WHERE c.rowid = (
                SELECT rowid FROM vault_captures x
                WHERE x.archive_id=c.archive_id
                ORDER BY x.captured_at DESC,x.snapshot_id DESC LIMIT 1
             )",
            [],
        )?;
        Ok(())
    }

    /// v2 -> v3: create the import tables, backfill one origin row per
    /// existing capture from its own object (`live` / `migrated` /
    /// `unknown`), and number the existing captures in `captured_at` order
    /// (ties by archive and snapshot id) as the publication counter.
    fn migrate_v2_to_v3(
        tx: &Connection,
        origin_of: &mut dyn FnMut(&str, &str) -> Result<CaptureOrigin>,
    ) -> Result<()> {
        tx.execute_batch(SCHEMA_V3_TABLES)?;
        let captures = {
            let mut statement = tx.prepare(
                "SELECT archive_id,snapshot_id FROM vault_captures
                 ORDER BY captured_at,archive_id,snapshot_id",
            )?;
            let rows = statement.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut counter = 0i64;
        {
            let mut insert = tx.prepare(
                "INSERT INTO vault_capture_origin(
                    archive_id,snapshot_id,origin,importer_version_number,publication_counter
                 ) VALUES(?1,?2,?3,NULL,?4)",
            )?;
            for (archive_id, snapshot_id) in &captures {
                let origin = origin_of(archive_id, snapshot_id)?;
                counter += 1;
                insert.execute(params![archive_id, snapshot_id, origin.as_str(), counter])?;
            }
        }
        tx.execute(
            "INSERT INTO catalog_counters(name,value) VALUES('publication',?1)",
            [counter],
        )?;
        Ok(())
    }

    /// Allocate the next publication counter inside the caller's transaction.
    pub(crate) fn next_publication_counter(tx: &Connection) -> Result<i64> {
        let changed = tx.execute(
            "UPDATE catalog_counters SET value=value+1 WHERE name='publication'",
            [],
        )?;
        if changed != 1 {
            return Err(IndexError::InvalidIndex);
        }
        Ok(tx.query_row(
            "SELECT value FROM catalog_counters WHERE name='publication'",
            [],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn connection(&self) -> Result<VaultConnection> {
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let path = self.db_path();
        let db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        self.cipher.unlock(&db)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        Ok(VaultConnection {
            db,
            _writer: writer,
        })
    }

    fn integrity(db: &Connection) -> Result<()> {
        let _: i64 = db.query_row("SELECT count(*) FROM vault_captures", [], |r| r.get(0))?;
        let missing: i64 = db.query_row(
            "SELECT count(*) FROM (
                SELECT DISTINCT archive_id FROM vault_captures
             ) archives
             LEFT JOIN vault_current_snapshots current
               ON current.archive_id=archives.archive_id
             WHERE current.archive_id IS NULL",
            [],
            |row| row.get(0),
        )?;
        let orphaned: i64 = db.query_row(
            "SELECT count(*) FROM vault_current_snapshots current
             WHERE NOT EXISTS (
                SELECT 1 FROM vault_captures capture
                WHERE capture.archive_id=current.archive_id
                  AND capture.snapshot_id=current.snapshot_id
             )",
            [],
            |row| row.get(0),
        )?;
        if missing != 0 || orphaned != 0 {
            return Err(IndexError::InvalidIndex);
        }
        Self::integrity_v3(db)
    }

    /// Cross-table invariants of the v3 tables (single-table rules are CHECK
    /// constraints). Every query must return zero violations.
    fn integrity_v3(db: &Connection) -> Result<()> {
        const VIOLATIONS: &[&str] = &[
            // Exactly one origin row per capture and no origin without capture.
            "SELECT count(*) FROM vault_captures c WHERE NOT EXISTS (
                SELECT 1 FROM vault_capture_origin o
                WHERE o.archive_id=c.archive_id AND o.snapshot_id=c.snapshot_id)",
            "SELECT count(*) FROM vault_capture_origin o WHERE NOT EXISTS (
                SELECT 1 FROM vault_captures c
                WHERE c.archive_id=o.archive_id AND c.snapshot_id=o.snapshot_id)",
            // One publication counter that covers every allocated value.
            "SELECT CASE WHEN (SELECT count(*) FROM catalog_counters
                               WHERE name='publication')=1 THEN 0 ELSE 1 END",
            "SELECT count(*) FROM vault_capture_origin
             WHERE publication_counter >
                   (SELECT value FROM catalog_counters WHERE name='publication')",
            "SELECT count(*) FROM import_superseded
             WHERE superseded_since_counter >
                   (SELECT value FROM catalog_counters WHERE name='publication')",
            // A superseded conversation is hidden, never deleted.
            "SELECT count(*) FROM import_superseded s WHERE NOT EXISTS (
                SELECT 1 FROM vault_captures c WHERE c.archive_id=s.archive_id)",
            // A projected disposition names an existing capture revision.
            "SELECT count(*) FROM import_dispositions d WHERE d.outcome='projected'
               AND NOT EXISTS (SELECT 1 FROM vault_captures c
                   WHERE c.archive_id=d.archive_id AND c.snapshot_id=d.snapshot_id)",
            // Every disposition except source-removed has its evidence row.
            "SELECT count(*) FROM import_dispositions d WHERE d.outcome<>'source-removed'
               AND NOT EXISTS (SELECT 1 FROM import_evidence e
                   WHERE e.evidence_id=d.evidence_id)",
            // A done row has the intent of the same item and its disposition.
            "SELECT count(*) FROM import_items_done d WHERE NOT EXISTS (
                SELECT 1 FROM import_intents i
                WHERE i.job_key=d.job_key AND i.seq=d.seq AND i.evidence_id=d.evidence_id)",
            "SELECT count(*) FROM import_items_done d WHERE NOT EXISTS (
                SELECT 1 FROM import_dispositions x
                WHERE x.evidence_id=d.evidence_id AND x.job_key=d.job_key
                  AND x.seq=d.seq AND x.outcome=d.outcome)",
            // Staged files belong to an existing job (discard removes both).
            "SELECT count(*) FROM import_staged s WHERE NOT EXISTS (
                SELECT 1 FROM import_jobs j WHERE j.job_key=s.job_key)",
        ];
        for query in VIOLATIONS {
            let violations: i64 = db.query_row(query, [], |row| row.get(0))?;
            if violations != 0 {
                return Err(IndexError::InvalidIndex);
            }
        }
        Ok(())
    }

    pub(crate) fn storage(&self) -> Result<ImmutableVaultStorage<'_>> {
        ImmutableVaultStorage::new(&self.root, &self.vault, &self.gate, self.lease)
            .map_err(|_| IndexError::InvalidEvidence)
    }

    pub(crate) fn identity(archive_id: &str, snapshot_id: &str) -> String {
        format!("capture/{archive_id}/{snapshot_id}")
    }

    /// Identity of one content-addressed inline image of a live capture
    /// (MP-R1-WP09.5 Part E). Sealed as an `Archive` object whose AEAD binding
    /// and keyed filename are separated from capture objects by this prefix
    /// and bound to its conversation, so an asset can never be read through
    /// another conversation or mistaken for capture evidence.
    pub(crate) fn asset_identity(archive_id: &str, name: &str) -> String {
        format!("asset/{archive_id}/{name}")
    }

    /// Map an archive conversation back to its versioned state authority.
    /// Unindexed legacy import types have no provider canonical identity here;
    /// migration/unsupported-provider policy is a separate release gate.
    fn capture_redacted(
        &self,
        authority: &StateStore,
        provider: &str,
        conversation_id: &str,
    ) -> Result<bool> {
        Ok(authority.source_is_redacted(&Self::source_id(provider, conversation_id)?)?)
    }

    fn source_id(provider: &str, conversation_id: &str) -> Result<String> {
        // Unknown/legacy provider types must never bypass source authority.
        // Generic imports have their own explicit, canonical namespace.
        let namespace =
            crate::namespace_for_provider(provider).ok_or(IndexError::InvalidEvidence)?;
        Ok(canonical_source_id(&SourceDescriptor {
            provider,
            source_namespace: namespace,
            source_kind: "conversation",
            key: SourceKey::External(conversation_id),
        })?)
    }

    /// Every forgotten source, read once for a whole list. Fails closed when any
    /// stored tombstone is malformed.
    fn redacted_sources(authority: &StateStore) -> Result<HashSet<String>> {
        Ok(authority.redacted_source_ids()?.into_iter().collect())
    }

    fn require_visible(
        &self,
        authority: &StateStore,
        provider: &str,
        conversation_id: &str,
    ) -> Result<()> {
        if self.capture_redacted(authority, provider, conversation_id)? {
            return Err(IndexError::Revoked);
        }
        Ok(())
    }

    pub fn save(&self, capture: Capture) -> Result<SaveReceipt> {
        crate::vault_import::refuse_reentrant_call()?;
        self.save_internal(capture, false)
    }

    /// Only an explicit owner-consented offline migration may carry legacy
    /// import provenance into the encrypted archive. Ordinary native capture
    /// remains unable to impersonate that source type or a generic import.
    pub fn import_legacy_consented(
        &self,
        _consent: &mind_place_security::vault_migration::ExplicitMigrationConsent,
        capture: Capture,
    ) -> Result<SaveReceipt> {
        crate::vault_import::refuse_reentrant_call()?;
        self.save_internal(capture, true)
    }

    fn save_internal(&self, capture: Capture, migration: bool) -> Result<SaveReceipt> {
        self.save_internal_with_checkpoint(capture, migration, || {})
    }

    // Test checkpoint is invoked under the exact production privacy fence,
    // immediately after authority visibility and before ciphertext publication.
    fn save_internal_with_checkpoint(
        &self,
        mut capture: Capture,
        migration: bool,
        after_visibility_check: impl FnOnce(),
    ) -> Result<SaveReceipt> {
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        if migration {
            validate_stored_capture(&capture)?;
        } else {
            validate_live_capture(&mut capture)?;
        }
        // One shared identity implementation for both stores (archive-core).
        let id = archive_id(&capture.provider, &capture.conversation_id);
        // Part E: a live capture's safe inline raster images become encrypted,
        // content-addressed asset objects, exactly like `ArchiveStore::save`.
        // Every image is verified before anything is written. The browser never
        // supplies an archive path. A consented migration stays byte-exact.
        let mut assets: Vec<(String, Vec<u8>)> = Vec::new();
        if !migration {
            let mut total = 0usize;
            for message in &mut capture.messages {
                for attachment in &mut message.attachments {
                    if attachment.asset_path.is_some() {
                        return Err(IndexError::InvalidEvidence);
                    }
                    if let Some(data) = attachment.data_url.take() {
                        let (name, bytes) =
                            mind_place_archive::decode_inline_image(&data, &attachment.mime_type)?;
                        total = total.saturating_add(bytes.len());
                        if total > mind_place_archive::MAX_INLINE_IMAGE_TOTAL_BYTES {
                            return Err(IndexError::InvalidEvidence);
                        }
                        attachment.asset_path = Some(name.clone());
                        if !assets.iter().any(|(known, _)| known == &name) {
                            assets.push((name, bytes));
                        }
                    }
                }
            }
        }
        // Observation timestamps do not mint a new immutable revision.
        let mut normalized = capture.clone();
        normalized.captured_at.clear();
        let snapshot_id = snapshot_identity(&capture).map_err(|_| IndexError::InvalidEvidence)?;
        let identity = Self::identity(&id, &snapshot_id);
        // Lock order: privacy exclusive -> nested shared writer leases.
        // The writer fence alone is SHARED and cannot serialize redaction.
        // Keep this lock across the visibility check, immutable publication,
        // and catalog commit; redaction takes the same exclusive privacy lock
        // BEFORE it opens a writable state connection.
        let _privacy =
            VaultWriterFence::privacy(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        // New live captures establish canonical owner authority. An explicit
        // offline migration MUST preserve source-state rows byte-for-byte:
        // registration during conversion breaks independently verified legacy
        // SQLite equality. Migrated records can be registered through the
        // trusted owner-state API before owner-authorized redaction.
        if !migration {
            let namespace = crate::namespace_for_provider(&capture.provider)
                .ok_or(IndexError::InvalidEvidence)?;
            authority.register_source(&SourceDescriptor {
                provider: &capture.provider,
                source_namespace: namespace,
                source_kind: "conversation",
                key: SourceKey::External(&capture.conversation_id),
            })?;
        }
        self.require_visible(&authority, &capture.provider, &capture.conversation_id)?;
        after_visibility_check();
        let mut db = self.connection()?;
        if db
            .query_row(
                "SELECT 1 FROM vault_captures WHERE archive_id=?1 AND snapshot_id=?2",
                params![id, snapshot_id],
                |row| row.get::<_, i64>(0),
            )
            .optional()?
            .is_some()
        {
            if !migration {
                let shown = self
                    .fuller_live_copy(&db, &id, &capture)?
                    .unwrap_or_else(|| snapshot_id.clone());
                let tx = db.transaction()?;
                tx.execute(
                    "INSERT INTO vault_current_snapshots(archive_id,snapshot_id)
                     VALUES(?1,?2)
                     ON CONFLICT(archive_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
                    params![id, shown],
                )?;
                self.gate
                    .validate_lease(self.lease)
                    .map_err(|_| IndexError::Revoked)?;
                tx.commit()?;
            }
            return Ok(SaveReceipt {
                ok: true,
                id,
                snapshot_id,
                message_count: capture.messages.len(),
                unchanged: true,
                completeness: capture.completeness,
                warnings: capture.warnings,
            });
        }
        let payload = serde_json::to_vec(&capture).map_err(|_| IndexError::InvalidEvidence)?;
        if payload.len() > MAX_CAPTURE_BYTES {
            return Err(IndexError::InvalidEvidence);
        }
        let storage = self.storage()?;
        // Assets are published before the capture that references them, so a
        // committed revision never points at a missing image. Identical bytes
        // adopt the existing object; a crash leaves only unreferenced
        // ciphertext that the next identical save adopts.
        for (name, bytes) in &assets {
            storage
                .write_immutable(
                    &self.gate,
                    self.lease,
                    ContentKind::Archive,
                    Self::asset_identity(&id, name).as_bytes(),
                    bytes,
                )
                .map_err(|_| IndexError::InvalidEvidence)?;
        }
        let previous_current_identity = if migration {
            db.query_row(
                "SELECT capture.identity
                 FROM vault_current_snapshots current
                 JOIN vault_captures capture
                   ON capture.archive_id=current.archive_id
                  AND capture.snapshot_id=current.snapshot_id
                 WHERE current.archive_id=?1",
                [&id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        } else {
            None
        };
        if let Err(error) = storage.write_immutable(
            &self.gate,
            self.lease,
            ContentKind::Archive,
            identity.as_bytes(),
            &payload,
        ) {
            let collision = match &error {
                SecurityError::Crypto => true,
                SecurityError::Io(error) => error.kind() == std::io::ErrorKind::AlreadyExists,
                _ => false,
            };
            if !collision {
                return Err(IndexError::InvalidEvidence);
            }
            // A crash can publish immutable evidence before its catalog commit.
            // Adopt only authenticated, identical normalized content; retain the
            // original observation timestamp and never replace the raw object.
            let previous = storage
                .read(
                    &self.gate,
                    self.lease,
                    ContentKind::Archive,
                    identity.as_bytes(),
                )
                .map_err(|_| IndexError::InvalidEvidence)?;
            let original: Capture =
                serde_json::from_slice(&previous).map_err(|_| IndexError::InvalidEvidence)?;
            validate_stored_capture(&original)?;
            let mut original_normalized = original.clone();
            original_normalized.captured_at.clear();
            if serde_json::to_vec(&original_normalized).map_err(|_| IndexError::InvalidEvidence)?
                != serde_json::to_vec(&normalized).map_err(|_| IndexError::InvalidEvidence)?
            {
                return Err(IndexError::InvalidEvidence);
            }
            capture = original;
        }
        // Evaluate the legacy selection policy against the exact immutable
        // object adopted above, not a retry payload with a different timestamp.
        let preserve_current = if let Some(previous_identity) = previous_current_identity {
            let previous = storage
                .read(
                    &self.gate,
                    self.lease,
                    ContentKind::Archive,
                    previous_identity.as_bytes(),
                )
                .map_err(|_| IndexError::InvalidEvidence)?;
            let prior: Capture =
                serde_json::from_slice(&previous).map_err(|_| IndexError::InvalidEvidence)?;
            validate_stored_capture(&prior)?;
            let prior_time = mind_place_archive::parse_rfc3339(&prior.captured_at)
                .ok_or(IndexError::InvalidEvidence)?;
            let incoming_time = mind_place_archive::parse_rfc3339(&capture.captured_at)
                .ok_or(IndexError::InvalidEvidence)?;
            matches!(
                prior.capture_method.as_str(),
                "manual-dom" | "automatic-dom"
            ) || prior_time >= incoming_time
        } else {
            false
        };
        // A live save shows the fullest copy that still holds everything just
        // saved, so a small automatic save never hides a longer manual one.
        let shown = if migration {
            snapshot_id.clone()
        } else {
            self.fuller_live_copy(&db, &id, &capture)?
                .unwrap_or_else(|| snapshot_id.clone())
        };
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO vault_captures(
                archive_id,snapshot_id,identity,provider,conversation_id,title,source_url,
                captured_at,message_count,completeness,warnings_json
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                id,
                snapshot_id,
                identity,
                capture.provider,
                capture.conversation_id,
                capture.title,
                capture.source_url,
                capture.captured_at,
                capture.messages.len() as i64,
                capture.completeness,
                serde_json::to_string(&capture.warnings)
                    .map_err(|_| IndexError::InvalidEvidence)?
            ],
        )?;
        // Schema v3: every revision records where it came from and when it was
        // published. A consented migration classifies by the stored method,
        // exactly as the v2 -> v3 backfill does.
        let origin = if migration {
            CaptureOrigin::from_capture_method(&capture.capture_method)
        } else {
            CaptureOrigin::Live
        };
        let counter = Self::next_publication_counter(&tx)?;
        tx.execute(
            "INSERT INTO vault_capture_origin(
                archive_id,snapshot_id,origin,importer_version_number,publication_counter
             ) VALUES(?1,?2,?3,NULL,?4)",
            params![id, snapshot_id, origin.as_str(), counter],
        )?;
        Self::store_chat_date(
            &tx,
            &id,
            &snapshot_id,
            &original_conversation_date(&capture),
        )?;
        // A live or migrated capture is support for its conversation: it is
        // never hidden as superseded (design §6).
        tx.execute("DELETE FROM import_superseded WHERE archive_id=?1", [&id])?;
        if !preserve_current {
            tx.execute(
                "INSERT INTO vault_current_snapshots(archive_id,snapshot_id)
                 VALUES(?1,?2)
                 ON CONFLICT(archive_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
                params![id, shown],
            )?;
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(SaveReceipt {
            ok: true,
            id,
            snapshot_id,
            message_count: capture.messages.len(),
            unchanged: false,
            completeness: capture.completeness,
            warnings: capture.warnings,
        })
    }

    /// The longest stored copy of this chat that has more messages than
    /// `incoming` and holds every one of them, or `None` when `incoming` adds
    /// something no longer copy has. Every copy stays stored either way; this
    /// only decides which one is shown. Imports are never considered, and a
    /// copy that cannot be read is skipped rather than failing the save.
    fn fuller_live_copy(
        &self,
        db: &Connection,
        archive_id: &str,
        incoming: &Capture,
    ) -> Result<Option<String>> {
        let candidates = db
            .prepare(
                "SELECT c.snapshot_id,c.identity FROM vault_captures c
                 JOIN vault_capture_origin o
                   ON o.archive_id=c.archive_id AND o.snapshot_id=c.snapshot_id
                 WHERE c.archive_id=?1 AND c.message_count>?2 AND o.origin<>'import'
                 ORDER BY c.message_count DESC,c.captured_at DESC,c.snapshot_id DESC
                 LIMIT ?3",
            )?
            .query_map(
                params![
                    archive_id,
                    incoming.messages.len() as i64,
                    FULLER_COPY_LOOKBACK
                ],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let storage = self.storage()?;
        for (snapshot_id, identity) in candidates {
            let Ok(bytes) = storage.read(
                &self.gate,
                self.lease,
                ContentKind::Archive,
                identity.as_bytes(),
            ) else {
                continue;
            };
            let Ok(stored) = serde_json::from_slice::<Capture>(bytes.as_slice()) else {
                continue;
            };
            if holds_every_message(&stored, incoming) {
                return Ok(Some(snapshot_id));
            }
        }
        Ok(None)
    }

    pub fn read(&self, archive_id: &str, revision: Option<&str>) -> Result<Conversation> {
        crate::vault_import::refuse_reentrant_call()?;
        self.read_with_checkpoint(archive_id, revision, || {})
    }

    // Test-only checkpoints use the same production shared disclosure fence.
    // Unlike the shared writer fence, this conflicts with source redaction's
    // exclusive privacy transition. The lock is acquired BEFORE opening state.
    fn read_with_checkpoint(
        &self,
        archive_id: &str,
        revision: Option<&str>,
        after_visibility_check: impl FnOnce(),
    ) -> Result<Conversation> {
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        self.read_under_privacy(archive_id, revision, after_visibility_check)
    }

    // The caller must already hold privacy_reader. Used by export/assets to
    // avoid a second shared lock after an exclusive writer has queued.
    fn read_under_privacy(
        &self,
        archive_id: &str,
        revision: Option<&str>,
        after_visibility_check: impl FnOnce(),
    ) -> Result<Conversation> {
        let authority = self.open_state_store()?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let db = self.connection()?;
        let mut statement = db.prepare(
            "SELECT snapshot_id,identity,provider,conversation_id,title,source_url,
                    captured_at,message_count,completeness,warnings_json
             FROM vault_captures
             WHERE archive_id=?1
               AND (
                 (?2 IS NOT NULL AND snapshot_id=?2)
                 OR (?2 IS NULL AND snapshot_id=(
                    SELECT snapshot_id FROM vault_current_snapshots WHERE archive_id=?1
                 ))
               )
             LIMIT 1",
        )?;
        let row = statement
            .query_row(params![archive_id, revision], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, String>(5)?,
                    r.get::<_, String>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, String>(8)?,
                    r.get::<_, String>(9)?,
                ))
            })
            .optional()?
            .ok_or(IndexError::InvalidEvidence)?;
        // Direct archive-id + revision fetch cannot bypass logical redaction.
        // Hold privacy_reader through decrypt, validation and the return handoff.
        self.require_visible(&authority, &row.2, &row.3)?;
        after_visibility_check();
        let snapshot_count: i64 = db.query_row(
            "SELECT count(*) FROM vault_captures WHERE archive_id=?1",
            [archive_id],
            |r| r.get(0),
        )?;
        let bytes = self
            .storage()?
            .read(
                &self.gate,
                self.lease,
                ContentKind::Archive,
                row.1.as_bytes(),
            )
            .map_err(|_| IndexError::InvalidEvidence)?;
        let capture: Capture =
            serde_json::from_slice(bytes.as_slice()).map_err(|_| IndexError::InvalidEvidence)?;
        validate_stored_capture(&capture)?;
        if capture.provider != row.2
            || capture.conversation_id != row.3
            || capture.title != row.4
            || capture.source_url != row.5
            || capture.captured_at != row.6
            || capture.messages.len() as i64 != row.7
            || capture.completeness != row.8
            || Self::identity(archive_id, &row.0) != row.1
        {
            return Err(IndexError::InvalidEvidence);
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let warnings: Vec<String> =
            serde_json::from_str(&row.9).map_err(|_| IndexError::InvalidEvidence)?;
        if capture.warnings != warnings {
            return Err(IndexError::InvalidEvidence);
        }
        let summary = ConversationSummary {
            id: archive_id.to_owned(),
            conversation_id: row.3,
            provider: row.2,
            title: row.4,
            source_url: row.5,
            conversation_date: original_conversation_date(&capture).0,
            date_source: original_conversation_date(&capture).1,
            captured_at: row.6,
            message_count: capture.messages.len(),
            snapshot_count: snapshot_count as usize,
            completeness: capture.completeness.clone(),
            warnings,
        };
        Ok(Conversation {
            summary,
            capture,
            snapshot_id: row.0,
        })
    }

    pub(crate) fn select_current_snapshot(
        &self,
        archive_id: &str,
        snapshot_id: &str,
    ) -> Result<()> {
        let valid = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        };
        if !valid(archive_id) || !valid(snapshot_id) {
            return Err(IndexError::InvalidEvidence);
        }
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let mut db = self.connection()?;
        let exists: Option<i64> = db
            .query_row(
                "SELECT 1 FROM vault_captures WHERE archive_id=?1 AND snapshot_id=?2",
                params![archive_id, snapshot_id],
                |row| row.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Err(IndexError::InvalidEvidence);
        }
        let tx = db.transaction()?;
        tx.execute(
            "INSERT INTO vault_current_snapshots(archive_id,snapshot_id)
             VALUES(?1,?2)
             ON CONFLICT(archive_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
            params![archive_id, snapshot_id],
        )?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(())
    }

    /// A vault export stays in owner memory. The caller can explicitly copy or
    /// save it using the desktop UI; never silently create a plaintext file.
    /// Pictures stay in the vault. The text says at each place that one was
    /// left out, so an export never looks complete when it is not (U3).
    pub fn export_markdown(
        &self,
        archive_id: &str,
        revision: Option<&str>,
    ) -> Result<ExportResult> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let mut conversation = self.read_under_privacy(archive_id, revision, || {})?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        self.require_visible(
            &authority,
            &conversation.capture.provider,
            &conversation.capture.conversation_id,
        )?;
        for message in &mut conversation.capture.messages {
            for attachment in &mut message.attachments {
                if attachment.asset_path.take().is_some() {
                    attachment.unavailable_reason = Some(
                        "picture left out of this file; it is still in your Mind Place archive"
                            .into(),
                    );
                }
            }
        }
        let rendered = markdown(&conversation.capture);
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(ExportResult {
            path: String::new(),
            markdown: rendered,
        })
    }

    pub fn asset(&self, archive_id: &str, name: &str) -> Result<AssetResult> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let valid_hash = |value: &str| {
            value.len() == 64
                && value
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        };
        let (hash, extension) = name.split_once('.').ok_or(IndexError::InvalidEvidence)?;
        if !valid_hash(archive_id)
            || !valid_hash(hash)
            || !matches!(extension, "png" | "jpg" | "gif" | "webp")
        {
            return Err(IndexError::InvalidEvidence);
        }
        // Ownership comes from the catalog, not from parsing the whole chat: the
        // chat must exist and be visible, and the encrypted picture is bound to
        // this exact archive ID and name (`asset_identity`), so the name of
        // another chat's picture never opens here.
        let authority = self.open_state_store()?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let (provider, conversation_id): (String, String) = self
            .connection()?
            .query_row(
                "SELECT c.provider,c.conversation_id FROM vault_captures c
                 JOIN vault_current_snapshots current
                   ON current.archive_id=c.archive_id
                  AND current.snapshot_id=c.snapshot_id
                 WHERE c.archive_id=?1",
                [archive_id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?
            .ok_or(IndexError::InvalidEvidence)?;
        self.require_visible(&authority, &provider, &conversation_id)?;
        let storage = self.storage()?;
        // Live captures (Part E) keep their images as vault asset objects;
        // migrated legacy captures keep them in the raw legacy inventory.
        let identity = Self::asset_identity(archive_id, name);
        if storage
            .contains(
                &self.gate,
                self.lease,
                ContentKind::Archive,
                identity.as_bytes(),
            )
            .map_err(|_| IndexError::InvalidEvidence)?
        {
            let bytes = storage
                .read(
                    &self.gate,
                    self.lease,
                    ContentKind::Archive,
                    identity.as_bytes(),
                )
                .map_err(|_| IndexError::InvalidEvidence)?;
            let image = mind_place_archive::verified_image_asset(name, &bytes)?;
            self.gate
                .validate_lease(self.lease)
                .map_err(|_| IndexError::Revoked)?;
            return Ok(image);
        }
        let inventory = crate::vault_legacy_objects::RawLegacyInventory::read(
            &self.root,
            &self.vault,
            &storage,
            &self.gate,
            self.lease,
        )
        .map_err(|_| IndexError::InvalidEvidence)?
        .ok_or(IndexError::InvalidEvidence)?;
        let relative = format!("archive-v1/conversations/{archive_id}/assets/{name}");
        let bytes = inventory
            .read_file(&relative, &storage, &self.gate, self.lease)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let image = mind_place_archive::verified_image_asset(name, &bytes)?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(image)
    }

    /// Sidebar search remains capped; the FTS reindexer instead requests a
    /// complete cursor-paged inventory from one stable SQLCipher read snapshot.
    pub fn list(&self, query: &str) -> Result<Vec<ConversationSummary>> {
        self.list_catalog(query, false)
    }

    pub(crate) fn list_complete_for_index(&self) -> Result<Vec<ConversationSummary>> {
        self.list_catalog("", true)
    }

    fn list_catalog(&self, query: &str, complete: bool) -> Result<Vec<ConversationSummary>> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        if query.len() > 1024 {
            return Err(IndexError::InvalidQuery);
        }
        let authority = self.open_state_store()?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let mut db = self.connection()?;
        // One transaction prevents page drift while a concurrent capture appends
        // or updates a conversation between keyset pages.
        let tx = db.transaction()?;
        let result = Self::catalog_rows(&tx, query, complete)?;
        // Hide even historical catalogue titles and metadata for a redacted
        // source; the complete reindex inventory drops these derived rows.
        let redacted = Self::redacted_sources(&authority)?;
        let mut filtered = Vec::with_capacity(result.len());
        for summary in result {
            let source_id = Self::source_id(&summary.provider, &summary.conversation_id)?;
            if !redacted.contains(&source_id) {
                filtered.push(summary);
            }
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        // Only the library list shows chat dates; the index inventory does not.
        if !complete {
            let pending = self.pending_chat_dates(&db, &mut filtered)?;
            // Captures must not wait while older copies are decrypted. The
            // privacy reader stays held, so none of them can be forgotten here.
            drop(db);
            drop(_writer);
            self.read_chat_dates(pending, &mut filtered)?;
        }
        Ok(filtered)
    }

    /// Fill stored dates and return, for every other row, the stored copies
    /// (current first) that have to be read to find one.
    fn pending_chat_dates(
        &self,
        db: &Connection,
        rows: &mut [ConversationSummary],
    ) -> Result<Vec<(usize, Vec<ChatCopy>)>> {
        let position: HashMap<String, usize> = rows
            .iter()
            .enumerate()
            .map(|(index, row)| (row.id.clone(), index))
            .collect();
        let mut copies: HashMap<usize, Vec<ChatCopy>> = HashMap::new();
        let mut statement = db.prepare(
            "SELECT c.archive_id,c.snapshot_id,c.identity,
                    d.archive_id IS NOT NULL,d.chat_date,d.date_source
             FROM vault_captures c
             JOIN vault_current_snapshots current ON current.archive_id=c.archive_id
             LEFT JOIN vault_chat_dates d
               ON d.archive_id=c.archive_id AND d.snapshot_id=c.snapshot_id
             ORDER BY c.archive_id,(c.snapshot_id=current.snapshot_id) DESC,
                      c.captured_at DESC,c.snapshot_id DESC",
        )?;
        let mut found = statement.query([])?;
        while let Some(row) = found.next()? {
            let Some(index) = position.get(row.get_ref(0)?.as_str().unwrap_or_default()) else {
                continue;
            };
            let known: bool = row.get(3)?;
            let entry = copies.entry(*index).or_default();
            if entry.len() < CHAT_DATE_LOOKBACK {
                entry.push(ChatCopy {
                    snapshot_id: row.get(1)?,
                    identity: row.get(2)?,
                    date: known.then_some((row.get(4)?, row.get(5)?)),
                });
            }
        }
        let mut pending = Vec::new();
        for (index, copies) in copies {
            let mut unread = false;
            for copy in &copies {
                match &copy.date {
                    None => {
                        unread = true;
                        break;
                    }
                    Some((date, source)) if date.is_some() => {
                        rows[index].conversation_date = date.clone();
                        rows[index].date_source = source.clone();
                        break;
                    }
                    Some(_) => {}
                }
            }
            if unread {
                pending.push((index, copies));
            }
        }
        Ok(pending)
    }

    /// Copies saved before the date was stored (or imported) are read once, and
    /// the result is kept in the encrypted catalog.
    fn read_chat_dates(
        &self,
        pending: Vec<(usize, Vec<ChatCopy>)>,
        rows: &mut [ConversationSummary],
    ) -> Result<()> {
        if pending.is_empty() {
            return Ok(());
        }
        let storage = self.storage()?;
        let mut learned = Vec::new();
        for (index, copies) in pending {
            for copy in copies {
                let date = match copy.date {
                    Some(date) => date,
                    None => {
                        self.gate
                            .validate_lease(self.lease)
                            .map_err(|_| IndexError::Revoked)?;
                        let capture = storage
                            .read(
                                &self.gate,
                                self.lease,
                                ContentKind::Archive,
                                copy.identity.as_bytes(),
                            )
                            .ok()
                            .and_then(|bytes| {
                                serde_json::from_slice::<Capture>(bytes.as_slice()).ok()
                            });
                        // A damaged copy leaves this chat undated in the list;
                        // opening it still fails closed in `read`.
                        let Some(capture) = capture else {
                            break;
                        };
                        let date = original_conversation_date(&capture);
                        learned.push((rows[index].id.clone(), copy.snapshot_id, date.clone()));
                        date
                    }
                };
                if date.0.is_some() {
                    (rows[index].conversation_date, rows[index].date_source) = date;
                    break;
                }
            }
        }
        if !learned.is_empty() {
            use rusqlite::ErrorCode::{DatabaseBusy, DatabaseLocked, DiskFull, ReadOnly};
            match self.store_learned_dates(&learned) {
                // A derived cache that cannot be written now is learned again
                // next time. Damage, Lock and every other error still fail.
                Err(IndexError::Sql(error))
                    if matches!(
                        error.sqlite_error_code(),
                        Some(DatabaseBusy | DatabaseLocked | DiskFull | ReadOnly)
                    ) =>
                {
                    self.gate
                        .validate_lease(self.lease)
                        .map_err(|_| IndexError::Revoked)?;
                }
                stored => stored?,
            }
        }
        Ok(())
    }

    fn store_learned_dates(&self, learned: &[(String, String, ChatDate)]) -> Result<()> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (archive_id, snapshot_id, date) in learned {
            Self::store_chat_date(&tx, archive_id, snapshot_id, date)?;
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(())
    }

    fn store_chat_date(
        db: &Connection,
        archive_id: &str,
        snapshot_id: &str,
        date: &ChatDate,
    ) -> Result<()> {
        db.prepare_cached(
            "INSERT OR IGNORE INTO vault_chat_dates(archive_id,snapshot_id,chat_date,date_source)
             VALUES(?1,?2,?3,?4)",
        )?
        .execute(params![archive_id, snapshot_id, date.0, date.1])?;
        Ok(())
    }

    /// PERF-1: identities of every visible chat (or only `only`) and its stored
    /// copies, straight from the catalog. Nothing is decrypted but the catalog.
    pub(crate) fn inventory_for_index(
        &self,
        only: Option<&str>,
    ) -> Result<Vec<crate::ArchiveInventory>> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let redacted = Self::redacted_sources(&authority)?;
        let db = self.connection()?;
        let mut statement = db.prepare(
            "SELECT c.archive_id,c.provider,c.conversation_id,current.snapshot_id,c.snapshot_id
             FROM vault_captures c
             JOIN vault_current_snapshots current ON current.archive_id=c.archive_id
             WHERE (?1 IS NULL OR c.archive_id=?1)
               AND NOT EXISTS (
                   SELECT 1 FROM import_superseded s WHERE s.archive_id=c.archive_id)
             ORDER BY c.archive_id",
        )?;
        let mut rows = statement.query([only])?;
        let mut out: Vec<crate::ArchiveInventory> = Vec::new();
        while let Some(row) = rows.next()? {
            let archive_id: String = row.get(0)?;
            let snapshot_id: String = row.get(4)?;
            match out.last_mut() {
                Some(chat) if chat.archive_id == archive_id => {
                    chat.snapshots.insert(snapshot_id);
                }
                _ => out.push(crate::ArchiveInventory {
                    archive_id,
                    provider: row.get(1)?,
                    conversation_id: row.get(2)?,
                    current: row.get(3)?,
                    snapshots: [snapshot_id].into(),
                }),
            }
        }
        let mut visible = Vec::with_capacity(out.len());
        for chat in out {
            if !redacted.contains(&Self::source_id(&chat.provider, &chat.conversation_id)?) {
                visible.push(chat);
            }
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(visible)
    }

    fn catalog_rows(
        db: &Connection,
        query: &str,
        complete: bool,
    ) -> Result<Vec<ConversationSummary>> {
        const PAGE_SIZE: i64 = 512;
        const SIDEBAR_LIMIT: i64 = 10_000;
        let page_size = if complete { PAGE_SIZE } else { SIDEBAR_LIMIT };
        let needle = query.to_lowercase();
        let mut cursor: Option<(String, String)> = None;
        let mut results = Vec::new();
        loop {
            let mut statement = db.prepare(
                "SELECT c.archive_id,c.conversation_id,c.provider,c.title,c.source_url,
                        c.captured_at,c.message_count,c.completeness,c.warnings_json,
                        (SELECT count(*) FROM vault_captures WHERE archive_id=c.archive_id)
                 FROM vault_captures c
                 JOIN vault_current_snapshots current
                   ON current.archive_id=c.archive_id
                  AND current.snapshot_id=c.snapshot_id
                 WHERE NOT EXISTS (
                       SELECT 1 FROM import_superseded s WHERE s.archive_id=c.archive_id)
                   AND (?1 IS NULL OR c.captured_at < ?1
                      OR (c.captured_at = ?1 AND c.archive_id < ?2))
                 ORDER BY c.captured_at DESC,c.archive_id DESC LIMIT ?3",
            )?;
            let rows = statement.query_map(
                params![
                    cursor.as_ref().map(|pair| pair.0.as_str()),
                    cursor.as_ref().map(|pair| pair.1.as_str()),
                    page_size
                ],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, i64>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, i64>(9)?,
                    ))
                },
            )?;
            let mut scanned = 0i64;
            for row in rows {
                let row = row?;
                scanned += 1;
                cursor = Some((row.5.clone(), row.0.clone()));
                if !needle.is_empty()
                    && !row.3.to_lowercase().contains(&needle)
                    && !row.2.contains(&needle)
                    && !row.1.contains(&needle)
                {
                    continue;
                }
                let warnings: Vec<String> =
                    serde_json::from_str(&row.8).map_err(|_| IndexError::InvalidEvidence)?;
                results.push(ConversationSummary {
                    id: row.0,
                    conversation_id: row.1,
                    provider: row.2,
                    title: row.3,
                    source_url: row.4,
                    captured_at: row.5,
                    message_count: row.6 as usize,
                    completeness: row.7,
                    warnings,
                    snapshot_count: row.9 as usize,
                    conversation_date: None,
                    date_source: None,
                });
            }
            if !complete || scanned < page_size {
                break;
            }
        }
        Ok(results)
    }

    /// Explicit owner-requested online portable backup. Never runs in the
    /// native capture host or a remote connector; the desktop owns the lease.
    pub fn online_backup(
        &self,
        destination: &Path,
        generation: u64,
    ) -> Result<mind_place_security::vault_backup::BackupMetadata> {
        crate::vault_import::refuse_reentrant_call()?;
        crate::vault_online_backup::VaultOnlineBackup::create(
            &self.gate,
            self.lease,
            &self.vault,
            &self.root,
            destination,
            generation,
        )
    }

    /// Backup/restore validation must walk every immutable revision, including
    /// non-current captures, without recreating or trusting a missing catalog,
    /// and check done/intent-only import objects (design §8).
    pub(crate) fn verify_backup_catalog(
        root: &Path,
        vault: &CryptoVault,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<BackupCatalogObjects> {
        let path = root.join("archive-index.sqlite3");
        if !path.exists() {
            return if Self::archive_objects_present(root)? {
                Err(IndexError::InvalidEvidence)
            } else {
                Ok(BackupCatalogObjects::default())
            };
        }
        let derived = vault
            .derived_key(gate, lease, b"archive-index/sqlcipher/v1")
            .map_err(|_| IndexError::Revoked)?;
        let mut raw = [0u8; 32];
        raw.copy_from_slice(derived.as_ref());
        let key = CipherKey::new(raw, gate, lease);
        raw.zeroize();
        // This is an unpublished snapshot. A read-only WAL reader leaves
        // empty WAL/SHM sidecars behind; a writable pager closes/checkpoints
        // them before the snapshot's quiescent packaging/publication step.
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        key.unlock(&db)?;
        let storage = ImmutableVaultStorage::new(root, vault, gate, lease)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let mut origin_of = |archive_id: &str, snapshot_id: &str| {
            Self::stored_origin(&storage, gate, lease, archive_id, snapshot_id)
        };
        Self::ensure_schema(&mut db, root, &mut origin_of)
            .map_err(|_| IndexError::InvalidEvidence)?;
        Self::integrity(&db).map_err(|_| IndexError::InvalidEvidence)?;
        let mut expected = BackupCatalogObjects::default();
        let mut verified_assets = std::collections::HashSet::new();
        {
            let mut statement = db.prepare("SELECT archive_id,snapshot_id,identity,provider,conversation_id,title,source_url,captured_at,message_count,completeness,warnings_json FROM vault_captures ORDER BY archive_id,snapshot_id")?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                gate.validate_lease(lease)
                    .map_err(|_| IndexError::Revoked)?;
                let id: String = row.get(0)?;
                let snapshot: String = row.get(1)?;
                let identity: String = row.get(2)?;
                if identity != Self::identity(&id, &snapshot) {
                    return Err(IndexError::InvalidEvidence);
                }
                let object_name = vault
                    .storage_name(gate, lease, ContentKind::Archive, identity.as_bytes())
                    .map_err(|_| IndexError::InvalidEvidence)?;
                if !expected.archive.insert(object_name) {
                    return Err(IndexError::InvalidEvidence);
                }
                let bytes = storage
                    .read(gate, lease, ContentKind::Archive, identity.as_bytes())
                    .map_err(|_| IndexError::InvalidEvidence)?;
                let capture: Capture =
                    serde_json::from_slice(&bytes).map_err(|_| IndexError::InvalidEvidence)?;
                validate_stored_capture(&capture)?;
                let expected_id = archive_id(&capture.provider, &capture.conversation_id);
                let expected_snapshot =
                    snapshot_identity(&capture).map_err(|_| IndexError::InvalidEvidence)?;
                let warnings: Vec<String> = serde_json::from_str(&row.get::<_, String>(10)?)
                    .map_err(|_| IndexError::InvalidEvidence)?;
                // Part E asset objects of this revision are expected objects
                // too, so the exact object-tree check still rejects any
                // unreferenced ciphertext. A LIVE capture owns its image
                // objects: each referenced asset must exist, decrypt and
                // verify against its content-addressed name, or the backup is
                // rejected. Migrated legacy images live in the raw legacy
                // inventory and are listed and verified by it instead.
                let origin: Option<String> = db
                    .query_row(
                        "SELECT origin FROM vault_capture_origin
                         WHERE archive_id=?1 AND snapshot_id=?2",
                        params![id, snapshot],
                        |row| row.get(0),
                    )
                    .optional()?;
                let live = origin.as_deref() == Some("live");
                for message in &capture.messages {
                    for attachment in &message.attachments {
                        let Some(name) = &attachment.asset_path else {
                            continue;
                        };
                        let asset = Self::asset_identity(&id, name);
                        let asset_object = vault
                            .storage_name(gate, lease, ContentKind::Archive, asset.as_bytes())
                            .map_err(|_| IndexError::InvalidEvidence)?;
                        if live {
                            if !verified_assets.insert(asset_object.clone()) {
                                continue;
                            }
                            // `read` fails closed on a missing object and on
                            // ciphertext that does not authenticate.
                            let bytes = storage
                                .read(gate, lease, ContentKind::Archive, asset.as_bytes())
                                .map_err(|_| IndexError::InvalidEvidence)?;
                            mind_place_archive::verified_image_asset(name, &bytes)
                                .map_err(|_| IndexError::InvalidEvidence)?;
                            expected.archive.insert(asset_object);
                        } else if storage
                            .contains(gate, lease, ContentKind::Archive, asset.as_bytes())
                            .map_err(|_| IndexError::InvalidEvidence)?
                        {
                            expected.archive.insert(asset_object);
                        }
                    }
                }
                if id != expected_id
                    || snapshot != expected_snapshot
                    || capture.provider != row.get::<_, String>(3)?
                    || capture.conversation_id != row.get::<_, String>(4)?
                    || capture.title != row.get::<_, String>(5)?
                    || capture.source_url != row.get::<_, String>(6)?
                    || capture.captured_at != row.get::<_, String>(7)?
                    || capture.messages.len() as i64 != row.get::<_, i64>(8)?
                    || capture.completeness != row.get::<_, String>(9)?
                    || capture.warnings != warnings
                {
                    return Err(IndexError::InvalidEvidence);
                }
            }
        }
        // Done rows (outcome other than source-removed) require both raw and
        // evidence objects.
        let mut verified_raw = std::collections::HashSet::new();
        {
            let mut statement = db.prepare(
                "SELECT DISTINCT e.evidence_id, e.payload_sha256, e.payload_bytes,
                        e.manifest_sha256, e.member_path, e.member_sha256, e.offset, e.length
                 FROM import_items_done d
                 JOIN import_evidence e ON e.evidence_id = d.evidence_id
                 WHERE d.outcome <> 'source-removed'
                 ORDER BY e.evidence_id",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                gate.validate_lease(lease)
                    .map_err(|_| IndexError::Revoked)?;
                let evidence_id: String = row.get(0)?;
                let payload_sha256: String = row.get(1)?;
                let payload_bytes: i64 = row.get(2)?;
                let manifest_sha256: String = row.get(3)?;
                let member_path: String = row.get(4)?;
                let member_sha256: String = row.get(5)?;
                let offset: i64 = row.get(6)?;
                let length: i64 = row.get(7)?;
                if payload_bytes < 0 || offset < 0 || length < 0 {
                    return Err(IndexError::InvalidEvidence);
                }
                let ev_name = vault
                    .storage_name(
                        gate,
                        lease,
                        ContentKind::ImportEvidence,
                        evidence_id.as_bytes(),
                    )
                    .map_err(|_| IndexError::InvalidEvidence)?;
                expected.evidence_required.insert(ev_name);
                let ev_bytes = storage
                    .read(
                        gate,
                        lease,
                        ContentKind::ImportEvidence,
                        evidence_id.as_bytes(),
                    )
                    .map_err(|_| IndexError::InvalidEvidence)?;
                let facts: BackupEvidenceFacts =
                    serde_json::from_slice(&ev_bytes).map_err(|_| IndexError::InvalidEvidence)?;
                if facts.schema_version != 1
                    || facts.evidence_id != evidence_id
                    || facts.manifest_sha256 != manifest_sha256
                    || facts.member_path != member_path
                    || facts.member_sha256 != member_sha256
                    || facts.offset != offset as u64
                    || facts.length != length as u64
                    || facts.payload_sha256 != payload_sha256
                    || facts.payload_bytes != payload_bytes as u64
                {
                    return Err(IndexError::InvalidEvidence);
                }
                let raw_name = vault
                    .storage_name(
                        gate,
                        lease,
                        ContentKind::ImportRaw,
                        payload_sha256.as_bytes(),
                    )
                    .map_err(|_| IndexError::InvalidEvidence)?;
                expected.raw_required.insert(raw_name);
                if verified_raw.insert(payload_sha256.clone()) {
                    let raw_bytes = storage
                        .read(
                            gate,
                            lease,
                            ContentKind::ImportRaw,
                            payload_sha256.as_bytes(),
                        )
                        .map_err(|_| IndexError::InvalidEvidence)?;
                    if raw_bytes.len() as u64 != payload_bytes as u64
                        || format!("{:x}", Sha256::digest(&raw_bytes)) != payload_sha256
                    {
                        return Err(IndexError::InvalidEvidence);
                    }
                }
            }
        }
        // Intent-only rows (no done row) allow optional objects from a crash
        // between intent and commit without failing backup or restore.
        {
            let mut statement = db.prepare(
                "SELECT DISTINCT i.evidence_id, i.payload_sha256
                 FROM import_intents i
                 WHERE NOT EXISTS (
                     SELECT 1 FROM import_items_done d
                     WHERE d.job_key = i.job_key AND d.seq = i.seq
                 )
                 ORDER BY i.evidence_id",
            )?;
            let mut rows = statement.query([])?;
            while let Some(row) = rows.next()? {
                gate.validate_lease(lease)
                    .map_err(|_| IndexError::Revoked)?;
                let evidence_id: String = row.get(0)?;
                let payload_sha256: String = row.get(1)?;
                let ev_name = vault
                    .storage_name(
                        gate,
                        lease,
                        ContentKind::ImportEvidence,
                        evidence_id.as_bytes(),
                    )
                    .map_err(|_| IndexError::InvalidEvidence)?;
                if !expected.evidence_required.contains(&ev_name)
                    && expected.evidence_optional.insert(ev_name)
                    && storage
                        .contains(
                            gate,
                            lease,
                            ContentKind::ImportEvidence,
                            evidence_id.as_bytes(),
                        )
                        .map_err(|_| IndexError::InvalidEvidence)?
                {
                    let ev_bytes = storage
                        .read(
                            gate,
                            lease,
                            ContentKind::ImportEvidence,
                            evidence_id.as_bytes(),
                        )
                        .map_err(|_| IndexError::InvalidEvidence)?;
                    let facts: BackupEvidenceFacts = serde_json::from_slice(&ev_bytes)
                        .map_err(|_| IndexError::InvalidEvidence)?;
                    if facts.schema_version != 1
                        || facts.evidence_id != evidence_id
                        || facts.payload_sha256 != payload_sha256
                    {
                        return Err(IndexError::InvalidEvidence);
                    }
                }
                let raw_name = vault
                    .storage_name(
                        gate,
                        lease,
                        ContentKind::ImportRaw,
                        payload_sha256.as_bytes(),
                    )
                    .map_err(|_| IndexError::InvalidEvidence)?;
                if !expected.raw_required.contains(&raw_name)
                    && expected.raw_optional.insert(raw_name)
                    && verified_raw.insert(payload_sha256.clone())
                    && storage
                        .contains(
                            gate,
                            lease,
                            ContentKind::ImportRaw,
                            payload_sha256.as_bytes(),
                        )
                        .map_err(|_| IndexError::InvalidEvidence)?
                {
                    let raw_bytes = storage
                        .read(
                            gate,
                            lease,
                            ContentKind::ImportRaw,
                            payload_sha256.as_bytes(),
                        )
                        .map_err(|_| IndexError::InvalidEvidence)?;
                    if format!("{:x}", Sha256::digest(&raw_bytes)) != payload_sha256 {
                        return Err(IndexError::InvalidEvidence);
                    }
                }
            }
        }
        Ok(expected)
    }

    /// Backups exclude `import-spool/`, so any restored job still in `staging`
    /// or `verified` transitions to `restage_required` before publication (§8).
    pub(crate) fn mark_restored_import_jobs(
        root: &Path,
        vault: &CryptoVault,
        gate: &SecurityGate,
        lease: UnlockLease,
    ) -> Result<()> {
        let path = root.join("archive-index.sqlite3");
        if !path.exists() {
            return Ok(());
        }
        let derived = vault
            .derived_key(gate, lease, b"archive-index/sqlcipher/v1")
            .map_err(|_| IndexError::Revoked)?;
        let mut raw = [0u8; 32];
        raw.copy_from_slice(derived.as_ref());
        let key = CipherKey::new(raw, gate, lease);
        raw.zeroize();
        let mut db = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        key.unlock(&db)?;
        let pending: i64 = db.query_row(
            "SELECT count(*) FROM import_jobs WHERE phase IN ('staging','verified')",
            [],
            |row| row.get(0),
        )?;
        if pending == 0 {
            return Ok(());
        }
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM import_staged WHERE job_key IN (
                SELECT job_key FROM import_jobs WHERE phase IN ('staging','verified')
             )",
            [],
        )?;
        tx.execute(
            "UPDATE import_jobs SET phase='restage_required'
             WHERE phase IN ('staging','verified')",
            [],
        )?;
        gate.validate_lease(lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Self::integrity(&db).map_err(|_| IndexError::InvalidEvidence)?;
        Ok(())
    }

    pub fn snapshots(&self, archive_id: &str) -> Result<Vec<SnapshotSummary>> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let db = self.connection()?;
        let identity: Option<(String, String)> = db
            .query_row(
                "SELECT provider,conversation_id FROM vault_captures
             WHERE archive_id=?1 LIMIT 1",
                [archive_id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?;
        if let Some((provider, conversation_id)) = identity {
            self.require_visible(&authority, &provider, &conversation_id)?;
        }
        let mut statement = db.prepare(
            "SELECT snapshot_id,captured_at,message_count,completeness
             FROM vault_captures WHERE archive_id=?1 ORDER BY captured_at DESC",
        )?;
        let rows = statement.query_map([archive_id], |row| {
            Ok(SnapshotSummary {
                snapshot_id: row.get(0)?,
                captured_at: row.get(1)?,
                message_count: row.get::<_, i64>(2)? as usize,
                completeness: row.get(3)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// MP-UI2-BG-02: the archive chats behind a memory the owner can see.
    /// Read-only and bounded (see `StateStore::memory_evidence_conversations`).
    /// A chat that is redacted, superseded by an import, not in this vault or
    /// recorded under a foreign namespace is left out, exactly like an unknown
    /// one. Returns catalogue metadata only: no messages and no excerpt.
    pub fn memory_evidence_chats(&self, claim_id: &str) -> Result<Vec<MemoryEvidenceChat>> {
        self.evidence_chats(|authority| authority.memory_evidence_conversations(claim_id))
    }

    /// MP-UI2-05: the archive chats behind one accepted Constellation node,
    /// with the same rules as `memory_evidence_chats` (see
    /// `StateStore::curated_node_evidence_conversations`).
    pub fn curated_node_chats(&self, node_key: &str) -> Result<Vec<MemoryEvidenceChat>> {
        self.evidence_chats(|authority| authority.curated_node_evidence_conversations(node_key))
    }

    /// MP-R1-WP05A Part B: catalogue metadata (title, provider, saved time) for
    /// chats inside one staged draft package. Desktop owner review only, never
    /// exposed over MCP. Redacted, superseded, foreign-namespace, and non-staged
    /// entries are skipped like unknown ones. No message text or excerpts.
    pub fn staged_package_chats(&self, generation_id: &str) -> Result<Vec<StagedPackageChat>> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let wanted = authority.staged_package_conversations(generation_id)?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let db = self.connection()?;
        let mut chats = Vec::with_capacity(wanted.len());
        for entry in wanted {
            if crate::namespace_for_provider(&entry.provider)
                != Some(entry.source_namespace.as_str())
            {
                continue;
            }
            if self.capture_redacted(&authority, &entry.provider, &entry.conversation_id)? {
                continue;
            }
            let id = archive_id(&entry.provider, &entry.conversation_id);
            let row = db
                .query_row(
                    "SELECT c.provider,c.title,c.captured_at
                     FROM vault_captures c
                     JOIN vault_current_snapshots current
                       ON current.archive_id=c.archive_id
                      AND current.snapshot_id=c.snapshot_id
                     WHERE c.archive_id=?1
                       AND NOT EXISTS (
                           SELECT 1 FROM import_superseded s WHERE s.archive_id=c.archive_id)",
                    [&id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                        ))
                    },
                )
                .optional()?;
            let Some((provider, title, captured_at)) = row else {
                continue;
            };
            chats.push(StagedPackageChat {
                source_id: entry.source_id,
                provider,
                title,
                captured_at,
            });
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(chats)
    }

    fn evidence_chats(
        &self,
        resolve: impl FnOnce(
            &mind_place_state::StateStore,
        ) -> std::result::Result<
            Vec<mind_place_state::MemoryEvidenceConversation>,
            mind_place_state::StateError,
        >,
    ) -> Result<Vec<MemoryEvidenceChat>> {
        crate::vault_import::refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        let authority = self.open_state_store()?;
        let wanted = resolve(&authority)?;
        let _writer =
            VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
        let db = self.connection()?;
        let mut chats = Vec::with_capacity(wanted.len());
        for entry in wanted {
            if crate::namespace_for_provider(&entry.provider)
                != Some(entry.source_namespace.as_str())
            {
                continue;
            }
            if self.capture_redacted(&authority, &entry.provider, &entry.conversation_id)? {
                continue;
            }
            let id = archive_id(&entry.provider, &entry.conversation_id);
            let row = db
                .query_row(
                    "SELECT c.provider,c.title,c.captured_at,c.message_count
                     FROM vault_captures c
                     JOIN vault_current_snapshots current
                       ON current.archive_id=c.archive_id
                      AND current.snapshot_id=c.snapshot_id
                     WHERE c.archive_id=?1
                       AND NOT EXISTS (
                           SELECT 1 FROM import_superseded s WHERE s.archive_id=c.archive_id)",
                    [&id],
                    |r| {
                        Ok((
                            r.get::<_, String>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, String>(2)?,
                            r.get::<_, i64>(3)?,
                        ))
                    },
                )
                .optional()?;
            let Some((provider, title, captured_at, message_count)) = row else {
                continue;
            };
            chats.push(MemoryEvidenceChat {
                id,
                provider,
                title,
                captured_at,
                message_count: message_count.max(0) as usize,
                evidence_kind: entry.evidence_kind,
            });
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        Ok(chats)
    }
}

/// One chat behind a memory (MP-UI2-BG-02). `id` is the archive ID the
/// Archive page already opens; nothing else identifies the source.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct MemoryEvidenceChat {
    pub id: String,
    pub provider: String,
    pub title: String,
    pub captured_at: String,
    pub message_count: usize,
    pub evidence_kind: String,
}

/// Catalogue metadata for one chat in a staged draft package (MP-R1-WP05A
/// Part B). Desktop owner review only, never exposed over MCP. `source_id`
/// joins the row to `StagedGenerationReview.package_members` in memory and is
/// never shown in the UI.
#[derive(Clone, Debug, serde::Serialize, PartialEq, Eq)]
pub struct StagedPackageChat {
    pub source_id: String,
    pub provider: String,
    pub title: String,
    pub captured_at: String,
}

#[cfg(test)]
mod vault_catalog_pagination_tests {
    use super::*;
    #[test]
    fn full_inventory_exceeds_sidebar_limit_without_dropping_old_fts_inputs() {
        let mut db = Connection::open_in_memory().expect("synthetic in-memory catalog");
        db.execute_batch(SCHEMA).expect("create catalog schema");
        db.execute_batch(SCHEMA_V3_TABLES)
            .expect("create v3 catalog tables");
        let tx = db.transaction().expect("begin");
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO vault_captures(archive_id,snapshot_id,identity,provider,
                  conversation_id,title,source_url,captured_at,message_count,completeness,
                  warnings_json) VALUES (?1,?2,?3,'chatgpt',?4,'synthetic','',
                  ?5,1,'complete','[]')",
                )
                .expect("insert");
            for i in 0..10_021usize {
                let id = format!("synthetic-{i:05}");
                let order = format!("2026-01-01T{i:05}");
                stmt.execute(params![
                    id,
                    "snapshot-0",
                    format!("identity-{i:05}"),
                    format!("conversation-{i:05}"),
                    order
                ])
                .expect("insert synthetic row");
            }
        }
        tx.execute(
            "INSERT INTO vault_current_snapshots(archive_id,snapshot_id)
             SELECT archive_id,snapshot_id FROM vault_captures",
            [],
        )
        .expect("populate current pointers");
        tx.commit().expect("commit");
        let sidebar = VaultCaptureStore::catalog_rows(&db, "", false).expect("sidebar");
        assert_eq!(sidebar.len(), 10_000);
        let full = VaultCaptureStore::catalog_rows(&db, "", true).expect("FTS inventory");
        assert_eq!(full.len(), 10_021);
        assert_eq!(full.first().unwrap().id, "synthetic-10020");
        assert_eq!(full.last().unwrap().id, "synthetic-00000");
        let unique: std::collections::HashSet<_> = full.iter().map(|item| &item.id).collect();
        assert_eq!(unique.len(), full.len());
    }
    #[test]
    fn schema_v1_upgrade_backfills_the_latest_current_revision() {
        let home = tempfile::tempdir().unwrap();
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(
            "CREATE TABLE vault_captures(
                archive_id TEXT NOT NULL,
                snapshot_id TEXT NOT NULL,
                captured_at TEXT NOT NULL
             );
             INSERT INTO vault_captures VALUES
                ('synthetic-archive','older','2026-10-28T08:00:00Z'),
                ('synthetic-archive','newer','2026-10-28T09:00:00Z');",
        )
        .unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        db.pragma_update(None, "user_version", 1).unwrap();

        let mut asked = Vec::new();
        VaultCaptureStore::ensure_schema(&mut db, home.path(), &mut |archive, snapshot| {
            asked.push(format!("{archive}/{snapshot}"));
            Ok(if snapshot == "older" {
                CaptureOrigin::Live
            } else {
                CaptureOrigin::Unknown
            })
        })
        .unwrap();

        let version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        let current: String = db
            .query_row(
                "SELECT snapshot_id FROM vault_current_snapshots WHERE archive_id=?1",
                ["synthetic-archive"],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(current, "newer");
        // v1 -> v3 in one step: origins backfilled in captured_at order.
        assert_eq!(
            asked,
            ["synthetic-archive/older", "synthetic-archive/newer"]
        );
        let origins: Vec<(String, String, i64)> = db
            .prepare(
                "SELECT snapshot_id,origin,publication_counter FROM vault_capture_origin
                 ORDER BY publication_counter",
            )
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap();
        assert_eq!(
            origins,
            [
                ("older".to_owned(), "live".to_owned(), 1),
                ("newer".to_owned(), "unknown".to_owned(), 2)
            ]
        );
        let counter: i64 = db
            .query_row(
                "SELECT value FROM catalog_counters WHERE name='publication'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(counter, 2);
    }

    #[test]
    fn failed_origin_backfill_rolls_back_the_whole_migration() {
        let home = tempfile::tempdir().unwrap();
        let mut db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db.execute_batch(
            "INSERT INTO vault_captures VALUES('a','s','capture/a/s','chatgpt','c','t','',
               '2026-10-28T08:00:00Z',1,'complete','[]');
             INSERT INTO vault_current_snapshots VALUES('a','s');",
        )
        .unwrap();
        db.pragma_update(None, "application_id", APPLICATION_ID)
            .unwrap();
        db.pragma_update(None, "user_version", 2).unwrap();
        // A Lock during the backfill surfaces as an error from the reader.
        assert!(
            VaultCaptureStore::ensure_schema(&mut db, home.path(), &mut |_, _| {
                Err(IndexError::Revoked)
            })
            .is_err()
        );
        let version: i64 = db
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap();
        let v3_tables: i64 = db
            .query_row(
                "SELECT count(*) FROM sqlite_master
                 WHERE name IN ('vault_capture_origin','catalog_counters','import_jobs')",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!((version, v3_tables), (2, 0));
        // A later successful open migrates it.
        VaultCaptureStore::ensure_schema(&mut db, home.path(), &mut |_, _| Ok(CaptureOrigin::Live))
            .unwrap();
        VaultCaptureStore::integrity(&db).unwrap();
    }

    #[test]
    fn future_or_foreign_catalog_versions_fail_closed() {
        let home = tempfile::tempdir().unwrap();
        for (version, app) in [(SCHEMA_VERSION + 1, APPLICATION_ID), (2, 0x4d504958)] {
            let mut db = Connection::open_in_memory().unwrap();
            db.execute_batch(SCHEMA).unwrap();
            db.pragma_update(None, "application_id", app).unwrap();
            db.pragma_update(None, "user_version", version).unwrap();
            assert!(matches!(
                VaultCaptureStore::ensure_schema(&mut db, home.path(), &mut |_, _| {
                    Ok(CaptureOrigin::Live)
                }),
                Err(IndexError::InvalidIndex)
            ));
        }
    }

    #[test]
    fn v3_integrity_rejects_broken_cross_table_invariants() {
        let fresh = || {
            let home = tempfile::tempdir().unwrap();
            let mut db = Connection::open_in_memory().unwrap();
            VaultCaptureStore::ensure_schema(&mut db, home.path(), &mut |_, _| {
                Ok(CaptureOrigin::Live)
            })
            .unwrap();
            db.execute_batch(
                "INSERT INTO vault_captures VALUES('a','s','capture/a/s','chatgpt','c','t','',
                   '2026-10-28T08:00:00Z',1,'complete','[]');
                 INSERT INTO vault_current_snapshots VALUES('a','s');
                 UPDATE catalog_counters SET value=1;
                 INSERT INTO vault_capture_origin VALUES('a','s','live',NULL,1);",
            )
            .unwrap();
            VaultCaptureStore::integrity(&db).unwrap();
            db
        };
        let e = "e".repeat(64);
        let j = "j".repeat(64);
        let h = "0".repeat(64);
        let broken = [
            "DELETE FROM vault_capture_origin".to_owned(),
            "INSERT INTO vault_capture_origin VALUES('x','y','live',NULL,2);
             UPDATE catalog_counters SET value=2"
                .to_owned(),
            "UPDATE catalog_counters SET value=0".to_owned(),
            "DELETE FROM catalog_counters".to_owned(),
            "INSERT INTO import_superseded VALUES('missing',1)".to_owned(),
            format!(
                "INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
                   outcome,archive_id,snapshot_id) VALUES('{e}',2,'{j}',0,'projected','a','s')"
            ),
            format!(
                "INSERT INTO import_evidence VALUES('{e}','{h}',1,'{h}','m','{h}',0,1);
                 INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
                   outcome,archive_id,snapshot_id) VALUES('{e}',2,'{j}',0,'projected','a','gone')"
            ),
            format!(
                "INSERT INTO import_evidence VALUES('{e}','{h}',1,'{h}','m','{h}',0,1);
                 INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
                   outcome) VALUES('{e}',2,'{j}',0,'raw-only');
                 INSERT INTO import_items_done VALUES('{j}',0,'{e}','raw-only')"
            ),
            format!(
                "INSERT INTO import_intents VALUES('{j}',0,'{e}','{h}');
                 INSERT INTO import_items_done VALUES('{j}',0,'{e}','raw-only')"
            ),
            format!("INSERT INTO import_staged VALUES('{j}',0,'item','{h}',1)"),
        ];
        for statement in &broken {
            let db = fresh();
            db.execute_batch(statement).unwrap();
            assert!(
                matches!(
                    VaultCaptureStore::integrity(&db),
                    Err(IndexError::InvalidIndex)
                ),
                "integrity accepted: {statement}"
            );
        }
        // The valid shapes pass: a source-removed item (no evidence row) and
        // a raw-only item with its evidence, intent, disposition and done row.
        let db = fresh();
        db.execute_batch(&format!(
            "INSERT INTO import_intents VALUES('{j}',0,'{e}','{h}');
             INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
               outcome,source_key) VALUES('{e}',2,'{j}',0,'source-removed','k');
             INSERT INTO import_items_done VALUES('{j}',0,'{e}','source-removed');
             INSERT INTO import_evidence VALUES('{h}','{h}',1,'{h}','m','{h}',0,1);
             INSERT INTO import_intents VALUES('{j}',1,'{h}','{h}');
             INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
               outcome,archive_id,snapshot_id) VALUES('{h}',2,'{j}',1,'projected','a','s');
             INSERT INTO import_items_done VALUES('{j}',1,'{h}','projected');"
        ))
        .unwrap();
        VaultCaptureStore::integrity(&db).unwrap();
        // Single-table rules are CHECK constraints.
        for statement in [
            "INSERT INTO vault_capture_origin VALUES('a','t','import',NULL,5)".to_owned(),
            "INSERT INTO vault_capture_origin VALUES('a','t','live',2,5)".to_owned(),
            "INSERT INTO vault_capture_origin VALUES('a','t','other',NULL,5)".to_owned(),
            format!(
                "INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
                   outcome,archive_id) VALUES('{e}',2,'{j}',5,'raw-only','a')"
            ),
            format!(
                "INSERT INTO import_dispositions(evidence_id,importer_version_number,job_key,seq,
                   outcome,metadata_json) VALUES('{e}',2,'{j}',5,'source-removed','{{}}')"
            ),
            format!(
                "INSERT INTO import_jobs(job_key,provider,importer_version,importer_version_number,
                   manifest_sha256,phase,stage_nonce,created_at)
                 VALUES('{j}','chatgpt','v',2,'{h}','complete',zeroblob(16),'t')"
            ),
            format!(
                "INSERT INTO import_jobs(job_key,provider,importer_version,importer_version_number,
                   manifest_sha256,phase,stage_nonce,created_at)
                 VALUES('{j}','chatgpt','v',2,'{h}','staging',zeroblob(15),'t')"
            ),
        ] {
            assert!(
                db.execute_batch(&statement).is_err(),
                "accepted: {statement}"
            );
        }
    }

    #[cfg(feature = "sqlcipher-preview")]
    #[test]
    fn lost_catalog_with_raw_inventory_fails_closed_for_open_and_backup() {
        use crate::vault_legacy_objects::RawLegacyInventory;
        use mind_place_security::vault::CryptoVault;

        let home = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic-lost-catalog-raw-map").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let root = home.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();

        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let storage = ImmutableVaultStorage::new(&root, &vault, &gate, lease).unwrap();
        RawLegacyInventory {
            version: 1,
            files: Vec::new(),
        }
        .persist(&storage, &gate, lease)
        .unwrap();
        drop(storage);
        drop(store);
        fs::remove_file(root.join("archive-index.sqlite3")).unwrap();

        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        assert!(VaultCaptureStore::open(&root, vault, &gate, lease).is_err());
        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        assert!(VaultCaptureStore::verify_backup_catalog(&root, &vault, &gate, lease).is_err());
        assert!(!root.join("archive-index.sqlite3").exists());
    }
}

#[cfg(test)]
mod privacy_capture_race_tests {
    use super::*;
    use mind_place_security::vault::CryptoVault;
    use mind_place_state::ClientCapability;
    use std::{
        sync::{mpsc, Arc},
        thread,
        time::Duration,
    };

    fn synthetic_capture(title: &str) -> Capture {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "provider": "chatgpt",
            "conversation_id": "123e4567-e89b-12d3-a456-426614174099",
            "source_url": "https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174099",
            "title": title,
            "captured_at": "2026-11-07T10:00:00Z",
            "capture_method": "manual-dom",
            "completeness": "partial",
            "warnings": [],
            "messages": [{
                "id": "synthetic-message",
                "role": "user",
                "text": "synthetic privacy fence evidence",
                "format": "plain",
                "attachments": []
            }]
        }))
        .unwrap()
    }

    fn fixture() -> (
        tempfile::TempDir,
        SecurityGate,
        UnlockLease,
        mind_place_security::vault::VaultManifest,
        mind_place_security::vault::RecoverySecret,
        Arc<VaultCaptureStore>,
        String,
        String,
    ) {
        let home = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
        gate.initialize(b"synthetic-redaction-race-password")
            .unwrap();
        let lease = gate.require_unlocked().unwrap();
        let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
        let root = home.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let archive = Arc::new(VaultCaptureStore::open(&root, vault, &gate, lease).unwrap());
        let state = archive.open_state_store().unwrap();
        let admin = "a".repeat(64);
        state
            .issue_client(
                "client:v1:owner",
                "Synthetic owner",
                &admin,
                &[ClientCapability::Admin],
            )
            .unwrap();
        let source = state
            .register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
                source_kind: "conversation",
                key: SourceKey::External("123e4567-e89b-12d3-a456-426614174099"),
            })
            .unwrap();
        (
            home, gate, lease, manifest, recovery, archive, admin, source,
        )
    }

    #[test]
    fn library_list_shows_each_chats_own_date_and_keeps_it_across_a_partial_resave() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, _admin, _source) = fixture();
        let mut first = synthetic_capture("synthetic dated chat");
        first.messages[0].authored_at = Some("2026-01-05T09:00:00Z".to_owned());
        archive.save(first).unwrap();

        let listed = archive.list("").unwrap();
        assert_eq!(
            listed[0].conversation_date.as_deref(),
            Some("2026-01-05T09:00:00Z")
        );
        assert_eq!(listed[0].date_source.as_deref(), Some("message-authored"));

        // A newer copy without any timestamp: the date already evidenced stays,
        // and the save time is still reported separately.
        let mut later = synthetic_capture("synthetic dated chat");
        later.captured_at = "2026-11-09T10:00:00Z".to_owned();
        later.messages[0].text = "only the loaded part".to_owned();
        archive.save(later).unwrap();
        for _ in 0..2 {
            let listed = archive.list("").unwrap();
            assert_eq!(listed[0].captured_at, "2026-11-09T10:00:00Z");
            assert_eq!(
                listed[0].conversation_date.as_deref(),
                Some("2026-01-05T09:00:00Z")
            );
        }
    }

    #[test]
    fn redaction_waits_for_inflight_archive_disclosure_and_denies_subsequent_reads() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        let saved = archive
            .save(synthetic_capture("sensitive synthetic read"))
            .unwrap();
        let (checked_tx, checked_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let reader = Arc::clone(&archive);
        let snapshot_id = saved.snapshot_id.clone();
        let id = saved.id.clone();
        let reading = thread::spawn(move || {
            reader.read_with_checkpoint(&id, Some(&snapshot_id), || {
                checked_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            })
        });
        checked_rx.recv_timeout(Duration::from_secs(30)).unwrap();

        let state = archive.open_state_store().unwrap();
        let (attempt_tx, attempt_rx) = mpsc::channel();
        let (redacted_tx, redacted_rx) = mpsc::channel();
        let redacting = thread::spawn(move || {
            attempt_tx.send(()).unwrap();
            redacted_tx
                .send(state.redact_source(&admin, &source, "Synthetic in-flight read"))
                .unwrap();
        });
        attempt_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        assert!(matches!(
            redacted_rx.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        release_tx.send(()).unwrap();
        let prior = reading.join().unwrap().unwrap();
        assert_eq!(prior.summary.id, saved.id);
        redacting.join().unwrap();
        assert!(redacted_rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .is_ok());

        // After the exclusive commit returns, every public archive disclosure
        // path denies the source even when addressed by immutable snapshot ID.
        assert!(archive.read(&saved.id, Some(&saved.snapshot_id)).is_err());
        assert!(archive.export_markdown(&saved.id, None).is_err());
        assert!(archive.snapshots(&saved.id).is_err());
        assert!(archive.list("").unwrap().is_empty());
    }

    #[test]
    fn redaction_waits_for_checked_capture_publication_then_denies_later_writes() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let producer = Arc::clone(&archive);
        let capturing = thread::spawn(move || {
            producer.save_internal_with_checkpoint(synthetic_capture("first"), false, || {
                entered_tx.send(()).unwrap();
                resume_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(30)).unwrap();

        let state = archive.open_state_store().unwrap();
        let (began_tx, began_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let redactor = thread::spawn(move || {
            began_tx.send(()).unwrap();
            done_tx
                .send(state.redact_source(&admin, &source, "Synthetic owner redaction"))
                .unwrap();
        });
        began_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        // The mutation cannot commit while capture is between its visibility
        // check and immutable publication. The old shared-only fence failed here.
        assert!(matches!(
            done_rx.recv_timeout(Duration::from_millis(150)),
            Err(mpsc::RecvTimeoutError::Timeout)
        ));
        resume_tx.send(()).unwrap();
        let saved = capturing.join().unwrap().unwrap();
        redactor.join().unwrap();
        assert!(done_rx
            .recv_timeout(Duration::from_secs(30))
            .unwrap()
            .is_ok());

        assert!(archive.read(&saved.id, Some(&saved.snapshot_id)).is_err());
        assert!(archive.save(synthetic_capture("new revision")).is_err());
        let state = archive.open_state_store().unwrap();
        let source_id = state.register_source(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
            source_kind: "conversation",
            key: SourceKey::External("123e4567-e89b-12d3-a456-426614174099"),
        });
        assert!(
            source_id.is_err(),
            "redacted source cannot re-enter ingestion"
        );
    }

    #[test]
    fn raw_capture_and_consented_generic_import_register_redactable_authority() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, _) = fixture();
        let raw_id = "123e4567-e89b-12d3-a456-426614174098";
        let mut raw = synthetic_capture("unregistered browser source");
        raw.conversation_id = raw_id.to_owned();
        raw.source_url = format!("https://chatgpt.com/c/{raw_id}");
        let saved = archive.save(raw.clone()).unwrap();
        let state = archive.open_state_store().unwrap();
        let raw_source = canonical_source_id(&SourceDescriptor {
            provider: "chatgpt",
            source_namespace: crate::namespace_for_provider("chatgpt").unwrap(),
            source_kind: "conversation",
            key: SourceKey::External(raw_id),
        })
        .unwrap();
        assert!(state.source(&raw_source).unwrap().is_some());
        state
            .redact_source(&admin, &raw_source, "Synthetic capture")
            .unwrap();
        assert!(archive.read(&saved.id, None).is_err());
        assert!(archive.save(raw).is_err());

        let generic_key = "f".repeat(64);
        let mut generic = synthetic_capture("consented generic import");
        generic.provider = "generic".to_owned();
        generic.conversation_id = generic_key.clone();
        generic.source_url = format!("mindplace-import://generic/{generic_key}");
        generic.capture_method = "generic-import".to_owned();
        let imported = archive.save_internal(generic.clone(), true).unwrap();
        let generic_source = canonical_source_id(&SourceDescriptor {
            provider: "generic",
            source_namespace: crate::namespace_for_provider("generic").unwrap(),
            source_kind: "conversation",
            key: SourceKey::External(&generic_key),
        })
        .unwrap();
        // Owner-consented migration preserves its original state DB exactly.
        // Register provenance only after the import verification boundary.
        assert!(state.source(&generic_source).unwrap().is_none());
        assert_eq!(
            state
                .register_source(&SourceDescriptor {
                    provider: "generic",
                    source_namespace: crate::namespace_for_provider("generic").unwrap(),
                    source_kind: "conversation",
                    key: SourceKey::External(&generic_key),
                })
                .unwrap(),
            generic_source
        );
        state
            .redact_source(&admin, &generic_source, "Synthetic generic import")
            .unwrap();
        assert!(archive.read(&imported.id, None).is_err());
        assert!(archive.save_internal(generic, true).is_err());
    }

    #[test]
    fn a_smaller_save_never_hides_a_fuller_copy_that_holds_it() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, _admin, _source) = fixture();
        let copy = |range: std::ops::Range<usize>, minute: usize, style: &str| {
            let mut capture = synthetic_capture("Synthetic long chat");
            capture.captured_at = format!("2026-11-07T10:{minute:02}:00Z");
            capture.messages = range
                .map(|index| {
                    let mut message = synthetic_capture("x").messages.remove(0);
                    message.id = format!("message-{index}");
                    message.text = format!("{style}synthetic text {}", "z".repeat(index + 1));
                    message
                })
                .collect();
            capture
        };
        let shown = |id: &str| archive.read(id, None).unwrap();

        let first = archive.save(copy(20..30, 0, "")).unwrap();
        archive.save(copy(0..30, 1, "")).unwrap();
        assert_eq!(shown(&first.id).capture.messages.len(), 30);
        // The same small window again (an automatic save), then one whose
        // formatting differs: the full copy stays shown.
        assert!(archive.save(copy(20..30, 2, "")).unwrap().unchanged);
        assert_eq!(shown(&first.id).capture.messages.len(), 30);
        archive.save(copy(20..30, 3, "1. ")).unwrap();
        assert_eq!(shown(&first.id).capture.messages.len(), 30);
        // New messages win, even in a smaller copy; a later full copy wins again.
        archive.save(copy(25..32, 4, "")).unwrap();
        assert_eq!(shown(&first.id).capture.messages.len(), 7);
        archive.save(copy(0..32, 5, "")).unwrap();
        archive.save(copy(25..32, 6, "")).unwrap();
        assert_eq!(shown(&first.id).capture.messages.len(), 32);
        // A changed message is new content, and equal length means the newest.
        archive.save(copy(31..32, 7, "edited ")).unwrap();
        assert_eq!(shown(&first.id).capture.messages.len(), 1);
        archive.save(copy(0..32, 8, "## ")).unwrap();
        assert!(shown(&first.id).capture.messages[0].text.starts_with("## "));
        // Nothing was thrown away.
        assert_eq!(shown(&first.id).summary.snapshot_count, 7);
    }

    #[test]
    fn holds_every_message_keeps_digits_and_operators_significant_while_ignoring_markdown_drift() {
        let make = |text: &str| {
            let mut capture = synthetic_capture("Numeric check");
            capture.messages[0].text = text.to_owned();
            capture
        };
        // Numeric, version, operator, and number-only edits are never treated as identical.
        for (older, newer) in [
            ("15g / 240ml @ 93C", "18g / 300ml @ 96C"),
            ("v1", "v2"),
            ("x == y", "x != y"),
            ("42", "99"),
            ("2 * 3", "2 / 3"),
            ("foo_bar", "foobar"),
            ("1. v1", "1. v2"),
        ] {
            assert!(
                !holds_every_message(&make(older), &make(newer)),
                "expected {older:?} vs {newer:?} to differ"
            );
        }
        // Pure Markdown formatting drift of the same content still matches.
        assert!(holds_every_message(
            &make("Title\nFirst item\nSecond item\nSee docs"),
            &make("## Title\n- **First** item\n- *Second* `item`\nSee [docs](https://example.com)"),
        ));
        assert!(holds_every_message(
            &make("Col A Col B\n15g 240ml"),
            &make("| Col A | Col B |\n| --- | --- |\n| 15g | 240ml |"),
        ));
        assert!(holds_every_message(
            &make("Step one\nStep two"),
            &make("1. Step one\n2. Step two"),
        ));
    }

    #[test]
    fn ui2_bg02_memory_resolves_to_its_visible_chat_and_hides_it_after_redaction() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        let saved = archive
            .save(synthetic_capture("Synthetic chat behind a memory"))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        let foreign = state
            .register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: "not-the-archive",
                source_kind: "conversation",
                key: SourceKey::External("123e4567-e89b-12d3-a456-426614174099"),
            })
            .unwrap();
        state
            .create_evidenced_claim(
                &mind_place_state::MemoryClaim {
                    id: "claim:bg02".into(),
                    statement: "Synthetic remembered fact".into(),
                    asserted_by: "user".into(),
                    epistemic_origin: "explicit".into(),
                    status: "active".into(),
                },
                &[
                    mind_place_state::ClaimEvidence {
                        source_ref: source.clone(),
                        evidence_kind: "support".into(),
                    },
                    mind_place_state::ClaimEvidence {
                        source_ref: foreign,
                        evidence_kind: "support".into(),
                    },
                ],
            )
            .unwrap();
        let chats = archive.memory_evidence_chats("claim:bg02").unwrap();
        assert_eq!(
            chats.len(),
            1,
            "a foreign namespace never maps onto an archive chat"
        );
        assert_eq!(chats[0].id, saved.id);
        assert_eq!(chats[0].title, "Synthetic chat behind a memory");
        assert_eq!(chats[0].message_count, 1);
        let json = serde_json::to_string(&chats).unwrap();
        assert!(
            !json.contains("src:v1:"),
            "no source identifiers in the answer"
        );
        assert!(
            !json.contains("synthetic privacy fence evidence"),
            "no message text"
        );
        assert!(archive
            .memory_evidence_chats("claim:unknown")
            .unwrap()
            .is_empty());

        state
            .redact_source(&admin, &source, "Synthetic owner redaction")
            .unwrap();
        assert!(
            archive
                .memory_evidence_chats("claim:bg02")
                .unwrap()
                .is_empty(),
            "a redacted chat answers like an unknown one"
        );
    }

    #[test]
    fn ui2_05_constellation_node_resolves_to_its_visible_chat_and_hides_it_after_redaction() {
        use mind_place_state::{
            AssertionSource, CnfRecord, CuratedNodeKind, CurationProfile, EvidenceSpan,
            NewCurationGeneration, NewTopic,
        };
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        let saved = archive
            .save(synthetic_capture("Synthetic chat behind a node"))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        state
            .create_topic(&NewTopic {
                id: "topic:ui205",
                slug: "ui205",
                name: "Synthetic topic",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        state
            .create_staged_generation(&NewCurationGeneration {
                id: "gen:ui205",
                topic_id: "topic:ui205",
                run_id: "run:ui205",
                profile: CurationProfile::Detailed,
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic-model"),
                base_generation_id: None,
            })
            .unwrap();
        state
            .append_staged_ops(
                "gen:ui205",
                "shard-00",
                &[CnfRecord::Upsert {
                    key: "ui205/fact/synthetic".into(),
                    kind: CuratedNodeKind::Fact,
                    title: "Synthetic node".into(),
                    summary: "About a synthetic node".into(),
                    body: None,
                    attrs: Default::default(),
                    aliases: vec![],
                    evidence: vec![EvidenceSpan {
                        src: source.clone(),
                        msg: 1,
                        span: [0, 12],
                        sha: format!("b3:{}", "c".repeat(64)),
                        quote: None,
                    }],
                    confidence: Some(0.9),
                    base_rev: 0,
                }],
            )
            .unwrap();
        state.publish_generation("gen:ui205").unwrap();

        let chats = archive.curated_node_chats("ui205/fact/synthetic").unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].id, saved.id);
        assert_eq!(chats[0].title, "Synthetic chat behind a node");
        let json = serde_json::to_string(&chats).unwrap();
        assert!(
            !json.contains("src:v1:"),
            "no source identifiers in the answer"
        );
        assert!(archive
            .curated_node_chats("ui205/fact/unknown")
            .unwrap()
            .is_empty());
        assert!(archive.curated_node_chats("not a key").unwrap().is_empty());

        state
            .redact_source(&admin, &source, "Synthetic owner redaction")
            .unwrap();
        assert!(
            archive
                .curated_node_chats("ui205/fact/synthetic")
                .unwrap()
                .is_empty(),
            "a redacted chat answers like an unknown one"
        );
    }

    #[test]
    fn wp05a_staged_package_chats_resolves_titles_and_hides_redacted_or_closed() {
        use mind_place_state::{
            ClientCapability, CurationProfile, CurationWriteFence, StageTopicPackage,
            TopicPackageTarget,
        };
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        archive
            .save(synthetic_capture("Tax planning 2026"))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        let client_id = "client:v1:wp05a-pkg-titles";
        let client_hash = format!("{:x}", Sha256::digest(b"wp05a-pkg-titles-key"));
        state
            .issue_client(
                client_id,
                "Claude Code",
                &client_hash,
                &[ClientCapability::Read],
            )
            .unwrap();
        let revision = state
            .authorize_client_curation(&client_hash, true)
            .unwrap()
            .unwrap()
            .policy_revision;
        let gen_id = "gen:v1:wp05a-pkg-titles";
        state
            .stage_topic_package(&StageTopicPackage {
                fence: CurationWriteFence {
                    client_id,
                    policy_revision: revision,
                    topic_id: "topic:v1:wp05a-tax",
                    local_principal: true,
                },
                generation_id: gen_id,
                run_id: "run:v1:wp05a-pkg-titles",
                target: TopicPackageTarget::New {
                    id: "topic:v1:wp05a-tax",
                    slug: "tax-planning",
                    name: "Tax planning",
                    parent_topic_id: None,
                    description: None,
                },
                source_ids: std::slice::from_ref(&source),
                profile: CurationProfile::Brief,
                model_id: "synthetic-model",
                plan_json: "{}",
            })
            .unwrap();

        let chats = archive.staged_package_chats(gen_id).unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].source_id, source);
        assert_eq!(chats[0].provider, "chatgpt");
        assert_eq!(chats[0].title, "Tax planning 2026");
        let json = serde_json::to_string(&chats).unwrap();
        assert!(
            !json.contains("synthetic privacy fence evidence"),
            "no message text leaks into package chat metadata"
        );
        assert!(archive
            .staged_package_chats("gen:v1:unknown")
            .unwrap()
            .is_empty());

        state
            .redact_source(&admin, &source, "Synthetic owner redaction")
            .unwrap();
        assert!(
            archive.staged_package_chats(gen_id).unwrap().is_empty(),
            "a redacted chat disappears from staged package title resolution"
        );
    }

    #[test]
    fn redacted_source_is_pruned_from_encrypted_fts_sync_and_rebuild() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, source) = fixture();
        archive.save(synthetic_capture("fts")).unwrap();
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        assert!(!index.search("privacy", false, 20).unwrap().is_empty());

        state
            .redact_source(&admin, &source, "Synthetic FTS redaction")
            .unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        assert!(index.search("privacy", true, 20).unwrap().is_empty());

        index
            .rebuild_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        assert!(index.search("privacy", true, 20).unwrap().is_empty());
    }

    #[test]
    fn interrupted_capture_releases_privacy_lock_and_restart_preserves_denial() {
        let (home, gate, lease, manifest, recovery, archive, admin, source) = fixture();
        let interrupted = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            archive
                .save_internal_with_checkpoint(synthetic_capture("interrupted"), false, || {
                    panic!("synthetic interruption before immutable publication")
                })
                .unwrap();
        }));
        assert!(interrupted.is_err());
        let authority = archive.open_state_store().unwrap();
        authority
            .redact_source(&admin, &source, "After interrupted capture")
            .unwrap();
        assert!(archive
            .save(synthetic_capture("after interruption"))
            .is_err());
        drop(archive);

        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let reopened =
            VaultCaptureStore::open(home.path().join("vault"), vault, &gate, lease).unwrap();
        assert!(reopened
            .open_state_store()
            .unwrap()
            .source_is_redacted(&source)
            .unwrap());
        assert!(reopened.save(synthetic_capture("after restart")).is_err());
        assert!(!home.path().join("vault").join("archive").exists());
    }

    fn capture_with(conversation_id: &str, title: &str, text: &str) -> Capture {
        let mut capture = synthetic_capture(title);
        capture.conversation_id = conversation_id.to_owned();
        capture.source_url = format!("https://chatgpt.com/c/{conversation_id}");
        capture.messages[0].text = text.to_owned();
        capture
    }

    fn zebra(limit: usize) -> crate::RetrievalRequest {
        crate::RetrievalRequest {
            queries: vec![crate::QueryTerm::Text("zebracorn".into())],
            limit,
            ..Default::default()
        }
    }

    fn file_count(path: &Path) -> usize {
        let mut count = 0;
        for entry in std::fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                count += file_count(&entry.path());
            } else {
                count += 1;
            }
        }
        count
    }

    /// MP-9C stale-index adversarial: redaction commits but the FTS/graph
    /// projection is NOT resynchronized. Every index-derived surface must hide
    /// the redacted source and must not turn its match into an error.
    #[test]
    fn stale_index_never_discloses_or_signals_a_redacted_source() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, secret) = fixture();
        const VISIBLE_ID: &str = "123e4567-e89b-12d3-a456-426614174098";
        archive
            .save(capture_with(
                "123e4567-e89b-12d3-a456-426614174099",
                "Secret forgotten title",
                "zebracorn secret evidence",
            ))
            .unwrap();
        archive
            .save(capture_with(VISIBLE_ID, "Visible title", "zebracorn kept"))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        state
            .redact_source(&admin, &secret, "Synthetic stale index")
            .unwrap();

        // The projection is deliberately stale: raw retrieval still sees it.
        let raw = index.retrieve(&zebra(20)).unwrap();
        assert!(raw.hits.iter().any(|hit| hit.source_id == secret));

        // MP-9C: a hidden source still indexed would displace visible hits at
        // LIMIT and shift BM25 scores, so every authority-aware read fails
        // closed (enumerated tombstones) instead of filtering after ranking.
        let stale = |result: crate::Result<crate::RetrievalResponse>| {
            matches!(result, Err(crate::IndexError::StaleGeneration))
        };
        assert!(stale(index.retrieve_filtered(
            &zebra(20),
            &mut crate::AuthorityVisibility(&state)
        )));
        // A bare predicate fails closed when a surfaced candidate is hidden.
        assert!(stale(
            index.retrieve_filtered(
                &zebra(1),
                &mut |id: &str| Ok(!state.source_is_redacted(id)?)
            )
        ));
        assert!(matches!(
            index.inspect_retrieval_filtered_with_check(
                &zebra(20),
                || Ok(()),
                &mut crate::AuthorityVisibility(&state)
            ),
            Err(crate::IndexError::StaleGeneration)
        ));
        assert!(matches!(
            index.search_visible(
                "zebracorn",
                false,
                20,
                &mut crate::AuthorityVisibility(&state)
            ),
            Err(crate::IndexError::StaleGeneration)
        ));
        // Aggregates exclude the hidden source exactly, even while stale.
        let raw_stats = index.stats().unwrap();
        let visible_stats = index
            .stats_visible(&mut crate::AuthorityVisibility(&state))
            .unwrap();
        assert_eq!(visible_stats.sources, raw_stats.sources - 1);
        assert!(visible_stats.revisions < raw_stats.revisions);
        assert!(visible_stats.chunks < raw_stats.chunks);

        // Context building consults the same authority and also fails closed.
        assert!(matches!(
            index.build_context_vault_with_check(
                &archive,
                &crate::ContextRequest {
                    queries: vec![crate::QueryTerm::Text("zebracorn".into())],
                    ..Default::default()
                },
                || Ok(()),
            ),
            Err(crate::IndexError::StaleGeneration)
        ));
        // Graph traversal needs no prune: it is visibility-gated while walking.
        let mut visible_graph = index
            .graph_neighbors_visible_with_check(
                &crate::GraphNeighborhoodRequest {
                    scope: "archive:chatgpt".into(),
                    seeds: vec![crate::GraphNodeRef::new(
                        crate::GraphKind::Conversation,
                        &secret,
                    )],
                    direction: crate::GraphDirection::Both,
                    max_hops: 2,
                    max_nodes: 120,
                    max_edges: 240,
                },
                &mut crate::AuthorityVisibility(&state),
                || Ok(()),
            )
            .unwrap();
        assert!(visible_graph.nodes.is_empty() && visible_graph.edges.is_empty());
        visible_graph.truncated = false;

        // Pruning the stale projection restores visible-only retrieval.
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        let pruned = index
            .retrieve_filtered(&zebra(20), &mut crate::AuthorityVisibility(&state))
            .unwrap();
        assert!(!pruned.hits.is_empty());
        assert!(pruned.hits.iter().all(|hit| hit.source_id != secret
            && !hit.title.contains("Secret")
            && !hit.snippet.contains("secret")));
        assert_eq!(pruned.candidate_count, pruned.hits.len());
        let one = index
            .retrieve_filtered(&zebra(1), &mut crate::AuthorityVisibility(&state))
            .unwrap();
        assert_eq!(one.hits.len(), 1);
        assert!(!one.truncated);
        let inspection = index
            .inspect_retrieval_filtered_with_check(
                &zebra(20),
                || Ok(()),
                &mut crate::AuthorityVisibility(&state),
            )
            .unwrap();
        assert!(inspection
            .result
            .hits
            .iter()
            .all(|hit| hit.source_id != secret));
        assert_eq!(
            inspection.trace.candidate_count,
            inspection.result.hits.len()
        );
        assert_eq!(
            index
                .stats_visible(&mut crate::AuthorityVisibility(&state))
                .unwrap()
                .chunks,
            index.stats().unwrap().chunks
        );
        let resynced = index.retrieve(&zebra(20)).unwrap();
        assert!(resynced.hits.iter().all(|hit| hit.source_id != secret));

        // Context building (desktop and MCP vault) succeeds without the source.
        let context = index
            .build_context_vault_with_check(
                &archive,
                &crate::ContextRequest {
                    queries: vec![crate::QueryTerm::Text("zebracorn".into())],
                    ..Default::default()
                },
                || Ok(()),
            )
            .unwrap();
        assert!(!context.groups.is_empty());
        assert!(context
            .groups
            .iter()
            .all(|group| group.source_id != secret && !group.title.contains("Secret")));
        let encoded = serde_json::to_string(&context).unwrap();
        assert!(!encoded.contains("secret evidence") && !encoded.contains(&secret));
    }

    /// MP-R1-WP09.8 PERF-1: saving one chat updates only that chat, gives the
    /// same index as a rebuild, and still removes a chat forgotten meanwhile.
    #[test]
    fn one_saved_chat_updates_search_like_a_rebuild_and_drops_a_forgotten_one() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, secret) = fixture();
        let id = |number: u32| format!("123e4567-e89b-12d3-a456-4266141740{number}");
        archive
            .save(capture_with(&id(99), "Secret title", "zebracorn secret"))
            .unwrap();
        let kept = archive
            .save(capture_with(&id(98), "Kept title", "zebracorn kept"))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        let all = |index: &IndexStore| {
            index
                .sync_vault_with_check(&archive, &state, || Ok(()))
                .unwrap()
        };
        assert_eq!(all(&index).inserted_revisions, 2);
        assert_eq!(all(&index).inserted_revisions, 0);

        // A longer copy of one chat: only that copy is new.
        let again = archive
            .save(capture_with(&id(98), "Kept title", "zebracorn kept, more"))
            .unwrap();
        assert_eq!(again.id, kept.id);
        let one = index
            .sync_vault_chat_with_check(&archive, &state, &kept.id, || Ok(()))
            .unwrap();
        assert_eq!((one.sources, one.inserted_revisions), (2, 1));
        let shown = index.search("more", false, 10).unwrap();
        assert_eq!(shown.len(), 1);
        assert_eq!(shown[0].snapshot_id, again.snapshot_id);

        // Forget the other chat, then save the first one again. The one-chat
        // update must remove the forgotten chat in the same transaction.
        state
            .redact_source(&admin, &secret, "Synthetic forget")
            .unwrap();
        let after = index
            .sync_vault_chat_with_check(&archive, &state, &kept.id, || Ok(()))
            .unwrap();
        assert_eq!(after.sources, 1);
        assert!(index.search("secret", true, 10).unwrap().is_empty());
        assert!(archive
            .list("")
            .unwrap()
            .iter()
            .all(|row| row.id == kept.id));

        // The incremental result, graph included, equals a rebuild.
        let snapshot = |index: &IndexStore| {
            let db = index.connection().unwrap();
            [
                "SELECT source_id||snapshot_id||is_current FROM revisions ORDER BY 1",
                "SELECT source_id||snapshot_id||message_id||part||body FROM chunks ORDER BY 1",
                "SELECT id||label||source_ref FROM graph_nodes ORDER BY 1",
                "SELECT id||from_node||to_node||relation FROM graph_edges ORDER BY 1",
                "SELECT scope||node_id FROM graph_scope_nodes ORDER BY 1",
            ]
            .map(|sql| {
                db.prepare(sql)
                    .unwrap()
                    .query_map([], |row| row.get::<_, String>(0))
                    .unwrap()
                    .collect::<rusqlite::Result<Vec<_>>>()
                    .unwrap()
            })
        };
        let incremental = snapshot(&index);
        index
            .rebuild_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        assert_eq!(incremental, snapshot(&index));
        // Lock during an update leaves the earlier index as it was.
        archive
            .save(capture_with(&id(98), "Kept title", "zebracorn third copy"))
            .unwrap();
        let mut checks = 0;
        let stopped = index.sync_vault_chat_with_check(&archive, &state, &kept.id, || {
            checks += 1;
            if checks > 2 {
                return Err(IndexError::Revoked);
            }
            Ok(())
        });
        assert!(matches!(stopped, Err(IndexError::Revoked)));
        assert_eq!(incremental, snapshot(&index));
    }

    /// MP-R1-WP09.8 PERF-2: a passed health scan is not repeated in the same
    /// unlock, but damage found later ends that trust at once, and a new unlock
    /// always scans again. A damaged database never opens as healthy.
    #[test]
    fn a_damaged_index_still_fails_closed_after_an_earlier_passed_scan() {
        let (home, gate, _lease, manifest, recovery, archive, _admin, _secret) = fixture();
        for number in 10..40 {
            archive
                .save(capture_with(
                    &format!("123e4567-e89b-12d3-a456-4266141740{number}"),
                    "Synthetic title",
                    &"zebracorn filler ".repeat(200),
                ))
                .unwrap();
        }
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        index
            .connection()
            .unwrap()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .unwrap();
        archive.open_index_store().unwrap();

        // Damage every page after the first few: the cheap checks still pass.
        let path = home.path().join("vault").join("index.sqlite3");
        let mut bytes = fs::read(&path).unwrap();
        let from = bytes.len() / 2;
        for byte in bytes[from..].iter_mut().step_by(97) {
            *byte ^= 0x5a;
        }
        fs::write(&path, &bytes).unwrap();

        let read = archive
            .open_index_store()
            .and_then(|index| index.search("zebracorn", true, 100));
        assert!(read.is_err(), "damaged pages are never returned as data");
        assert!(
            archive.open_index_store().is_err(),
            "after damage was seen the full scan runs again and refuses"
        );
        gate.lock();
        gate.unlock(b"synthetic-redaction-race-password").unwrap();
        let lease = gate.require_unlocked().unwrap();
        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let reopened =
            VaultCaptureStore::open(home.path().join("vault"), vault, &gate, lease).unwrap();
        assert!(reopened.open_index_store().is_err());
    }

    /// MP-R1-WP09.8 PERF-4: a chat saved before dates were stored is read once;
    /// the date then comes from the catalog, also when the copy is gone.
    #[test]
    fn chat_dates_are_stored_once_in_the_encrypted_catalog() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, _admin, _secret) = fixture();
        let mut dated = synthetic_capture("dated");
        dated.conversation_created_at = Some("2026-10-02T03:04:05Z".into());
        archive.save(dated).unwrap();
        let stored = || {
            archive
                .connection()
                .unwrap()
                .query_row("SELECT count(*) FROM vault_chat_dates", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        assert_eq!(stored(), 1);
        let first = archive.list("").unwrap();
        assert!(first[0].conversation_date.is_some());
        archive
            .connection()
            .unwrap()
            .execute("DELETE FROM vault_chat_dates", [])
            .unwrap();
        let filled = archive.list("").unwrap();
        assert_eq!(filled[0].conversation_date, first[0].conversation_date);
        assert_eq!(filled[0].date_source, first[0].date_source);
        assert_eq!(stored(), 1);
    }

    /// The stored date is only a cache: the list is still returned when it
    /// cannot be written, and still fails for any other error.
    #[test]
    fn a_chat_date_that_cannot_be_stored_does_not_fail_the_list() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, _admin, _secret) = fixture();
        let mut dated = synthetic_capture("dated");
        dated.conversation_created_at = Some("2026-10-02T03:04:05Z".into());
        archive.save(dated).unwrap();
        let execute = |sql: &str| archive.connection().unwrap().execute_batch(sql).unwrap();
        let stored = || {
            archive
                .connection()
                .unwrap()
                .query_row("SELECT count(*) FROM vault_chat_dates", [], |row| {
                    row.get::<_, i64>(0)
                })
                .unwrap()
        };
        execute("DELETE FROM vault_chat_dates");

        // Another writer keeps the catalog busy for longer than the wait.
        let other = Connection::open(archive.db_path()).unwrap();
        archive.cipher.unlock(&other).unwrap();
        other.execute_batch("BEGIN IMMEDIATE").unwrap();
        let listed = archive.list("").unwrap();
        assert!(listed[0].conversation_date.is_some());
        other.execute_batch("ROLLBACK").unwrap();
        assert_eq!(stored(), 0);

        execute(
            "CREATE TRIGGER refuse_dates BEFORE INSERT ON vault_chat_dates
             BEGIN SELECT RAISE(ABORT, 'synthetic'); END",
        );
        assert!(matches!(archive.list(""), Err(IndexError::Sql(_))));
    }

    /// Forgotten-source reimport through the owner one-time confirmation:
    /// no capture of the same canonical source may re-enter the vault,
    /// including after a restart, and nothing of it is disclosed. Immutable
    /// encrypted evidence is retained (logical redaction, never erasure).
    #[test]
    fn forgotten_source_cannot_be_reimported_or_read_after_restart() {
        let (home, gate, lease, manifest, recovery, archive, admin, secret) = fixture();
        let first = archive.save(synthetic_capture("before forget")).unwrap();
        let files_before = file_count(&home.path().join("vault"));
        let state = archive.open_state_store().unwrap();
        let preview = state
            .preview_source_forget(&admin, &secret, "Synthetic owner forget")
            .unwrap();
        state
            .confirm_source_forget(
                &admin,
                &secret,
                &preview.one_time_token,
                &preview.preview_sha256,
            )
            .unwrap();
        // Refused at source registration or the visibility gate; either is
        // fail-closed and nothing is published.
        assert!(archive
            .save(synthetic_capture("changed after forget"))
            .is_err());
        assert!(archive.read(&first.id, None).is_err());
        assert!(archive.list("").unwrap().is_empty());
        drop(state);
        drop(archive);

        let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
        let reopened =
            VaultCaptureStore::open(home.path().join("vault"), vault, &gate, lease).unwrap();
        assert!(reopened.save(synthetic_capture("after restart")).is_err());
        assert!(reopened.read(&first.id, None).is_err());
        assert!(reopened.export_markdown(&first.id, None).is_err());
        assert!(reopened.snapshots(&first.id).is_err());
        assert!(reopened.list("").unwrap().is_empty());
        assert!(file_count(&home.path().join("vault")) >= files_before);
    }

    /// Review P1 (desktop path): a command holds `disclosure_fence` from its
    /// first authority read to its materialized result, exactly as the
    /// desktop retrieval/inspection/graph/archive commands now do. Ordering A:
    /// a concurrent redaction waits for the in-flight command, and a NESTED
    /// archive read made while that redaction is already waiting neither
    /// deadlocks nor lets it in. Ordering B: later commands hide the source.
    #[test]
    fn desktop_disclosure_command_serializes_against_redaction_without_deadlock() {
        let (_home, _gate, _lease, _manifest, _recovery, archive, admin, secret) = fixture();
        let receipt = archive
            .save(capture_with(
                "123e4567-e89b-12d3-a456-426614174099",
                "Secret forgotten title",
                "zebracorn secret evidence",
            ))
            .unwrap();
        archive
            .save(capture_with(
                "123e4567-e89b-12d3-a456-426614174098",
                "Visible title",
                "zebracorn kept",
            ))
            .unwrap();
        let state = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &state, || Ok(()))
            .unwrap();
        drop(state);

        let (decided_tx, decided_rx) = mpsc::channel();
        let (nested_tx, nested_rx) = mpsc::channel::<()>();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (redacted_tx, redacted_rx) = mpsc::channel();
        let command_archive = archive.clone();
        let archive_id = receipt.id.clone();
        let command = thread::spawn(move || {
            // == desktop command body ==
            let _privacy = command_archive.disclosure_fence().unwrap();
            let authority = command_archive.open_state_store().unwrap();
            let index = command_archive.open_index_store().unwrap();
            let mut paused = false;
            let hits = index
                .retrieve_filtered(&zebra(20), &mut |id: &str| {
                    let visible = !authority.source_is_redacted(id)?;
                    if !paused {
                        paused = true;
                        decided_tx.send(()).unwrap();
                        // Wait until the redactor is blocked on the fence,
                        // then perform a nested archive read (re-entrant).
                        let _ = nested_rx.recv_timeout(Duration::from_secs(20));
                        let nested = command_archive.read(&archive_id, None);
                        assert!(nested.is_ok(), "nested read under the fence failed");
                        let _ = release_rx.recv_timeout(Duration::from_secs(20));
                    }
                    Ok(visible)
                })
                .unwrap();
            hits
        });
        decided_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        let redactor_archive = archive.clone();
        let (admin_hash, source) = (admin.clone(), secret.clone());
        let redactor = thread::spawn(move || {
            let result = redactor_archive.open_state_store().unwrap().redact_source(
                &admin_hash,
                &source,
                "Concurrent owner redaction",
            );
            redacted_tx.send(()).unwrap();
            result
        });
        assert!(
            redacted_rx
                .recv_timeout(Duration::from_millis(300))
                .is_err(),
            "redaction committed during an in-flight desktop disclosure"
        );
        nested_tx.send(()).unwrap();
        assert!(
            redacted_rx
                .recv_timeout(Duration::from_millis(300))
                .is_err(),
            "nested read released the fence early"
        );
        release_tx.send(()).unwrap();
        let hits = command.join().unwrap();
        // Linearized before the redaction commit.
        assert!(hits.hits.iter().any(|hit| hit.source_id == secret));
        redacted_rx.recv_timeout(Duration::from_secs(30)).unwrap();
        redactor.join().unwrap().unwrap();

        // Ordering B: a command starting after the commit sees no trace.
        let _privacy = archive.disclosure_fence().unwrap();
        let authority = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        // The projection is stale, so the read fails closed until pruned.
        assert!(matches!(
            index.retrieve_filtered(&zebra(20), &mut crate::AuthorityVisibility(&authority)),
            Err(crate::IndexError::StaleGeneration)
        ));
        index
            .sync_vault_with_check(&archive, &authority, || Ok(()))
            .unwrap();
        let after = index
            .retrieve_filtered(&zebra(20), &mut crate::AuthorityVisibility(&authority))
            .unwrap();
        assert!(!after.hits.is_empty());
        assert!(after.hits.iter().all(|hit| hit.source_id != secret));
        assert_eq!(after.candidate_count, after.hits.len());
        assert!(archive.read(&receipt.id, None).is_err());
    }
}

/// MP-R1-WP01 phase 2 §4.3: forward migration of real encrypted catalogs.
#[cfg(test)]
mod schema_v3_migration_tests {
    use super::*;
    use mind_place_security::vault::{CryptoVault, RecoverySecret, VaultManifest};

    struct Fixture {
        home: tempfile::TempDir,
        gate: SecurityGate,
        lease: UnlockLease,
        manifest: VaultManifest,
        recovery: RecoverySecret,
    }

    impl Fixture {
        fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
            gate.initialize(b"synthetic-schema-v3-migration").unwrap();
            let lease = gate.require_unlocked().unwrap();
            let (_, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
            manifest.persist_new(&home.path().join("vault")).unwrap();
            Self {
                home,
                gate,
                lease,
                manifest,
                recovery,
            }
        }
        fn root(&self) -> PathBuf {
            self.home.path().join("vault")
        }
        fn vault(&self) -> CryptoVault {
            CryptoVault::restore_with_recovery(
                &self.gate,
                self.lease,
                &self.manifest,
                &self.recovery,
            )
            .unwrap()
        }
        fn open(&self) -> Result<VaultCaptureStore> {
            VaultCaptureStore::open(self.root(), self.vault(), &self.gate, self.lease)
        }
    }

    fn live(conversation_id: &str, at: &str) -> Capture {
        serde_json::from_value(serde_json::json!({
            "schema_version": 1,
            "provider": "chatgpt",
            "conversation_id": conversation_id,
            "source_url": format!("https://chatgpt.com/c/{conversation_id}"),
            "title": "Synthetic migration capture",
            "captured_at": at,
            "capture_method": "manual-dom",
            "completeness": "partial",
            "warnings": [],
            "messages": [{
                "id": "synthetic-message",
                "role": "user",
                "text": "synthetic schema migration evidence",
                "format": "plain",
                "attachments": []
            }]
        }))
        .unwrap()
    }

    fn generic(key: &str, at: &str) -> Capture {
        let mut capture = live("123e4567-e89b-12d3-a456-426614174000", at);
        capture.provider = "generic".to_owned();
        capture.conversation_id = key.to_owned();
        capture.source_url = format!("mindplace-import://generic/{key}");
        capture.capture_method = "generic-import".to_owned();
        capture
    }

    fn origins(store: &VaultCaptureStore) -> Vec<(String, String, i64)> {
        let db = store.connection().unwrap();
        let mut statement = db
            .prepare(
                "SELECT o.archive_id,o.origin,o.publication_counter
                 FROM vault_capture_origin o ORDER BY o.publication_counter",
            )
            .unwrap();
        let rows = statement
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap();
        rows.collect::<rusqlite::Result<_>>().unwrap()
    }

    fn counter(store: &VaultCaptureStore) -> i64 {
        store
            .connection()
            .unwrap()
            .query_row(
                "SELECT value FROM catalog_counters WHERE name='publication'",
                [],
                |r| r.get(0),
            )
            .unwrap()
    }

    /// Turn the v3 catalog back into the exact shape an older build wrote.
    fn downgrade(store: &VaultCaptureStore, version: i64) {
        let db = store.connection().unwrap();
        db.execute_batch(
            "DROP TABLE import_jobs; DROP TABLE import_staged; DROP TABLE import_intents;
             DROP TABLE import_evidence; DROP TABLE import_dispositions;
             DROP TABLE import_items_done; DROP TABLE vault_capture_origin;
             DROP TABLE import_superseded; DROP TABLE catalog_counters;",
        )
        .unwrap();
        if version == 1 {
            db.execute_batch("DROP TABLE vault_current_snapshots;")
                .unwrap();
        }
        db.pragma_update(None, "user_version", version).unwrap();
    }

    fn object_path(fixture: &Fixture, archive_id: &str, snapshot_id: &str) -> PathBuf {
        let identity = VaultCaptureStore::identity(archive_id, snapshot_id);
        let name = fixture
            .vault()
            .storage_name(
                &fixture.gate,
                fixture.lease,
                ContentKind::Archive,
                identity.as_bytes(),
            )
            .unwrap();
        fixture.root().join("archive").join(&name[..2]).join(name)
    }

    #[test]
    fn fresh_catalog_records_live_and_migrated_origins_with_a_counter() {
        let fixture = Fixture::new();
        let store = fixture.open().unwrap();
        let a = store
            .save(live(
                "123e4567-e89b-12d3-a456-426614174001",
                "2026-11-02T00:00:00Z",
            ))
            .unwrap();
        let g = store
            .save_internal(generic(&"a".repeat(64), "2026-11-01T00:00:00Z"), true)
            .unwrap();
        let m = store
            .save_internal(
                live(
                    "123e4567-e89b-12d3-a456-426614174002",
                    "2026-11-03T00:00:00Z",
                ),
                true,
            )
            .unwrap();
        // An unchanged re-save allocates nothing.
        assert!(
            store
                .save(live(
                    "123e4567-e89b-12d3-a456-426614174001",
                    "2026-11-04T00:00:00Z"
                ))
                .unwrap()
                .unchanged
        );
        assert_eq!(
            origins(&store),
            [
                (a.id.clone(), "live".to_owned(), 1),
                (g.id.clone(), "migrated".to_owned(), 2),
                // A migrated DOM capture is protected like a live one.
                (m.id.clone(), "live".to_owned(), 3),
            ]
        );
        assert_eq!(counter(&store), 3);
        let version: i64 = store
            .connection()
            .unwrap()
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 3);
    }

    #[test]
    fn v1_and_v2_catalogs_migrate_with_origin_backfill() {
        for version in [1i64, 2] {
            let fixture = Fixture::new();
            let store = fixture.open().unwrap();
            // Saved in an order that differs from captured_at order.
            let b = store
                .save(live(
                    "123e4567-e89b-12d3-a456-426614174011",
                    "2026-11-03T00:00:00Z",
                ))
                .unwrap();
            let a = store
                .save(live(
                    "123e4567-e89b-12d3-a456-426614174010",
                    "2026-11-02T00:00:00Z",
                ))
                .unwrap();
            let g = store
                .save_internal(generic(&"b".repeat(64), "2026-11-01T00:00:00Z"), true)
                .unwrap();
            let c = store
                .save(live(
                    "123e4567-e89b-12d3-a456-426614174012",
                    "2026-11-04T00:00:00Z",
                ))
                .unwrap();
            downgrade(&store, version);
            drop(store);

            // One object cannot be read: corrupted (v2) or missing (v1).
            let lost = object_path(&fixture, &c.id, &c.snapshot_id);
            if version == 2 {
                let mut bytes = fs::read(&lost).unwrap();
                *bytes.last_mut().unwrap() ^= 0x5a;
                fs::write(&lost, bytes).unwrap();
            } else {
                fs::remove_file(&lost).unwrap();
            }

            let store = fixture.open().unwrap();
            assert_eq!(
                origins(&store),
                [
                    (g.id.clone(), "migrated".to_owned(), 1),
                    (a.id.clone(), "live".to_owned(), 2),
                    (b.id.clone(), "live".to_owned(), 3),
                    (c.id.clone(), "unknown".to_owned(), 4),
                ],
                "schema v{version}"
            );
            assert_eq!(counter(&store), 4);
            // Current pointers survive (v2) or are rebuilt (v1); reads work.
            assert_eq!(store.read(&a.id, None).unwrap().snapshot_id, a.snapshot_id);
            assert_eq!(store.read(&g.id, None).unwrap().snapshot_id, g.snapshot_id);
            // New publications continue the counter.
            let d = store
                .save(live(
                    "123e4567-e89b-12d3-a456-426614174013",
                    "2026-11-05T00:00:00Z",
                ))
                .unwrap();
            assert_eq!(
                origins(&store).last().unwrap(),
                &(d.id.clone(), "live".to_owned(), 5)
            );
            drop(store);
            // Re-opening a v3 catalog does not re-run the backfill.
            let store = fixture.open().unwrap();
            assert_eq!(origins(&store).len(), 5);
        }
    }

    #[test]
    fn locked_vault_never_migrates_and_a_v3_catalog_refuses_an_older_reader_shape() {
        let fixture = Fixture::new();
        let store = fixture.open().unwrap();
        store
            .save(live(
                "123e4567-e89b-12d3-a456-426614174020",
                "2026-11-02T00:00:00Z",
            ))
            .unwrap();
        downgrade(&store, 2);
        drop(store);
        let vault = fixture.vault();
        fixture.gate.lock();
        assert!(
            VaultCaptureStore::open(fixture.root(), vault, &fixture.gate, fixture.lease).is_err()
        );
        fixture
            .gate
            .unlock(b"synthetic-schema-v3-migration")
            .unwrap();
        let lease = fixture.gate.require_unlocked().unwrap();
        // Still v2: the locked attempt committed nothing.
        {
            let vault = fixture.vault_for(lease);
            let key = vault
                .derived_key(&fixture.gate, lease, b"archive-index/sqlcipher/v1")
                .unwrap();
            let mut raw = [0u8; 32];
            raw.copy_from_slice(key.as_ref());
            let key = CipherKey::new(raw, &fixture.gate, lease);
            let db = Connection::open(fixture.root().join("archive-index.sqlite3")).unwrap();
            key.unlock(&db).unwrap();
            let version: i64 = db
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .unwrap();
            assert_eq!(version, 2);
        }
        let reopened = VaultCaptureStore::open(
            fixture.root(),
            fixture.vault_for(lease),
            &fixture.gate,
            lease,
        )
        .unwrap();
        assert_eq!(origins(&reopened).len(), 1);
        // A catalog from a newer build fails closed here, as v3 does in a v2 build.
        reopened
            .connection()
            .unwrap()
            .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
            .unwrap();
        drop(reopened);
        assert!(matches!(
            VaultCaptureStore::open(
                fixture.root(),
                fixture.vault_for(lease),
                &fixture.gate,
                lease
            ),
            Err(IndexError::InvalidIndex)
        ));
    }

    impl Fixture {
        fn vault_for(&self, lease: UnlockLease) -> CryptoVault {
            CryptoVault::restore_with_recovery(&self.gate, lease, &self.manifest, &self.recovery)
                .unwrap()
        }
    }

    #[test]
    fn lost_catalog_with_only_import_objects_fails_closed() {
        for kind in [ContentKind::ImportRaw, ContentKind::ImportEvidence] {
            let fixture = Fixture::new();
            let store = fixture.open().unwrap();
            drop(store);
            let vault = fixture.vault();
            let storage =
                ImmutableVaultStorage::new(fixture.root(), &vault, &fixture.gate, fixture.lease)
                    .unwrap();
            storage
                .write_immutable(&fixture.gate, fixture.lease, kind, b"synthetic", b"bytes")
                .unwrap();
            drop(storage);
            fs::remove_file(fixture.root().join("archive-index.sqlite3")).unwrap();
            assert!(!fixture.root().join("archive").exists());
            assert!(matches!(fixture.open(), Err(IndexError::InvalidIndex)));
            assert!(VaultCaptureStore::verify_backup_catalog(
                &fixture.root(),
                &fixture.vault(),
                &fixture.gate,
                fixture.lease
            )
            .is_err());
            assert!(!fixture.root().join("archive-index.sqlite3").exists());
        }
    }
}
