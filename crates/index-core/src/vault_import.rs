//! In-app import into the encrypted vault (MP-R1-WP01 phase 2, design §5–§7).
//!
//! The RAW-01 phases with every at-rest byte encrypted:
//! 1. **Preflight**: one import job per vault (cross-process job lock), stale
//!    temporaries swept under the exclusive writer fence, disk-space check.
//! 2. **Measure, authorize, re-measure**: `SourceManifest` and the owner's
//!    capability, exactly as the plaintext job.
//! 3. **Stage** every record into the ciphertext spool (`import_staged` rows
//!    committed with each item), 4. **verify** (one transaction to `verified`).
//! 5. **Publish** in batches of 64: the batch's intents first, then per item:
//!    privacy fence → redaction check (a removed source writes no object) →
//!    writer fence → capability check (returns and holds nothing) → `ImportRaw`
//!    → `ImportEvidence` (existence-first) → projection → ONE catalog
//!    transaction. Lock order: privacy → writer → SQLite. The gate mutex is
//!    never held across vault work: every vault primitive re-validates the
//!    lease, so a Lock stops the job at the next primitive.
//! 6. **Complete**: receipt from the done rows, spool deleted, then one index
//!    sync after every fence is released.
//!
//! Evidence objects hold source facts only (§3); parser output lives in the
//! append-only dispositions. Re-import is never required.
use crate::vault_archive::{CaptureOrigin, VaultCaptureStore};
use crate::{IndexError, Result};
use mind_place_archive::historical::{
    self as hist, ImportPoint, SourceImportRequest, SourceManifest, StageSink, StagedDisposition,
    StagedItem, StagedRoot,
};
use mind_place_archive::{
    archive_id, snapshot_identity, validate_historical_capture, validate_stored_capture, Capture,
    SaveReceipt, MAX_CAPTURE_BYTES,
};
use mind_place_security::{
    vault::ContentKind,
    vault_fence::{ImportJobsLock, VaultWriterFence},
    vault_spool::{delete_all_spools, ImportSpool, SpoolDigest, SpoolRole},
    SecurityError, UnlockLease,
};
use mind_place_state::{
    canonical_source_id, ImportForgetImpact, SourceDescriptor, SourceKey, StateError, StateStore,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{cell::Cell, collections::HashSet, sync::Mutex};

/// Items per intent batch (design §5.5).
pub const IMPORT_BATCH: usize = 64;

fn coded(code: &str, detail: &str) -> IndexError {
    IndexError::Archive(hist::historical_error(code, detail))
}

/// Security errors at vault primitives: a Lock is a revocation, anything else
/// is an integrity failure. Never carries content.
fn security(error: SecurityError) -> IndexError {
    match error {
        SecurityError::Locked => IndexError::Revoked,
        _ => IndexError::InvalidEvidence,
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn unhex32(value: &str) -> Option<[u8; 32]> {
    if value.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in value.as_bytes().chunks(2).enumerate() {
        let text = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(text, 16).ok()?;
    }
    Some(out)
}

fn now_rfc3339() -> String {
    time::OffsetDateTime::now_utc()
        .format(&time::format_description::well_known::Rfc3339)
        .unwrap_or_default()
}

// ---------------------------------------------------------------- re-entrancy

thread_local! {
    /// Depth of import publication sections on this thread that hold the
    /// exclusive privacy fence.
    static PUBLISHING_UNDER_PRIVACY: Cell<usize> = const { Cell::new(0) };
}

/// Marks this thread as holding the privacy fence for import publication.
/// `privacy_reader` does not refuse a thread that holds the exclusive lock and
/// would hang, so every public read, list, snapshot or capture API refuses to
/// run while this guard is alive (design §5, re-entrancy rule).
pub(crate) struct PublishGuard(());

impl PublishGuard {
    fn enter() -> Self {
        PUBLISHING_UNDER_PRIVACY.with(|depth| depth.set(depth.get() + 1));
        Self(())
    }
}

impl Drop for PublishGuard {
    fn drop(&mut self) {
        PUBLISHING_UNDER_PRIVACY.with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

/// Debug builds panic (a programming error); release builds refuse.
pub(crate) fn refuse_reentrant_call() -> Result<()> {
    if PUBLISHING_UNDER_PRIVACY.with(|depth| depth.get()) > 0 {
        if cfg!(debug_assertions) {
            panic!(
                "MP_IMPORT_REENTRANT: a public vault read, list, snapshot or capture API was \
                 called while the import publish path holds the privacy fence"
            );
        }
        return Err(coded(
            "E_IMPORT_REENTRANT",
            "A vault read was attempted inside import publication",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------- test knobs

#[cfg(test)]
pub(crate) mod knobs {
    use std::cell::{Cell, RefCell};
    thread_local! {
        /// Simulates a newer importer build (string, number).
        pub static VERSION: RefCell<Option<(String, u32)>> = const { RefCell::new(None) };
        /// Simulates a parser change that shifts `record_index`.
        pub static RECORD_INDEX_SHIFT: Cell<u64> = const { Cell::new(0) };
        /// Makes `register_source` report `MemoryDenied`.
        pub static FORCE_MEMORY_DENIED: Cell<bool> = const { Cell::new(false) };
    }
}

#[cfg(test)]
pub(crate) mod tests_support {
    /// Runs the §6 superseded update on a catalog connection.
    pub fn update_superseded(db: &rusqlite::Connection, evidence_id: &str, archive: &str) {
        crate::vault_archive::VaultCaptureStore::update_superseded(db, evidence_id, archive)
            .unwrap();
    }
}

fn importer_version() -> (String, u32) {
    #[cfg(test)]
    if let Some(version) = knobs::VERSION.with(|v| v.borrow().clone()) {
        return version;
    }
    (
        hist::IMPORTER_VERSION.to_owned(),
        hist::IMPORTER_VERSION_NUMBER,
    )
}

fn record_index_of(item: &StagedItem) -> u64 {
    #[cfg(test)]
    {
        item.record_index() + knobs::RECORD_INDEX_SHIFT.with(|shift| shift.get())
    }
    #[cfg(not(test))]
    {
        item.record_index()
    }
}

// ---------------------------------------------------------------- public types

/// An owner-authorized vault import. The source, provider and manifest come
/// from the capability; nothing about the source is taken from the caller.
pub struct VaultImportRequest<'a> {
    pub source: SourceImportRequest<'a>,
    /// After completion, sync the derived search index once, serialized with
    /// this writer gate (the desktop's archive/index write gate) and under the
    /// disclosure fence, after every import fence is released. `None`: the
    /// caller syncs.
    pub index_write_gate: Option<&'a Mutex<()>>,
    /// Free bytes required before staging: this factor times the measured
    /// bytes of the selected members (spool plus objects, design §5.1).
    /// 0 disables the check.
    pub disk_space_factor: u64,
}

impl<'a> VaultImportRequest<'a> {
    pub fn new(source: SourceImportRequest<'a>) -> Self {
        Self {
            source,
            index_write_gate: None,
            disk_space_factor: 3,
        }
    }
}

/// Whether the post-import index sync ran. Not stored in the receipt.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum IndexSyncOutcome {
    #[default]
    NotRequested,
    Synced,
    /// The import stands; the existing sync path retries later.
    Failed,
}

/// Counts only: no path, title or content.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VaultImportReceipt {
    pub schema_version: u32,
    pub job_key: String,
    pub importer_version: String,
    pub importer_version_number: u32,
    pub provider: String,
    pub manifest_sha256: String,
    pub staged_root_sha256: String,
    pub records_scanned: u64,
    pub projected: u64,
    pub raw_only: u64,
    pub rejected: u64,
    /// Records of a source the owner removed: no object was written.
    pub source_removed: u64,
    pub raw_bytes_preserved: u64,
    /// The job needed more than one run.
    pub resumed: bool,
    /// This call returned the stored receipt of a finished job after checking
    /// that every object it lists still exists.
    pub already_complete: bool,
    #[serde(skip)]
    pub index_sync: IndexSyncOutcome,
}

/// Content-free integrity audit returned by [`VaultCaptureStore::verify_import_integrity_for_harness`]
/// for the local qualification harness (`import_trio_local_vault --vault`, design §15).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VaultImportAudit {
    pub raw_objects: u64,
    pub raw_hash_mismatch: u64,
    pub evidence_objects: u64,
    pub evidence_mismatch: u64,
    pub archive_objects: u64,
    pub archive_mismatch: u64,
    pub reason_categories: std::collections::BTreeMap<String, u64>,
    pub gemini_unread_time_shapes: std::collections::BTreeMap<String, u64>,
}

/// Strips quoted fragments (which might echo a provider field) and digits from
/// fixed importer reasons so only the structural category remains.
pub fn content_free_category(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars().take(256) {
        match c {
            '\'' | '"' | '`' => {
                out.push('…');
                break;
            }
            c if c.is_ascii_digit() => {
                if !out.ends_with('#') {
                    out.push('#');
                }
            }
            c => out.push(c),
        }
    }
    out
}

/// Single-use proof for [`VaultCaptureStore::save_authorized_import`]. Minted
/// only by the vault import job after the per-item checks of §5, while it
/// holds the privacy fence. Consumed by value; neither `Clone` nor `Copy`.
pub struct VerifiedImportItem {
    lease: UnlockLease,
    job_id: String,
    provider: String,
    evidence_id: String,
    archive_id: String,
    snapshot_id: String,
    record: ImportItemRecord,
}

/// Catalog facts of one published item.
#[derive(Clone, Debug)]
pub(crate) struct ImportItemRecord {
    job_key: String,
    seq: u64,
    importer_version_number: u32,
    provider: String,
    evidence_id: String,
    manifest_sha256: String,
    member_path: String,
    member_sha256: String,
    offset: u64,
    length: u64,
    payload_sha256: String,
    payload_bytes: u64,
    record_index: u64,
    source_identifier: String,
    envelope_domain: String,
    source_key: Option<String>,
    metadata_json: String,
}

/// Source facts only (design §3): identical bytes for the same source slice
/// under every importer version.
#[derive(Serialize)]
struct EvidenceFacts<'a> {
    schema_version: u32,
    evidence_id: &'a str,
    manifest_sha256: &'a str,
    member_path: &'a str,
    member_sha256: &'a str,
    offset: u64,
    length: u64,
    payload_sha256: &'a str,
    payload_bytes: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Projected,
    RawOnly,
    Rejected,
    SourceRemoved,
}

impl Outcome {
    fn as_str(self) -> &'static str {
        match self {
            Self::Projected => "projected",
            Self::RawOnly => "raw-only",
            Self::Rejected => "rejected",
            Self::SourceRemoved => "source-removed",
        }
    }
}

struct JobRow {
    provider: String,
    importer_version: String,
    manifest_sha256: String,
    phase: String,
    stage_nonce: [u8; 16],
    item_count: u64,
    staged_root_sha256: Option<String>,
    receipt_json: Option<String>,
}

/// Source registration for one record (design §7): every record that names a
/// provider id. A projection uses its conversation id (duplicates are already
/// disambiguated, Gemini `-occN` is part of the id); a raw-only record uses
/// its source identifier. Claude project records are `project` sources.
fn source_descriptor(item: &StagedItem) -> Option<(String, &'static str, &'static str)> {
    let provider = item.provider();
    let namespace = crate::namespace_for_provider(provider)?;
    let kind =
        if item.envelope_domain() == mind_place_archive::importers::claude_export::PROJECT_DOMAIN {
            "project"
        } else {
            "conversation"
        };
    let key = match item.disposition() {
        StagedDisposition::Projected { capture, .. } => capture.conversation_id.clone(),
        _ if provider == "chatgpt" => item.source_identifier().to_ascii_lowercase(),
        _ => item.source_identifier().to_owned(),
    };
    if key.trim().is_empty() {
        return None;
    }
    Some((key, namespace, kind))
}

struct VaultSpoolSink<'a> {
    store: &'a VaultCaptureStore,
    spool: &'a ImportSpool<'a>,
    nonce: [u8; 16],
    job_key: &'a str,
}

impl StageSink for VaultSpoolSink<'_> {
    fn stage(&mut self, seq: u64, raw: &[u8], item_json: &[u8]) -> mind_place_archive::Result<()> {
        let staged = || -> Result<()> {
            let store = self.store;
            let raw_digest = self
                .spool
                .write(
                    &store.gate,
                    store.lease,
                    seq,
                    SpoolRole::Raw,
                    &self.nonce,
                    raw,
                )
                .map_err(security)?;
            let item_digest = self
                .spool
                .write(
                    &store.gate,
                    store.lease,
                    seq,
                    SpoolRole::Item,
                    &self.nonce,
                    item_json,
                )
                .map_err(security)?;
            let mut db = store.connection()?;
            let tx = db.transaction()?;
            for (role, digest) in [("raw", raw_digest), ("item", item_digest)] {
                tx.execute(
                    "INSERT INTO import_staged(job_key,seq,role,sha256,bytes) VALUES(?1,?2,?3,?4,?5)
                     ON CONFLICT(job_key,seq,role) DO UPDATE
                     SET sha256=excluded.sha256, bytes=excluded.bytes",
                    params![
                        self.job_key,
                        seq as i64,
                        role,
                        hex(&digest.sha256),
                        digest.bytes as i64
                    ],
                )?;
            }
            tx.commit()?;
            Ok(())
        };
        staged().map_err(|error| match error {
            IndexError::Archive(error) => error,
            IndexError::Revoked => hist::historical_error(
                "E_AUTHORIZATION",
                "Owner import authorization is invalid or revoked",
            ),
            _ => hist::historical_error("E_STAGING_IO", "The import spool could not be written"),
        })
    }
}

// ---------------------------------------------------------------- the job

impl VaultCaptureStore {
    /// Runs an owner-authorized import into the encrypted vault. A failure
    /// while staging leaves a job that restages on the next run; a failure
    /// while publishing keeps the verified spool so the same call resumes
    /// (under the same or a new authorization). Re-running a finished job
    /// returns its receipt after checking every object it lists exists.
    pub fn import_authorized_source(
        &self,
        request: &VaultImportRequest<'_>,
    ) -> Result<VaultImportReceipt> {
        refuse_reentrant_call()?;
        let src = &request.source;
        let cap = src.capability;
        if src.lease != self.lease {
            return Err(IndexError::Revoked);
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let (version, version_number) = importer_version();
        let members = hist::normalized_members(src)?;
        self.verify_capability(src, cap.manifest_hash())?;
        let _job_lock = ImportJobsLock::try_acquire(&self.root)
            .map_err(security)?
            .ok_or_else(|| coded("E_JOB_BUSY", "Another import is running"))?;

        // Independent measurement at job start, pinned against the capability.
        let manifest =
            SourceManifest::measure_interruptible(cap.source_root(), src.limits.manifest, &|| {
                src.progress.measuring()
            })?;
        if manifest.sha256() != cap.manifest_hash() {
            return Err(coded(
                "E_SOURCE_CHANGED",
                "Import source changed since it was authorized",
            ));
        }
        let mut member_bytes = 0u64;
        for member in &members {
            let entry = manifest.entry(&member.path).ok_or_else(|| {
                coded(
                    "E_MEMBER_UNKNOWN",
                    "An import member is not part of the measured source",
                )
            })?;
            member_bytes = member_bytes.saturating_add(entry.size);
        }
        let job_key = hist::job_key(&version, cap.provider(), &manifest, &members, &src.limits);
        let key_bytes = unhex32(&job_key).ok_or(IndexError::InvalidEvidence)?;
        let spool = ImportSpool::open(&self.root, &self.vault, &self.gate, self.lease, key_bytes)
            .map_err(security)?;

        // §5.1 preflight: stale temporaries left by a crash.
        self.storage()?
            .sweep_stale_temporaries(
                &self.gate,
                self.lease,
                &[
                    ContentKind::Archive,
                    ContentKind::ImportRaw,
                    ContentKind::ImportEvidence,
                ],
            )
            .map_err(security)?;

        let existing = self.load_job(&job_key)?;
        if let Some(job) = &existing {
            if job.manifest_sha256 != manifest.sha256_hex()
                || job.provider != cap.provider()
                || job.importer_version != version
            {
                return Err(coded("E_STATE_CORRUPT", "Import job state does not match"));
            }
            if job.phase == "complete" {
                return self.completed_receipt(&job_key, job);
            }
        }
        if request.disk_space_factor > 0 {
            let needed = member_bytes.saturating_mul(request.disk_space_factor);
            if hist::available_space(&self.root)? < needed {
                return Err(coded(
                    "E_DISK_SPACE",
                    "Not enough free disk space for this import",
                ));
            }
        }
        let resumed = existing.is_some();

        let (nonce, item_count, staged_root) = match existing {
            None => {
                let nonce = ImportSpool::new_stage_nonce().map_err(security)?;
                self.insert_job(
                    &job_key,
                    cap.provider(),
                    &version,
                    version_number,
                    &manifest,
                    &nonce,
                )?;
                self.stage_into_spool(src, &manifest, &members, &spool, &job_key, None)?
            }
            Some(job) if job.phase == "verified" => {
                let root = job
                    .staged_root_sha256
                    .clone()
                    .ok_or_else(|| coded("E_STATE_CORRUPT", "Import job state does not match"))?;
                match self.verify_spool(&spool, &job_key, &job, &root) {
                    Ok(()) => (job.stage_nonce, job.item_count, root),
                    // §5.8: a corrupt spool (or one holding a since-forgotten
                    // source) is staged again and must stage to the same root.
                    Err(IndexError::Revoked) => return Err(IndexError::Revoked),
                    Err(_) => self.stage_into_spool(
                        src,
                        &manifest,
                        &members,
                        &spool,
                        &job_key,
                        Some(&root),
                    )?,
                }
            }
            // `staging` (interrupted while staging) or `restage_required`.
            Some(job) => {
                let expected = job.staged_root_sha256.clone();
                self.stage_into_spool(
                    src,
                    &manifest,
                    &members,
                    &spool,
                    &job_key,
                    expected.as_deref(),
                )?
            }
        };

        src.progress.items_total(item_count);
        self.publish_job(
            src,
            &manifest,
            &spool,
            &job_key,
            &nonce,
            item_count,
            version_number,
        )?;
        src.progress.checkpoint(ImportPoint::BeforeComplete)?;
        let mut receipt = self.complete_job(
            &job_key,
            cap.provider(),
            &version,
            version_number,
            &manifest,
            &staged_root,
            item_count,
            resumed,
        )?;
        // Ciphertext only; a failure here leaves a spool the next job sweeps.
        let _ = spool.delete(&self.gate, self.lease);
        if let Some(write_gate) = request.index_write_gate {
            receipt.index_sync = match self.sync_index_after_import(write_gate) {
                Ok(()) => IndexSyncOutcome::Synced,
                Err(_) => IndexSyncOutcome::Failed,
            };
        }
        Ok(receipt)
    }

    /// Removes the spool, staged rows and job row of an unfinished job. Intents
    /// and done rows stay: they record objects already written. A finished
    /// job is an audit record (`E_JOB_COMPLETE`).
    pub fn discard_import_job(&self, job_key: &str) -> Result<()> {
        refuse_reentrant_call()?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let key_bytes =
            unhex32(job_key).ok_or_else(|| coded("E_JOB_KEY", "Invalid import job identity"))?;
        let _job_lock = ImportJobsLock::try_acquire(&self.root)
            .map_err(security)?
            .ok_or_else(|| coded("E_JOB_BUSY", "Another import is running"))?;
        if let Some(job) = self.load_job(job_key)? {
            if job.phase == "complete" {
                return Err(coded(
                    "E_JOB_COMPLETE",
                    "A finished import job is an audit record and cannot be discarded",
                ));
            }
        }
        ImportSpool::open(&self.root, &self.vault, &self.gate, self.lease, key_bytes)
            .and_then(|spool| spool.delete(&self.gate, self.lease))
            .map_err(security)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute("DELETE FROM import_staged WHERE job_key=?1", [job_key])?;
        tx.execute("DELETE FROM import_jobs WHERE job_key=?1", [job_key])?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(())
    }

    /// Import records that name `source_id` (design §7). For the state-core
    /// forget hook: it runs inside the forget step's own privacy lock and
    /// takes no privacy fence itself.
    pub fn import_forget_impact(&self, source_id: &str) -> Result<ImportForgetImpact> {
        let db = self.connection()?;
        let (evidence, dispositions): (i64, i64) = db.query_row(
            "SELECT count(DISTINCT evidence_id), count(*) FROM import_dispositions
             WHERE source_key=?1",
            [source_id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        Ok(ImportForgetImpact {
            evidence: evidence as u64,
            dispositions: dispositions as u64,
        })
    }

    /// The forget hook in the shape state-core expects.
    pub fn import_forget_hook(
        &self,
    ) -> impl Fn(&str) -> mind_place_state::Result<ImportForgetImpact> + '_ {
        move |source_id| {
            self.import_forget_impact(source_id)
                .map_err(|_| StateError::Corrupt)
        }
    }

    /// After a forget tombstone commits (design §7, best effort): delete every
    /// import spool and mark unfinished jobs `restage_required`. While another
    /// import runs this does nothing; that job deletes its spool when it
    /// completes, and a resumed job restages when its spool names a source
    /// forgotten since staging. Returns the number of spool folders removed.
    pub fn after_source_forget(&self) -> Result<usize> {
        refuse_reentrant_call()?;
        let Some(_job_lock) = ImportJobsLock::try_acquire(&self.root).map_err(security)? else {
            return Ok(0);
        };
        let removed = delete_all_spools(&self.root, &self.gate, self.lease).map_err(security)?;
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM import_staged WHERE job_key IN (
                SELECT job_key FROM import_jobs WHERE phase IN ('staging','verified'))",
            [],
        )?;
        tx.execute(
            "UPDATE import_jobs SET phase='restage_required'
             WHERE phase IN ('staging','verified')",
            [],
        )?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(removed)
    }

    /// Store a projection minted by the vault import job (design §6). The
    /// caller (the job) holds the privacy fence; this never takes a second
    /// privacy handle.
    pub fn save_authorized_import(
        &self,
        proof: VerifiedImportItem,
        capture: Capture,
    ) -> Result<SaveReceipt> {
        self.save_under_privacy(proof, capture, &mut || Ok(()))
    }

    // ------------------------------------------------------------ internals

    fn verify_capability(
        &self,
        src: &SourceImportRequest<'_>,
        manifest_hash: &[u8; 32],
    ) -> Result<()> {
        let cap = src.capability;
        src.gate
            .verify_import_capability_bound(
                src.lease,
                cap,
                cap.provider(),
                cap.job_id(),
                cap.source_root(),
                manifest_hash,
            )
            .map_err(|_| {
                coded(
                    "E_AUTHORIZATION",
                    "Owner import authorization is invalid or revoked",
                )
            })
    }

    fn load_job(&self, job_key: &str) -> Result<Option<JobRow>> {
        let db = self.connection()?;
        let row = db
            .query_row(
                "SELECT provider,importer_version,manifest_sha256,phase,stage_nonce,item_count,
                        staged_root_sha256,receipt_json
                 FROM import_jobs WHERE job_key=?1",
                [job_key],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, Vec<u8>>(4)?,
                        row.get::<_, i64>(5)?,
                        row.get::<_, Option<String>>(6)?,
                        row.get::<_, Option<String>>(7)?,
                    ))
                },
            )
            .optional()?;
        let Some(row) = row else { return Ok(None) };
        Ok(Some(JobRow {
            provider: row.0,
            importer_version: row.1,
            manifest_sha256: row.2,
            phase: row.3,
            stage_nonce: row.4.try_into().map_err(|_| IndexError::InvalidIndex)?,
            item_count: u64::try_from(row.5).map_err(|_| IndexError::InvalidIndex)?,
            staged_root_sha256: row.6,
            receipt_json: row.7,
        }))
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_job(
        &self,
        job_key: &str,
        provider: &str,
        version: &str,
        version_number: u32,
        manifest: &SourceManifest,
        nonce: &[u8; 16],
    ) -> Result<()> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO import_jobs(job_key,provider,importer_version,importer_version_number,
                manifest_sha256,phase,stage_nonce,item_count,created_at)
             VALUES(?1,?2,?3,?4,?5,'staging',?6,0,?7)",
            params![
                job_key,
                provider,
                version,
                version_number,
                manifest.sha256_hex(),
                nonce.as_slice(),
                now_rfc3339()
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// §5.3/§5.4 and §5.8: a fresh staging run with a new nonce. Done rows and
    /// intents are kept; a restage must reproduce `expected_root`.
    fn stage_into_spool(
        &self,
        src: &SourceImportRequest<'_>,
        manifest: &SourceManifest,
        members: &[hist::ImportMember],
        spool: &ImportSpool<'_>,
        job_key: &str,
        expected_root: Option<&str>,
    ) -> Result<([u8; 16], u64, String)> {
        spool.delete(&self.gate, self.lease).map_err(security)?;
        let nonce = ImportSpool::new_stage_nonce().map_err(security)?;
        {
            let mut db = self.connection()?;
            let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute("DELETE FROM import_staged WHERE job_key=?1", [job_key])?;
            tx.execute(
                "UPDATE import_jobs SET phase='staging', stage_nonce=?2 WHERE job_key=?1",
                params![job_key, nonce.as_slice()],
            )?;
            tx.commit()?;
        }
        let mut sink = VaultSpoolSink {
            store: self,
            spool,
            nonce,
            job_key,
        };
        let staged = match hist::stage_source(src, manifest, members, &mut sink) {
            Ok(staged) => staged,
            Err(error) => {
                // Nothing was published from this run; the spool is ciphertext
                // and the next run restages from the source.
                let _ = spool.delete(&self.gate, self.lease);
                return Err(error.into());
            }
        };
        // The member bytes are bound by hash; this re-checks the file set.
        manifest.verify_layout_unchanged(src.limits.manifest)?;
        if expected_root.is_some_and(|root| root != staged.staged_root_sha256) {
            return Err(coded(
                "E_STAGING_CORRUPT",
                "The source no longer stages to the recorded import",
            ));
        }
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE import_jobs SET phase='verified', item_count=?2, staged_root_sha256=?3
             WHERE job_key=?1",
            params![job_key, staged.item_count as i64, staged.staged_root_sha256],
        )?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        src.progress.checkpoint(ImportPoint::Verified)?;
        Ok((nonce, staged.item_count, staged.staged_root_sha256))
    }

    fn staged_digest(&self, job_key: &str, seq: u64, role: &str) -> Result<SpoolDigest> {
        let db = self.connection()?;
        let row: Option<(String, i64)> = db
            .query_row(
                "SELECT sha256,bytes FROM import_staged WHERE job_key=?1 AND seq=?2 AND role=?3",
                params![job_key, seq as i64, role],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (sha, bytes) =
            row.ok_or_else(|| coded("E_STAGING_CORRUPT", "A staged import item is missing"))?;
        Ok(SpoolDigest {
            sha256: unhex32(&sha).ok_or(IndexError::InvalidIndex)?,
            bytes: u64::try_from(bytes).map_err(|_| IndexError::InvalidIndex)?,
        })
    }

    fn read_spool(
        &self,
        spool: &ImportSpool<'_>,
        job_key: &str,
        nonce: &[u8; 16],
        seq: u64,
        role: SpoolRole,
    ) -> Result<zeroize::Zeroizing<Vec<u8>>> {
        let name = match role {
            SpoolRole::Item => "item",
            SpoolRole::Raw => "raw",
        };
        let digest = self.staged_digest(job_key, seq, name)?;
        spool
            .read_verified(&self.gate, self.lease, seq, role, nonce, &digest)
            .map_err(|error| match error {
                SecurityError::Locked => IndexError::Revoked,
                _ => coded("E_STAGING_CORRUPT", "The import spool is corrupt"),
            })
    }

    fn read_staged_item(
        &self,
        spool: &ImportSpool<'_>,
        job_key: &str,
        nonce: &[u8; 16],
        seq: u64,
        provider: &str,
    ) -> Result<StagedItem> {
        let bytes = self.read_spool(spool, job_key, nonce, seq, SpoolRole::Item)?;
        let item = StagedItem::from_json(&bytes)?;
        if item.seq() != seq || item.provider() != provider {
            return Err(coded(
                "E_STAGING_CORRUPT",
                "A staged import item does not match",
            ));
        }
        Ok(item)
    }

    /// Re-hashes every staged item record against the recorded root, and
    /// refuses a spool that names a source forgotten since it was staged.
    fn verify_spool(
        &self,
        spool: &ImportSpool<'_>,
        job_key: &str,
        job: &JobRow,
        expected_root: &str,
    ) -> Result<()> {
        let authority = self.open_state_store()?;
        let redacted: HashSet<String> = authority.redacted_source_ids()?.into_iter().collect();
        let mut root = StagedRoot::default();
        for seq in 0..job.item_count {
            let bytes = self.read_spool(spool, job_key, &job.stage_nonce, seq, SpoolRole::Item)?;
            let item = StagedItem::from_json(&bytes)?;
            if item.seq() != seq {
                return Err(coded(
                    "E_STAGING_CORRUPT",
                    "A staged import item does not match",
                ));
            }
            if !redacted.is_empty() {
                if let Some(id) = Self::source_id_of(&item)? {
                    if redacted.contains(&id) {
                        return Err(coded(
                            "E_STAGING_FORGOTTEN",
                            "The spool names a source removed since staging",
                        ));
                    }
                }
            }
            root.add_item(&item, &bytes)?;
        }
        if root.finish(job.item_count) != expected_root {
            return Err(coded(
                "E_STAGING_CORRUPT",
                "The staged import does not match its recorded hash",
            ));
        }
        Ok(())
    }

    fn source_id_of(item: &StagedItem) -> Result<Option<String>> {
        let Some((key, namespace, kind)) = source_descriptor(item) else {
            return Ok(None);
        };
        Ok(Some(canonical_source_id(&SourceDescriptor {
            provider: item.provider(),
            source_namespace: namespace,
            source_kind: kind,
            key: SourceKey::External(&key),
        })?))
    }

    #[allow(clippy::too_many_arguments)]
    fn publish_job(
        &self,
        src: &SourceImportRequest<'_>,
        manifest: &SourceManifest,
        spool: &ImportSpool<'_>,
        job_key: &str,
        nonce: &[u8; 16],
        item_count: u64,
        version_number: u32,
    ) -> Result<()> {
        let provider = src.capability.provider();
        let done: HashSet<u64> = {
            let db = self.connection()?;
            let mut statement = db.prepare("SELECT seq FROM import_items_done WHERE job_key=?1")?;
            let rows = statement.query_map([job_key], |row| row.get::<_, i64>(0))?;
            rows.map(|seq| seq.map(|seq| seq as u64))
                .collect::<rusqlite::Result<_>>()?
        };
        let pending: Vec<u64> = (0..item_count).filter(|seq| !done.contains(seq)).collect();
        for batch in pending.chunks(IMPORT_BATCH) {
            // §5.5.1: intents for the whole batch before any object write.
            let mut intents = Vec::with_capacity(batch.len());
            for &seq in batch {
                let item = self.read_staged_item(spool, job_key, nonce, seq, provider)?;
                intents.push((
                    seq,
                    item.evidence_id(manifest.sha256()),
                    item.payload_sha256().to_owned(),
                ));
            }
            self.commit_intents(job_key, &intents)?;
            for &seq in batch {
                self.publish_item(src, manifest, spool, job_key, nonce, seq, version_number)?;
            }
        }
        Ok(())
    }

    fn commit_intents(&self, job_key: &str, intents: &[(u64, String, String)]) -> Result<()> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        for (seq, evidence_id, payload_sha256) in intents {
            let existing: Option<(String, String)> = tx
                .query_row(
                    "SELECT evidence_id,payload_sha256 FROM import_intents
                     WHERE job_key=?1 AND seq=?2",
                    params![job_key, *seq as i64],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()?;
            match existing {
                Some((evidence, payload))
                    if &evidence == evidence_id && &payload == payload_sha256 => {}
                Some(_) => {
                    return Err(coded(
                        "E_STAGING_CORRUPT",
                        "A staged item differs from its recorded intent",
                    ))
                }
                None => {
                    tx.execute(
                        "INSERT INTO import_intents(job_key,seq,evidence_id,payload_sha256)
                         VALUES(?1,?2,?3,?4)",
                        params![job_key, *seq as i64, evidence_id, payload_sha256],
                    )?;
                }
            }
        }
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(())
    }

    /// §5.5.2: one item. Lock order privacy → writer → SQLite; the re-entrancy
    /// guard is alive for exactly as long as the privacy fence.
    #[allow(clippy::too_many_arguments)]
    fn publish_item(
        &self,
        src: &SourceImportRequest<'_>,
        manifest: &SourceManifest,
        spool: &ImportSpool<'_>,
        job_key: &str,
        nonce: &[u8; 16],
        seq: u64,
        version_number: u32,
    ) -> Result<()> {
        let cap = src.capability;
        src.progress.checkpoint(ImportPoint::BeforeItem { seq })?;
        {
            // 1. Exclusive privacy fence, once per item.
            let _privacy =
                VaultWriterFence::privacy(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
            let _publishing = PublishGuard::enter();
            // 2. Staged item, source key, redaction check before any object.
            let item = self.read_staged_item(spool, job_key, nonce, seq, cap.provider())?;
            let record = ImportItemRecord {
                job_key: job_key.to_owned(),
                seq,
                importer_version_number: version_number,
                provider: item.provider().to_owned(),
                evidence_id: item.evidence_id(manifest.sha256()),
                manifest_sha256: manifest.sha256_hex(),
                member_path: item.member_path().to_owned(),
                member_sha256: item.member_sha256().to_owned(),
                offset: item.offset(),
                length: item.length(),
                payload_sha256: item.payload_sha256().to_owned(),
                payload_bytes: item.payload_bytes(),
                record_index: record_index_of(&item),
                source_identifier: item.source_identifier().to_owned(),
                envelope_domain: item.envelope_domain().to_owned(),
                source_key: Self::source_id_of(&item)?,
                metadata_json: item.metadata_json().to_owned(),
            };
            self.verify_capability(src, manifest.sha256())?;
            let authority = self.open_state_store()?;
            let removed = self.source_removed(&authority, &item, record.source_key.as_deref())?;
            drop(authority);
            // 3. Writer fence; 4. capability (returns and holds nothing).
            let _writer =
                VaultWriterFence::writer(&self.root).map_err(|_| IndexError::InvalidEvidence)?;
            self.verify_capability(src, manifest.sha256())?;
            if removed {
                self.commit_item(&record, Outcome::SourceRemoved, None, None)?;
            } else {
                self.publish_objects(src, spool, nonce, item, record)?;
            }
        }
        src.progress.checkpoint(ImportPoint::AfterItem { seq })?;
        Ok(())
    }

    /// Redaction check, then source registration (only after it passed).
    /// `MemoryDenied` from registration is a removed source too.
    fn source_removed(
        &self,
        authority: &StateStore,
        item: &StagedItem,
        source_id: Option<&str>,
    ) -> Result<bool> {
        let (Some(source_id), Some((key, namespace, kind))) = (source_id, source_descriptor(item))
        else {
            return Ok(false);
        };
        if authority.source_is_redacted(source_id)? {
            return Ok(true);
        }
        #[cfg(test)]
        if knobs::FORCE_MEMORY_DENIED.with(|force| force.get()) {
            return Ok(true);
        }
        match authority.register_source(&SourceDescriptor {
            provider: item.provider(),
            source_namespace: namespace,
            source_kind: kind,
            key: SourceKey::External(&key),
        }) {
            Ok(registered) if registered == source_id => Ok(false),
            Ok(_) => Err(IndexError::InvalidEvidence),
            Err(StateError::MemoryDenied) => Ok(true),
            Err(error) => Err(error.into()),
        }
    }

    /// 5. `ImportRaw`, `ImportEvidence` (existence-first), projection, then
    /// 6. the single catalog transaction.
    fn publish_objects(
        &self,
        src: &SourceImportRequest<'_>,
        spool: &ImportSpool<'_>,
        nonce: &[u8; 16],
        item: StagedItem,
        record: ImportItemRecord,
    ) -> Result<()> {
        let seq = record.seq;
        let raw = self.read_spool(spool, &record.job_key, nonce, seq, SpoolRole::Raw)?;
        if raw.len() as u64 != record.payload_bytes
            || format!("{:x}", Sha256::digest(raw.as_slice())) != record.payload_sha256
        {
            return Err(coded(
                "E_STAGING_CORRUPT",
                "A staged raw payload is corrupt",
            ));
        }
        let storage = self.storage()?;
        storage
            .write_immutable(
                &self.gate,
                self.lease,
                ContentKind::ImportRaw,
                record.payload_sha256.as_bytes(),
                &raw,
            )
            .map_err(|error| match error {
                SecurityError::Locked => IndexError::Revoked,
                SecurityError::Crypto => coded(
                    "E_RAW_CORRUPT",
                    "Existing raw evidence does not match its hash",
                ),
                _ => IndexError::InvalidEvidence,
            })?;
        drop(raw);
        src.progress.checkpoint(ImportPoint::AfterRaw { seq })?;
        let facts = serde_json::to_vec(&EvidenceFacts {
            schema_version: 1,
            evidence_id: &record.evidence_id,
            manifest_sha256: &record.manifest_sha256,
            member_path: &record.member_path,
            member_sha256: &record.member_sha256,
            offset: record.offset,
            length: record.length,
            payload_sha256: &record.payload_sha256,
            payload_bytes: record.payload_bytes,
        })
        .map_err(|_| IndexError::InvalidEvidence)?;
        storage
            .write_immutable(
                &self.gate,
                self.lease,
                ContentKind::ImportEvidence,
                record.evidence_id.as_bytes(),
                &facts,
            )
            .map_err(|error| match error {
                SecurityError::Locked => IndexError::Revoked,
                SecurityError::Crypto => coded(
                    "E_EVIDENCE_CONFLICT",
                    "An evidence record exists with different provenance",
                ),
                _ => IndexError::InvalidEvidence,
            })?;
        drop(storage);
        src.progress
            .checkpoint(ImportPoint::AfterEvidence { seq })?;
        let provider = record.provider.clone();
        match item.into_disposition() {
            StagedDisposition::Projected {
                capture,
                snapshot_id,
                archive_id,
            } => match hist::classify_capture(*capture, &provider) {
                Ok((capture, expected_snapshot, expected_archive)) => {
                    if expected_snapshot != snapshot_id || expected_archive != archive_id {
                        return Err(coded(
                            "E_STAGING_CORRUPT",
                            "A staged projection identity does not match",
                        ));
                    }
                    let proof = VerifiedImportItem {
                        lease: self.lease,
                        job_id: src.capability.job_id().to_owned(),
                        provider,
                        evidence_id: record.evidence_id.clone(),
                        archive_id,
                        snapshot_id,
                        record,
                    };
                    self.save_under_privacy(proof, capture, &mut || {
                        src.progress
                            .checkpoint(ImportPoint::AfterProjection { seq })
                            .map_err(IndexError::from)
                    })?;
                }
                Err(reason) => {
                    src.progress
                        .checkpoint(ImportPoint::AfterProjection { seq })?;
                    self.commit_item(&record, Outcome::Rejected, Some(&reason), None)?;
                }
            },
            StagedDisposition::RawOnly { reason } => {
                src.progress
                    .checkpoint(ImportPoint::AfterProjection { seq })?;
                self.commit_item(&record, Outcome::RawOnly, Some(&reason), None)?;
            }
            StagedDisposition::Rejected { reason } => {
                src.progress
                    .checkpoint(ImportPoint::AfterProjection { seq })?;
                self.commit_item(&record, Outcome::Rejected, Some(&reason), None)?;
            }
        }
        Ok(())
    }

    /// §6: validation, the projection object, then ONE transaction with the
    /// capture rows, origin, current pointer, superseded marks and the item's
    /// evidence, disposition, done row, counter and `published_through`.
    fn save_under_privacy(
        &self,
        proof: VerifiedImportItem,
        capture: Capture,
        after_object: &mut dyn FnMut() -> Result<()>,
    ) -> Result<SaveReceipt> {
        let VerifiedImportItem {
            lease,
            job_id,
            provider,
            evidence_id,
            archive_id: expected_archive,
            snapshot_id: expected_snapshot,
            record,
        } = proof;
        if lease != self.lease || job_id.is_empty() {
            return Err(IndexError::Revoked);
        }
        self.gate
            .validate_lease(lease)
            .map_err(|_| IndexError::Revoked)?;
        if record.evidence_id != evidence_id || record.provider != provider {
            return Err(IndexError::InvalidEvidence);
        }
        let mut capture = capture;
        validate_historical_capture(&mut capture, &provider)?;
        if !matches!(
            capture.capture_method.as_str(),
            "export-import" | "takeout-import"
        ) || capture.messages.iter().any(|message| {
            message
                .attachments
                .iter()
                .any(|a| a.data_url.is_some() || a.asset_path.is_some())
        }) {
            return Err(IndexError::InvalidEvidence);
        }
        // The shared identity functions (one implementation for both stores).
        let id = archive_id(&capture.provider, &capture.conversation_id);
        let snapshot_id = snapshot_identity(&capture).map_err(|_| IndexError::InvalidEvidence)?;
        if id != expected_archive || snapshot_id != expected_snapshot {
            return Err(IndexError::InvalidEvidence);
        }
        let payload = serde_json::to_vec(&capture).map_err(|_| IndexError::InvalidEvidence)?;
        if payload.len() > MAX_CAPTURE_BYTES {
            return Err(IndexError::InvalidEvidence);
        }
        let identity = Self::identity(&id, &snapshot_id);
        let storage = self.storage()?;
        match storage.write_immutable(
            &self.gate,
            self.lease,
            ContentKind::Archive,
            identity.as_bytes(),
            &payload,
        ) {
            Ok(_) => {}
            Err(SecurityError::Locked) => return Err(IndexError::Revoked),
            Err(SecurityError::Crypto) => {
                // The same revision published earlier with another observation
                // time: adopt the stored object, never replace it.
                let previous = storage
                    .read(
                        &self.gate,
                        self.lease,
                        ContentKind::Archive,
                        identity.as_bytes(),
                    )
                    .map_err(security)?;
                let original: Capture =
                    serde_json::from_slice(&previous).map_err(|_| IndexError::InvalidEvidence)?;
                validate_stored_capture(&original)?;
                if snapshot_identity(&original).map_err(|_| IndexError::InvalidEvidence)?
                    != snapshot_id
                {
                    return Err(IndexError::InvalidEvidence);
                }
                capture = original;
            }
            Err(_) => return Err(IndexError::InvalidEvidence),
        }
        drop(storage);
        after_object()?;

        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let existing_origin: Option<String> = tx
            .query_row(
                "SELECT o.origin FROM vault_captures c
                 JOIN vault_capture_origin o
                   ON o.archive_id=c.archive_id AND o.snapshot_id=c.snapshot_id
                 WHERE c.archive_id=?1 AND c.snapshot_id=?2",
                params![id, snapshot_id],
                |row| row.get(0),
            )
            .optional()?;
        let unchanged = existing_origin.is_some();
        match existing_origin.as_deref() {
            None => {
                let counter = Self::next_publication_counter(&tx)?;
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
                tx.execute(
                    "INSERT INTO vault_capture_origin(
                        archive_id,snapshot_id,origin,importer_version_number,publication_counter
                     ) VALUES(?1,?2,?3,?4,?5)",
                    params![
                        id,
                        snapshot_id,
                        CaptureOrigin::Import.as_str(),
                        record.importer_version_number,
                        counter
                    ],
                )?;
            }
            // Re-publishing an imported (or migrated) revision: a new counter,
            // so it becomes the projection published last (reviewer decision).
            Some("import" | "migrated") => {
                let counter = Self::next_publication_counter(&tx)?;
                tx.execute(
                    "UPDATE vault_capture_origin
                     SET origin=?3, importer_version_number=?4, publication_counter=?5
                     WHERE archive_id=?1 AND snapshot_id=?2",
                    params![
                        id,
                        snapshot_id,
                        CaptureOrigin::Import.as_str(),
                        record.importer_version_number,
                        counter
                    ],
                )?;
            }
            // A live or unknown revision is never re-labelled.
            Some(_) => {}
        }
        // §6 current-revision rule, also when the snapshot already existed.
        let current: Option<(String, String)> = tx
            .query_row(
                "SELECT c.snapshot_id,o.origin FROM vault_current_snapshots c
                 JOIN vault_capture_origin o
                   ON o.archive_id=c.archive_id AND o.snapshot_id=c.snapshot_id
                 WHERE c.archive_id=?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let make_current = match &current {
            None => true,
            Some((current_snapshot, _)) if current_snapshot == &snapshot_id => false,
            Some((_, origin)) => !matches!(origin.as_str(), "live" | "unknown"),
        };
        if make_current {
            tx.execute(
                "INSERT INTO vault_current_snapshots(archive_id,snapshot_id) VALUES(?1,?2)
                 ON CONFLICT(archive_id) DO UPDATE SET snapshot_id=excluded.snapshot_id",
                params![id, snapshot_id],
            )?;
        }
        Self::commit_item_rows(
            &tx,
            &record,
            Outcome::Projected,
            None,
            Some((&id, &snapshot_id)),
        )?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(SaveReceipt {
            ok: true,
            id,
            snapshot_id,
            message_count: capture.messages.len(),
            unchanged,
            completeness: capture.completeness,
            warnings: capture.warnings,
        })
    }

    /// The single catalog transaction of an item without a projection.
    fn commit_item(
        &self,
        record: &ImportItemRecord,
        outcome: Outcome,
        reason: Option<&str>,
        projection: Option<(&str, &str)>,
    ) -> Result<()> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        Self::commit_item_rows(&tx, record, outcome, reason, projection)?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(())
    }

    fn commit_item_rows(
        tx: &Connection,
        record: &ImportItemRecord,
        outcome: Outcome,
        reason: Option<&str>,
        projection: Option<(&str, &str)>,
    ) -> Result<()> {
        if outcome != Outcome::SourceRemoved {
            Self::insert_or_verify_evidence(tx, record)?;
        }
        // A removed source's disposition is content-free.
        let removed = outcome == Outcome::SourceRemoved;
        tx.execute(
            "INSERT INTO import_dispositions(
                evidence_id,importer_version_number,job_key,seq,outcome,reason,archive_id,
                snapshot_id,record_index,source_identifier,envelope_domain,source_key,metadata_json
             ) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                record.evidence_id,
                record.importer_version_number,
                record.job_key,
                record.seq as i64,
                outcome.as_str(),
                reason,
                projection.map(|p| p.0),
                projection.map(|p| p.1),
                (!removed).then_some(record.record_index as i64),
                (!removed).then_some(record.source_identifier.as_str()),
                (!removed).then_some(record.envelope_domain.as_str()),
                record.source_key,
                (!removed).then_some(record.metadata_json.as_str()),
            ],
        )?;
        if let Some((archive, _)) = projection {
            Self::update_superseded(tx, &record.evidence_id, archive)?;
        }
        tx.execute(
            "INSERT INTO import_items_done(job_key,seq,evidence_id,outcome) VALUES(?1,?2,?3,?4)",
            params![
                record.job_key,
                record.seq as i64,
                record.evidence_id,
                outcome.as_str()
            ],
        )?;
        tx.execute(
            "UPDATE import_jobs
             SET published_through=max(coalesce(published_through,0),?2)
             WHERE job_key=?1",
            params![record.job_key, record.seq as i64],
        )?;
        Ok(())
    }

    fn insert_or_verify_evidence(tx: &Connection, record: &ImportItemRecord) -> Result<()> {
        let existing: Option<(String, i64, String, String, String, i64, i64)> = tx
            .query_row(
                "SELECT payload_sha256,payload_bytes,manifest_sha256,member_path,member_sha256,
                        offset,length
                 FROM import_evidence WHERE evidence_id=?1",
                [&record.evidence_id],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .optional()?;
        let wanted = (
            record.payload_sha256.clone(),
            record.payload_bytes as i64,
            record.manifest_sha256.clone(),
            record.member_path.clone(),
            record.member_sha256.clone(),
            record.offset as i64,
            record.length as i64,
        );
        match existing {
            Some(row) if row == wanted => Ok(()),
            Some(_) => Err(coded(
                "E_EVIDENCE_CONFLICT",
                "An evidence record exists with different provenance",
            )),
            None => {
                tx.execute(
                    "INSERT INTO import_evidence(evidence_id,payload_sha256,payload_bytes,
                        manifest_sha256,member_path,member_sha256,offset,length)
                     VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                    params![
                        record.evidence_id,
                        wanted.0,
                        wanted.1,
                        wanted.2,
                        wanted.3,
                        wanted.4,
                        wanted.5,
                        wanted.6
                    ],
                )?;
                Ok(())
            }
        }
    }

    /// §6 superseded conversations. Runs after this item's disposition row is
    /// inserted: an earlier archive id this evidence projected to is marked
    /// when nothing supports it any more (no live, unknown or migrated
    /// capture, no evidence whose effective disposition projects to it); the
    /// new archive id is unmarked. Never deletes anything.
    pub(crate) fn update_superseded(
        tx: &Connection,
        evidence_id: &str,
        archive: &str,
    ) -> Result<()> {
        let previous: Vec<String> = {
            let mut statement = tx.prepare(
                "SELECT DISTINCT archive_id FROM import_dispositions
                 WHERE evidence_id=?1 AND outcome='projected' AND archive_id<>?2",
            )?;
            let rows = statement.query_map(params![evidence_id, archive], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let counter: i64 = tx.query_row(
            "SELECT value FROM catalog_counters WHERE name='publication'",
            [],
            |row| row.get(0),
        )?;
        for old in previous {
            let supported: i64 = tx.query_row(
                "SELECT EXISTS(
                    SELECT 1 FROM vault_capture_origin
                    WHERE archive_id=?1 AND origin IN ('live','unknown','migrated')
                 ) OR EXISTS(
                    SELECT 1 FROM import_dispositions d
                    WHERE d.archive_id=?1 AND d.outcome='projected'
                      AND d.rowid=(SELECT x.rowid FROM import_dispositions x
                                   WHERE x.evidence_id=d.evidence_id
                                   ORDER BY x.importer_version_number DESC, x.rowid DESC
                                   LIMIT 1)
                 )",
                [&old],
                |row| row.get(0),
            )?;
            if supported == 0 {
                tx.execute(
                    "INSERT INTO import_superseded(archive_id,superseded_since_counter)
                     VALUES(?1,?2) ON CONFLICT(archive_id) DO NOTHING",
                    params![old, counter.max(1)],
                )?;
            }
        }
        tx.execute(
            "DELETE FROM import_superseded WHERE archive_id=?1",
            [archive],
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn complete_job(
        &self,
        job_key: &str,
        provider: &str,
        version: &str,
        version_number: u32,
        manifest: &SourceManifest,
        staged_root: &str,
        item_count: u64,
        resumed: bool,
    ) -> Result<VaultImportReceipt> {
        let mut db = self.connection()?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut receipt = VaultImportReceipt {
            schema_version: 1,
            job_key: job_key.to_owned(),
            importer_version: version.to_owned(),
            importer_version_number: version_number,
            provider: provider.to_owned(),
            manifest_sha256: manifest.sha256_hex(),
            staged_root_sha256: staged_root.to_owned(),
            records_scanned: item_count,
            projected: 0,
            raw_only: 0,
            rejected: 0,
            source_removed: 0,
            raw_bytes_preserved: 0,
            resumed,
            already_complete: false,
            index_sync: IndexSyncOutcome::NotRequested,
        };
        {
            let mut statement = tx.prepare(
                "SELECT outcome,count(*) FROM import_items_done WHERE job_key=?1 GROUP BY outcome",
            )?;
            let rows = statement.query_map([job_key], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?))
            })?;
            for row in rows {
                let (outcome, count) = row?;
                let count = count as u64;
                match outcome.as_str() {
                    "projected" => receipt.projected = count,
                    "raw-only" => receipt.raw_only = count,
                    "rejected" => receipt.rejected = count,
                    "source-removed" => receipt.source_removed = count,
                    _ => return Err(IndexError::InvalidIndex),
                }
            }
        }
        let done = receipt.projected + receipt.raw_only + receipt.rejected + receipt.source_removed;
        if done != item_count {
            return Err(coded("E_JOB_INCOMPLETE", "The import job is not finished"));
        }
        receipt.raw_bytes_preserved = tx.query_row(
            "SELECT coalesce(sum(e.payload_bytes),0) FROM import_items_done d
             JOIN import_evidence e ON e.evidence_id=d.evidence_id
             WHERE d.job_key=?1 AND d.outcome<>'source-removed'",
            [job_key],
            |row| row.get::<_, i64>(0),
        )? as u64;
        tx.execute(
            "UPDATE import_jobs SET phase='complete', completed_at=?2, receipt_json=?3
             WHERE job_key=?1",
            params![
                job_key,
                now_rfc3339(),
                serde_json::to_string(&receipt).map_err(|_| IndexError::InvalidEvidence)?
            ],
        )?;
        tx.execute("DELETE FROM import_staged WHERE job_key=?1", [job_key])?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        tx.commit()?;
        Ok(receipt)
    }

    /// §5.7: a finished job's receipt is a claim; check every object of every
    /// done row exists (Windows has no directory fsync). `source-removed` rows
    /// have no objects.
    fn completed_receipt(&self, job_key: &str, job: &JobRow) -> Result<VaultImportReceipt> {
        let mismatch = || {
            coded(
                "E_PUBLISHED_MISMATCH",
                "A published import object is missing",
            )
        };
        let rows: Vec<(String, String, String, Option<String>, Option<String>)> = {
            let db = self.connection()?;
            let mut statement = db.prepare(
                "SELECT d.evidence_id,d.outcome,i.payload_sha256,x.archive_id,x.snapshot_id
                 FROM import_items_done d
                 JOIN import_intents i ON i.job_key=d.job_key AND i.seq=d.seq
                 LEFT JOIN import_dispositions x
                   ON x.evidence_id=d.evidence_id AND x.job_key=d.job_key AND x.seq=d.seq
                 WHERE d.job_key=?1 ORDER BY d.seq",
            )?;
            let rows = statement.query_map([job_key], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        if rows.len() as u64 != job.item_count {
            return Err(mismatch());
        }
        let storage = self.storage()?;
        let present = |kind, identity: &str| {
            storage
                .contains(&self.gate, self.lease, kind, identity.as_bytes())
                .map_err(security)
        };
        for (evidence_id, outcome, payload_sha256, archive, snapshot) in rows {
            if outcome == "source-removed" {
                continue;
            }
            if !present(ContentKind::ImportRaw, &payload_sha256)?
                || !present(ContentKind::ImportEvidence, &evidence_id)?
            {
                return Err(mismatch());
            }
            if outcome == "projected" {
                let (Some(archive), Some(snapshot)) = (archive, snapshot) else {
                    return Err(mismatch());
                };
                if !present(ContentKind::Archive, &Self::identity(&archive, &snapshot))? {
                    return Err(mismatch());
                }
            }
        }
        let mut receipt: VaultImportReceipt =
            serde_json::from_str(job.receipt_json.as_deref().ok_or_else(mismatch)?)
                .map_err(|_| mismatch())?;
        receipt.already_complete = true;
        Ok(receipt)
    }

    /// One index sync after a completed import: disclosure fence first, then
    /// the serialized archive/index writer gate, as the desktop sync does.
    fn sync_index_after_import(&self, write_gate: &Mutex<()>) -> Result<()> {
        let _privacy = self.disclosure_fence()?;
        let _serialized = write_gate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let authority = self.open_state_store()?;
        let index = self.open_index_store()?;
        index.sync_vault_with_check(self, &authority, || {
            self.gate
                .validate_lease(self.lease)
                .map_err(|_| IndexError::Revoked)
        })?;
        Ok(())
    }

    /// Reads and hash-checks every published raw, evidence and projection object
    /// for `job_key` through encrypted vault reads (design §15 harness).
    pub fn verify_import_integrity_for_harness(
        &self,
        job_key: &str,
        provider: &str,
    ) -> Result<VaultImportAudit> {
        use mind_place_archive::importers::gemini_takeout::GeminiTakeoutParser;
        use std::collections::HashSet;

        #[derive(Deserialize)]
        struct HarnessEvidenceFacts {
            schema_version: u32,
            evidence_id: String,
            payload_sha256: String,
            payload_bytes: u64,
        }

        refuse_reentrant_call()?;
        let _privacy = VaultWriterFence::privacy_reader(&self.root)
            .map_err(|_| IndexError::InvalidEvidence)?;
        self.gate
            .validate_lease(self.lease)
            .map_err(|_| IndexError::Revoked)?;
        let storage = self.storage()?;
        let rows: Vec<(
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
        )> = {
            let db = self.connection()?;
            let mut stmt = db.prepare(
                "SELECT d.evidence_id, d.outcome, i.payload_sha256, x.reason, x.archive_id, x.snapshot_id
                 FROM import_items_done d
                 JOIN import_intents i ON i.job_key=d.job_key AND i.seq=d.seq
                 LEFT JOIN import_dispositions x
                   ON x.evidence_id=d.evidence_id AND x.job_key=d.job_key AND x.seq=d.seq
                 WHERE d.job_key=?1
                 ORDER BY d.seq",
            )?;
            let mapped = stmt.query_map([job_key], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<_>>()?
        };

        let mut audit = VaultImportAudit::default();
        let mut seen_raw = HashSet::new();
        let mut seen_evidence = HashSet::new();
        let mut seen_archive = HashSet::new();
        for (evidence_id, outcome, payload_sha256, reason, archive_id, snapshot_id) in rows {
            self.gate
                .validate_lease(self.lease)
                .map_err(|_| IndexError::Revoked)?;
            if matches!(outcome.as_str(), "raw-only" | "rejected") {
                let key = content_free_category(reason.as_deref().unwrap_or("(none)"));
                *audit.reason_categories.entry(key).or_default() += 1;
            }
            if outcome == "source-removed" {
                continue;
            }
            if seen_raw.insert(payload_sha256.clone()) {
                audit.raw_objects += 1;
                match storage.read(
                    &self.gate,
                    self.lease,
                    ContentKind::ImportRaw,
                    payload_sha256.as_bytes(),
                ) {
                    Ok(bytes) => {
                        if format!("{:x}", Sha256::digest(bytes.as_slice())) != payload_sha256 {
                            audit.raw_hash_mismatch += 1;
                        } else if provider == "gemini" {
                            if let Some(shape) =
                                GeminiTakeoutParser::unread_time_line_shape(bytes.as_slice())
                            {
                                *audit.gemini_unread_time_shapes.entry(shape).or_default() += 1;
                            }
                        }
                    }
                    Err(SecurityError::Locked) => return Err(IndexError::Revoked),
                    Err(_) => audit.raw_hash_mismatch += 1,
                }
            }
            if seen_evidence.insert(evidence_id.clone()) {
                audit.evidence_objects += 1;
                match storage.read(
                    &self.gate,
                    self.lease,
                    ContentKind::ImportEvidence,
                    evidence_id.as_bytes(),
                ) {
                    Ok(bytes) => {
                        match serde_json::from_slice::<HarnessEvidenceFacts>(bytes.as_slice()) {
                            Ok(facts)
                                if facts.schema_version == 1
                                    && facts.evidence_id == evidence_id
                                    && facts.payload_sha256 == payload_sha256
                                    && facts.payload_bytes > 0 => {}
                            Ok(facts)
                                if facts.schema_version == 1
                                    && facts.evidence_id == evidence_id
                                    && facts.payload_sha256 == payload_sha256
                                    && facts.payload_bytes == 0 => {}
                            _ => audit.evidence_mismatch += 1,
                        }
                    }
                    Err(SecurityError::Locked) => return Err(IndexError::Revoked),
                    Err(_) => audit.evidence_mismatch += 1,
                }
            }
            if outcome == "projected" {
                let (Some(archive_id), Some(snapshot_id)) = (archive_id, snapshot_id) else {
                    audit.archive_mismatch += 1;
                    continue;
                };
                let identity = Self::identity(&archive_id, &snapshot_id);
                if seen_archive.insert(identity.clone()) {
                    audit.archive_objects += 1;
                    match storage.read(
                        &self.gate,
                        self.lease,
                        ContentKind::Archive,
                        identity.as_bytes(),
                    ) {
                        Ok(bytes) => {
                            let valid = serde_json::from_slice::<Capture>(bytes.as_slice())
                                .ok()
                                .is_some_and(|c| validate_stored_capture(&c).is_ok());
                            if !valid {
                                audit.archive_mismatch += 1;
                            }
                        }
                        Err(SecurityError::Locked) => return Err(IndexError::Revoked),
                        Err(_) => audit.archive_mismatch += 1,
                    }
                }
            }
        }
        Ok(audit)
    }
}
