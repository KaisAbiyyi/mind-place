//! Owner import of a ChatGPT export or a Gemini Takeout from the desktop app (MP-IMPORT-APP-01).
//!
//! Backend commands only (owner decision: option A). The Archive's Import button arrives with
//! MP-UI2-06. Design: `docs/implementation-plan/2026-11-14-mp-import-app-01-design.md`, section 4.
//!
//! - Every command needs an unlocked owner session and the legacy plaintext archive; the RAW-01
//!   import path refuses an encrypted vault. None of them is reachable from MCP or the extension.
//! - A source is named by a **selection grant**, never by a path the webview typed: the backend
//!   mints a short-lived opaque token for a path the owner picked in a native dialog
//!   ([`grant_selection`]; the picker command arrives with MP-UI2-06, so until then no command
//!   can mint one and the commands below refuse every request: fail closed).
//! - Measuring the source (hashing, decompressing) is part of the running operation: Cancel and
//!   Lock stop it within about a MiB of reading, for `inspect_import_source` and `start_import`
//!   alike. Inspecting and importing share one slot, so they never run at the same time.
//! - `start_import` re-authenticates the owner, authorizes a capability bound to the measured
//!   source, and always revokes it when the job ends.
//! - The credential is wrapped in `Zeroizing` on arrival and is never logged or echoed. Events
//!   carry counts only, never paths or content.

use super::{
    begin_unlocked, finish_unlocked, legacy_archive, owner_vault, security_error, AppState,
};
use mind_place_archive::historical::{
    member_extension_allowed, ImportJobReceipt, ImportMember, ImportPoint, ImportProgress,
    ManifestLimits, MemberKind, SourceImportRequest, SourceManifest,
};
use mind_place_archive::{ArchiveError, ArchiveStore};
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_index::vault_import::{IndexSyncOutcome, VaultImportReceipt, VaultImportRequest};
use mind_place_index::IndexError;
use mind_place_security::vault_import_auth::validate_import_source;
use mind_place_security::{SecurityError, SecurityGate, UnlockLease};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::collections::HashSet;
use std::path::{Component, Path, PathBuf, Prefix};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_dialog::DialogExt;
use zeroize::Zeroizing;

/// The cancel flag of the import that is running in this process, if any.
pub(super) type RunningImport = Arc<Mutex<Option<Arc<AtomicBool>>>>;
/// One-dialog-at-a-time guard for the native picker (G6).
pub(super) type PickingDialog = Arc<Mutex<bool>>;

pub(super) const PROGRESS_EVENT: &str = "import-progress";
const CAPABILITY_TTL: Duration = Duration::from_secs(3600);
const MAX_PATH_CHARS: usize = 4096;
const MAX_EXPLICIT_MEMBERS: usize = 1000;
/// Emit at most one staging/publishing event per this many records.
const EVENT_EVERY: u64 = 64;
/// A source grant is valid this long after it was minted.
const SELECTION_TTL: Duration = Duration::from_secs(600);
/// At most this many grants are held; the oldest is dropped first (G6).
const MAX_SELECTIONS: usize = 8;
const MAX_PICK_FILES: usize = 8;

struct Selection {
    token: String,
    path: String,
    epoch: u64,
    expires: Instant,
}

/// Grants minted by the backend for sources the owner picked. Process-wide and in memory only:
/// a restart or a lock forgets them, and each grant is bound to an unlock epoch.
static SELECTIONS: Mutex<Vec<Selection>> = Mutex::new(Vec::new());

fn selections() -> std::sync::MutexGuard<'static, Vec<Selection>> {
    SELECTIONS.lock().unwrap_or_else(|error| error.into_inner())
}

/// Mints an opaque, epoch-bound grant for one source path the owner chose through a native
/// dialog. Backend code only: never a command, so a webview cannot name a path by itself.
pub(crate) fn grant_selection(path: &Path, epoch: u64) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| coded("E_IMPORT_PATH", "Invalid import source path"))?;
    check_path(text)?;
    let mut raw = [0u8; 16];
    getrandom::fill(&mut raw)
        .map_err(|_| coded("E_IMPORT_ENTROPY", "Could not create an import selection"))?;
    let token: String = raw.iter().map(|byte| format!("{byte:02x}")).collect();
    let mut held = selections();
    held.retain(|grant| grant.expires > Instant::now());
    while held.len() >= MAX_SELECTIONS {
        held.remove(0);
    }
    held.push(Selection {
        token: token.clone(),
        path: text.to_owned(),
        epoch,
        expires: Instant::now() + SELECTION_TTL,
    });
    Ok(token)
}

/// The path a live epoch-bound grant names. The grant is not consumed on inspect.
fn resolve_selection(token: &str, epoch: u64) -> Result<String, String> {
    let mut held = selections();
    held.retain(|grant| grant.expires > Instant::now());
    held.iter()
        .find(|grant| grant.token == token && grant.epoch == epoch)
        .map(|grant| grant.path.clone())
        .ok_or_else(|| {
            coded(
                "E_IMPORT_SELECTION",
                "Choose the export again; the selection is missing or expired",
            )
        })
}

/// Forgets every grant (the owner session ended).
fn clear_selections() {
    selections().clear();
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PickedSelection {
    pub selection: String,
    pub label: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PickImportResponse {
    pub selections: Vec<PickedSelection>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ImportCommandReceipt {
    pub provider: String,
    pub already_complete: bool,
    pub resumed: bool,
    pub records_scanned: u64,
    pub imported: u64,
    pub deduplicated: u64,
    pub raw_only: u64,
    pub rejected: u64,
    pub source_removed: u64,
    pub raw_bytes_preserved: u64,
    pub index_synced: bool,
}

impl From<ImportJobReceipt> for ImportCommandReceipt {
    fn from(r: ImportJobReceipt) -> Self {
        Self {
            provider: r.provider,
            already_complete: r.already_complete,
            resumed: r.resumed,
            records_scanned: r.records_scanned,
            imported: r.imported,
            deduplicated: r.deduplicated,
            raw_only: r.raw_only,
            rejected: r.rejected,
            source_removed: 0,
            raw_bytes_preserved: r.raw_bytes_preserved,
            index_synced: false,
        }
    }
}

impl From<VaultImportReceipt> for ImportCommandReceipt {
    fn from(r: VaultImportReceipt) -> Self {
        Self {
            provider: r.provider,
            already_complete: r.already_complete,
            resumed: r.resumed,
            records_scanned: r.records_scanned,
            imported: r.projected,
            deduplicated: 0,
            raw_only: r.raw_only,
            rejected: r.rejected,
            source_removed: r.source_removed,
            raw_bytes_preserved: r.raw_bytes_preserved,
            index_synced: r.index_sync == IndexSyncOutcome::Synced,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchPartRequest {
    pub selection: String,
    pub source_token: String,
    pub members: Option<Vec<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct BatchPartResult {
    pub selection: String,
    pub ok: bool,
    pub receipt: Option<ImportCommandReceipt>,
    pub error: Option<String>,
    pub needs_confirmation_again: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CandidateMember {
    pub path: String,
    pub bytes: u64,
}

/// What the owner is shown before authorizing. `source_token` is the manifest hash; it is
/// opaque to the UI and only lets `start_import` refuse a source that changed since.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct SourceInspection {
    pub provider: String,
    pub kind: String,
    pub files: usize,
    pub bytes: u64,
    pub stored_bytes: u64,
    pub candidates: Vec<CandidateMember>,
    pub source_token: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProgressEvent {
    /// `staging`, `verified`, `publishing` or `finishing`.
    pub phase: &'static str,
    pub done: u64,
    pub total: Option<u64>,
}

fn coded(code: &str, detail: &str) -> String {
    format!("{code}: {detail}")
}

fn archive_error(error: ArchiveError) -> String {
    match error {
        // Coded, content-free messages from the import path.
        ArchiveError::Invalid(message) => message,
        // Never forward an OS error text (it may name a path).
        ArchiveError::Io(_) => coded("E_STORAGE_IO", "Archive storage could not be written"),
        ArchiveError::Json(_) => coded("E_STORAGE_IO", "Archive storage could not be read"),
    }
}

/// The providers with an official-export importer: ChatGPT export, Gemini Takeout, Claude.ai
/// export. Member kinds are chosen per file by `MemberKind::for_member`.
fn check_provider(provider: &str) -> Result<(), String> {
    match provider {
        "chatgpt" | "gemini" | "claude" => Ok(()),
        _ => Err(coded("E_IMPORT_PROVIDER", "Unknown import provider")),
    }
}

fn check_pick_mode(mode: &str, multiple: bool) -> Result<(), String> {
    match mode {
        "zip" => Ok(()),
        "folder" if !multiple => Ok(()),
        "folder" => Err(coded(
            "E_IMPORT_MODE",
            "Only zip exports can select multiple files",
        )),
        _ => Err(coded("E_IMPORT_MODE", "Choose a zip file or folder")),
    }
}

fn check_path(path: &str) -> Result<PathBuf, String> {
    if path.is_empty() || path.chars().count() > MAX_PATH_CHARS || path.contains('\0') {
        return Err(coded("E_IMPORT_PATH", "Invalid import source path"));
    }
    // Network shares and device namespaces (`\\host\share`, `\\?\UNC\..`, `\\.\..`) are never a
    // source: touching them could send the owner's network credentials to another host.
    if path.starts_with("\\\\") || path.starts_with("//") {
        return Err(coded(
            "E_IMPORT_PATH",
            "Import sources must be on this computer",
        ));
    }
    let path = PathBuf::from(path);
    if !path.is_absolute()
        || path.components().any(|component| {
            matches!(
                component,
                Component::Prefix(prefix)
                    if matches!(
                        prefix.kind(),
                        Prefix::UNC(..) | Prefix::VerbatimUNC(..) | Prefix::DeviceNS(..)
                    )
            )
        })
    {
        return Err(coded("E_IMPORT_PATH", "Invalid import source path"));
    }
    Ok(path)
}

pub(super) fn is_remote_drive(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
        // WinBase.h DRIVE_REMOTE = 4 (mapped network drives).
        const DRIVE_REMOTE: u32 = 4;
        let Some(Component::Prefix(prefix)) = path.components().next() else {
            return false;
        };
        let drive_byte = match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
            _ => return false,
        };
        let root_str = format!("{}:\\", drive_byte as char);
        let wide: Vec<u16> = std::ffi::OsStr::new(&root_str)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        return unsafe { GetDriveTypeW(wide.as_ptr()) } == DRIVE_REMOTE;
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

fn validate_picked_path_with(
    path: &Path,
    mode: &str,
    remote_check: &dyn Fn(&Path) -> bool,
) -> Result<String, String> {
    let text = path
        .to_str()
        .ok_or_else(|| coded("E_IMPORT_PATH", "Invalid import source path"))?;
    check_path(text)?;
    if remote_check(path) {
        return Err(coded(
            "E_IMPORT_NETWORK",
            "Network drives are not supported; copy the export to a local folder / Drive jaringan tidak didukung; salin ekspor ke folder lokal",
        ));
    }
    if let Err(error) = validate_import_source(path) {
        return match error {
            SecurityError::UnsafePath => Err(coded(
                "E_IMPORT_REPARSE",
                "Cloud-synced or linked folders (such as OneDrive) are not supported; copy the export to a local folder / Folder sinkronisasi cloud atau tautan (seperti OneDrive) tidak didukung; salin ekspor ke folder lokal",
            )),
            _ => Err(coded(
                "E_IMPORT_PATH",
                "Selected export could not be opened on this computer",
            )),
        };
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| {
        coded(
            "E_IMPORT_PATH",
            "Selected export could not be opened on this computer",
        )
    })?;
    match mode {
        "zip" => {
            let is_zip = path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
            if !meta.is_file() || !is_zip {
                return Err(coded("E_IMPORT_PATH", "Choose a .zip export file"));
            }
        }
        "folder" => {
            if !meta.is_dir() {
                return Err(coded("E_IMPORT_PATH", "Choose an export folder"));
            }
        }
        _ => return Err(coded("E_IMPORT_MODE", "Choose a zip file or folder")),
    }
    let label = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
        .ok_or_else(|| {
            coded(
                "E_IMPORT_PATH",
                "Choose a folder or .zip file, not a drive root",
            )
        })?;
    Ok(label)
}

fn finalize_picked_paths_with(
    gate: &SecurityGate,
    lease: UnlockLease,
    mode: &str,
    multiple: bool,
    paths: Vec<PathBuf>,
    remote_check: &dyn Fn(&Path) -> bool,
) -> Result<PickImportResponse, String> {
    check_pick_mode(mode, multiple)?;
    gate.validate_lease(lease).map_err(security_error)?;
    if paths.is_empty() {
        return Ok(PickImportResponse {
            selections: Vec::new(),
        });
    }
    if paths.len() > MAX_PICK_FILES {
        return Err(coded(
            "E_IMPORT_TOO_MANY",
            "Choose at most 8 export files at once",
        ));
    }
    if mode == "folder" && paths.len() > 1 {
        return Err(coded("E_IMPORT_MODE", "Choose one export folder at a time"));
    }
    let mut validated = Vec::with_capacity(paths.len());
    for path in paths {
        let label = validate_picked_path_with(&path, mode, remote_check)?;
        validated.push((path, label));
    }
    gate.validate_lease(lease).map_err(security_error)?;
    let mut selections_out = Vec::with_capacity(validated.len());
    for (path, label) in validated {
        let selection = grant_selection(&path, lease.epoch())?;
        selections_out.push(PickedSelection { selection, label });
    }
    Ok(PickImportResponse {
        selections: selections_out,
    })
}

/// Why the running operation must stop, if it must: the owner session ended, or Cancel.
fn stop_reason(
    gate: &SecurityGate,
    lease: UnlockLease,
    cancel: &AtomicBool,
) -> mind_place_archive::Result<()> {
    if gate.validate_lease(lease).is_err() {
        return Err(ArchiveError::Invalid(coded(
            "E_AUTHORIZATION",
            "The owner session was locked",
        )));
    }
    if cancel.load(Ordering::Acquire) {
        return Err(ArchiveError::Invalid(coded(
            "E_IMPORT_CANCELLED",
            "Import stopped by the owner",
        )));
    }
    Ok(())
}

/// Measures the source, polling Cancel and the lease while it reads.
fn measure(
    path: &Path,
    gate: &SecurityGate,
    lease: UnlockLease,
    cancel: &AtomicBool,
) -> Result<SourceManifest, String> {
    SourceManifest::measure_interruptible(path, ManifestLimits::default(), &|| {
        stop_reason(gate, lease, cancel)
    })
    .map_err(archive_error)
}

pub(crate) fn inspect_source(
    gate: &SecurityGate,
    lease: UnlockLease,
    cancel: &AtomicBool,
    provider: &str,
    path: &str,
) -> Result<SourceInspection, String> {
    check_provider(provider)?;
    let manifest = measure(&check_path(path)?, gate, lease, cancel)?;
    Ok(SourceInspection {
        provider: provider.to_owned(),
        kind: manifest.source_kind().to_owned(),
        files: manifest.total_files(),
        bytes: manifest.total_bytes(),
        stored_bytes: manifest.stored_bytes(),
        candidates: manifest
            .candidate_members(provider)
            .into_iter()
            .map(|entry| CandidateMember {
                path: entry.path.clone(),
                bytes: entry.size,
            })
            .collect(),
        source_token: manifest.sha256_hex(),
    })
}

/// Explicit members must be measured entries with the provider's extension; without a list,
/// the documented-layout candidates are used.
fn choose_members(
    manifest: &SourceManifest,
    provider: &str,
    explicit: Option<&[String]>,
) -> Result<Vec<ImportMember>, String> {
    let paths: Vec<String> = match explicit {
        Some(list) => {
            if list.len() > MAX_EXPLICIT_MEMBERS {
                return Err(coded("E_IMPORT_MEMBERS", "Too many import members"));
            }
            let mut seen = HashSet::new();
            for path in list {
                if manifest.entry(path).is_none()
                    || !member_extension_allowed(path, provider)
                    || !seen.insert(path.as_str())
                {
                    return Err(coded(
                        "E_IMPORT_MEMBERS",
                        "An import member is not a measured file of this provider",
                    ));
                }
            }
            list.to_vec()
        }
        None => manifest
            .candidate_members(provider)
            .into_iter()
            .map(|entry| entry.path.clone())
            .collect(),
    };
    if paths.is_empty() {
        return Err(coded(
            "E_IMPORT_NO_MEMBERS",
            "No conversations file was found in this export",
        ));
    }
    let members = paths
        .into_iter()
        .map(|path| match MemberKind::for_member(provider, &path) {
            Some(kind) => Ok(ImportMember { path, kind }),
            None => Err(coded(
                "E_IMPORT_MEMBERS",
                "An import member is not a measured file of this provider",
            )),
        })
        .collect::<Result<Vec<_>, String>>()?;
    // A Claude projects file alone imports no conversation: say so instead of running a job
    // that projects nothing.
    if members
        .iter()
        .all(|member| member.kind.is_claude_projects())
    {
        return Err(coded(
            "E_IMPORT_NO_MEMBERS",
            "No conversations file was found in this export",
        ));
    }
    Ok(members)
}

/// Bridges job checkpoints to throttled count-only events and honours cancel at points where
/// stopping is clean (while staging, after verification, before an item).
struct CommandProgress<'a> {
    cancel: &'a AtomicBool,
    sink: &'a dyn Fn(ProgressEvent),
    total: Cell<Option<u64>>,
    /// Staging is not fenced by the capability (only publication is), so the lease is checked
    /// at every safe point: Lock stops staging too.
    gate: &'a SecurityGate,
    lease: UnlockLease,
}

impl ImportProgress for CommandProgress<'_> {
    fn checkpoint(&self, point: ImportPoint) -> mind_place_archive::Result<()> {
        let cancellable = matches!(
            point,
            ImportPoint::Staged { .. } | ImportPoint::Verified | ImportPoint::BeforeItem { .. }
        );
        if cancellable {
            stop_reason(self.gate, self.lease, self.cancel)?;
        }
        let event = match point {
            ImportPoint::Staged { seq } if seq % EVENT_EVERY == 0 => Some(ProgressEvent {
                phase: "staging",
                done: seq + 1,
                total: None,
            }),
            ImportPoint::Verified => Some(ProgressEvent {
                phase: "verified",
                done: 0,
                total: None,
            }),
            ImportPoint::AfterItem { seq } => {
                let total = self.total.get();
                let last = total.is_some_and(|total| seq + 1 == total);
                (seq % EVENT_EVERY == 0 || last).then_some(ProgressEvent {
                    phase: "publishing",
                    done: seq + 1,
                    total,
                })
            }
            ImportPoint::BeforeComplete => Some(ProgressEvent {
                phase: "finishing",
                done: self.total.get().unwrap_or(0),
                total: self.total.get(),
            }),
            _ => None,
        };
        if let Some(event) = event {
            (self.sink)(event);
        }
        Ok(())
    }

    fn measuring(&self) -> mind_place_archive::Result<()> {
        stop_reason(self.gate, self.lease, self.cancel)
    }

    fn items_total(&self, total: u64) {
        self.total.set(Some(total));
        (self.sink)(ProgressEvent {
            phase: "publishing",
            done: 0,
            total: Some(total),
        });
    }
}

pub(crate) struct StartRequest<'a> {
    pub provider: &'a str,
    pub path: &'a str,
    pub source_token: &'a str,
    pub members: Option<&'a [String]>,
}

fn take_zeroizing_bytes(credential: &mut Zeroizing<String>) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(std::mem::take(&mut **credential).into_bytes())
}

/// Re-authenticates, re-measures, authorizes and runs one import. The credential is dropped
/// immediately after minting the capability, and the capability is revoked whatever the outcome.
pub(crate) fn run_import(
    store: &ArchiveStore,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<Vec<u8>>,
    request: StartRequest<'_>,
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
) -> Result<ImportJobReceipt, String> {
    run_import_with_ttl(
        store,
        gate,
        lease,
        credential,
        request,
        sink,
        cancel,
        CAPABILITY_TTL,
    )
}

#[allow(clippy::too_many_arguments)]
fn run_import_with_ttl(
    store: &ArchiveStore,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<Vec<u8>>,
    request: StartRequest<'_>,
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
    ttl: Duration,
) -> Result<ImportJobReceipt, String> {
    check_provider(request.provider)?;
    let path = check_path(request.path)?;
    // Verify the owner before reading the source again (fail fast, same backoff as unlock).
    gate.verify_owner_credential(credential.as_slice())
        .map_err(security_error)?;
    let manifest = measure(&path, gate, lease, cancel)?;
    if manifest.sha256_hex() != request.source_token {
        return Err(coded(
            "E_SOURCE_CHANGED",
            "The export changed since it was inspected; inspect it again",
        ));
    }
    let members = choose_members(&manifest, request.provider, request.members)?;
    let capability = gate
        .authorize_import_session(
            lease,
            credential.as_slice(),
            request.provider,
            &path,
            *manifest.sha256(),
            ttl,
        )
        .map_err(security_error)?;
    // Credential is never kept after minting the capability (§10).
    drop(credential);
    // Revoked when this function returns or unwinds.
    let _revoke = RevokeOnDrop {
        gate,
        job_id: capability.job_id(),
    };
    let progress = CommandProgress {
        cancel,
        sink,
        total: Cell::new(None),
        gate,
        lease,
    };
    let mut job = SourceImportRequest::new(gate, lease, &capability, &members);
    job.progress = &progress;
    let result = store.import_authorized_source(&job);
    map_legacy_import_result(result, gate, lease)
}

fn map_legacy_import_result(
    result: mind_place_archive::Result<ImportJobReceipt>,
    gate: &SecurityGate,
    lease: UnlockLease,
) -> Result<ImportJobReceipt, String> {
    result.map_err(|error| {
        let message = archive_error(error);
        // Still unlocked, so the capability itself ran out (it lives at most an hour) or was
        // revoked. Published items are kept; running the import again resumes the job.
        if message.starts_with("E_AUTHORIZATION") && gate.validate_lease(lease).is_ok() {
            coded(
                "E_IMPORT_AUTH_EXPIRED",
                "The import authorization ended before the job finished; needs confirmation again to continue",
            )
        } else {
            message
        }
    })
}

fn map_vault_import_result(
    result: mind_place_index::Result<VaultImportReceipt>,
    gate: &SecurityGate,
    lease: UnlockLease,
) -> Result<VaultImportReceipt, String> {
    if matches!(&result, Ok(receipt) if receipt.index_sync == IndexSyncOutcome::Failed) {
        // The chats are saved, but search may miss them. Settings says so.
        crate::search_state::SEARCH.record_failure("MP_IMPORT_INDEX_SYNC");
    }
    result.map_err(|error| match error {
        IndexError::Revoked => {
            if gate.validate_lease(lease).is_ok() {
                coded(
                    "E_IMPORT_AUTH_EXPIRED",
                    "The import authorization ended before the job finished; needs confirmation again to continue",
                )
            } else {
                coded("E_AUTHORIZATION", "The owner session was locked")
            }
        }
        IndexError::Archive(archive) => {
            let message = archive_error(archive);
            if message.starts_with("E_AUTHORIZATION") && gate.validate_lease(lease).is_ok() {
                coded(
                    "E_IMPORT_AUTH_EXPIRED",
                    "The import authorization ended before the job finished; needs confirmation again to continue",
                )
            } else {
                message
            }
        }
        _ => coded("E_STORAGE_IO", "Encrypted archive storage could not be updated"),
    })
}

#[derive(Clone)]
pub(crate) enum ImportTarget {
    Vault {
        store: Arc<VaultCaptureStore>,
        index_write_gate: Arc<Mutex<()>>,
    },
    Legacy(ArchiveStore),
}

fn resolve_target(state: &AppState) -> Result<ImportTarget, String> {
    if let Some(store) = owner_vault(state) {
        return Ok(ImportTarget::Vault {
            store,
            index_write_gate: state.archive_index_write_gate.clone(),
        });
    }
    Ok(ImportTarget::Legacy(legacy_archive(state)?))
}

fn execute_authorized_target(
    target: &ImportTarget,
    gate: &SecurityGate,
    lease: UnlockLease,
    capability: &mind_place_security::ImportAuthorizationCapability,
    members: &[ImportMember],
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
) -> Result<ImportCommandReceipt, String> {
    let progress = CommandProgress {
        cancel,
        sink,
        total: Cell::new(None),
        gate,
        lease,
    };
    let mut job = SourceImportRequest::new(gate, lease, capability, members);
    job.progress = &progress;
    match target {
        ImportTarget::Vault {
            store,
            index_write_gate,
        } => {
            let mut request = VaultImportRequest::new(job);
            request.index_write_gate = Some(index_write_gate);
            map_vault_import_result(store.import_authorized_source(&request), gate, lease)
                .map(ImportCommandReceipt::from)
        }
        ImportTarget::Legacy(store) => {
            map_legacy_import_result(store.import_authorized_source(&job), gate, lease)
                .map(ImportCommandReceipt::from)
        }
    }
}

/// Vault-mode single import with TTL control for tests.
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_vault_import_with_ttl(
    vault: &VaultCaptureStore,
    index_write_gate: &Mutex<()>,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<Vec<u8>>,
    request: StartRequest<'_>,
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
    ttl: Duration,
) -> Result<VaultImportReceipt, String> {
    run_vault_import_inner(
        vault,
        index_write_gate,
        gate,
        lease,
        credential,
        request,
        sink,
        cancel,
        ttl,
        &|_| {},
    )
}

#[allow(clippy::too_many_arguments)]
fn run_vault_import_inner(
    vault: &VaultCaptureStore,
    index_write_gate: &Mutex<()>,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<Vec<u8>>,
    request: StartRequest<'_>,
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
    ttl: Duration,
    on_authorized: &dyn Fn(&str),
) -> Result<VaultImportReceipt, String> {
    check_provider(request.provider)?;
    let path = check_path(request.path)?;
    gate.verify_owner_credential(credential.as_slice())
        .map_err(security_error)?;
    let manifest = measure(&path, gate, lease, cancel)?;
    if manifest.sha256_hex() != request.source_token {
        return Err(coded(
            "E_SOURCE_CHANGED",
            "The export changed since it was inspected; inspect it again",
        ));
    }
    let members = choose_members(&manifest, request.provider, request.members)?;
    let capability = gate
        .authorize_import_session(
            lease,
            credential.as_slice(),
            request.provider,
            &path,
            *manifest.sha256(),
            ttl,
        )
        .map_err(security_error)?;
    // Credential is never kept after minting the capability (§10).
    drop(credential);
    let _revoke = RevokeOnDrop {
        gate,
        job_id: capability.job_id(),
    };
    on_authorized(capability.job_id());
    let progress = CommandProgress {
        cancel,
        sink,
        total: Cell::new(None),
        gate,
        lease,
    };
    let mut job = SourceImportRequest::new(gate, lease, &capability, &members);
    job.progress = &progress;
    let mut vault_req = VaultImportRequest::new(job);
    vault_req.index_write_gate = Some(index_write_gate);
    map_vault_import_result(vault.import_authorized_source(&vault_req), gate, lease)
}

#[derive(Clone)]
pub(crate) struct ResolvedBatchPart {
    pub selection: String,
    pub path: String,
    pub source_token: String,
    pub members: Option<Vec<String>>,
}

/// Authorizes every part of a batch with ONE owner re-authentication (credential
/// is dropped before any job runs), then executes sequentially (design §10).
#[allow(clippy::too_many_arguments)]
pub(crate) fn run_import_batch_with_ttl(
    target: &ImportTarget,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<String>,
    provider: &str,
    parts: &[ResolvedBatchPart],
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
    ttl: Duration,
) -> Result<Vec<BatchPartResult>, String> {
    run_import_batch_inner(
        target,
        gate,
        lease,
        credential,
        provider,
        parts,
        sink,
        cancel,
        ttl,
        &|_| {},
    )
}

#[allow(clippy::too_many_arguments)]
fn run_import_batch_inner(
    target: &ImportTarget,
    gate: &SecurityGate,
    lease: UnlockLease,
    credential: Zeroizing<String>,
    provider: &str,
    parts: &[ResolvedBatchPart],
    sink: &dyn Fn(ProgressEvent),
    cancel: &AtomicBool,
    ttl: Duration,
    on_authorized: &dyn Fn(&[&str]),
) -> Result<Vec<BatchPartResult>, String> {
    check_provider(provider)?;
    if parts.is_empty() {
        return Err(coded(
            "E_IMPORT_MEMBERS",
            "Choose at least one export to import",
        ));
    }
    if parts.len() > MAX_PICK_FILES {
        return Err(coded(
            "E_IMPORT_TOO_MANY",
            "Choose at most 8 export files at once",
        ));
    }
    // Fail fast before Argon2 if owner session is locked or wrong secret.
    gate.verify_owner_credential(credential.as_bytes())
        .map_err(security_error)?;

    struct Prepared {
        selection: String,
        path: PathBuf,
        manifest_sha256: [u8; 32],
        members: Vec<ImportMember>,
    }
    let mut prepared = Vec::with_capacity(parts.len());
    for part in parts {
        let path = check_path(&part.path)?;
        let manifest = measure(&path, gate, lease, cancel)?;
        if manifest.sha256_hex() != part.source_token {
            return Err(coded(
                "E_SOURCE_CHANGED",
                "The export changed since it was inspected; inspect it again",
            ));
        }
        let members = choose_members(&manifest, provider, part.members.as_deref())?;
        prepared.push(Prepared {
            selection: part.selection.clone(),
            path,
            manifest_sha256: *manifest.sha256(),
            members,
        });
    }

    let auth_specs: Vec<(&str, &Path, [u8; 32])> = prepared
        .iter()
        .map(|p| (provider, p.path.as_path(), p.manifest_sha256))
        .collect();
    let capabilities = gate
        .authorize_import_batch(lease, credential.as_bytes(), &auth_specs, ttl)
        .map_err(security_error)?;
    // Credential is never kept after minting capabilities (§10).
    drop(credential);

    let _revokers: Vec<RevokeOnDrop<'_>> = capabilities
        .iter()
        .map(|cap| RevokeOnDrop {
            gate,
            job_id: cap.job_id(),
        })
        .collect();
    let job_ids: Vec<&str> = capabilities.iter().map(|cap| cap.job_id()).collect();
    on_authorized(&job_ids);

    let mut results = Vec::with_capacity(prepared.len());
    for (part, cap) in prepared.iter().zip(capabilities.iter()) {
        if gate.validate_lease(lease).is_err() {
            results.push(BatchPartResult {
                selection: part.selection.clone(),
                ok: false,
                receipt: None,
                error: Some(coded("E_AUTHORIZATION", "The owner session was locked")),
                needs_confirmation_again: false,
            });
            continue;
        }
        if cancel.load(Ordering::Acquire) {
            results.push(BatchPartResult {
                selection: part.selection.clone(),
                ok: false,
                receipt: None,
                error: Some(coded("E_IMPORT_CANCELLED", "Import stopped by the owner")),
                needs_confirmation_again: false,
            });
            continue;
        }
        if gate
            .verify_import_capability(lease, cap, &part.manifest_sha256)
            .is_err()
        {
            if gate.validate_lease(lease).is_err() {
                results.push(BatchPartResult {
                    selection: part.selection.clone(),
                    ok: false,
                    receipt: None,
                    error: Some(coded("E_AUTHORIZATION", "The owner session was locked")),
                    needs_confirmation_again: false,
                });
            } else {
                results.push(BatchPartResult {
                    selection: part.selection.clone(),
                    ok: false,
                    receipt: None,
                    error: Some(coded(
                        "E_IMPORT_AUTH_EXPIRED",
                        "This export part needs confirmation again",
                    )),
                    needs_confirmation_again: true,
                });
            }
            continue;
        }
        match execute_authorized_target(target, gate, lease, cap, &part.members, sink, cancel) {
            Ok(receipt) => results.push(BatchPartResult {
                selection: part.selection.clone(),
                ok: true,
                receipt: Some(receipt),
                error: None,
                needs_confirmation_again: false,
            }),
            Err(error) => {
                let needs_reconfirm = error.starts_with("E_IMPORT_AUTH_EXPIRED");
                results.push(BatchPartResult {
                    selection: part.selection.clone(),
                    ok: false,
                    receipt: None,
                    error: Some(error),
                    needs_confirmation_again: needs_reconfirm,
                });
            }
        }
    }
    Ok(results)
}

struct RevokeOnDrop<'a> {
    gate: &'a SecurityGate,
    job_id: &'a str,
}

impl Drop for RevokeOnDrop<'_> {
    fn drop(&mut self) {
        let _ = self.gate.revoke_import_job(self.job_id);
    }
}

/// Holds the process-wide import slot; released on drop.
struct SlotGuard {
    slot: RunningImport,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        *self.slot.lock().unwrap_or_else(|error| error.into_inner()) = None;
    }
}

/// Holds the one-dialog-at-a-time picker slot; released on drop.
struct DialogSlotGuard {
    slot: PickingDialog,
}

impl Drop for DialogSlotGuard {
    fn drop(&mut self) {
        *self.slot.lock().unwrap_or_else(|error| error.into_inner()) = false;
    }
}

fn claim_slot(slot: &RunningImport) -> Result<(SlotGuard, Arc<AtomicBool>), String> {
    let mut current = slot.lock().unwrap_or_else(|error| error.into_inner());
    if current.is_some() {
        return Err(coded("E_IMPORT_BUSY", "Another import is running"));
    }
    let flag = Arc::new(AtomicBool::new(false));
    *current = Some(flag.clone());
    Ok((SlotGuard { slot: slot.clone() }, flag))
}

fn claim_operation_slot(
    dialog: &PickingDialog,
    slot: &RunningImport,
) -> Result<(SlotGuard, Arc<AtomicBool>), String> {
    let dialog_open = dialog.lock().unwrap_or_else(|error| error.into_inner());
    if *dialog_open {
        return Err(coded("E_IMPORT_BUSY", "Finish choosing files first"));
    }
    claim_slot(slot)
}

fn claim_dialog_slot(
    dialog: &PickingDialog,
    running: &RunningImport,
) -> Result<DialogSlotGuard, String> {
    let mut dialog_open = dialog.lock().unwrap_or_else(|error| error.into_inner());
    if *dialog_open {
        return Err(coded(
            "E_IMPORT_BUSY",
            "A file picker dialog is already open",
        ));
    }
    if running
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_some()
    {
        return Err(coded("E_IMPORT_BUSY", "Another import is running"));
    }
    *dialog_open = true;
    Ok(DialogSlotGuard {
        slot: dialog.clone(),
    })
}

/// One native dialog at a time across the app (import and Sources pickers share
/// the slot). Unlike `claim_dialog_slot`, a running import does not block it.
/// Returns `None` while another dialog is open.
pub(super) fn claim_native_dialog(dialog: &PickingDialog) -> Option<impl Drop + Send> {
    let mut dialog_open = dialog.lock().unwrap_or_else(|error| error.into_inner());
    if *dialog_open {
        return None;
    }
    *dialog_open = true;
    Some(DialogSlotGuard {
        slot: dialog.clone(),
    })
}

/// The owner session ended: stop the running operation and forget every source grant.
pub(super) fn retire(slot: &RunningImport) {
    cancel_running(slot);
    clear_selections();
}

/// Asks the running import, if any, to stop at its next safe point. Returns whether one ran.
pub(super) fn cancel_running(slot: &RunningImport) -> bool {
    match slot
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .as_ref()
    {
        Some(flag) => {
            flag.store(true, Ordering::Release);
            true
        }
        None => false,
    }
}

/// Resolves the epoch-bound grant, takes the import slot (so Cancel and Lock reach the read, and
/// no import runs at the same time) and measures the selected source.
#[cfg(test)]
fn inspect_selection(
    slot: &RunningImport,
    gate: &SecurityGate,
    lease: UnlockLease,
    provider: &str,
    selection: &str,
) -> Result<SourceInspection, String> {
    let path = resolve_selection(selection, lease.epoch())?;
    let (_guard, cancel) = claim_slot(slot)?;
    inspect_source(gate, lease, &cancel, provider, &path)
}

fn ensure_import_store_ready(state: &AppState) -> Result<(), String> {
    if owner_vault(state).is_some() {
        return Ok(());
    }
    legacy_archive(state).map(drop)
}

/// Opens the native OS picker in Rust (never exposed via webview ACL), validates the picked local
/// source(s) against UNC/network/reparse-point rules, and returns epoch-bound opaque selection
/// tokens with filename-only labels (design §9).
#[tauri::command]
pub(super) async fn pick_import_source(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    mode: String,
    multiple: bool,
) -> Result<PickImportResponse, String> {
    let lease = begin_unlocked(&state)?;
    check_provider(&provider)?;
    check_pick_mode(&mode, multiple)?;
    ensure_import_store_ready(&state)?;
    let dialog_guard = claim_dialog_slot(&state.picking_dialog, &state.running_import)?;
    let security = state.security.clone();
    let response = tauri::async_runtime::spawn_blocking(move || {
        let _dialog_guard = dialog_guard;
        security.validate_lease(lease).map_err(security_error)?;
        let mut dialog = app.dialog().file();
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let paths: Vec<PathBuf> = match (mode.as_str(), multiple) {
            ("zip", true) => {
                dialog = dialog.add_filter("Export archive", &["zip"]);
                match dialog.blocking_pick_files() {
                    Some(list) => list
                        .into_iter()
                        .map(|p| {
                            p.into_path().map_err(|_| {
                                coded(
                                    "E_IMPORT_PATH",
                                    "Import sources must be local files on this computer",
                                )
                            })
                        })
                        .collect::<Result<Vec<_>, String>>()?,
                    None => Vec::new(),
                }
            }
            ("zip", false) => {
                dialog = dialog.add_filter("Export archive", &["zip"]);
                match dialog.blocking_pick_file() {
                    Some(p) => vec![p.into_path().map_err(|_| {
                        coded(
                            "E_IMPORT_PATH",
                            "Import sources must be local files on this computer",
                        )
                    })?],
                    None => Vec::new(),
                }
            }
            ("folder", false) => match dialog.blocking_pick_folder() {
                Some(p) => vec![p.into_path().map_err(|_| {
                    coded(
                        "E_IMPORT_PATH",
                        "Import sources must be local folders on this computer",
                    )
                })?],
                None => Vec::new(),
            },
            _ => unreachable!("validated by check_pick_mode"),
        };
        finalize_picked_paths_with(&security, lease, &mode, multiple, paths, &is_remote_drive)
    })
    .await
    .map_err(|_| "E_IMPORT_WORKER: import worker failed".to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(response)
}

/// Measures the export the owner selected (a folder or a zip) so they can review it. Read-only.
/// Holds the import slot while it reads, so `cancel_import` and Lock stop it.
#[tauri::command]
pub(super) async fn inspect_import_source(
    state: State<'_, AppState>,
    provider: String,
    selection: String,
) -> Result<SourceInspection, String> {
    let lease = begin_unlocked(&state)?;
    ensure_import_store_ready(&state)?;
    let path = resolve_selection(&selection, lease.epoch())?;
    let (guard, cancel) = claim_operation_slot(&state.picking_dialog, &state.running_import)?;
    let security = state.security.clone();
    let report = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        inspect_source(&security, lease, &cancel, &provider, &path)
    })
    .await
    .map_err(|_| "E_IMPORT_WORKER: import worker failed".to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(report)
}

/// Imports the inspected export after re-authenticating the owner. Emits `import-progress`.
#[tauri::command]
pub(super) async fn start_import(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    selection: String,
    source_token: String,
    credential: String,
    members: Option<Vec<String>>,
) -> Result<ImportCommandReceipt, String> {
    let mut credential = Zeroizing::new(credential);
    let lease = begin_unlocked(&state)?;
    let target = resolve_target(&state)?;
    let path = resolve_selection(&selection, lease.epoch())?;
    let (guard, cancel) = claim_operation_slot(&state.picking_dialog, &state.running_import)?;
    let security = state.security.clone();
    let credential_bytes = take_zeroizing_bytes(&mut credential);
    drop(credential);
    let receipt = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let sink = |event: ProgressEvent| {
            let _ = app.emit(PROGRESS_EVENT, event);
        };
        let req = StartRequest {
            provider: &provider,
            path: &path,
            source_token: &source_token,
            members: members.as_deref(),
        };
        match target {
            ImportTarget::Vault {
                store,
                index_write_gate,
            } => run_vault_import_with_ttl(
                &store,
                &index_write_gate,
                &security,
                lease,
                credential_bytes,
                req,
                &sink,
                &cancel,
                CAPABILITY_TTL,
            )
            .map(ImportCommandReceipt::from),
            ImportTarget::Legacy(store) => run_import(
                &store,
                &security,
                lease,
                credential_bytes,
                req,
                &sink,
                &cancel,
            )
            .map(ImportCommandReceipt::from),
        }
    })
    .await
    .map_err(|_| "E_IMPORT_WORKER: import worker failed".to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(receipt)
}

/// Imports a batch of split-export zips of one provider (design §10): one owner
/// re-authentication mints all per-part capabilities sharing 1h TTL, then runs them sequentially.
#[tauri::command]
pub(super) async fn start_import_batch(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    parts: Vec<BatchPartRequest>,
    credential: String,
) -> Result<Vec<BatchPartResult>, String> {
    let credential = Zeroizing::new(credential);
    let lease = begin_unlocked(&state)?;
    check_provider(&provider)?;
    if parts.is_empty() {
        return Err(coded(
            "E_IMPORT_MEMBERS",
            "Choose at least one export to import",
        ));
    }
    if parts.len() > MAX_PICK_FILES {
        return Err(coded(
            "E_IMPORT_TOO_MANY",
            "Choose at most 8 export files at once",
        ));
    }
    let target = resolve_target(&state)?;
    let mut seen = HashSet::new();
    let mut resolved = Vec::with_capacity(parts.len());
    for part in parts {
        if !seen.insert(part.selection.clone()) {
            return Err(coded(
                "E_IMPORT_SELECTION",
                "Each batch entry must refer to a distinct export selection",
            ));
        }
        let path = resolve_selection(&part.selection, lease.epoch())?;
        resolved.push(ResolvedBatchPart {
            selection: part.selection,
            path,
            source_token: part.source_token,
            members: part.members,
        });
    }
    let (guard, cancel) = claim_operation_slot(&state.picking_dialog, &state.running_import)?;
    let security = state.security.clone();
    let results = tauri::async_runtime::spawn_blocking(move || {
        let _guard = guard;
        let sink = |event: ProgressEvent| {
            let _ = app.emit(PROGRESS_EVENT, event);
        };
        run_import_batch_with_ttl(
            &target,
            &security,
            lease,
            credential,
            &provider,
            &resolved,
            &sink,
            &cancel,
            CAPABILITY_TTL,
        )
    })
    .await
    .map_err(|_| "E_IMPORT_WORKER: import worker failed".to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(results)
}

/// Stops the running import at its next safe point. A verified, partly published job is kept
/// and finished by running `start_import` on the same export again.
#[tauri::command]
pub(super) fn cancel_import(state: State<'_, AppState>) -> bool {
    cancel_running(&state.running_import)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const CRED: &[u8] = b"synthetic-owner-credential";

    fn conv(id: &str, text: &str) -> String {
        serde_json::to_string(&serde_json::json!({
            "id": id, "title": "Synthetic", "create_time": 1700000000.5,
            "update_time": 1700000100.5, "current_node": "n2",
            "mapping": {
                "n1": {"id":"n1","parent":null,"children":["n2"],"message":{
                    "id":"m1","author":{"role":"user"},"create_time":1700000001.0,
                    "content":{"content_type":"text","parts":[text]}}},
                "n2": {"id":"n2","parent":"n1","children":[],"message":{
                    "id":"m2","author":{"role":"assistant"},"create_time":1700000002.0,
                    "content":{"content_type":"text","parts":["reply"]}}}
            }
        }))
        .unwrap()
    }

    fn export(n: usize) -> Vec<u8> {
        let records: Vec<String> = (0..n)
            .map(|i| {
                conv(
                    &format!("{:08x}-aaaa-4aaa-8aaa-aaaaaaaaaaaa", i),
                    "question",
                )
            })
            .collect();
        format!("[{}]", records.join(",")).into_bytes()
    }

    /// Minimal stored-only zip writer for synthetic fixtures (the hostile-archive tests live in
    /// archive-core).
    fn zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut out = Vec::new();
        let mut central = Vec::new();
        for (name, data) in entries {
            let crc = flate2_crc(data);
            let offset = out.len() as u32;
            for part in [
                &0x0403_4b50u32.to_le_bytes()[..],
                &20u16.to_le_bytes(),
                &(1u16 << 11).to_le_bytes(),
                &0u16.to_le_bytes(),
                &0u32.to_le_bytes(),
                &crc.to_le_bytes(),
                &(data.len() as u32).to_le_bytes(),
                &(data.len() as u32).to_le_bytes(),
                &(name.len() as u16).to_le_bytes(),
                &0u16.to_le_bytes(),
                name.as_bytes(),
                data,
            ] {
                out.extend_from_slice(part);
            }
            for part in [
                &0x0201_4b50u32.to_le_bytes()[..],
                &20u16.to_le_bytes(),
                &20u16.to_le_bytes(),
                &(1u16 << 11).to_le_bytes(),
                &0u16.to_le_bytes(),
                &0u32.to_le_bytes(),
                &crc.to_le_bytes(),
                &(data.len() as u32).to_le_bytes(),
                &(data.len() as u32).to_le_bytes(),
                &(name.len() as u16).to_le_bytes(),
                &[0u8; 8],
                &0u32.to_le_bytes(),
                &offset.to_le_bytes(),
                name.as_bytes(),
            ] {
                central.extend_from_slice(part);
            }
        }
        let cd_offset = out.len() as u32;
        out.extend_from_slice(&central);
        for part in [
            &0x0605_4b50u32.to_le_bytes()[..],
            &[0u8; 4],
            &(entries.len() as u16).to_le_bytes(),
            &(entries.len() as u16).to_le_bytes(),
            &(central.len() as u32).to_le_bytes(),
            &cd_offset.to_le_bytes(),
            &0u16.to_le_bytes(),
        ] {
            out.extend_from_slice(part);
        }
        out
    }

    fn flate2_crc(data: &[u8]) -> u32 {
        // CRC-32 (IEEE), bitwise; fixtures are tiny.
        let mut crc = 0xFFFF_FFFFu32;
        for byte in data {
            crc ^= *byte as u32;
            for _ in 0..8 {
                crc = if crc & 1 != 0 {
                    (crc >> 1) ^ 0xEDB8_8320
                } else {
                    crc >> 1
                };
            }
        }
        !crc
    }

    struct Fx {
        home: tempfile::TempDir,
        store: ArchiveStore,
        gate: SecurityGate,
    }

    impl Fx {
        fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let store = ArchiveStore::open(home.path().join("archive-v1")).unwrap();
            let gate = SecurityGate::open(home.path().join("security-v1.json")).unwrap();
            gate.initialize(CRED).unwrap();
            Self { home, store, gate }
        }

        fn write_zip(&self, entries: &[(&str, &[u8])]) -> String {
            let path = self.home.path().join("export.zip");
            let mut file = std::fs::File::create(&path).unwrap();
            file.write_all(&zip(entries)).unwrap();
            path.to_string_lossy().into_owned()
        }

        fn inspect(&self, path: &str) -> Result<SourceInspection, String> {
            inspect_source(
                &self.gate,
                self.gate.require_unlocked().unwrap(),
                &AtomicBool::new(false),
                "chatgpt",
                path,
            )
        }

        fn start(
            &self,
            path: &str,
            token: &str,
            credential: &[u8],
            members: Option<&[String]>,
            cancel: &AtomicBool,
            events: &Mutex<Vec<ProgressEvent>>,
        ) -> Result<ImportJobReceipt, String> {
            let sink = |event: ProgressEvent| events.lock().unwrap().push(event);
            run_import(
                &self.store,
                &self.gate,
                self.gate.require_unlocked().unwrap(),
                Zeroizing::new(credential.to_vec()),
                StartRequest {
                    provider: "chatgpt",
                    path,
                    source_token: token,
                    members,
                },
                &sink,
                cancel,
            )
        }

        fn conversations(&self) -> usize {
            let dir = self.store.root().join("conversations");
            if dir.exists() {
                std::fs::read_dir(dir).unwrap().count()
            } else {
                0
            }
        }
    }

    fn claude_export() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!([{
            "uuid": "1b2c3d4e-0000-4000-8000-00000000c001", "name": "Synthetic",
            "created_at": "2026-01-02T03:04:00Z", "updated_at": "2026-01-02T03:10:00Z",
            "chat_messages": [
                {"uuid": "1b2c3d4e-0000-4000-8000-0000000000a1", "sender": "human",
                 "created_at": "2026-01-02T03:04:05Z", "text": "question",
                 "content": [{"type": "text", "text": "question"}],
                 "parent_message_uuid": "00000000-0000-4000-8000-000000000000"},
                {"uuid": "1b2c3d4e-0000-4000-8000-0000000000a2", "sender": "assistant",
                 "created_at": "2026-01-02T03:04:09Z", "text": "reply",
                 "content": [{"type": "text", "text": "reply"}],
                 "parent_message_uuid": "1b2c3d4e-0000-4000-8000-0000000000a1"}
            ]
        }]))
        .unwrap()
    }

    #[test]
    fn claude_export_zip_imports_conversations_keeps_projects_raw_and_never_reads_users() {
        let fx = Fx::new();
        let conversations = claude_export();
        let projects = br#"[{"uuid":"1b2c3d4e-0000-4000-8000-0000000000b1","name":"P","docs":[]}]"#;
        let users =
            br#"[{"uuid":"u","full_name":"Synthetic Person","email_address":"x@example.invalid"}]"#;
        let path = fx.write_zip(&[
            ("conversations.json", &conversations),
            ("projects.json", projects),
            ("users.json", users),
        ]);
        let lease = fx.gate.require_unlocked().unwrap();
        let report =
            inspect_source(&fx.gate, lease, &AtomicBool::new(false), "claude", &path).unwrap();
        let candidates: Vec<_> = report.candidates.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(candidates, ["conversations.json", "projects.json"]);
        let events = Mutex::new(Vec::new());
        let sink = |event: ProgressEvent| events.lock().unwrap().push(event);
        let receipt = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "claude",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap();
        assert_eq!(receipt.provider, "claude");
        assert_eq!(receipt.imported, 1);
        assert_eq!(receipt.raw_only, 1);
        assert_eq!(receipt.rejected, 0);
        assert_eq!(fx.conversations(), 1);
        // The account file is measured but never a member.
        assert!(receipt.members.iter().all(|m| m.path != "users.json"));
        // An explicit member list cannot name a file of another provider's shape.
        let refused = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "claude",
                path: &path,
                source_token: &report.source_token,
                members: Some(&["chat.html".to_owned()]),
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(refused.starts_with("E_IMPORT_MEMBERS"), "{refused}");
        // The account file is refused even when it is named explicitly.
        let explicit_member_error = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "claude",
                path: &path,
                source_token: &report.source_token,
                members: Some(&["conversations.json".to_owned(), "users.json".to_owned()]),
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(
            explicit_member_error.starts_with("E_IMPORT_MEMBERS"),
            "unexpected refusal code"
        );
        // A projects file alone is not an import of conversations.
        let projects_only = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "claude",
                path: &path,
                source_token: &report.source_token,
                members: Some(&["projects.json".to_owned()]),
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(
            projects_only.starts_with("E_IMPORT_NO_MEMBERS"),
            "unexpected refusal code"
        );
    }

    #[test]
    fn a_claude_split_export_projects_part_alone_is_not_an_import_of_conversations() {
        let fx = Fx::new();
        let project = br#"{"uuid":"1b2c3d4e-0000-4000-8000-0000000000b2","name":"P","docs":[]}"#;
        let path = fx.write_zip(&[(
            "projects/1b2c3d4e-0000-4000-8000-0000000000b2.json",
            project,
        )]);
        let lease = fx.gate.require_unlocked().unwrap();
        let report =
            inspect_source(&fx.gate, lease, &AtomicBool::new(false), "claude", &path).unwrap();
        let candidates: Vec<_> = report.candidates.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(
            candidates,
            ["projects/1b2c3d4e-0000-4000-8000-0000000000b2.json"]
        );
        let sink = |_: ProgressEvent| {};
        let refused = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "claude",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(
            refused.starts_with("E_IMPORT_NO_MEMBERS"),
            "unexpected refusal code"
        );
    }

    #[test]
    fn inspect_then_start_imports_a_zip_and_reports_count_only_progress() {
        let fx = Fx::new();
        let json = export(3);
        let path = fx.write_zip(&[("conversations.json", &json), ("chat.html", b"<html/>")]);
        let report = fx.inspect(&path).unwrap();
        assert_eq!(report.kind, "zip");
        assert_eq!(report.files, 2);
        assert_eq!(
            report.candidates,
            vec![CandidateMember {
                path: "conversations.json".into(),
                bytes: json.len() as u64
            }]
        );
        let events = Mutex::new(Vec::new());
        let receipt = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(false),
                &events,
            )
            .unwrap();
        assert_eq!(receipt.imported, 3);
        assert_eq!(fx.conversations(), 3);
        let events = events.into_inner().unwrap();
        assert!(events.iter().any(|e| e.phase == "staging"));
        assert!(events
            .iter()
            .any(|e| e.phase == "publishing" && e.total == Some(3) && e.done == 3));
        assert_eq!(events.last().unwrap().phase, "finishing");
        // Events never carry paths or content: they are counts by construction.
        let serialized = serde_json::to_string(&events).unwrap();
        assert!(!serialized.contains("conversations"));
        // Re-running the same export is idempotent.
        let again = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
            .unwrap();
        assert!(again.already_complete);
        assert_eq!(fx.conversations(), 3);
    }

    #[test]
    fn a_wrong_credential_writes_nothing_and_backs_off() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(2))]);
        let report = fx.inspect(&path).unwrap();
        let message = fx
            .start(
                &path,
                &report.source_token,
                b"wrong-owner-credential",
                None,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
            .unwrap_err();
        assert!(message.starts_with("MP_"), "{message}");
        assert!(!message.contains("wrong-owner-credential"));
        assert_eq!(fx.conversations(), 0);
    }

    #[test]
    fn a_source_changed_since_inspection_is_refused() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(2))]);
        let report = fx.inspect(&path).unwrap();
        fx.write_zip(&[("conversations.json", &export(3))]);
        let message = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
            .unwrap_err();
        assert!(message.starts_with("E_SOURCE_CHANGED"), "{message}");
        assert_eq!(fx.conversations(), 0);
    }

    #[test]
    fn explicit_members_must_be_measured_files_of_the_provider() {
        let fx = Fx::new();
        let json = export(1);
        let path = fx.write_zip(&[("renamed-by-owner.json", &json), ("chat.html", b"<html/>")]);
        let report = fx.inspect(&path).unwrap();
        assert!(report.candidates.is_empty());
        let run = |members: Option<&[String]>| {
            fx.start(
                &path,
                &report.source_token,
                CRED,
                members,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
        };
        assert!(run(None).unwrap_err().starts_with("E_IMPORT_NO_MEMBERS"));
        for bad in [
            vec!["chat.html".to_owned()],
            vec!["missing.json".to_owned()],
            vec!["../renamed-by-owner.json".to_owned()],
            vec![
                "renamed-by-owner.json".to_owned(),
                "renamed-by-owner.json".to_owned(),
            ],
        ] {
            assert!(
                run(Some(&bad)).unwrap_err().starts_with("E_IMPORT_MEMBERS"),
                "{bad:?}"
            );
        }
        let receipt = run(Some(&["renamed-by-owner.json".to_owned()])).unwrap();
        assert_eq!(receipt.imported, 1);
    }

    #[test]
    fn cancel_while_staging_leaves_nothing_and_cancel_while_publishing_resumes() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(200))]);
        let report = fx.inspect(&path).unwrap();
        // Cancelled before the first record is staged: nothing visible, no job left.
        let message = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(true),
                &Mutex::new(Vec::new()),
            )
            .unwrap_err();
        assert!(message.starts_with("E_IMPORT_CANCELLED"), "{message}");
        assert_eq!(fx.conversations(), 0);
        assert!(fx.store.incomplete_jobs().unwrap().is_empty());

        // Cancelled mid-publication: some items published, the verified job is kept and a
        // second run finishes it.
        let cancel = AtomicBool::new(false);
        let events = Mutex::new(Vec::new());
        let sink_cancel = |event: ProgressEvent| {
            if event.phase == "publishing" && event.done >= 65 {
                cancel.store(true, Ordering::Release);
            }
            events.lock().unwrap().push(event);
        };
        let message = run_import(
            &fx.store,
            &fx.gate,
            fx.gate.require_unlocked().unwrap(),
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink_cancel,
            &cancel,
        )
        .unwrap_err();
        assert!(message.starts_with("E_IMPORT_CANCELLED"), "{message}");
        let partial = fx.conversations();
        assert!(partial > 0 && partial < 200, "{partial}");
        assert_eq!(fx.store.incomplete_jobs().unwrap().len(), 1);
        let receipt = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
            .unwrap();
        assert!(receipt.resumed);
        assert_eq!(fx.conversations(), 200);
    }

    #[test]
    fn an_authorization_that_ends_mid_job_asks_for_a_rerun_that_resumes() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(5))]);
        let report = fx.inspect(&path).unwrap();
        // The capability expires while the owner waits between staging and publication.
        let sink = |event: ProgressEvent| {
            if event.phase == "publishing" && event.done == 0 {
                std::thread::sleep(Duration::from_millis(1500));
            }
        };
        let message = run_import_with_ttl(
            &fx.store,
            &fx.gate,
            fx.gate.require_unlocked().unwrap(),
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink,
            &AtomicBool::new(false),
            Duration::from_secs(1),
        )
        .unwrap_err();
        assert!(message.starts_with("E_IMPORT_AUTH_EXPIRED"), "{message}");
        assert_eq!(fx.store.incomplete_jobs().unwrap().len(), 1);
        let receipt = fx
            .start(
                &path,
                &report.source_token,
                CRED,
                None,
                &AtomicBool::new(false),
                &Mutex::new(Vec::new()),
            )
            .unwrap();
        assert!(receipt.resumed);
        assert_eq!(fx.conversations(), 5);
    }

    #[test]
    fn locking_while_staging_stops_before_anything_is_published() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(10))]);
        let report = fx.inspect(&path).unwrap();
        let gate = fx.gate.clone();
        let sink = |event: ProgressEvent| {
            if event.phase == "staging" {
                gate.lock();
            }
        };
        let message = run_import(
            &fx.store,
            &fx.gate,
            fx.gate.require_unlocked().unwrap(),
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(message.starts_with("E_AUTHORIZATION"), "{message}");
        assert_eq!(fx.conversations(), 0);
        assert!(fx.store.incomplete_jobs().unwrap().is_empty());
    }

    #[test]
    fn locking_mid_import_stops_publication() {
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(200))]);
        let report = fx.inspect(&path).unwrap();
        let gate = fx.gate.clone();
        let sink = |event: ProgressEvent| {
            if event.phase == "publishing" && event.done >= 65 {
                gate.lock();
            }
        };
        let lease = fx.gate.require_unlocked().unwrap();
        let message = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &sink,
            &AtomicBool::new(false),
        )
        .unwrap_err();
        assert!(message.starts_with("E_AUTHORIZATION"), "{message}");
        let published = fx.conversations();
        assert!(published < 200, "{published}");
        // Locked: no new lease, and the old lease cannot authorize another run.
        assert!(fx.gate.require_unlocked().is_err());
        let stale = run_import(
            &fx.store,
            &fx.gate,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: &path,
                source_token: &report.source_token,
                members: None,
            },
            &|_| {},
            &AtomicBool::new(false),
        )
        .unwrap_err();
        // The measurement polls the lease before anything is read, so a stale lease stops there.
        assert!(stale.starts_with("E_AUTHORIZATION"), "{stale}");
        assert_eq!(fx.conversations(), published);
    }

    #[test]
    fn inputs_are_validated_before_any_read() {
        let fx = Fx::new();
        let inspect = |provider: &str, path: &str| {
            inspect_source(
                &fx.gate,
                fx.gate.require_unlocked().unwrap(),
                &AtomicBool::new(false),
                provider,
                path,
            )
        };
        assert!(inspect("perplexity", "/tmp/x.zip")
            .unwrap_err()
            .starts_with("E_IMPORT_PROVIDER"));
        for path in [
            "",
            "relative/export.zip",
            "bad\0path",
            r"\\attacker-host\share\export.zip",
            r"\\?\UNC\attacker-host\share\export.zip",
            r"\\.\pipe\export",
            "//attacker-host/share/export.zip",
        ] {
            assert!(
                inspect("chatgpt", path)
                    .unwrap_err()
                    .starts_with("E_IMPORT_PATH"),
                "{path:?}"
            );
        }
        let long = format!("/{}", "a".repeat(MAX_PATH_CHARS + 1));
        assert!(inspect("chatgpt", &long)
            .unwrap_err()
            .starts_with("E_IMPORT_PATH"));
    }

    #[test]
    fn cancel_and_lock_stop_the_measurement_of_a_large_source() {
        let fx = Fx::new();
        // Several MiB of stored content: measuring it polls Cancel and the lease repeatedly.
        let big = vec![b'x'; 6 * 1024 * 1024];
        let path = fx.write_zip(&[("conversations.json", &export(2)), ("big.bin", &big)]);
        let lease = fx.gate.require_unlocked().unwrap();

        // Cancelled before the read starts: nothing is read to the end.
        let cancel = AtomicBool::new(true);
        let message = inspect_source(&fx.gate, lease, &cancel, "chatgpt", &path).unwrap_err();
        assert!(message.starts_with("E_IMPORT_CANCELLED"), "{message}");

        // Cancelled while it is reading: the flag is raised by the second poll.
        let polls = std::cell::Cell::new(0u32);
        let cancel = AtomicBool::new(false);
        let result = SourceManifest::measure_interruptible(
            Path::new(&path),
            ManifestLimits::default(),
            &|| {
                polls.set(polls.get() + 1);
                if polls.get() >= 3 {
                    cancel.store(true, Ordering::Release);
                }
                stop_reason(&fx.gate, lease, &cancel)
            },
        );
        let message = archive_error(result.unwrap_err());
        assert!(message.starts_with("E_IMPORT_CANCELLED"), "{message}");
        // The 6 MiB member was not read to its end (a poll about every MiB, and one per member).
        assert!(polls.get() <= 4, "{}", polls.get());

        // Locked: the same read is refused as unauthorized.
        fx.gate.lock();
        let message =
            inspect_source(&fx.gate, lease, &AtomicBool::new(false), "chatgpt", &path).unwrap_err();
        assert!(message.starts_with("E_AUTHORIZATION"), "{message}");
    }

    /// Selection grants live in one process-wide list; tests that touch it run one at a time.
    static SELECTION_TESTS: Mutex<()> = Mutex::new(());

    #[test]
    fn a_source_must_be_named_by_a_backend_grant_and_grants_expire() {
        let _serial = SELECTION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_selections();
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(1))]);
        let slot: RunningImport = Arc::new(Mutex::new(None));
        let lease = fx.gate.require_unlocked().unwrap();
        let inspect =
            |selection: &str| inspect_selection(&slot, &fx.gate, lease, "chatgpt", selection);

        // A path typed by the webview is not a grant; neither is an unknown token.
        for bogus in [path.as_str(), "", "00000000000000000000000000000000"] {
            let message = inspect(bogus).unwrap_err();
            assert!(message.starts_with("E_IMPORT_SELECTION"), "{message}");
        }
        // A grant must still name a local absolute path.
        assert!(grant_selection(
            Path::new(r"\\attacker-host\share\export.zip"),
            lease.epoch()
        )
        .unwrap_err()
        .starts_with("E_IMPORT_PATH"));
        assert!(grant_selection(Path::new("relative.zip"), lease.epoch())
            .unwrap_err()
            .starts_with("E_IMPORT_PATH"));

        let token = grant_selection(Path::new(&path), lease.epoch()).unwrap();
        assert_eq!(token.len(), 32);
        assert_ne!(
            token,
            grant_selection(Path::new(&path), lease.epoch()).unwrap()
        );
        // Epoch mismatch refuses cleanly even before expiry/clear.
        assert!(resolve_selection(&token, lease.epoch() + 1)
            .unwrap_err()
            .starts_with("E_IMPORT_SELECTION"));
        // Inspect and import both resolve it; resolving does not consume it.
        assert_eq!(inspect(&token).unwrap().files, 1);
        assert_eq!(resolve_selection(&token, lease.epoch()).unwrap(), path);
        assert_eq!(inspect(&token).unwrap().files, 1);

        // The oldest grant is dropped beyond the cap (8).
        for _ in 0..MAX_SELECTIONS {
            grant_selection(Path::new(&path), lease.epoch()).unwrap();
        }
        assert!(resolve_selection(&token, lease.epoch())
            .unwrap_err()
            .starts_with("E_IMPORT_SELECTION"));

        // An expired grant is refused, and Lock (retire) forgets every grant.
        let expired = grant_selection(Path::new(&path), lease.epoch()).unwrap();
        for grant in selections().iter_mut() {
            if grant.token == expired {
                grant.expires = Instant::now() - Duration::from_secs(1);
            }
        }
        assert!(resolve_selection(&expired, lease.epoch())
            .unwrap_err()
            .starts_with("E_IMPORT_SELECTION"));
        let live = grant_selection(Path::new(&path), lease.epoch()).unwrap();
        retire(&slot);
        assert!(resolve_selection(&live, lease.epoch())
            .unwrap_err()
            .starts_with("E_IMPORT_SELECTION"));
    }

    #[test]
    fn inspection_and_import_never_run_at_the_same_time() {
        let _serial = SELECTION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_selections();
        let fx = Fx::new();
        let path = fx.write_zip(&[("conversations.json", &export(1))]);
        let slot: RunningImport = Arc::new(Mutex::new(None));
        let lease = fx.gate.require_unlocked().unwrap();
        let token = grant_selection(Path::new(&path), lease.epoch()).unwrap();
        // An import (or another inspection) holds the slot: inspection is refused, not queued.
        let (guard, flag) = claim_slot(&slot).unwrap();
        let message = inspect_selection(&slot, &fx.gate, lease, "chatgpt", &token).unwrap_err();
        assert!(message.starts_with("E_IMPORT_BUSY"), "{message}");
        // Lock/Cancel reach whatever holds the slot.
        retire(&slot);
        assert!(flag.load(Ordering::Acquire));
        drop(guard);
        // Free again: the inspection runs and releases the slot when it ends.
        let token = grant_selection(Path::new(&path), lease.epoch()).unwrap();
        assert_eq!(
            inspect_selection(&slot, &fx.gate, lease, "chatgpt", &token)
                .unwrap()
                .files,
            1
        );
        assert!(claim_slot(&slot).is_ok());
    }

    #[test]
    fn only_one_import_runs_at_a_time_and_cancel_reaches_it() {
        let slot: RunningImport = Arc::new(Mutex::new(None));
        assert!(!cancel_running(&slot));
        let (guard, flag) = claim_slot(&slot).unwrap();
        assert!(claim_slot(&slot)
            .err()
            .unwrap()
            .starts_with("E_IMPORT_BUSY"));
        assert!(cancel_running(&slot));
        assert!(flag.load(Ordering::Acquire));
        drop(guard);
        assert!(claim_slot(&slot).is_ok());
    }

    #[test]
    fn os_error_text_is_never_forwarded() {
        let error = ArchiveError::Io(std::io::Error::other("C:\\Users\\someone\\secret path"));
        let message = archive_error(error);
        assert!(!message.contains("someone"), "{message}");
    }

    #[test]
    fn g6_picker_rules_enforce_epoch_count_network_reparse_extension_and_slot() {
        let _serial = SELECTION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_selections();
        let fx = Fx::new();
        let lease = fx.gate.require_unlocked().unwrap();

        // Prepare 9 local zip files + 1 folder + 1 non-zip file.
        let mut zips = Vec::new();
        for i in 0..9 {
            let p = fx.home.path().join(format!("part-{i}.zip"));
            std::fs::write(&p, zip(&[("conversations.json", &export(1))])).unwrap();
            zips.push(p);
        }
        let txt = fx.home.path().join("notes.txt");
        std::fs::write(&txt, b"not a zip").unwrap();
        let folder = fx.home.path().join("export-folder");
        std::fs::create_dir_all(&folder).unwrap();

        // Cancelled picker returns empty list cleanly.
        let cancelled =
            finalize_picked_paths_with(&fx.gate, lease, "zip", true, Vec::new(), &|_| false)
                .unwrap();
        assert!(cancelled.selections.is_empty());

        // Folder mode with multiple=true is refused.
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "folder",
            true,
            vec![folder.clone()],
            &|_| false
        )
        .unwrap_err()
        .starts_with("E_IMPORT_MODE"));

        // 9 zip files exceeds the 8-file cap and mints nothing.
        assert!(
            finalize_picked_paths_with(&fx.gate, lease, "zip", true, zips.clone(), &|_| false)
                .unwrap_err()
                .starts_with("E_IMPORT_TOO_MANY")
        );

        // Wrong extension and folder passed to zip mode are refused cleanly.
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![txt.clone()],
            &|_| false
        )
        .unwrap_err()
        .starts_with("E_IMPORT_PATH"));
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![folder.clone()],
            &|_| false
        )
        .unwrap_err()
        .starts_with("E_IMPORT_PATH"));
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "folder",
            false,
            vec![zips[0].clone()],
            &|_| false
        )
        .unwrap_err()
        .starts_with("E_IMPORT_PATH"));

        // UNC path and remote/mapped drive are refused without leaking paths.
        let unc = finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![PathBuf::from(r"\\server\share\secret.zip")],
            &|_| false,
        )
        .unwrap_err();
        assert!(unc.starts_with("E_IMPORT_PATH"));
        assert!(!unc.contains("server"));
        let remote = finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![zips[0].clone()],
            &|_| true,
        )
        .unwrap_err();
        assert!(remote.starts_with("E_IMPORT_NETWORK"));

        // Reparse point (Windows junction) / symlink returns plain EN/ID copy.
        let target_dir = fx.home.path().join("reparse-target");
        std::fs::create_dir_all(&target_dir).unwrap();
        let junction = fx.home.path().join("OneDrive-link");
        #[cfg(windows)]
        let linked = {
            let status = std::process::Command::new("cmd")
                .args([
                    "/C",
                    "mklink",
                    "/J",
                    &junction.to_string_lossy(),
                    &target_dir.to_string_lossy(),
                ])
                .status()
                .unwrap();
            status.success()
        };
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&target_dir, &junction).is_ok();
        if linked {
            let linked_zip = junction.join("nested.zip");
            std::fs::write(&linked_zip, zip(&[("conversations.json", &export(1))])).unwrap();
            let err = finalize_picked_paths_with(
                &fx.gate,
                lease,
                "zip",
                false,
                vec![linked_zip],
                &|_| false,
            )
            .unwrap_err();
            assert!(err.starts_with("E_IMPORT_REPARSE"), "{err}");
            assert!(err.contains("OneDrive") && err.contains("lokal"), "{err}");
        }

        // Valid 8-zip selection returns leaf names only (no separators) and allows inspection.
        let picked =
            finalize_picked_paths_with(&fx.gate, lease, "zip", true, zips[..8].to_vec(), &|_| {
                false
            })
            .unwrap();
        assert_eq!(picked.selections.len(), 8);
        for (i, entry) in picked.selections.iter().enumerate() {
            assert_eq!(entry.label, format!("part-{i}.zip"));
            assert!(!entry.label.contains('\\') && !entry.label.contains('/'));
        }
        for entry in &picked.selections {
            assert!(resolve_selection(&entry.selection, lease.epoch()).is_ok());
        }

        // Lock (or Lock + re-unlock to new epoch) while dialog was open mints nothing.
        fx.gate.lock();
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![zips[0].clone()],
            &|_| false
        )
        .is_err());
        let new_status = fx.gate.unlock(CRED).unwrap();
        assert_ne!(new_status.epoch, lease.epoch());
        assert!(finalize_picked_paths_with(
            &fx.gate,
            lease,
            "zip",
            false,
            vec![zips[0].clone()],
            &|_| false
        )
        .is_err());

        // One-dialog-at-a-time slot excludes second dialog and concurrent operations.
        let dialog: PickingDialog = PickingDialog::default();
        let running: RunningImport = Arc::new(Mutex::new(None));
        let dlg_guard = claim_dialog_slot(&dialog, &running).unwrap();
        assert!(claim_dialog_slot(&dialog, &running)
            .err()
            .unwrap()
            .starts_with("E_IMPORT_BUSY"));
        assert!(claim_operation_slot(&dialog, &running)
            .err()
            .unwrap()
            .starts_with("E_IMPORT_BUSY"));
        drop(dlg_guard);
        let (op_guard, _) = claim_operation_slot(&dialog, &running).unwrap();
        assert!(claim_dialog_slot(&dialog, &running)
            .err()
            .unwrap()
            .starts_with("E_IMPORT_BUSY"));
        drop(op_guard);
    }

    /// MP-R1-WP09 Gate L: the synthetic chats A and B the owner runbook asks the owner to import
    /// (`test/fixtures/wp09-gate-l/conversations.json`, zipped) are accepted by the real vault
    /// import, keep every test value verbatim and are searchable without a separate rebuild.
    #[test]
    fn wp09_gate_l_synthetic_export_imports_into_the_vault_verbatim_and_searchable() {
        use mind_place_security::vault::CryptoVault;

        let _serial = SELECTION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_selections();
        let fixture: &[u8] = include_bytes!("../../test/fixtures/wp09-gate-l/conversations.json");

        let home = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(home.path().join("security-v1.json")).unwrap();
        security.initialize(CRED).unwrap();
        let lease = security.require_unlocked().unwrap();
        let (crypto, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
        let vault_root = home.path().join("encrypted-vault-v1");
        manifest.persist_new(&vault_root).unwrap();
        let vault =
            Arc::new(VaultCaptureStore::open(&vault_root, crypto, &security, lease).unwrap());
        let write_gate = Arc::new(Mutex::new(()));

        let path = home.path().join("wp09-gate-l.zip");
        std::fs::write(&path, zip(&[("conversations.json", fixture)])).unwrap();
        let inspected = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "chatgpt",
            path.to_str().unwrap(),
        )
        .unwrap();
        let receipt = run_vault_import_with_ttl(
            &vault,
            &write_gate,
            &security,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: path.to_str().unwrap(),
                source_token: &inspected.source_token,
                members: None,
            },
            &|_| {},
            &AtomicBool::new(false),
            CAPABILITY_TTL,
        )
        .unwrap();
        assert_eq!(receipt.projected, 2);
        assert_eq!(receipt.index_sync, IndexSyncOutcome::Synced);

        let chats = vault.list("").unwrap();
        let titles: std::collections::BTreeSet<&str> =
            chats.iter().map(|c| c.title.as_str()).collect();
        assert_eq!(
            titles,
            std::collections::BTreeSet::from(["WP09 chat A", "WP09 chat B"])
        );
        let chat_a = chats.iter().find(|c| c.title == "WP09 chat A").unwrap();
        let first = vault.read(&chat_a.id, None).unwrap().capture.messages[0]
            .text
            .clone();
        for value in [
            "jeruk-biru-42",
            "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123",
            "http://192.168.1.20/admin",
            "\nDB_PASSWORD=sandipalsu9182\n",
            "http://admin:sandipalsu7711@192.168.1.20/router",
        ] {
            assert!(first.contains(value), "chat A lost {value:?}");
        }

        let index = vault.open_index_store().unwrap();
        for (query, title) in [
            ("jeruk-biru-42", "WP09 chat A"),
            ("apel-merah-77", "WP09 chat B"),
        ] {
            // A raw FTS5 lookup: quote the term as a phrase (MCP search does this itself).
            let hits = index.search(&format!("\"{query}\""), false, 10).unwrap();
            assert!(!hits.is_empty(), "{query} not found right after import");
            assert!(hits.iter().all(|h| h.title == title), "{query}");
        }
    }

    #[test]
    fn vault_routing_and_batch_authorization_preserve_partial_progress_and_report_expiry() {
        use mind_place_security::vault::{CryptoVault, VaultManifest};

        let _serial = SELECTION_TESTS.lock().unwrap_or_else(|e| e.into_inner());
        clear_selections();

        let home = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(home.path().join("security-v1.json")).unwrap();
        security.initialize(CRED).unwrap();
        let lease = security.require_unlocked().unwrap();
        let (crypto, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
        let vault_root = home.path().join("encrypted-vault-v1");
        manifest.persist_new(&vault_root).unwrap();
        let vault =
            Arc::new(VaultCaptureStore::open(&vault_root, crypto, &security, lease).unwrap());
        let write_gate = Arc::new(Mutex::new(()));

        // 1. Single vault import routes through VaultCaptureStore + archive_index_write_gate.
        let zip1 = home.path().join("chatgpt.zip");
        std::fs::write(&zip1, zip(&[("conversations.json", &export(2))])).unwrap();
        let inspect1 = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "chatgpt",
            zip1.to_str().unwrap(),
        )
        .unwrap();
        let vreceipt = run_vault_import_with_ttl(
            &vault,
            &write_gate,
            &security,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: zip1.to_str().unwrap(),
                source_token: &inspect1.source_token,
                members: None,
            },
            &|_| {},
            &AtomicBool::new(false),
            CAPABILITY_TTL,
        )
        .unwrap();
        assert_eq!(vreceipt.projected, 2);
        assert_eq!(vreceipt.index_sync, IndexSyncOutcome::Synced);
        assert_eq!(
            vault.open_index_store().unwrap().stats().unwrap().sources,
            2
        );

        // 2. Claude batch authorization: 1 re-auth mints per-part capabilities;
        // a failed part never aborts subsequent parts.
        let good_part_a = home.path().join("claude-part-1.zip");
        let empty_part_b = home.path().join("claude-part-2.zip");
        let good_part_c = home.path().join("claude-part-3.zip");
        let claude_b = serde_json::to_vec(&serde_json::json!([{
            "uuid": "2b2c3d4e-0000-4000-8000-00000000c002",
            "name": "Part 3",
            "created_at": "2026-01-03T03:04:00Z",
            "updated_at": "2026-01-03T03:10:00Z",
            "chat_messages": [
                {"uuid": "2b2c3d4e-0000-4000-8000-0000000000a1", "sender": "human",
                 "text": "question three", "created_at": "2026-01-03T03:04:00Z"},
                {"uuid": "2b2c3d4e-0000-4000-8000-0000000000a2", "sender": "assistant",
                 "text": "answer three", "created_at": "2026-01-03T03:05:00Z"}
            ]
        }]))
        .unwrap();
        std::fs::write(
            &good_part_a,
            zip(&[("conversations.json", &claude_export())]),
        )
        .unwrap();
        std::fs::write(&empty_part_b, zip(&[("projects.json", b"[]")])).unwrap();
        std::fs::write(&good_part_c, zip(&[("conversations.json", &claude_b)])).unwrap();

        let sel_a = grant_selection(&good_part_a, lease.epoch()).unwrap();
        let sel_b = grant_selection(&empty_part_b, lease.epoch()).unwrap();
        let sel_c = grant_selection(&good_part_c, lease.epoch()).unwrap();
        let insp_a = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "claude",
            good_part_a.to_str().unwrap(),
        )
        .unwrap();
        let insp_b = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "claude",
            empty_part_b.to_str().unwrap(),
        )
        .unwrap();
        let insp_c = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "claude",
            good_part_c.to_str().unwrap(),
        )
        .unwrap();
        let target = ImportTarget::Vault {
            store: vault.clone(),
            index_write_gate: write_gate.clone(),
        };
        // Note part_b fails choose_members only inside start or fail before; test
        // invalid JSON in conversations.json so execution reaches part_b and fails cleanly.
        let bad_part_b = home.path().join("claude-bad.zip");
        std::fs::write(&bad_part_b, zip(&[("conversations.json", b"not-json")])).unwrap();
        let sel_bad = grant_selection(&bad_part_b, lease.epoch()).unwrap();
        let insp_bad = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "claude",
            bad_part_b.to_str().unwrap(),
        )
        .unwrap();
        // projects-only source is also rejected at batch prep time.
        assert!(insp_b.candidates.len() == 1);
        drop(sel_b);

        let batch = run_import_batch_with_ttl(
            &target,
            &security,
            lease,
            Zeroizing::new(String::from_utf8(CRED.to_vec()).unwrap()),
            "claude",
            &[
                ResolvedBatchPart {
                    selection: sel_a.clone(),
                    path: good_part_a.to_string_lossy().into_owned(),
                    source_token: insp_a.source_token.clone(),
                    members: None,
                },
                ResolvedBatchPart {
                    selection: sel_bad.clone(),
                    path: bad_part_b.to_string_lossy().into_owned(),
                    source_token: insp_bad.source_token.clone(),
                    members: None,
                },
                ResolvedBatchPart {
                    selection: sel_c.clone(),
                    path: good_part_c.to_string_lossy().into_owned(),
                    source_token: insp_c.source_token.clone(),
                    members: None,
                },
            ],
            &|_| {},
            &AtomicBool::new(false),
            CAPABILITY_TTL,
        )
        .unwrap();
        assert_eq!(batch.len(), 3);
        assert!(batch[0].ok);
        assert_eq!(batch[0].receipt.as_ref().unwrap().imported, 1);
        assert!(!batch[1].ok);
        assert!(!batch[1].needs_confirmation_again);
        assert!(batch[2].ok);
        assert_eq!(batch[2].receipt.as_ref().unwrap().imported, 1);

        // 3. Batch expiry: capability expires while part 0 runs -> part 1 reports
        // "needs confirmation again" and is not started.
        let zip_exp_0 = home.path().join("exp-0.zip");
        let zip_exp_1 = home.path().join("exp-1.zip");
        std::fs::write(&zip_exp_0, zip(&[("conversations.json", &export(1))])).unwrap();
        std::fs::write(&zip_exp_1, zip(&[("conversations.json", &export(2))])).unwrap();
        let i0 = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "chatgpt",
            zip_exp_0.to_str().unwrap(),
        )
        .unwrap();
        let i1 = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "chatgpt",
            zip_exp_1.to_str().unwrap(),
        )
        .unwrap();
        let s0 = grant_selection(&zip_exp_0, lease.epoch()).unwrap();
        let s1 = grant_selection(&zip_exp_1, lease.epoch()).unwrap();
        let exp_job_ids = Mutex::new(Vec::<String>::new());
        let exp_revoked = AtomicBool::new(false);
        let exp_batch = run_import_batch_inner(
            &target,
            &security,
            lease,
            Zeroizing::new(String::from_utf8(CRED.to_vec()).unwrap()),
            "chatgpt",
            &[
                ResolvedBatchPart {
                    selection: s0,
                    path: zip_exp_0.to_string_lossy().into_owned(),
                    source_token: i0.source_token,
                    members: None,
                },
                ResolvedBatchPart {
                    selection: s1,
                    path: zip_exp_1.to_string_lossy().into_owned(),
                    source_token: i1.source_token,
                    members: None,
                },
            ],
            &|event| {
                if event.phase == "finishing" {
                    for job_id in exp_job_ids.lock().unwrap_or_else(|e| e.into_inner()).iter() {
                        security.revoke_import_job(job_id).unwrap();
                    }
                    exp_revoked.store(true, Ordering::Release);
                }
            },
            &AtomicBool::new(false),
            CAPABILITY_TTL,
            &|job_ids| {
                *exp_job_ids.lock().unwrap_or_else(|e| e.into_inner()) =
                    job_ids.iter().map(|id| (*id).to_owned()).collect();
            },
        )
        .unwrap();
        assert!(exp_revoked.load(Ordering::Acquire));
        assert_eq!(exp_batch.len(), 2);
        assert!(exp_batch[0].ok);
        assert!(!exp_batch[1].ok);
        assert!(exp_batch[1].needs_confirmation_again);
        assert!(exp_batch[1]
            .error
            .as_deref()
            .unwrap_or("")
            .to_lowercase()
            .contains("needs confirmation again"));

        // 4. Mid-job capability expiry INSIDE VaultCaptureStore publication returns
        // E_IMPORT_AUTH_EXPIRED ("needs confirmation again") and resumes cleanly on rerun.
        let mid_zip = home.path().join("mid-vault-expire.zip");
        std::fs::write(&mid_zip, zip(&[("conversations.json", &export(4))])).unwrap();
        let mid_insp = inspect_source(
            &security,
            lease,
            &AtomicBool::new(false),
            "chatgpt",
            mid_zip.to_str().unwrap(),
        )
        .unwrap();
        let mid_job_id = Mutex::new(None::<String>);
        let mid_revoked = AtomicBool::new(false);
        let mid_err = run_vault_import_inner(
            &vault,
            &write_gate,
            &security,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: mid_zip.to_str().unwrap(),
                source_token: &mid_insp.source_token,
                members: None,
            },
            &|event| {
                if event.phase == "publishing" && event.done == 0 {
                    if let Some(job_id) = mid_job_id
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .as_deref()
                    {
                        security.revoke_import_job(job_id).unwrap();
                        mid_revoked.store(true, Ordering::Release);
                    }
                }
            },
            &AtomicBool::new(false),
            CAPABILITY_TTL,
            &|job_id| {
                *mid_job_id.lock().unwrap_or_else(|e| e.into_inner()) = Some(job_id.to_owned());
            },
        )
        .unwrap_err();
        assert!(mid_revoked.load(Ordering::Acquire));
        assert!(
            mid_err.starts_with("E_IMPORT_AUTH_EXPIRED"),
            "expected E_IMPORT_AUTH_EXPIRED, got {mid_err}"
        );
        assert!(mid_err.to_lowercase().contains("needs confirmation again"));
        let mid_resumed = run_vault_import_with_ttl(
            &vault,
            &write_gate,
            &security,
            lease,
            Zeroizing::new(CRED.to_vec()),
            StartRequest {
                provider: "chatgpt",
                path: mid_zip.to_str().unwrap(),
                source_token: &mid_insp.source_token,
                members: None,
            },
            &|_| {},
            &AtomicBool::new(false),
            CAPABILITY_TTL,
        )
        .unwrap();
        assert!(mid_resumed.resumed);
        assert_eq!(mid_resumed.projected, 4);
        assert!(VaultManifest::read(&vault_root).is_ok());
    }
}
