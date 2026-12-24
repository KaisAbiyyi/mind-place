//! Rebuildable, non-authoritative archive search projection.
//! Every durable source ID is registered in state.sqlite3, never assigned by this DB.
use mind_place_archive::{
    ArchiveStore, Capture, Conversation, ConversationSummary, SnapshotSummary,
};
use mind_place_security::vault_fence::VaultWriterFence;
use mind_place_state::{CipherKey, SourceDescriptor, SourceKey, StateStore};
use rusqlite::{params, Connection, OpenFlags, Transaction, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    ops::{Deref, DerefMut},
    path::{Path, PathBuf},
    time::Duration,
};

const APPLICATION_ID: i64 = 0x4D504958; // MPIX, deliberately distinct from state.
const SCHEMA_VERSION: i64 = 4;
const NAMESPACE: &str = "mind-place-chatgpt-archive-v1";

// Preserve historical ChatGPT source identity bytes; each newer provider has
// its own explicit local archive namespace.
pub(crate) fn namespace_for_provider(provider: &str) -> Option<&'static str> {
    match provider {
        "chatgpt" => Some(NAMESPACE),
        "gemini" => Some("mind-place-gemini-archive-v1"),
        "claude" => Some("mind-place-claude-archive-v1"),
        // Explicit owner-consented legacy/generic records are a distinct
        // canonical source, never an unaudited fallback to a named provider.
        "generic" => Some("mind-place-generic-archive-v1"),
        _ => None,
    }
}

/// Canonical source id that the index and MCP use for one archived
/// conversation, or `None` for an unknown provider. The owner UI uses it to
/// match saved chats to a client's read grants; it is never shown to people.
pub fn conversation_source_id(provider: &str, conversation_id: &str) -> Option<String> {
    let namespace = namespace_for_provider(provider)?;
    mind_place_state::canonical_source_id(&mind_place_state::SourceDescriptor {
        provider,
        source_namespace: namespace,
        source_kind: "conversation",
        key: mind_place_state::SourceKey::External(conversation_id),
    })
    .ok()
}
const MAX_CHUNK_BYTES: usize = 4096;
const SCHEMA: &str = include_str!("schema_v1.sql");
const GRAPH_SCHEMA: &str = include_str!("schema_v2.sql");
const GRAPH_GENERATION_SCHEMA: &str = include_str!("schema_v3.sql");
const GRAPHIFY_SCHEMA: &str = include_str!("schema_v4.sql");

pub mod context;
pub mod documents;
pub mod fetch;
pub mod graph;
pub mod graph_generation;
pub mod graph_maintenance;
pub mod graph_query;
pub mod graphify;
pub mod inspection;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_archive;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_import;
#[cfg(all(test, feature = "sqlcipher-preview"))]
mod vault_import_tests;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_legacy_migration;
#[cfg(feature = "sqlcipher-preview")]
mod vault_legacy_objects;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_online_backup;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_owner_migration;
#[cfg(feature = "sqlcipher-preview")]
pub mod vault_state_migration;
pub use context::{
    ContextBudget, ContextExcerpt, ContextGroup, ContextPack, ContextPreset, ContextRequest,
};
pub mod retrieval;
pub use fetch::{
    FetchBudget, FetchCursor, FetchGranularity, FetchRequest, FetchResponse, FetchSegment,
    VerifiedIndexedCapture,
};
pub use graph::{
    GraphEdge, GraphEvidence, GraphKind, GraphNode, GraphNodeRef, GraphOrigin, GraphProjection,
    GraphProjectionStats, GraphRelation,
};
pub use graph_generation::{GraphActivation, GraphGeneration, GraphInputHashes};
pub use graph_maintenance::{GraphBatchReceipt, GraphMaintenanceBatch, GraphMaintenanceJob};
pub use graph_query::{
    GraphCommunities, GraphCommunity, GraphDirection, GraphNeighborhood, GraphNeighborhoodRequest,
    GraphQueryEdge, GraphQueryNode,
};
pub use graphify::{
    graphify_prompt, inferred_edge, qualify_graphify_batch, submit_graphify_batch, GraphifyProfile,
    GraphifyPromptInput, GraphifyQualification,
};
pub use inspection::{ContextInspection, FetchInspection, RetrievalTrace, SearchInspection};
pub use retrieval::{
    MatchMode, QueryTerm, RetrievalFilters, RetrievalHit, RetrievalRequest, RetrievalResponse,
    ScoreContribution, WeightedQuery,
};

pub type Result<T> = std::result::Result<T, IndexError>;

#[derive(Debug, thiserror::Error)]
pub enum IndexError {
    #[error("index I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("index SQLite: {0}")]
    Sql(#[source] rusqlite::Error),
    #[error("archive: {0}")]
    Archive(#[from] mind_place_archive::ArchiveError),
    #[error("authority: {0}")]
    State(#[from] mind_place_state::StateError),
    #[error("unsafe index path")]
    UnsafePath,
    #[error("not a Mind Place derived index")]
    ForeignDatabase,
    #[error("unknown or damaged derived index; remove the disposable file to rebuild")]
    InvalidIndex,
    #[error("archive identity/integrity mismatch; raw evidence was not changed")]
    InvalidEvidence,
    #[error("index operation cancelled by security boundary")]
    Revoked,
    #[error("invalid index query")]
    InvalidQuery,
    #[error("stale derived graph generation; retry against the current fence")]
    StaleGeneration,
}

impl From<rusqlite::Error> for IndexError {
    fn from(error: rusqlite::Error) -> Self {
        mind_place_state::report_damage(&error);
        Self::Sql(error)
    }
}

impl IndexError {
    pub fn code(&self) -> &'static str {
        match self {
            Self::Io(_) => "MP_INDEX_IO",
            Self::Sql(_) => "MP_INDEX_SQL",
            Self::Archive(_) => "MP_INDEX_ARCHIVE",
            Self::State(mind_place_state::StateError::MigrationRequired { .. }) => {
                "MP_STATE_MIGRATION_REQUIRED"
            }
            Self::State(_) => "MP_INDEX_AUTHORITY",
            Self::UnsafePath => "MP_INDEX_UNSAFE_PATH",
            Self::ForeignDatabase => "MP_INDEX_FOREIGN_DATABASE",
            Self::InvalidIndex => "MP_INDEX_INVALID",
            Self::InvalidEvidence => "MP_INDEX_INVALID_EVIDENCE",
            Self::Revoked => "MP_INDEX_REVOKED",
            Self::InvalidQuery => "MP_INDEX_INVALID_QUERY",
            Self::StaleGeneration => "MP_INDEX_STALE_GENERATION",
        }
    }
}

// Both plaintext legacy and AEAD/SQLCipher vault captures feed the same
// validated, transactional FTS pipeline. This does not permit opening vault
// contents through the legacy ArchiveStore path.
pub(crate) trait CaptureArchiveReader {
    fn list_captures(&self) -> Result<Vec<ConversationSummary>>;
    fn read_capture(&self, id: &str, revision: Option<&str>) -> Result<Conversation>;
    fn capture_snapshots(&self, id: &str) -> Result<Vec<SnapshotSummary>>;
    /// Every visible chat (or only `only`) with its stored copies and the one
    /// that is shown. The vault answers from its catalog without decrypting.
    fn inventory(&self, only: Option<&str>) -> Result<Vec<ArchiveInventory>> {
        let mut out = Vec::new();
        for summary in self.list_captures()? {
            if only.is_some_and(|id| id != summary.id) {
                continue;
            }
            let current = self.read_capture(&summary.id, None)?.snapshot_id;
            let snapshots = self
                .capture_snapshots(&summary.id)?
                .into_iter()
                .map(|snapshot| snapshot.snapshot_id)
                .collect();
            out.push(ArchiveInventory {
                archive_id: summary.id,
                provider: summary.provider,
                conversation_id: summary.conversation_id,
                current,
                snapshots,
            });
        }
        Ok(out)
    }
    /// MP-9C: the source authority that index-derived disclosure (context,
    /// inspection) must consult before using a possibly stale FTS hit. The
    /// legacy plaintext reader has none here; the desktop and MCP boundaries
    /// refuse legacy archive access while plaintext state holds a tombstone.
    fn source_authority(&self) -> Result<Option<StateStore>>;
}

/// What the archive holds for one chat: identities only, no content.
#[derive(Clone, Debug)]
pub(crate) struct ArchiveInventory {
    pub archive_id: String,
    pub provider: String,
    pub conversation_id: String,
    /// The copy that is shown.
    pub current: String,
    pub snapshots: BTreeSet<String>,
}

#[derive(Clone, Copy)]
enum IndexPass<'a> {
    /// Compare every chat; read only the copies the index does not have.
    Changed,
    /// The same for one chat that was just saved.
    One(&'a str),
    /// Start again from the archive.
    Rebuild,
}

/// MP-9C: current source authority for index-derived disclosure. The derived
/// FTS projection is disposable and may predate a redaction until the next
/// sync/rebuild; because BM25 ranking and scores depend on corpus statistics
/// of EVERY indexed row, a hidden row that is still indexed would influence
/// visible results even when never returned. When the authority can enumerate
/// its tombstones (`hidden_sources`), readers therefore fail closed with
/// `StaleGeneration` while any hidden source is still indexed, and aggregate
/// counts exclude them exactly. A bare predicate (`FnMut(&str) -> Result<bool>`)
/// can only be asked about sources a query surfaces, so it fails closed when a
/// surfaced candidate is hidden.
pub trait SourceVisibility {
    fn is_visible(&mut self, source_id: &str) -> Result<bool>;
    /// Complete set of hidden source IDs, or `None` when not enumerable.
    fn hidden_sources(&mut self) -> Result<Option<Vec<String>>> {
        Ok(None)
    }
}

impl<F: FnMut(&str) -> Result<bool>> SourceVisibility for F {
    fn is_visible(&mut self, source_id: &str) -> Result<bool> {
        self(source_id)
    }
}

/// Authority-backed visibility with an enumerable tombstone set.
pub struct AuthorityVisibility<'a>(pub &'a StateStore);

impl SourceVisibility for AuthorityVisibility<'_> {
    fn is_visible(&mut self, source_id: &str) -> Result<bool> {
        Ok(!self.0.source_is_redacted(source_id)?)
    }
    fn hidden_sources(&mut self) -> Result<Option<Vec<String>>> {
        Ok(Some(self.0.redacted_source_ids()?))
    }
}

/// Visibility from an optional authority (legacy plaintext readers have none).
pub(crate) struct OptionalAuthorityVisibility<'a>(pub &'a Option<StateStore>);

impl SourceVisibility for OptionalAuthorityVisibility<'_> {
    fn is_visible(&mut self, source_id: &str) -> Result<bool> {
        match self.0 {
            Some(authority) => AuthorityVisibility(authority).is_visible(source_id),
            None => Ok(true),
        }
    }
    fn hidden_sources(&mut self) -> Result<Option<Vec<String>>> {
        match self.0 {
            Some(authority) => AuthorityVisibility(authority).hidden_sources(),
            None => Ok(Some(Vec::new())),
        }
    }
}

/// Fail closed when the derived projection still holds any hidden source.
pub(crate) fn assert_projection_current(
    db: &Connection,
    visible: &mut (impl SourceVisibility + ?Sized),
) -> Result<Option<String>> {
    let Some(hidden) = visible.hidden_sources()? else {
        return Ok(None);
    };
    if hidden.is_empty() {
        return Ok(Some("[]".into()));
    }
    let json = serde_json::to_string(&hidden).map_err(|_| IndexError::InvalidQuery)?;
    let stale: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM revisions WHERE source_id IN (SELECT value FROM json_each(?1)))
             OR EXISTS(SELECT 1 FROM chunks WHERE source_id IN (SELECT value FROM json_each(?1)))",
        [&json],
        |row| row.get(0),
    )?;
    if stale {
        return Err(IndexError::StaleGeneration);
    }
    Ok(Some(json))
}

impl CaptureArchiveReader for ArchiveStore {
    fn list_captures(&self) -> Result<Vec<ConversationSummary>> {
        Ok(ArchiveStore::list(self, "")?)
    }
    fn read_capture(&self, id: &str, revision: Option<&str>) -> Result<Conversation> {
        Ok(ArchiveStore::read(self, id, revision)?)
    }
    fn capture_snapshots(&self, id: &str) -> Result<Vec<SnapshotSummary>> {
        Ok(ArchiveStore::snapshots(self, id)?)
    }
    fn source_authority(&self) -> Result<Option<StateStore>> {
        Ok(None)
    }
}

#[cfg(feature = "sqlcipher-preview")]
impl CaptureArchiveReader for vault_archive::VaultCaptureStore {
    fn list_captures(&self) -> Result<Vec<ConversationSummary>> {
        vault_archive::VaultCaptureStore::list_complete_for_index(self)
    }
    fn read_capture(&self, id: &str, revision: Option<&str>) -> Result<Conversation> {
        vault_archive::VaultCaptureStore::read(self, id, revision)
    }
    fn capture_snapshots(&self, id: &str) -> Result<Vec<SnapshotSummary>> {
        vault_archive::VaultCaptureStore::snapshots(self, id)
    }
    fn inventory(&self, only: Option<&str>) -> Result<Vec<ArchiveInventory>> {
        vault_archive::VaultCaptureStore::inventory_for_index(self, only)
    }
    fn source_authority(&self) -> Result<Option<StateStore>> {
        Ok(Some(self.open_state_store()?))
    }
}

#[derive(Clone, Debug)]
pub struct IndexStore {
    path: PathBuf,
    cipher_key: Option<std::sync::Arc<CipherKey>>,
}

/// Holds the shared cross-process writer lock across a whole SQLCipher
/// projection transaction. Plaintext legacy indexes remain unchanged.
struct FencedIndexConnection {
    db: Connection,
    _writer: Option<VaultWriterFence>,
}
impl Deref for FencedIndexConnection {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        &self.db
    }
}
impl DerefMut for FencedIndexConnection {
    fn deref_mut(&mut self) -> &mut Connection {
        &mut self.db
    }
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct IndexStats {
    pub sources: i64,
    pub revisions: i64,
    pub chunks: i64,
    pub generation: i64,
    pub inserted_revisions: i64,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct SearchHit {
    pub source_id: String,
    pub archive_id: String,
    pub snapshot_id: String,
    pub message_id: String,
    pub part: i64,
    pub kind: String,
    pub role: String,
    pub title: String,
    pub snippet: String,
    pub score: f64,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub struct CurrentRevisionRef {
    pub source_id: String,
    pub archive_id: String,
    pub snapshot_id: String,
    pub provider: String,
    pub conversation_id: String,
    pub title: String,
    pub captured_at: String,
    pub completeness: String,
}

fn safe_path(path: &Path) -> Result<()> {
    for part in path.ancestors() {
        match fs::symlink_metadata(part) {
            Ok(meta) => {
                if meta.file_type().is_symlink() {
                    return Err(IndexError::UnsafePath);
                }
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    if meta.file_attributes() & 0x400 != 0 {
                        return Err(IndexError::UnsafePath);
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(())
}

fn configure(db: &Connection) -> Result<()> {
    db.busy_timeout(Duration::from_secs(5))?;
    db.pragma_update(None, "foreign_keys", "ON")?;
    db.pragma_update(None, "journal_mode", "WAL")?;
    db.pragma_update(None, "synchronous", "NORMAL")?;
    Ok(())
}

fn expected_schema_hash(version: i64) -> String {
    let mut hash = Sha256::new();
    hash.update(SCHEMA.as_bytes());
    if version >= 2 {
        hash.update(GRAPH_SCHEMA.as_bytes());
    }
    if version >= 3 {
        hash.update(GRAPH_GENERATION_SCHEMA.as_bytes());
    }
    if version >= 4 {
        hash.update(GRAPHIFY_SCHEMA.as_bytes());
    }
    format!("{:x}", hash.finalize())
}

fn verify(db: &Connection, check_integrity: bool) -> Result<()> {
    let app_id: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    if app_id != APPLICATION_ID {
        return Err(IndexError::ForeignDatabase);
    }
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if !(1..=SCHEMA_VERSION).contains(&version) {
        return Err(IndexError::InvalidIndex);
    }
    if check_integrity {
        let health: String = db.query_row("PRAGMA quick_check(1)", [], |r| r.get(0))?;
        if health != "ok" {
            return Err(IndexError::InvalidIndex);
        }
    }
    let schema_hash: String = db
        .query_row(
            "SELECT value FROM index_meta WHERE key='schema_hash'",
            [],
            |r| r.get(0),
        )
        .map_err(|_| IndexError::InvalidIndex)?;
    if schema_hash != expected_schema_hash(version) {
        return Err(IndexError::InvalidIndex);
    }
    Ok(())
}

impl IndexStore {
    /// Open after unlock only. Refuses an existing foreign/unrecognized file.
    /// Missing index files are safe to initialize because they contain no authority.
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_internal(path, None)
    }
    /// New encrypted vaults only; never modifies an existing plaintext index.
    pub fn open_encrypted(
        path: impl AsRef<Path>,
        raw_key: [u8; 32],
        gate: &mind_place_security::SecurityGate,
        lease: mind_place_security::UnlockLease,
    ) -> Result<Self> {
        Self::open_internal(path, Some(CipherKey::new(raw_key, gate, lease)))
    }
    fn open_internal(
        path: impl AsRef<Path>,
        cipher_key: Option<std::sync::Arc<CipherKey>>,
    ) -> Result<Self> {
        let opened = Self::open_checked(path, cipher_key);
        if matches!(
            opened,
            Err(IndexError::InvalidIndex | IndexError::ForeignDatabase)
        ) {
            mind_place_security::report_database_damage();
        }
        opened
    }
    fn open_checked(
        path: impl AsRef<Path>,
        cipher_key: Option<std::sync::Arc<CipherKey>>,
    ) -> Result<Self> {
        let reports = mind_place_security::database_damage_reports();
        let path = path.as_ref().to_owned();
        let parent = path.parent().ok_or(IndexError::UnsafePath)?;
        safe_path(parent)?;
        // Never materialize a cleartext search projection inside a vault.
        if cipher_key.is_none() && parent.join("vault-v1.json").exists() {
            return Err(IndexError::ForeignDatabase);
        }
        fs::create_dir_all(parent)?;
        safe_path(&path)?;
        let _writer_guard = if cipher_key.is_some() && parent.join("vault-v1.json").exists() {
            Some(VaultWriterFence::writer(parent).map_err(|_| IndexError::InvalidIndex)?)
        } else {
            None
        };
        let existed = path.exists();
        if existed {
            let ro = Connection::open_with_flags(
                &path,
                OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
            )?;
            if let Some(key) = cipher_key.as_ref() {
                key.unlock(&ro)?;
            }
            // Scanned in full earlier in this unlock: the key, application ID,
            // version and schema hash are still checked on every open.
            if cipher_key
                .as_ref()
                .is_some_and(|key| key.scan_passed(&path))
            {
                let version: i64 = ro.query_row("PRAGMA user_version", [], |r| r.get(0))?;
                verify(&ro, false)?;
                if version == SCHEMA_VERSION {
                    return Ok(Self { path, cipher_key });
                }
            }
            verify(&ro, true)?;
        }
        let mut db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_WRITE
                | OpenFlags::SQLITE_OPEN_CREATE
                | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        if let Some(key) = cipher_key.as_ref() {
            key.unlock(&db)?;
        }
        configure(&db)?;
        if !existed {
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(SCHEMA)?;
            tx.execute_batch(GRAPH_SCHEMA)?;
            tx.execute_batch(GRAPH_GENERATION_SCHEMA)?;
            tx.execute_batch(GRAPHIFY_SCHEMA)?;
            tx.pragma_update(None, "application_id", APPLICATION_ID)?;
            tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
            tx.execute(
                "INSERT INTO index_meta(key,value) VALUES('schema_hash',?1)",
                [expected_schema_hash(SCHEMA_VERSION)],
            )?;
            tx.commit()?;
        } else {
            let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
            if version < SCHEMA_VERSION {
                // Preserve existing FTS + MP-6A graph data. Both derived-schema
                // upgrades commit together; neither touches archives or state.
                let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
                if version == 1 {
                    tx.execute_batch(GRAPH_SCHEMA)?;
                }
                if version < 3 {
                    tx.execute_batch(GRAPH_GENERATION_SCHEMA)?;
                }
                tx.execute_batch(GRAPHIFY_SCHEMA)?;
                tx.execute(
                    "UPDATE index_meta SET value=?1 WHERE key='schema_hash'",
                    [expected_schema_hash(SCHEMA_VERSION)],
                )?;
                tx.pragma_update(None, "user_version", SCHEMA_VERSION)?;
                tx.commit()?;
            }
        }
        verify(&db, false)?;
        if let Some(key) = cipher_key.as_ref() {
            key.record_scan(&path, reports);
        }
        Ok(Self { path, cipher_key })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Create an encrypted, create-new SQLCipher snapshot containing committed
    /// WAL pages. This is a single derived-index primitive ONLY: not a vault-
    /// wide online backup or cross-DB generation cut.
    #[cfg(feature = "sqlcipher-preview")]
    pub fn create_encrypted_online_snapshot(&self, destination: impl AsRef<Path>) -> Result<()> {
        use rusqlite::backup::Backup;
        use std::fs::{File, OpenOptions};
        use std::io::Read;

        let key = self.cipher_key.as_ref().ok_or(IndexError::InvalidIndex)?;
        let destination = destination.as_ref();
        let parent = destination.parent().ok_or(IndexError::UnsafePath)?;
        safe_path(parent)?;
        safe_path(destination)?;
        if destination == self.path || !parent.is_dir() {
            return Err(IndexError::UnsafePath);
        }
        let vault_parent = self.path.parent().ok_or(IndexError::UnsafePath)?;
        let _writer_fence = if vault_parent.join("vault-v1.json").exists() {
            Some(VaultWriterFence::writer(vault_parent).map_err(|_| IndexError::InvalidIndex)?)
        } else {
            None
        };
        let source = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        key.unlock(&source)?;
        verify(&source, true)?;

        // Reserve the destination before any SQLite I/O; never overwrite a
        // preexisting backup, even on wrong-key or interrupted operations.
        let placeholder = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(destination)?;
        placeholder.sync_all()?;
        drop(placeholder);
        let mut target = Connection::open_with_flags(
            destination,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        key.unlock(&target)?;
        {
            let backup = Backup::new(&source, &mut target)?;
            backup.run_to_completion(64, Duration::from_millis(50), None)?;
        }
        key.unlock(&target)?;
        verify(&target, true)?;
        drop(target);
        drop(source);
        let mut first = [0u8; 16];
        File::open(destination)?.read_exact(&mut first)?;
        if &first == b"SQLite format 3\0" {
            return Err(IndexError::InvalidIndex);
        }
        Ok(())
    }

    fn connection(&self) -> Result<FencedIndexConnection> {
        safe_path(&self.path)?;
        let parent = self.path.parent().ok_or(IndexError::UnsafePath)?;
        let writer = if self.cipher_key.is_some() && parent.join("vault-v1.json").exists() {
            Some(VaultWriterFence::writer(parent).map_err(|_| IndexError::InvalidIndex)?)
        } else {
            None
        };
        let db = Connection::open_with_flags(
            &self.path,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        if let Some(key) = self.cipher_key.as_ref() {
            key.unlock(&db)?;
        }
        configure(&db)?;
        // Full integrity scans are done on open, not per hot search or transaction.
        verify(&db, false)?;
        Ok(FencedIndexConnection {
            db,
            _writer: writer,
        })
    }

    pub fn stats(&self) -> Result<IndexStats> {
        let db = self.connection()?;
        stats(&db, 0)
    }

    /// MP-9C: aggregates that count only visible sources, so a stale
    /// projection never discloses how many hidden revisions/chunks exist.
    pub fn stats_visible(&self, visible: &mut impl SourceVisibility) -> Result<IndexStats> {
        let db = self.connection()?;
        let Some(hidden) = visible.hidden_sources()? else {
            return stats(&db, 0);
        };
        let json = serde_json::to_string(&hidden).map_err(|_| IndexError::InvalidQuery)?;
        let count = |sql: &str| db.query_row(sql, [&json], |row| row.get::<_, i64>(0));
        Ok(IndexStats {
            sources: count(
                "SELECT COUNT(DISTINCT source_id) FROM revisions
                 WHERE source_id NOT IN (SELECT value FROM json_each(?1))",
            )?,
            revisions: count(
                "SELECT COUNT(*) FROM revisions
                 WHERE source_id NOT IN (SELECT value FROM json_each(?1))",
            )?,
            chunks: count(
                "SELECT COUNT(*) FROM chunks
                 WHERE source_id NOT IN (SELECT value FROM json_each(?1))",
            )?,
            generation: db.query_row(
                "SELECT CAST(value AS INTEGER) FROM index_meta WHERE key='generation'",
                [],
                |row| row.get(0),
            )?,
            inserted_revisions: 0,
        })
    }

    pub fn sync(&self, archive: &ArchiveStore, authority: &StateStore) -> Result<IndexStats> {
        self.sync_with_check(archive, authority, || Ok(()))
    }

    /// Check the unlock lease before every source and before committing.
    /// An interrupted scan leaves the previous search generation untouched.
    pub fn sync_with_check(
        &self,
        archive: &ArchiveStore,
        authority: &StateStore,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        self.index(archive, authority, IndexPass::Changed, &mut check)
    }

    #[cfg(feature = "sqlcipher-preview")]
    pub fn sync_vault_with_check(
        &self,
        archive: &vault_archive::VaultCaptureStore,
        authority: &StateStore,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        self.index(archive, authority, IndexPass::Changed, &mut check)
    }

    /// Bring the index up to date for one chat that was just saved. Other chats
    /// are left as they are, except that forgotten ones are always removed.
    #[cfg(feature = "sqlcipher-preview")]
    pub fn sync_vault_chat_with_check(
        &self,
        archive: &vault_archive::VaultCaptureStore,
        authority: &StateStore,
        archive_id: &str,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        self.index(archive, authority, IndexPass::One(archive_id), &mut check)
    }

    #[cfg(feature = "sqlcipher-preview")]
    pub fn rebuild_vault_with_check(
        &self,
        archive: &vault_archive::VaultCaptureStore,
        authority: &StateStore,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        self.index(archive, authority, IndexPass::Rebuild, &mut check)
    }

    pub fn rebuild(&self, archive: &ArchiveStore, authority: &StateStore) -> Result<IndexStats> {
        self.rebuild_with_check(archive, authority, || Ok(()))
    }

    pub fn rebuild_with_check(
        &self,
        archive: &ArchiveStore,
        authority: &StateStore,
        mut check: impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        self.index(archive, authority, IndexPass::Rebuild, &mut check)
    }

    fn index(
        &self,
        archive: &impl CaptureArchiveReader,
        authority: &StateStore,
        pass: IndexPass<'_>,
        check: &mut impl FnMut() -> Result<()>,
    ) -> Result<IndexStats> {
        check()?;
        let only = match pass {
            IndexPass::One(archive_id) => Some(archive_id),
            IndexPass::Changed | IndexPass::Rebuild => None,
        };
        // Acquire/validate the full conversation list before starting a mutation.
        let inventory = archive.inventory(only)?;
        let registered = authority.registered_source_ids()?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if matches!(pass, IndexPass::Rebuild) {
            tx.execute("DELETE FROM revisions", [])?;
        }
        let generation: i64 = tx.query_row(
            "SELECT CAST(value AS INTEGER) FROM index_meta WHERE key='generation'",
            [],
            |r| r.get(0),
        )?;
        let generation = generation.checked_add(1).ok_or(IndexError::InvalidIndex)?;
        // What is indexed now: (chat, copy) -> shown. Compared with the archive
        // BEFORE anything is decrypted, so an unchanged chat costs no read.
        let mut indexed = BTreeMap::<String, BTreeMap<String, bool>>::new();
        {
            let mut statement = tx.prepare(
                "SELECT source_id,snapshot_id,is_current FROM revisions
                 WHERE ?1 IS NULL OR archive_id=?1",
            )?;
            let mut rows = statement.query([only])?;
            while let Some(row) = rows.next()? {
                indexed
                    .entry(row.get(0)?)
                    .or_default()
                    .insert(row.get(1)?, row.get(2)?);
            }
        }
        let mut inserted = 0;
        let mut changed = BTreeSet::<String>::new();
        for chat in inventory {
            check()?;
            let namespace =
                namespace_for_provider(&chat.provider).ok_or(IndexError::InvalidEvidence)?;
            if mind_place_archive::archive_id(&chat.provider, &chat.conversation_id)
                != chat.archive_id
                || !chat.snapshots.contains(&chat.current)
            {
                return Err(IndexError::InvalidEvidence);
            }
            // An explicit provider-local namespace avoids cross-provider identity
            // collisions without pretending an unobserved account ID exists.
            let source = SourceDescriptor {
                provider: &chat.provider,
                source_namespace: namespace,
                source_kind: "conversation",
                key: SourceKey::External(&chat.conversation_id),
            };
            let source_id = mind_place_state::canonical_source_id(&source)?;
            if !registered.contains(&source_id) {
                authority.register_source(&source)?;
            }
            let mut known = indexed.remove(&source_id).unwrap_or_default();
            for snapshot_id in &chat.snapshots {
                let current = *snapshot_id == chat.current;
                match known.remove(snapshot_id) {
                    Some(shown) if shown == current => continue,
                    Some(_) => {
                        tx.execute(
                            "UPDATE revisions SET is_current=?3
                             WHERE source_id=?1 AND snapshot_id=?2",
                            params![source_id, snapshot_id, i64::from(current)],
                        )?;
                    }
                    None => {
                        check()?;
                        let stored = archive.read_capture(&chat.archive_id, Some(snapshot_id))?;
                        let capture = &stored.capture;
                        verify_snapshot(capture, snapshot_id)?;
                        if capture.conversation_id != chat.conversation_id
                            || capture.provider != chat.provider
                        {
                            return Err(IndexError::InvalidEvidence);
                        }
                        tx.execute(
                            "INSERT INTO revisions(source_id,archive_id,snapshot_id,provider,
                             conversation_id,title,source_url,captured_at,completeness,
                             is_current,seen_generation)
                             VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
                            params![
                                source_id,
                                chat.archive_id,
                                snapshot_id,
                                capture.provider,
                                capture.conversation_id,
                                capture.title,
                                capture.source_url,
                                capture.captured_at,
                                capture.completeness,
                                i64::from(current),
                                generation
                            ],
                        )?;
                        insert_capture(&tx, &source_id, snapshot_id, capture)?;
                        inserted += 1;
                    }
                }
                changed.insert(source_id.clone());
            }
            if !known.is_empty() {
                indexed.insert(source_id, known);
            }
        }
        // Prune only derived rows. The archive and authoritative identities
        // remain intact. What is left in `indexed` is no longer in the archive
        // (or no longer visible).
        for (source_id, snapshots) in &indexed {
            for snapshot_id in snapshots.keys() {
                tx.execute(
                    "DELETE FROM revisions WHERE source_id=?1 AND snapshot_id=?2",
                    params![source_id, snapshot_id],
                )?;
            }
            changed.insert(source_id.clone());
        }
        // Ask the authority again, last: a chat forgotten while this ran, or one
        // this pass did not look at, leaves in this same transaction.
        for source_id in authority.redacted_source_ids()? {
            if tx.execute("DELETE FROM revisions WHERE source_id=?1", [&source_id])? > 0 {
                changed.insert(source_id);
            }
        }
        if matches!(pass, IndexPass::Rebuild) {
            graph::refresh_archive_graph(&tx)?;
        } else {
            graph::update_archive_graph(&tx, &changed)?;
        }
        tx.execute(
            "UPDATE index_meta SET value=?1 WHERE key='generation'",
            [generation.to_string()],
        )?;
        check()?;
        tx.commit()?;
        stats(&db, inserted)
    }

    /// Provisional Phase 1D lexical lookup. Phase 2 will own ranking/filters.
    pub fn search(
        &self,
        query: &str,
        include_history: bool,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        self.search_visible(query, include_history, limit, &mut |_: &str| Ok(true))
    }

    /// MP-9C: lexical lookup under current source authority. Fails closed with
    /// `StaleGeneration` while a hidden source is still indexed (it would
    /// displace visible hits at LIMIT and shift BM25 scores); a bare predicate
    /// fails closed if any surfaced hit is hidden.
    pub fn search_visible(
        &self,
        query: &str,
        include_history: bool,
        limit: usize,
        visible: &mut impl SourceVisibility,
    ) -> Result<Vec<SearchHit>> {
        if query.trim().is_empty() || query.len() > 1024 || limit == 0 || limit > 100 {
            return Err(IndexError::InvalidQuery);
        }
        let db = self.connection()?;
        assert_projection_current(&db, visible)?;
        let mut statement = db.prepare(
            "SELECT c.source_id,r.archive_id,c.snapshot_id,c.message_id,c.part,
                    c.kind,c.role,r.title,
                    snippet(chunks_fts,0,'[',']','…',18),
                    bm25(chunks_fts)
             FROM chunks_fts
             JOIN chunks c ON c.id=chunks_fts.rowid
             JOIN revisions r ON r.source_id=c.source_id AND r.snapshot_id=c.snapshot_id
             WHERE chunks_fts MATCH ?1 AND (?2=1 OR r.is_current=1)
             ORDER BY bm25(chunks_fts), c.source_id, c.snapshot_id, c.id
             LIMIT ?3",
        )?;
        let rows = statement.query_map(
            params![query, i64::from(include_history), limit as i64],
            |row| {
                Ok(SearchHit {
                    source_id: row.get(0)?,
                    archive_id: row.get(1)?,
                    snapshot_id: row.get(2)?,
                    message_id: row.get(3)?,
                    part: row.get(4)?,
                    kind: row.get(5)?,
                    role: row.get(6)?,
                    title: row.get(7)?,
                    snippet: row.get(8)?,
                    score: row.get(9)?,
                })
            },
        )?;
        let hits = rows.collect::<std::result::Result<Vec<_>, _>>()?;
        for hit in &hits {
            if !visible.is_visible(&hit.source_id)? {
                return Err(IndexError::StaleGeneration);
            }
        }
        Ok(hits)
    }

    /// Resolves current indexed revision metadata for the specified visible
    /// sources, failing closed if any hidden source remains in the index.
    pub fn current_revisions_for_sources(
        &self,
        source_ids: &[String],
        visible: &mut (impl SourceVisibility + ?Sized),
    ) -> Result<Vec<CurrentRevisionRef>> {
        let db = self.connection()?;
        assert_projection_current(&db, visible)?;
        if source_ids.is_empty() {
            return Ok(Vec::new());
        }
        let json = serde_json::to_string(source_ids).map_err(|_| IndexError::InvalidQuery)?;
        let mut statement = db.prepare(
            "SELECT source_id, archive_id, snapshot_id, provider, conversation_id,
                    title, captured_at, completeness
             FROM revisions
             WHERE is_current = 1
               AND source_id IN (SELECT value FROM json_each(?1))
             ORDER BY source_id, snapshot_id",
        )?;
        let rows = statement.query_map([&json], |row| {
            Ok(CurrentRevisionRef {
                source_id: row.get(0)?,
                archive_id: row.get(1)?,
                snapshot_id: row.get(2)?,
                provider: row.get(3)?,
                conversation_id: row.get(4)?,
                title: row.get(5)?,
                captured_at: row.get(6)?,
                completeness: row.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for item in rows {
            let item = item?;
            if !visible.is_visible(&item.source_id)? {
                return Err(IndexError::StaleGeneration);
            }
            if seen.insert(item.source_id.clone()) {
                out.push(item);
            }
        }
        Ok(out)
    }
}

fn stats(db: &Connection, inserted_revisions: i64) -> Result<IndexStats> {
    let count = |sql| db.query_row(sql, [], |row| row.get::<_, i64>(0));
    Ok(IndexStats {
        sources: count("SELECT COUNT(DISTINCT source_id) FROM revisions")?,
        revisions: count("SELECT COUNT(*) FROM revisions")?,
        chunks: count("SELECT COUNT(*) FROM chunks")?,
        generation: count("SELECT CAST(value AS INTEGER) FROM index_meta WHERE key='generation'")?,
        inserted_revisions,
    })
}

fn verify_snapshot(capture: &Capture, snapshot_id: &str) -> Result<()> {
    // ArchiveStore::save computes the revision identity over this exact
    // normalized capture with observation time removed.
    let mut revision = capture.clone();
    revision.captured_at.clear();
    let bytes = serde_json::to_vec(&revision).map_err(|_| IndexError::InvalidEvidence)?;
    if format!("{:x}", Sha256::digest(&bytes)) != snapshot_id {
        return Err(IndexError::InvalidEvidence);
    }
    Ok(())
}

fn insert_capture(
    tx: &Transaction<'_>,
    source_id: &str,
    snapshot_id: &str,
    capture: &Capture,
) -> Result<()> {
    insert_parts(
        tx,
        source_id,
        snapshot_id,
        "@title",
        "title",
        "title",
        None,
        &capture.title,
    )?;
    for message in &capture.messages {
        insert_parts(
            tx,
            source_id,
            snapshot_id,
            &message.id,
            "message",
            &message.role,
            message.model.as_deref(),
            &message.text,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn insert_parts(
    tx: &Transaction<'_>,
    source_id: &str,
    snapshot_id: &str,
    message_id: &str,
    kind: &str,
    role: &str,
    model: Option<&str>,
    text: &str,
) -> Result<()> {
    let mut offset = 0;
    let mut part = 0i64;
    while offset < text.len() {
        let mut end = (offset + MAX_CHUNK_BYTES).min(text.len());
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        if end == offset {
            return Err(IndexError::InvalidEvidence);
        }
        let chunk = &text[offset..end];
        if !chunk.trim().is_empty() {
            tx.execute(
                "INSERT INTO chunks(source_id,snapshot_id,message_id,part,kind,role,model,body)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![
                    source_id,
                    snapshot_id,
                    message_id,
                    part,
                    kind,
                    role,
                    model,
                    chunk
                ],
            )?;
        }
        offset = end;
        part += 1;
    }
    Ok(())
}
