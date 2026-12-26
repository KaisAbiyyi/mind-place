#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_log;
mod auto_lock;
#[cfg(windows)]
mod browser_registration;
mod cloud_gateway;
mod constellation_commands;
mod document_picker;
mod document_refresh;
mod forget_commands;
mod hosted_tunnel;
mod import_commands;
mod mcp_commands;
mod native_capture_ipc;
mod search_state;
mod sign_in_notice;
mod startup;
mod state_migration_commands;
mod storage_use;
mod vault_commands;

use document_refresh::DocumentRefreshRegistry;

use mind_place_archive::{
    ArchiveStore, AssetResult, Conversation, ConversationSummary, ExportResult,
    GenericImportReceipt, ImportReceipt, SnapshotSummary, NATIVE_HOST_NAME,
};
use mind_place_index::documents::{
    DocumentHit, DocumentIndex, DocumentIndexReport, DocumentPreview,
};
use mind_place_index::{
    vault_archive::{MemoryEvidenceChat, VaultCaptureStore},
    ContextInspection, ContextPack, ContextRequest, FetchInspection, FetchRequest, FetchResponse,
    GraphDirection, GraphKind, GraphNeighborhoodRequest, GraphNodeRef, IndexError, IndexStats,
    IndexStore, RetrievalRequest, RetrievalResponse, SearchHit, SearchInspection,
};
use mind_place_integration::transport::LocalMcpServer;
use mind_place_security::{SecurityError, SecurityGate, SecurityStatus, UnlockLease};
use mind_place_state::{DocumentRoot, MemoryInspectionDetail, RankedClaim, StateStore};
use serde::Serialize;
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
};
use tauri::{Emitter, Manager, State};
use zeroize::Zeroizing;

#[derive(Clone)]
struct AppState {
    store: Option<ArchiveStore>,
    archive_root: PathBuf,
    vault_root: PathBuf,
    pending_vault: vault_commands::PendingVault,
    vault: Arc<Mutex<Option<Arc<VaultCaptureStore>>>>,
    native_capture: Arc<Mutex<Option<native_capture_ipc::NativeCaptureIpc>>>,
    security: SecurityGate,
    // Serializes password/recovery unlock with explicit Lock across all workers.
    owner_unlock_gate: Arc<Mutex<()>>,
    // Monotonic for the lifetime of this desktop process: never reopen after Exit.
    shutdown_requested: Arc<AtomicBool>,
    state_path: PathBuf,
    index_path: PathBuf,
    // One derived-index writer per process. Avoid competing refresh/rebuild
    // transactions and revalidate the unlock epoch after a queued writer wakes.
    archive_index_write_gate: Arc<Mutex<()>>,
    authority_ready: Arc<AtomicBool>,
    // Serializes owner filesystem grants against Lock; prevents late approvals.
    document_authority_gate: Arc<Mutex<()>>,
    document_refresh: Arc<DocumentRefreshRegistry>,
    mcp: Arc<Mutex<Option<LocalMcpServer>>>,
    hosted: Arc<Mutex<Option<hosted_tunnel::HostedTunnel>>>,
    // MP-R1-WP08 cloud-tier gateway session (listener + contained Funnel).
    gateway: Arc<Mutex<Option<cloud_gateway::GatewaySession>>>,
    // One authorization core per public name; keeps owner-only breakers.
    gateway_oauth: Arc<Mutex<Option<Arc<mind_place_integration::oauth::OAuthCore>>>>,
    gateway_sessions: Arc<std::sync::atomic::AtomicU64>,
    // Cancel flag of the owner import running in this process (MP-IMPORT-APP-01).
    running_import: import_commands::RunningImport,
    // One-dialog-at-a-time gate for native import picker G6.
    picking_dialog: import_commands::PickingDialog,
    // MP-9C one-time owner forget tokens; native memory only, cleared on Lock.
    forget_intents: forget_commands::ForgetIntents,
    extension_path: PathBuf,
    host_path: PathBuf,
    legacy_path: PathBuf,
}

#[derive(Serialize)]
struct OtherInstallInfo {
    browser: String,
    /// Opaque: names the exact state a confirmation applies to.
    token: String,
}

#[derive(Serialize)]
struct SetupInfo {
    archive_path: String,
    extension_path: String,
    host_path: String,
    extension_id: String,
    native_host_name: String,
    registered_browsers: Vec<String>,
    /// Browsers connected to another Mind Place that the owner may replace.
    other_installs: Vec<OtherInstallInfo>,
    platform: String,
    legacy_available: bool,
}

fn legacy_archive(state: &AppState) -> Result<ArchiveStore, String> {
    let store = state
        .store
        .clone()
        .ok_or_else(|| "MP_VAULT_NOT_READY:legacy plaintext archive disabled".to_owned())?;
    refuse_legacy_with_redactions(&state.state_path)?;
    Ok(store)
}

/// MP-9C: every legacy plaintext archive surface (read, list, snapshots,
/// export, assets, fetch, context, index sync and all imports) goes through
/// `legacy_archive`. None of them has a per-source visibility gate, so they
/// are refused while plaintext state holds any source tombstone or the policy
/// cannot be read. Logical redaction is enforced in full only by the vault.
fn refuse_legacy_with_redactions(state_path: &Path) -> Result<(), String> {
    if !state_path.exists() {
        return Ok(());
    }
    let redacted = StateStore::open(state_path)
        .and_then(|authority| authority.has_source_redactions())
        .map_err(|error| format!("{}:legacy privacy policy unavailable", error.code()))?;
    if redacted {
        return Err(
            "MP_PRIVACY_REQUIRES_VAULT:legacy archive unavailable while a source is redacted"
                .to_owned(),
        );
    }
    Ok(())
}

// The owner vault handle pins the same epoch-bound cipher keys for each
// invocation. No legacy plaintext open is permitted for a provisioned vault.
fn owner_vault(state: &AppState) -> Option<Arc<VaultCaptureStore>> {
    state
        .vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
}

fn open_owner_state(
    vault: &Option<Arc<VaultCaptureStore>>,
    path: &Path,
) -> mind_place_index::Result<StateStore> {
    match vault {
        Some(vault) => vault.open_state_store(),
        None => Ok(StateStore::open(path)?),
    }
}

fn open_owner_index(
    vault: &Option<Arc<VaultCaptureStore>>,
    path: &Path,
) -> mind_place_index::Result<IndexStore> {
    match vault {
        Some(vault) => vault.open_index_store(),
        None => IndexStore::open(path),
    }
}

fn open_owner_document_index(
    vault: &Option<Arc<VaultCaptureStore>>,
    path: &Path,
) -> mind_place_index::Result<DocumentIndex> {
    match vault {
        Some(vault) => vault.open_document_index(),
        None => DocumentIndex::open(path),
    }
}

/// MP-9C: shared privacy disclosure fence for an owner command in vault mode.
/// Acquire first inside the blocking task (before state/index connections)
/// and hold until the command's result value is complete. Re-entrant with the
/// archive's own read fence; a source redaction cannot commit meanwhile.
fn disclosure_fence(
    vault: &Option<Arc<VaultCaptureStore>>,
) -> mind_place_index::Result<Option<mind_place_security::vault_fence::PrivacyReadGuard>> {
    vault
        .as_ref()
        .map(|vault| vault.disclosure_fence())
        .transpose()
}

fn security_error(error: SecurityError) -> String {
    match error.retry_after_ms() {
        Some(retry_after_ms) => format!("{}:{retry_after_ms}:{}", error.code(), error),
        None => format!("{}:{}", error.code(), error),
    }
}

/// Lock and privileged document-root writes share this gate. The lease must
/// still be live *inside* the gate before any persistent grant is committed.
fn with_document_authority<T>(
    gate: &Mutex<()>,
    ready: &AtomicBool,
    security: &SecurityGate,
    lease: UnlockLease,
    operation: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let _guard = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if !ready.load(Ordering::Acquire) {
        return Err("MP_STATE_NOT_READY:authoritative state not ready".to_owned());
    }
    security.validate_lease(lease).map_err(security_error)?;
    let result = operation()?;
    security.validate_lease(lease).map_err(security_error)?;
    Ok(result)
}

/// All document grants that committed before this returns were serialized
/// before the epoch revocation. Queued grants must fail validation afterward.
fn lock_document_authority(
    gate: &Mutex<()>,
    ready: &AtomicBool,
    security: &SecurityGate,
) -> SecurityStatus {
    let _guard = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    ready.store(false, Ordering::Release);
    security.lock()
}

fn begin_unlocked(state: &AppState) -> Result<UnlockLease, String> {
    if !state.authority_ready.load(Ordering::Acquire) {
        return Err("MP_STATE_NOT_READY:authoritative state not ready".into());
    }
    state.security.require_unlocked().map_err(security_error)
}

fn finish_unlocked(state: &AppState, lease: UnlockLease) -> Result<(), String> {
    if !state.authority_ready.load(Ordering::Acquire) {
        return Err("MP_STATE_NOT_READY:authoritative state not ready".into());
    }
    state.security.validate_lease(lease).map_err(security_error)
}

async fn blocking<T: Send + 'static>(
    operation: impl FnOnce() -> mind_place_archive::Result<T> + Send + 'static,
) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(operation)
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())
}

async fn vaulted_blocking<T: Send + 'static>(
    state: &AppState,
    operation: impl FnOnce(Arc<VaultCaptureStore>) -> mind_place_index::Result<T> + Send + 'static,
) -> Result<Option<T>, String> {
    let adapter = state
        .vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone();
    let Some(adapter) = adapter else {
        return Ok(None);
    };
    let lease = begin_unlocked(state)?;
    let result = tauri::async_runtime::spawn_blocking(move || {
        // MP-9C: the whole archive command, not just the inner read.
        let _privacy = adapter.disclosure_fence()?;
        operation(adapter)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| format!("{}:{}", error.code(), error))?;
    finish_unlocked(state, lease)?;
    Ok(Some(result))
}

async fn gated_blocking<T: Send + 'static>(
    state: &AppState,
    operation: impl FnOnce() -> mind_place_archive::Result<T> + Send + 'static,
) -> Result<T, String> {
    let lease = begin_unlocked(state)?;
    let result = blocking(operation).await?;
    finish_unlocked(state, lease)?;
    Ok(result)
}

async fn index_task<T: Send + 'static>(
    state: &AppState,
    operation: impl FnOnce(UnlockLease, SecurityGate) -> mind_place_index::Result<T> + Send + 'static,
) -> Result<T, String> {
    let lease = begin_unlocked(state)?;
    let security = state.security.clone();
    let result = tauri::async_runtime::spawn_blocking(move || operation(lease, security))
        .await
        .map_err(|error| error.to_string())?
        .map_err(|error| format!("{}:{}", error.code(), error))?;
    finish_unlocked(state, lease)?;
    Ok(result)
}

use search_state::SEARCH;

fn serialized_archive_index_writer<T>(
    gate: &Mutex<()>,
    security: &SecurityGate,
    lease: UnlockLease,
    operation: impl FnOnce() -> mind_place_index::Result<T>,
) -> mind_place_index::Result<T> {
    let _guard = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    security
        .validate_lease(lease)
        .map_err(|_| IndexError::Revoked)?;
    operation()
}

/// MP-9C: a disclosure read fails closed with `MP_INDEX_STALE_GENERATION`
/// while the derived index still holds a redacted source (its ranking, scores
/// and counts would otherwise depend on hidden rows). In vault mode, prune the
/// projection once through the serialized index writer and retry the read once.
fn read_pruning_stale_projection<T>(
    vault: &Option<Arc<VaultCaptureStore>>,
    state_path: &Path,
    index_path: &Path,
    write_gate: &Mutex<()>,
    security: &SecurityGate,
    lease: UnlockLease,
    read: impl Fn() -> mind_place_index::Result<T>,
) -> mind_place_index::Result<T> {
    match read() {
        Err(IndexError::StaleGeneration) if vault.is_some() => {
            serialized_archive_index_writer(write_gate, security, lease, || {
                let archive = vault.as_ref().ok_or(IndexError::Revoked)?;
                let authority = open_owner_state(vault, state_path)?;
                let index = open_owner_index(vault, index_path)?;
                SEARCH.update(true, || {
                    index.sync_vault_with_check(archive, &authority, || {
                        security
                            .validate_lease(lease)
                            .map_err(|_| IndexError::Revoked)
                    })
                })?;
                Ok(())
            })?;
            read()
        }
        other => other,
    }
}

#[cfg(test)]
mod legacy_redaction_gate_tests {
    use super::*;
    use mind_place_state::{ClientCapability, SourceDescriptor, SourceKey};

    #[test]
    fn legacy_archive_surfaces_are_refused_once_plaintext_state_has_a_tombstone() {
        let home = tempfile::tempdir().unwrap();
        let path = home.path().join("state.sqlite3");
        // Fresh install: no state file yet, nothing to enforce.
        assert!(refuse_legacy_with_redactions(&path).is_ok());
        let state = StateStore::open(&path).unwrap();
        assert!(refuse_legacy_with_redactions(&path).is_ok());
        let admin = "a".repeat(64);
        state
            .issue_client(
                "client:v1:owner",
                "Owner",
                &admin,
                &[ClientCapability::Admin],
            )
            .unwrap();
        let source = state
            .register_source(&SourceDescriptor {
                provider: "chatgpt",
                source_namespace: "synthetic",
                source_kind: "conversation",
                key: SourceKey::External("legacy-source"),
            })
            .unwrap();
        // Primary control: plaintext state cannot record a tombstone at all,
        // so none can appear under an in-flight legacy read.
        let denied = state
            .redact_source(&admin, &source, "Owner redaction")
            .unwrap_err();
        assert_eq!(denied.code(), "MP_PRIVACY_REQUIRES_VAULT");
        assert!(refuse_legacy_with_redactions(&path).is_ok());
        // Defence in depth: a tombstone that nonetheless exists (tampering,
        // older build) still makes every legacy archive surface refuse.
        let raw = rusqlite::Connection::open(&path).unwrap();
        raw.execute(
            "INSERT INTO settings(key,value_json) VALUES(?1,?2)",
            [
                format!("privacy:source-redaction:v1:{source}"),
                format!(
                    "{{\"version\":1,\"source_id\":\"{source}\",\"actor_id\":\"client:v1:owner\",\
                     \"reason_sha256\":\"{}\",\"recorded_at_ms\":1}}",
                    "0".repeat(64)
                ),
            ],
        )
        .unwrap();
        drop(raw);
        let refused = refuse_legacy_with_redactions(&path).unwrap_err();
        assert!(refused.starts_with("MP_PRIVACY_REQUIRES_VAULT:"));
        assert!(!refused.contains(&source));
    }
}

#[cfg(test)]
mod archive_index_writer_regression_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    #[test]
    fn queued_refresh_cannot_write_after_owner_locks() {
        let folder = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(folder.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-index-gate-secret").unwrap();
        let lease = security.require_unlocked().unwrap();
        let gate = Arc::new(Mutex::new(()));
        let hold = gate.lock().unwrap();
        let ran = Arc::new(AtomicBool::new(false));
        let worker_gate = gate.clone();
        let worker_security = security.clone();
        let worker_ran = ran.clone();
        let pending = std::thread::spawn(move || {
            serialized_archive_index_writer(&worker_gate, &worker_security, lease, || {
                worker_ran.store(true, Ordering::SeqCst);
                Ok(())
            })
        });
        security.lock();
        drop(hold);
        assert!(matches!(pending.join().unwrap(), Err(IndexError::Revoked)));
        assert!(!ran.load(Ordering::SeqCst));
    }

    #[test]
    fn current_writer_runs_with_valid_epoch() {
        let folder = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(folder.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-index-gate-secret").unwrap();
        let lease = security.require_unlocked().unwrap();
        let gate = Mutex::new(());
        let value = serialized_archive_index_writer(&gate, &security, lease, || Ok(7)).unwrap();
        assert_eq!(value, 7);
    }
}

async fn read_memory_authority<T: Send + 'static>(
    state: &AppState,
    operation: impl FnOnce(StateStore) -> mind_place_state::Result<T> + Send + 'static,
) -> Result<T, String> {
    let lease = begin_unlocked(state)?;
    let state_path = state.state_path.clone();
    let vault = owner_vault(state);
    let output = tauri::async_runtime::spawn_blocking(move || {
        let _privacy = disclosure_fence(&vault)?;
        let authority = open_owner_state(&vault, &state_path)?;
        operation(authority).map_err(IndexError::from)
    })
    .await
    .map_err(|error| error.to_string())?
    .map_err(|error| format!("{}:{}", error.code(), error))?;
    finish_unlocked(state, lease)?;
    Ok(output)
}

#[tauri::command]
async fn list_memory_inspection(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Vec<RankedClaim>, String> {
    read_memory_authority(&state, move |authority| {
        authority.memory_inspection_overview(query.as_deref().unwrap_or(""))
    })
    .await
}

#[tauri::command]
async fn get_memory_inspection(
    state: State<'_, AppState>,
    claim_id: String,
) -> Result<Option<MemoryInspectionDetail>, String> {
    read_memory_authority(&state, move |authority| {
        authority.memory_inspection_detail(&claim_id)
    })
    .await
}

/// MP-UI2-BG-02: the archive chats behind a memory the owner can already see.
/// Desktop owner command, never an MCP tool. Takes a claim, not a source ID, so
/// it cannot be used to probe sources: redacted, forgotten and unknown all
/// answer with an empty list. Bounded; catalogue metadata only, no message text.
/// The legacy plaintext archive has no per-source visibility gate, so it refuses.
#[tauri::command]
async fn resolve_memory_evidence_chats(
    state: State<'_, AppState>,
    claim_id: String,
) -> Result<Vec<MemoryEvidenceChat>, String> {
    if claim_id.len() > 256 {
        return Ok(Vec::new());
    }
    match vaulted_blocking(&state, move |vault| vault.memory_evidence_chats(&claim_id)).await? {
        Some(chats) => Ok(chats),
        None => Err("MP_PRIVACY_REQUIRES_VAULT:This needs the encrypted vault".into()),
    }
}

/// MP-UI2-05: the archive chats behind one Constellation node (same rules as
/// `resolve_memory_evidence_chats`). Desktop owner command, not in MCP.
#[tauri::command]
async fn resolve_curated_node_chats(
    state: State<'_, AppState>,
    node_key: String,
) -> Result<Vec<MemoryEvidenceChat>, String> {
    if node_key.len() > 256 {
        return Ok(Vec::new());
    }
    match vaulted_blocking(&state, move |vault| vault.curated_node_chats(&node_key)).await? {
        Some(chats) => Ok(chats),
        None => Err("MP_PRIVACY_REQUIRES_VAULT:This needs the encrypted vault".into()),
    }
}

#[tauri::command]
async fn refresh_archive_index(state: State<'_, AppState>) -> Result<IndexStats, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let state_path = state.state_path.clone();
    let index_path = state.index_path.clone();
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        SEARCH.update(true, || {
            let _privacy = disclosure_fence(&vault)?;
            serialized_archive_index_writer(&write_gate, &security, lease, || {
                let authority = open_owner_state(&vault, &state_path)?;
                let index = open_owner_index(&vault, &index_path)?;
                let check = || {
                    security
                        .validate_lease(lease)
                        .map_err(|_| IndexError::Revoked)
                };
                match (vault.as_ref(), archive.as_ref()) {
                    (Some(vault), _) => index.sync_vault_with_check(vault, &authority, check),
                    (None, Some(archive)) => index.sync_with_check(archive, &authority, check),
                    _ => Err(IndexError::Revoked),
                }
            })
        })
    })
    .await
}

#[tauri::command]
async fn rebuild_archive_index(state: State<'_, AppState>) -> Result<IndexStats, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let state_path = state.state_path.clone();
    let index_path = state.index_path.clone();
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        SEARCH.update(true, || {
            let _privacy = disclosure_fence(&vault)?;
            serialized_archive_index_writer(&write_gate, &security, lease, || {
                let authority = open_owner_state(&vault, &state_path)?;
                let index = open_owner_index(&vault, &index_path)?;
                let check = || {
                    security
                        .validate_lease(lease)
                        .map_err(|_| IndexError::Revoked)
                };
                match (vault.as_ref(), archive.as_ref()) {
                    (Some(vault), _) => index.rebuild_vault_with_check(vault, &authority, check),
                    (None, Some(archive)) => index.rebuild_with_check(archive, &authority, check),
                    _ => Err(IndexError::Revoked),
                }
            })
        })
    })
    .await
}

/// MP-8E archive-only read surface. Never accepts an arbitrary document/root
/// graph scope. The owner unlock epoch is checked during traversal and before
/// disclosing data, and the graph query itself enforces node/edge budgets.
#[tauri::command]
async fn read_archive_hive(
    state: State<'_, AppState>,
    kind: String,
    key: String,
    max_hops: Option<usize>,
) -> Result<serde_json::Value, String> {
    let seed_kind = match kind.as_str() {
        "conversation" => GraphKind::Conversation,
        "revision" => GraphKind::Revision,
        "import" => GraphKind::Import,
        _ => return Err("MP_HIVE_INVALID_KIND".into()),
    };
    if key.trim().is_empty() || key.len() > 4096 || key.as_bytes().contains(&0) {
        return Err("MP_HIVE_INVALID_KEY".into());
    }
    let hops = max_hops.unwrap_or(2).min(3);
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        let authority = open_owner_state(&vault, &state_path)?;
        let query = GraphNeighborhoodRequest {
            scope: "archive:chatgpt".into(),
            seeds: vec![GraphNodeRef::new(seed_kind, key)],
            direction: GraphDirection::Both,
            max_hops: hops,
            max_nodes: 120,
            max_edges: 240,
        };
        // MP-9C: the projection may predate a redaction until the next sync,
        // so visibility is enforced during seed resolution and traversal.
        let graph = open_owner_index(&vault, &index_path)?.graph_neighbors_visible_with_check(
            &query,
            &mut mind_place_index::AuthorityVisibility(&authority),
            || {
                security
                    .validate_lease(lease)
                    .map_err(|_| IndexError::Revoked)
            },
        )?;
        security
            .validate_lease(lease)
            .map_err(|_| IndexError::Revoked)?;
        let nodes = graph
            .nodes
            .iter()
            .map(|node| {
                serde_json::json!({
                    "id": node.id,
                    "kind": node.kind.as_str(),
                    "canonical_key": node.canonical_key,
                    "label": node.label,
                    "source_ref": node.source_ref,
                    "depth": node.depth,
                })
            })
            .collect::<Vec<_>>();
        let edges = graph
            .edges
            .iter()
            .map(|edge| {
                serde_json::json!({
                    "id": edge.id,
                    "from_node": edge.from_node,
                    "to_node": edge.to_node,
                    "relation": edge.relation.as_str(),
                    "origin": edge.origin.as_str(),
                    "confidence_bps": edge.origin.confidence_bps(),
                    "source_ref": edge.source_ref,
                    "source_revision": edge.source_revision,
                    "locator": edge.locator,
                })
            })
            .collect::<Vec<_>>();
        Ok(serde_json::json!({
            "nodes": nodes,
            "edges": edges,
            "truncated": graph.truncated,
        }))
    })
    .await
}

/// Counts plus what is happening to search now: `ready`, `updating` or
/// `attention` (the last update failed and nothing complete ran since).
#[derive(Serialize)]
struct ArchiveIndexStatus {
    #[serde(flatten)]
    stats: IndexStats,
    update: &'static str,
}

#[tauri::command]
async fn get_archive_index_stats(state: State<'_, AppState>) -> Result<ArchiveIndexStatus, String> {
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    index_task(&state, move |_, _| {
        let _privacy = disclosure_fence(&vault)?;
        // MP-9C: aggregates count visible sources only.
        let authority = open_owner_state(&vault, &state_path)?;
        let stats = open_owner_index(&vault, &index_path)?
            .stats_visible(&mut mind_place_index::AuthorityVisibility(&authority))?;
        Ok(ArchiveIndexStatus {
            stats,
            update: SEARCH.label(),
        })
    })
    .await
}

#[tauri::command]
async fn search_archive_index(
    state: State<'_, AppState>,
    query: String,
    include_history: Option<bool>,
    limit: Option<usize>,
) -> Result<Vec<SearchHit>, String> {
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        read_pruning_stale_projection(
            &vault,
            &state_path,
            &index_path,
            &write_gate,
            &security,
            lease,
            || {
                let authority = open_owner_state(&vault, &state_path)?;
                // MP-9C: hidden sources are excluded before LIMIT/ranking by
                // failing closed on a stale projection, never filtered after.
                open_owner_index(&vault, &index_path)?.search_visible(
                    &query,
                    include_history.unwrap_or(false),
                    limit.unwrap_or(20),
                    &mut mind_place_index::AuthorityVisibility(&authority),
                )
            },
        )
    })
    .await
}

#[tauri::command]
async fn search_retrieval(
    state: State<'_, AppState>,
    request: RetrievalRequest,
) -> Result<RetrievalResponse, String> {
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        read_pruning_stale_projection(
            &vault,
            &state_path,
            &index_path,
            &write_gate,
            &security,
            lease,
            || {
                let authority = open_owner_state(&vault, &state_path)?;
                // Hidden rows never shape shortlist, ranking, scores or counts.
                open_owner_index(&vault, &index_path)?.retrieve_filtered(
                    &request,
                    &mut mind_place_index::AuthorityVisibility(&authority),
                )
            },
        )
    })
    .await
}

#[tauri::command]
async fn fetch_retrieval(
    state: State<'_, AppState>,
    request: FetchRequest,
) -> Result<FetchResponse, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let index_path = state.index_path.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        let index = open_owner_index(&vault, &index_path)?;
        let check = || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        };
        match (vault.as_ref(), archive.as_ref()) {
            (Some(vault), _) => index.fetch_vault_with_check(vault, &request, check),
            (None, Some(archive)) => index.fetch_with_check(archive, &request, check),
            _ => Err(IndexError::Revoked),
        }
    })
    .await
}

#[tauri::command]
async fn build_retrieval_context(
    state: State<'_, AppState>,
    request: ContextRequest,
) -> Result<ContextPack, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        read_pruning_stale_projection(
            &vault,
            &state_path,
            &index_path,
            &write_gate,
            &security,
            lease,
            || {
                let index = open_owner_index(&vault, &index_path)?;
                let check = || {
                    security
                        .validate_lease(lease)
                        .map_err(|_| IndexError::Revoked)
                };
                match (vault.as_ref(), archive.as_ref()) {
                    (Some(vault), _) => {
                        index.build_context_vault_with_check(vault, &request, check)
                    }
                    (None, Some(archive)) => {
                        index.build_context_with_check(archive, &request, check)
                    }
                    _ => Err(IndexError::Revoked),
                }
            },
        )
    })
    .await
}

#[tauri::command]
async fn inspect_retrieval(
    state: State<'_, AppState>,
    request: RetrievalRequest,
) -> Result<SearchInspection, String> {
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        // MP-9C: inspection carries snippets; apply current source authority.
        read_pruning_stale_projection(
            &vault,
            &state_path,
            &index_path,
            &write_gate,
            &security,
            lease,
            || {
                let authority = open_owner_state(&vault, &state_path)?;
                open_owner_index(&vault, &index_path)?.inspect_retrieval_filtered_with_check(
                    &request,
                    || {
                        security
                            .validate_lease(lease)
                            .map_err(|_| IndexError::Revoked)
                    },
                    &mut mind_place_index::AuthorityVisibility(&authority),
                )
            },
        )
    })
    .await
}

#[tauri::command]
async fn inspect_retrieval_context(
    state: State<'_, AppState>,
    request: ContextRequest,
) -> Result<ContextInspection, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let index_path = state.index_path.clone();
    let state_path = state.state_path.clone();
    let write_gate = state.archive_index_write_gate.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        read_pruning_stale_projection(
            &vault,
            &state_path,
            &index_path,
            &write_gate,
            &security,
            lease,
            || {
                let index = open_owner_index(&vault, &index_path)?;
                let check = || {
                    security
                        .validate_lease(lease)
                        .map_err(|_| IndexError::Revoked)
                };
                match (vault.as_ref(), archive.as_ref()) {
                    (Some(vault), _) => {
                        index.inspect_context_vault_with_check(vault, &request, check)
                    }
                    (None, Some(archive)) => {
                        index.inspect_context_with_check(archive, &request, check)
                    }
                    _ => Err(IndexError::Revoked),
                }
            },
        )
    })
    .await
}

#[tauri::command]
async fn inspect_retrieval_fetch(
    state: State<'_, AppState>,
    request: FetchRequest,
) -> Result<FetchInspection, String> {
    let vault = owner_vault(&state);
    let archive = if vault.is_none() {
        Some(legacy_archive(&state)?)
    } else {
        None
    };
    let index_path = state.index_path.clone();
    index_task(&state, move |lease, security| {
        let _privacy = disclosure_fence(&vault)?;
        let index = open_owner_index(&vault, &index_path)?;
        let check = || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        };
        match (vault.as_ref(), archive.as_ref()) {
            (Some(vault), _) => index.inspect_fetch_vault_with_check(vault, &request, check),
            (None, Some(archive)) => index.inspect_fetch_with_check(archive, &request, check),
            _ => Err(IndexError::Revoked),
        }
    })
    .await
}

#[derive(Serialize)]
struct DesktopSecurityStatus {
    #[serde(flatten)]
    status: SecurityStatus,
    vault_mode: &'static str,
}

#[tauri::command]
fn get_security_status(state: State<'_, AppState>) -> DesktopSecurityStatus {
    DesktopSecurityStatus {
        status: state.security.status(),
        vault_mode: if state.store.is_some() {
            "legacy"
        } else {
            "encrypted"
        },
    }
}

#[tauri::command]
async fn initialize_security(
    state: State<'_, AppState>,
    secret: String,
) -> Result<SecurityStatus, String> {
    if state.store.is_none() {
        return Err(
            "MP_VAULT_PROVISION_REQUIRED:new installs cannot initialize plaintext state".into(),
        );
    }
    let security = state.security.clone();
    let state_path = state.state_path.clone();
    let authority_ready = state.authority_ready.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let secret = Zeroizing::new(secret);
        let status = security
            .initialize(secret.as_bytes())
            .map_err(security_error)?;
        if let Err(error) = StateStore::open(&state_path) {
            security.lock();
            return Err(format!("{}:{}", error.code(), error));
        }
        authority_ready.store(true, Ordering::Release);
        Ok(status)
    })
    .await
    .map_err(|error| error.to_string())?
}

/// A queued command submitted before an explicit Lock or a newer unlock
/// cannot later resurrect that older session after the owner revokes it.
fn reject_superseded_unlock(security: &SecurityGate, request_epoch: u64) -> Result<(), String> {
    if security.status().epoch != request_epoch {
        return Err("MP_UNLOCK_SUPERSEDED".to_owned());
    }
    Ok(())
}

fn owner_session_present(
    native_capture: &Arc<Mutex<Option<native_capture_ipc::NativeCaptureIpc>>>,
    vault: &Arc<Mutex<Option<Arc<VaultCaptureStore>>>>,
) -> bool {
    native_capture
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .is_some()
        || vault
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .is_some()
}

/// MP-R1-WP09.5 Part E: a browser capture that committed a new revision is
/// made searchable at once by an incremental encrypted index sync, serialized
/// with every other archive-index writer. The lease is rechecked before every
/// source, so Lock cancels it; a failure leaves the committed raw capture
/// untouched (Rebuild search can always derive the index again) and is never
/// reported with content, keys or paths.
fn post_capture_index_sync(
    writer: Arc<VaultCaptureStore>,
    index_write_gate: Arc<Mutex<()>>,
    security: SecurityGate,
    lease: UnlockLease,
) -> native_capture_ipc::AfterNewRevision {
    Arc::new(move |archive_id| {
        // Only the saved chat, unless an earlier update is still missing.
        let complete = SEARCH.needs_complete_pass();
        let check = || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        };
        // Lock order matches refresh/rebuild_archive_index and
        // sync_index_after_import: disclosure (privacy reader) fence FIRST,
        // archive index write gate SECOND. The reverse order can deadlock
        // (AB-BA) against a queued redaction/forget.
        // A failure is kept in `SEARCH` and in the local log: Settings shows it.
        let _ = SEARCH.update(complete, || {
            let _privacy = writer.disclosure_fence()?;
            serialized_archive_index_writer(&index_write_gate, &security, lease, || {
                let authority = writer.open_state_store()?;
                let index = writer.open_index_store()?;
                if complete {
                    index.sync_vault_with_check(&writer, &authority, check)
                } else {
                    index.sync_vault_chat_with_check(&writer, &authority, archive_id, check)
                }
            })
        });
    })
}

fn publish_owner_capture_with_hook(
    archive_root: PathBuf,
    writer: Arc<VaultCaptureStore>,
    security: &SecurityGate,
    lease: UnlockLease,
    commit_gate: &Arc<Mutex<()>>,
    index_write_gate: &Arc<Mutex<()>>,
    shutdown_requested: &AtomicBool,
    native_capture: &Arc<Mutex<Option<native_capture_ipc::NativeCaptureIpc>>>,
    vault: &Arc<Mutex<Option<Arc<VaultCaptureStore>>>>,
    ready: &AtomicBool,
    before_start: impl FnOnce(),
) -> Result<(), String> {
    // Shutdown sets its monotonic fence under this SAME gate. Until we
    // release the gate, it cannot revoke/teardown between descriptor
    // publication and native receiver installation.
    let publish_guard = commit_gate
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if shutdown_requested.load(Ordering::Acquire) {
        return Err("MP_APP_SHUTTING_DOWN".to_owned());
    }
    if owner_session_present(native_capture, vault) {
        return Err("MP_VAULT_IPC_SESSION_ALREADY_PRESENT".to_owned());
    }

    // This callback is a no-op in production; tests use it to force a
    // deterministic overlap while the real publication gate is held.
    before_start();
    let receiver = native_capture_ipc::NativeCaptureIpc::start_with_index_sync(
        archive_root,
        writer.clone(),
        security.clone(),
        lease,
        commit_gate.clone(),
        post_capture_index_sync(
            writer.clone(),
            index_write_gate.clone(),
            security.clone(),
            lease,
        ),
    )?;
    if let Err(error) = security.validate_lease(lease) {
        // A live receiver's Drop joins a worker which may need commit_gate.
        // NEVER drop that receiver while holding the publication gate.
        drop(publish_guard);
        drop(receiver);
        return Err(security_error(error));
    }
    *native_capture
        .lock()
        .unwrap_or_else(|error| error.into_inner()) = Some(receiver);
    *vault.lock().unwrap_or_else(|error| error.into_inner()) = Some(writer);
    ready.store(true, Ordering::Release);
    Ok(())
}

fn publish_owner_capture(
    archive_root: PathBuf,
    writer: Arc<VaultCaptureStore>,
    security: &SecurityGate,
    lease: UnlockLease,
    commit_gate: &Arc<Mutex<()>>,
    index_write_gate: &Arc<Mutex<()>>,
    shutdown_requested: &AtomicBool,
    native_capture: &Arc<Mutex<Option<native_capture_ipc::NativeCaptureIpc>>>,
    vault: &Arc<Mutex<Option<Arc<VaultCaptureStore>>>>,
    ready: &AtomicBool,
) -> Result<(), String> {
    publish_owner_capture_with_hook(
        archive_root,
        writer,
        security,
        lease,
        commit_gate,
        index_write_gate,
        shutdown_requested,
        native_capture,
        vault,
        ready,
        || {},
    )
}

#[tauri::command]
async fn unlock_security(
    state: State<'_, AppState>,
    secret: String,
) -> Result<SecurityStatus, String> {
    if state.store.is_none() {
        let security = state.security.clone();
        let request_epoch = security.status().epoch;
        let owner_unlock_gate = state.owner_unlock_gate.clone();
        let vault_root = state.vault_root.clone();
        let vault = state.vault.clone();
        let ready = state.authority_ready.clone();
        let native_capture = state.native_capture.clone();
        let archive_root = state.archive_root.clone();
        let active_hosted_id = hosted_tunnel::active_client_id(&state);
        let commit_gate = state.document_authority_gate.clone();
        let index_write_gate = state.archive_index_write_gate.clone();
        let shutdown_requested = state.shutdown_requested.clone();
        return tauri::async_runtime::spawn_blocking(move || {
            let _attempt = owner_unlock_gate
                .lock()
                .unwrap_or_else(|error| error.into_inner());
            reject_superseded_unlock(&security, request_epoch)?;
            if shutdown_requested.load(Ordering::Acquire) {
                return Err("MP_APP_SHUTTING_DOWN".to_owned());
            }
            let secret = Zeroizing::new(secret);
            // MP-SEC-13: a password change cut short by a crash is finished
            // before any password is checked.
            security
                .finish_password_change(&vault_root)
                .map_err(security_error)?;
            let status = security.unlock(secret.as_bytes()).map_err(security_error)?;
            let lease = security.require_unlocked().map_err(security_error)?;
            if shutdown_requested.load(Ordering::Acquire) {
                security.lock_if_lease(lease);
                return Err("MP_APP_SHUTTING_DOWN".to_owned());
            }
            if owner_session_present(&native_capture, &vault) {
                return Err("MP_VAULT_IPC_SESSION_ALREADY_PRESENT".to_owned());
            }
            if !vault_root.exists()
                && matches!(
                    mind_place_security::vault_first_run::FirstRunJournal::can_resume(
                        &vault_root,
                        secret.as_bytes(),
                    ),
                    Ok(true)
                )
            {
                // The owner authenticated; the verifier is not an active vault.
                // Revoke this epoch before starting a fresh offline ceremony.
                security.lock_if_lease(lease);
                return Err("MP_VAULT_INCOMPLETE_FIRST_RUN".to_owned());
            }
            let opened = (|| -> Result<Arc<VaultCaptureStore>, String> {
                // Needs the password and this Windows account; an older vault
                // is re-wrapped here.
                let crypto = security
                    .open_vault(lease, secret.as_bytes(), &vault_root)
                    .map_err(security_error)?;
                let adapter = VaultCaptureStore::open(&vault_root, crypto, &security, lease)
                    .map_err(|error| format!("{}:{}", error.code(), error))?;
                Ok(Arc::new(adapter))
            })();
            let adapter = match opened {
                Ok(value) => value,
                Err(error) => {
                    security.lock_if_lease(lease);
                    return Err(error);
                }
            };
            let data_dir = archive_root.parent().unwrap_or(&archive_root);
            if let Err(error) = hosted_tunnel::revoke_orphaned_credentials_for_vault(
                &adapter,
                &vault_root,
                data_dir,
                active_hosted_id.as_deref(),
            ) {
                security.lock_if_lease(lease);
                return Err(error);
            }
            // Serialize startup, no-clobber publication and installation with
            // the same gate used by owner shutdown and filesystem grants.
            if let Err(error) = publish_owner_capture(
                archive_root,
                adapter,
                &security,
                lease,
                &commit_gate,
                &index_write_gate,
                &shutdown_requested,
                &native_capture,
                &vault,
                &ready,
            ) {
                security.lock_if_lease(lease);
                return Err(error);
            }
            Ok(status)
        })
        .await
        .map_err(|error| error.to_string())?;
    }
    let security = state.security.clone();
    let request_epoch = security.status().epoch;
    let owner_unlock_gate = state.owner_unlock_gate.clone();
    let state_path = state.state_path.clone();
    let active_hosted_id = hosted_tunnel::active_client_id(&state);
    let data_dir = state
        .archive_root
        .parent()
        .unwrap_or(&state.archive_root)
        .to_path_buf();
    let authority_ready = state.authority_ready.clone();
    let shutdown_requested = state.shutdown_requested.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _attempt = owner_unlock_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        reject_superseded_unlock(&security, request_epoch)?;
        if shutdown_requested.load(Ordering::Acquire) {
            return Err("MP_APP_SHUTTING_DOWN".to_owned());
        }
        let secret = Zeroizing::new(secret);
        let status = security.unlock(secret.as_bytes()).map_err(security_error)?;
        let lease = security.require_unlocked().map_err(security_error)?;
        if shutdown_requested.load(Ordering::Acquire) {
            security.lock_if_lease(lease);
            return Err("MP_APP_SHUTTING_DOWN".to_owned());
        }
        let store = match StateStore::open(&state_path) {
            Ok(store) => store,
            Err(error) => {
                if !authority_ready.load(Ordering::Acquire) {
                    security.lock_if_lease(lease);
                }
                return Err(format!("{}:{}", error.code(), error));
            }
        };
        if let Err(error) = hosted_tunnel::revoke_orphaned_credentials_in_store(
            &store,
            &data_dir,
            active_hosted_id.as_deref(),
        ) {
            if !authority_ready.load(Ordering::Acquire) {
                security.lock_if_lease(lease);
            }
            return Err(error);
        }
        authority_ready.store(true, Ordering::Release);
        Ok(status)
    })
    .await
    .map_err(|error| error.to_string())?
}

// Also used by native application shutdown. Dropping the owned receiver
// invokes its identity-checked descriptor cleanup; never unlink a session
// descriptor directly from a window or process exit handler.
fn retire_owner_handles(state: &AppState) {
    // A running import also stops at its next safe point; the revoked lease already fences
    // every further publication (E_AUTHORIZATION).
    import_commands::retire(&state.running_import);
    forget_commands::clear_intents(&state.forget_intents);
    // A first-run setup holds the new vault key in memory.
    state
        .pending_vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    state.document_refresh.deactivate_all();
    state
        .vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    state
        .native_capture
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    // Listener first, then the gateway (same order as local MCP stop, T11).
    let local = state
        .mcp
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    cloud_gateway::stop(state);
    let _ = hosted_tunnel::stop_and_revoke(state);
    drop(local);
}

fn teardown_owner_session(state: &AppState) -> SecurityStatus {
    // Lock must complete after any credential worker already in flight.
    let _attempt = state
        .owner_unlock_gate
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    // Explicit Lock retains its existing serialized lease revocation.
    let status = lock_document_authority(
        &state.document_authority_gate,
        &state.authority_ready,
        &state.security,
    );
    // Never join the IPC worker while holding document_authority_gate.
    retire_owner_handles(state);
    status
}

fn shutdown_owner_session(state: &AppState) {
    // Acquiring the same gate as receiver startup makes the shutdown fence
    // monotonic with respect to publication: after the fence is set, no new
    // native capture descriptor can be published or installed by this process.
    let guard = state
        .document_authority_gate
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    if state.shutdown_requested.swap(true, Ordering::AcqRel) {
        return;
    }
    state.authority_ready.store(false, Ordering::Release);
    state.security.lock();
    drop(guard);
    // The receiver's Drop may join an in-flight capture worker which itself
    // waits on document_authority_gate, so resource retirement is outside it.
    retire_owner_handles(state);
}

#[tauri::command]
fn lock_security(state: State<'_, AppState>) -> SecurityStatus {
    teardown_owner_session(&state)
}

/// Owner-only document root inventory. Never part of the MCP tool catalog.
#[tauri::command]
async fn list_document_roots(state: State<'_, AppState>) -> Result<Vec<DocumentRoot>, String> {
    let lease = begin_unlocked(&state)?;
    let db_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let roots = tauri::async_runtime::spawn_blocking(move || {
        let db = open_owner_state(&vault, &db_path).map_err(|e| format!("{}:{}", e.code(), e))?;
        db.list_document_roots()
            .map_err(|e| format!("{}:{}", e.code(), e))
    })
    .await
    .map_err(|e| e.to_string())??;
    finish_unlocked(&state, lease)?;
    Ok(roots)
}

/// Stages an existing directory as pending. No approval, scan, or document read.
#[tauri::command]
async fn stage_document_root(
    state: State<'_, AppState>,
    path: String,
) -> Result<DocumentRoot, String> {
    let lease = begin_unlocked(&state)?;
    if path.is_empty() || path.len() > 4096 || path.contains('\0') {
        return Err("MP_STATE_INVALID_VALUE:invalid directory path".into());
    }
    let db_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let root = tauri::async_runtime::spawn_blocking(move || {
        let db = open_owner_state(&vault, &db_path).map_err(|e| format!("{}:{}", e.code(), e))?;
        db.register_document_root(Path::new(&path))
            .map_err(|e| format!("{}:{}", e.code(), e))
    })
    .await
    .map_err(|e| e.to_string())??;
    finish_unlocked(&state, lease)?;
    Ok(root)
}

/// Explicit authenticated desktop owner grant. NEVER expose via MCP.
#[tauri::command]
async fn approve_document_root(
    state: State<'_, AppState>,
    root_id: String,
) -> Result<DocumentRoot, String> {
    let lease = begin_unlocked(&state)?;
    let db_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let gate = state.document_authority_gate.clone();
    let security = state.security.clone();
    let authority_ready = state.authority_ready.clone();
    let root = tauri::async_runtime::spawn_blocking(move || {
        with_document_authority(&gate, &authority_ready, &security, lease, || {
            let db =
                open_owner_state(&vault, &db_path).map_err(|e| format!("{}:{}", e.code(), e))?;
            db.approve_document_root(&root_id)
                .map_err(|e| format!("{}:{}", e.code(), e))
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    finish_unlocked(&state, lease)?;
    Ok(root)
}

/// Immediate, terminal owner revocation. Tombstones deny future reads.
#[tauri::command]
async fn revoke_document_root(state: State<'_, AppState>, root_id: String) -> Result<(), String> {
    let lease = begin_unlocked(&state)?;
    let db_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let gate = state.document_authority_gate.clone();
    let security = state.security.clone();
    let authority_ready = state.authority_ready.clone();
    let revoked_root = root_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        with_document_authority(&gate, &authority_ready, &security, lease, || {
            let db =
                open_owner_state(&vault, &db_path).map_err(|e| format!("{}:{}", e.code(), e))?;
            db.revoke_document_root(&root_id)
                .map_err(|e| format!("{}:{}", e.code(), e))
        })
    })
    .await
    .map_err(|e| e.to_string())??;
    state.document_refresh.deactivate(&revoked_root);
    finish_unlocked(&state, lease)
}

/// Owner-triggered scan only. The optional periodic schedule only begins after
/// this explicit action; no boot or MCP task may enroll document roots.
#[derive(Serialize)]
struct DocumentRefreshResponse {
    #[serde(flatten)]
    report: DocumentIndexReport,
    auto_refresh_active: bool,
}

#[tauri::command]
async fn refresh_document_root_index(
    state: State<'_, AppState>,
    root_id: String,
) -> Result<DocumentRefreshResponse, String> {
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let document_index_path = state.index_path.with_file_name("document-index.sqlite3");
    let polling_root = root_id.clone();
    let report = index_task(&state, move |lease, security| {
        let authority = open_owner_state(&vault, &state_path)?;
        let projection = open_owner_document_index(&vault, &document_index_path)?;
        projection.refresh_root(&authority, &root_id, || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        })
    })
    .await?;
    let lease = begin_unlocked(&state)?;
    let auto_refresh_active = state
        .document_refresh
        .activate(&state, &polling_root, lease);
    if let Err(error) = finish_unlocked(&state, lease) {
        state.document_refresh.deactivate(&polling_root);
        return Err(error);
    }
    Ok(DocumentRefreshResponse {
        report,
        auto_refresh_active,
    })
}

/// Owner can pause periodic filesystem reads without withdrawing approval.
#[tauri::command]
fn pause_document_root_refresh(state: State<'_, AppState>, root_id: String) -> Result<(), String> {
    let lease = begin_unlocked(&state)?;
    state.document_refresh.deactivate(&root_id);
    finish_unlocked(&state, lease)
}

/// Owner search only: checks live root grant, immutable head, native source
/// content hash and lock lease before any derived snippet is disclosed.
#[tauri::command]
async fn search_document_index(
    state: State<'_, AppState>,
    query: String,
    limit: Option<usize>,
) -> Result<Vec<DocumentHit>, String> {
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let document_index_path = state.index_path.with_file_name("document-index.sqlite3");
    index_task(&state, move |lease, security| {
        let authority = open_owner_state(&vault, &state_path)?;
        let projection = open_owner_document_index(&vault, &document_index_path)?;
        projection.search(&authority, &query, limit.unwrap_or(20), || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        })
    })
    .await
}

/// Owner-only bounded extracted preview. Never fetch by native filesystem path.
#[tauri::command]
async fn preview_document_source(
    state: State<'_, AppState>,
    uri: String,
    version_id: String,
) -> Result<DocumentPreview, String> {
    let state_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let document_index_path = state.index_path.with_file_name("document-index.sqlite3");
    index_task(&state, move |lease, security| {
        let authority = open_owner_state(&vault, &state_path)?;
        let projection = open_owner_document_index(&vault, &document_index_path)?;
        projection.preview(&authority, &uri, &version_id, || {
            security
                .validate_lease(lease)
                .map_err(|_| IndexError::Revoked)
        })
    })
    .await
}

#[tauri::command]
async fn list_conversations(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Vec<ConversationSummary>, String> {
    let vault_query = query.clone().unwrap_or_default();
    if let Some(result) = vaulted_blocking(&state, move |vault| vault.list(&vault_query)).await? {
        return Ok(result);
    }
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || store.list(query.as_deref().unwrap_or(""))).await
}

#[tauri::command]
async fn read_conversation(
    state: State<'_, AppState>,
    id: String,
    snapshot_id: Option<String>,
) -> Result<Conversation, String> {
    let vault_id = id.clone();
    let vault_snapshot = snapshot_id.clone();
    if let Some(result) = vaulted_blocking(&state, move |vault| {
        vault.read(&vault_id, vault_snapshot.as_deref())
    })
    .await?
    {
        return Ok(result);
    }
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || store.read(&id, snapshot_id.as_deref())).await
}

#[tauri::command]
async fn list_snapshots(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<SnapshotSummary>, String> {
    let vault_id = id.clone();
    if let Some(result) = vaulted_blocking(&state, move |vault| vault.snapshots(&vault_id)).await? {
        return Ok(result);
    }
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || store.snapshots(&id)).await
}

#[tauri::command]
async fn export_markdown(
    state: State<'_, AppState>,
    id: String,
    snapshot_id: Option<String>,
) -> Result<ExportResult, String> {
    let vault_id = id.clone();
    let vault_snapshot = snapshot_id.clone();
    if let Some(result) = vaulted_blocking(&state, move |vault| {
        vault.export_markdown(&vault_id, vault_snapshot.as_deref())
    })
    .await?
    {
        // The encrypted route only returns plaintext to this authorized
        // owner-session response; it never writes unencrypted export files.
        return Ok(result);
    }
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || {
        store.export_snapshot(&id, snapshot_id.as_deref())
    })
    .await
}

#[tauri::command]
async fn get_asset(
    state: State<'_, AppState>,
    id: String,
    asset_path: String,
) -> Result<AssetResult, String> {
    let archive_id = id.clone();
    let name = asset_path.clone();
    if let Some(asset) =
        vaulted_blocking(&state, move |vault| vault.asset(&archive_id, &name)).await?
    {
        return Ok(asset);
    }
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || store.asset(&id, &asset_path)).await
}

#[tauri::command]
async fn import_legacy(state: State<'_, AppState>) -> Result<ImportReceipt, String> {
    let store = legacy_archive(&state)?;
    let source = state.legacy_path.clone();
    gated_blocking(&state, move || store.import_legacy(&source)).await
}

/// Explicit owner action. Takes text bytes from the selected file, never a filesystem path.
/// No browser extension or remote MCP client can invoke this Tauri command.
#[tauri::command]
async fn import_generic_text(
    state: State<'_, AppState>,
    format: String,
    raw: String,
) -> Result<GenericImportReceipt, String> {
    let store = legacy_archive(&state)?;
    gated_blocking(&state, move || {
        store.import_generic(&format, raw.as_bytes())
    })
    .await
}

fn native_manifest_path(state: &AppState, browser: &str) -> PathBuf {
    // Preserve existing registration paths for legacy installs. On new encrypted
    // installs keep browser registration metadata outside the legacy archive root:
    // creating archive-v1 here could incorrectly mark a first-run as legacy.
    let parent = state
        .store
        .as_ref()
        .map(ArchiveStore::root)
        .unwrap_or_else(|| state.archive_root.parent().unwrap_or(&state.archive_root));
    parent.join("native-host").join(format!("{browser}.json"))
}

fn setup_info(state: &AppState) -> SetupInfo {
    let mut registered_browsers = Vec::new();
    let mut other_installs = Vec::new();
    #[cfg(windows)]
    for browser in ["chrome", "edge", "brave"] {
        use browser_registration::Registration;
        let target = native_manifest_path(state, browser);
        match browser_registration::registration(&target, &state.host_path, browser) {
            Registration::Ours => registered_browsers.push(browser.to_owned()),
            Registration::OtherInstall(token) => other_installs.push(OtherInstallInfo {
                browser: browser.to_owned(),
                token,
            }),
            Registration::None => {}
        }
    }
    SetupInfo {
        archive_path: state.archive_root.display().to_string(),
        extension_path: state.extension_path.display().to_string(),
        host_path: state.host_path.display().to_string(),
        extension_id: mind_place_archive::extension_id(),
        native_host_name: NATIVE_HOST_NAME.into(),
        registered_browsers,
        other_installs,
        platform: std::env::consts::OS.into(),
        legacy_available: state.legacy_path.is_dir(),
    }
}

#[tauri::command]
fn get_setup(state: State<'_, AppState>) -> Result<SetupInfo, String> {
    let lease = begin_unlocked(&state)?;
    let info = setup_info(&state);
    finish_unlocked(&state, lease)?;
    Ok(info)
}

#[tauri::command]
fn register_extension(state: State<'_, AppState>, browser: String) -> Result<SetupInfo, String> {
    change_registration(&state, &browser, None)
}

/// The owner confirmed that this browser should leave the other Mind Place it is
/// connected to. `token` comes from `other_installs`; a different state is refused.
#[tauri::command]
fn replace_extension_registration(
    state: State<'_, AppState>,
    browser: String,
    token: String,
) -> Result<SetupInfo, String> {
    change_registration(&state, &browser, Some(&token))
}

fn change_registration(
    state: &AppState,
    browser: &str,
    replace: Option<&str>,
) -> Result<SetupInfo, String> {
    if !matches!(browser, "chrome" | "edge" | "brave") {
        return Err("MP_BROWSER_UNSUPPORTED:Choose Chrome, Edge or Brave".into());
    }
    #[cfg(windows)]
    {
        // Lock cannot interleave a registration write between authorization
        // and its completion. The registry writer additionally serializes
        // concurrent Chrome/Brave requests within the process.
        let _owner_gate = state
            .owner_unlock_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let lease = begin_unlocked(state)?;
        if state.shutdown_requested.load(Ordering::Acquire) {
            return Err("MP_SHUTDOWN:registration unavailable during shutdown".into());
        }
        let target = native_manifest_path(state, browser);
        match replace {
            Some(token) => {
                browser_registration::replace(&target, &state.host_path, browser, token)?
            }
            None => browser_registration::register(&target, &state.host_path, browser)?,
        }
        let info = setup_info(state);
        finish_unlocked(state, lease)?;
        Ok(info)
    }
    #[cfg(not(windows))]
    {
        let _ = replace;
        let _lease = begin_unlocked(state)?;
        Err("Browser native-host registration is currently implemented for Windows Chrome, Edge and Brave".into())
    }
}

#[cfg(all(test, windows))]
mod browser_registration_tests {
    use super::browser_registration::registry_path;

    #[test]
    fn native_host_registry_paths_are_browser_specific_and_unknown_browsers_rejected() {
        assert_eq!(
            registry_path("brave").as_deref(),
            Some("Software\\Google\\Chrome\\NativeMessagingHosts\\com.mindplace.capture")
        );
        assert_eq!(
            registry_path("chrome").as_deref(),
            Some("Software\\Google\\Chrome\\NativeMessagingHosts\\com.mindplace.capture")
        );
        assert_eq!(
            registry_path("edge").as_deref(),
            Some("Software\\Microsoft\\Edge\\NativeMessagingHosts\\com.mindplace.capture")
        );
        assert_eq!(registry_path("opera"), None);
        assert_eq!(registry_path("brave\\NativeMessagingHosts"), None);
    }
}

fn configure_plugins<R: tauri::Runtime>(builder: tauri::Builder<R>) -> tauri::Builder<R> {
    // G6: registered for Rust-side FileDialogBuilder only; webview capabilities
    // remain strictly ["core:default"] so plugin:dialog|* IPC is refused.
    builder.plugin(tauri_plugin_dialog::init())
}

/// The vault is the data directory's sibling, and its lock files live one level
/// above that. A data directory directly under a drive root would let the vault be
/// created and then fail every later read and write.
fn require_nested_data_dir(root: &std::path::Path) -> Result<(), String> {
    let vault_root = root.parent().unwrap_or(root).join("encrypted-vault-v1");
    if vault_root
        .parent()
        .and_then(std::path::Path::parent)
        .is_none()
    {
        return Err("MIND_PLACE_DATA_DIR must be at least two directories deep, for example D:\\mp-test\\profile\\archive-v1".into());
    }
    Ok(())
}

/// Everything the app needs from the data folder before it opens a window.
struct Profile {
    root: PathBuf,
    vault_root: PathBuf,
    legacy_path: PathBuf,
    state_path: PathBuf,
    index_path: PathBuf,
    store: Option<ArchiveStore>,
    security: SecurityGate,
}

fn open_profile(root: PathBuf) -> Result<Profile, startup::StartFailure> {
    let data_dir = root.parent().unwrap_or(&root).to_owned();
    let fail = |code| startup::StartFailure::new(code, Some(&data_dir));
    let mut state_path = data_dir.join("state.sqlite3");
    let mut index_path = data_dir.join("index.sqlite3");
    let security =
        SecurityGate::open(data_dir.join("security-v1.json")).map_err(|e| fail(e.code()))?;
    let vault_root = data_dir.join("encrypted-vault-v1");
    // New installations must not create legacy plaintext archive
    // directories before an independently verified encrypted vault is
    // provisioned. Existing users remain in their legacy profile
    // pending an explicitly consented migration.
    let legacy_exists = root.exists() || state_path.exists() || index_path.exists();
    let vault_exists = data_dir.join("vault-v1.json").exists()
        || mind_place_security::vault_first_run::FirstRunJournal::has_vault_evidence(&vault_root)
            .map_err(|e| fail(e.code()))?;
    let store = if legacy_exists && !vault_exists {
        Some(ArchiveStore::open(&root).map_err(|_| fail("MP_START_ARCHIVE"))?)
    } else {
        None
    };
    if store.is_none() {
        state_path = vault_root.join("state.sqlite3");
        index_path = vault_root.join("index.sqlite3");
    }
    Ok(Profile {
        legacy_path: data_dir.join("sessions"),
        root,
        vault_root,
        state_path,
        index_path,
        store,
        security,
    })
}

/// Unminimize, show and focus the one window there is.
fn bring_to_front(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn open_window(app: &mut tauri::App, profile: Profile) -> Result<(), Box<dyn std::error::Error>> {
    let Profile {
        root,
        vault_root,
        legacy_path,
        state_path,
        index_path,
        store,
        security,
    } = profile;
    let host_path = std::env::current_exe()?
        .parent()
        .unwrap()
        .join(if cfg!(windows) {
            "mind-place-capture-host.exe"
        } else {
            "mind-place-capture-host"
        });
    let extension_path = if cfg!(debug_assertions) {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../extension")
    } else {
        app.path().resource_dir()?.join("extension")
    };
    let window_events = app.handle().clone();
    native_capture_ipc::on_archive_updated(move |notice| {
        // A missed event only means the list is reloaded by hand.
        let _ = window_events.emit(native_capture_ipc::ARCHIVE_UPDATED_EVENT, notice);
    });
    app.manage(AppState {
        store,
        archive_root: root,
        vault_root,
        pending_vault: Arc::new(Mutex::new(None)),
        vault: Arc::new(Mutex::new(None)),
        native_capture: Arc::new(Mutex::new(None)),
        security,
        owner_unlock_gate: Arc::new(Mutex::new(())),
        shutdown_requested: Arc::new(AtomicBool::new(false)),
        state_path,
        index_path,
        archive_index_write_gate: Arc::new(Mutex::new(())),
        authority_ready: Arc::new(AtomicBool::new(false)),
        document_authority_gate: Arc::new(Mutex::new(())),
        document_refresh: Arc::new(DocumentRefreshRegistry::default()),
        mcp: Arc::new(Mutex::new(None)),
        hosted: Arc::new(Mutex::new(None)),
        gateway: Arc::new(Mutex::new(None)),
        gateway_oauth: Arc::new(Mutex::new(None)),
        gateway_sessions: Arc::new(std::sync::atomic::AtomicU64::new(0)),
        running_import: Arc::new(Mutex::new(None)),
        picking_dialog: import_commands::PickingDialog::default(),
        forget_intents: forget_commands::ForgetIntents::default(),
        extension_path,
        host_path,
        legacy_path,
    });
    tauri::WebviewWindowBuilder::from_config(app, &app.config().app.windows[0])?
        // Mind Place has no form that a browser should remember.
        .general_autofill_enabled(false)
        // A saved chat may hold any link. No window opens inside the app.
        .on_new_window(|url, _features| {
            startup::open_outside(&url);
            tauri::webview::NewWindowResponse::Deny
        })
        .on_navigation(|url| {
            (url.scheme() == "tauri" && url.host_str() == Some("localhost"))
                || matches!(
                    url.origin().ascii_serialization().as_str(),
                    "http://tauri.localhost" | "https://tauri.localhost"
                )
                || (cfg!(debug_assertions)
                    && url.origin().ascii_serialization() == "http://127.0.0.1:1420")
        })
        .build()?;
    auto_lock::start(app.handle());
    Ok(())
}

fn main() {
    if let Some(code) = hosted_tunnel::maybe_run_supervisor_from_args() {
        std::process::exit(code);
    }
    let root = mind_place_archive::data_root()
        .unwrap_or_else(|_| startup::StartFailure::new("MP_START_DATA_FOLDER", None).exit());
    if require_nested_data_dir(&root).is_err() {
        startup::StartFailure::new("MP_START_DATA_FOLDER", Some(&root)).exit();
    }
    let data_dir = root.parent().unwrap_or(&root).to_owned();
    app_log::set_folder(&data_dir);
    // Before anything else touches the data folder: a second start must not
    // sweep the helpers of the app that is already open.
    let mut instance = match startup::claim(&data_dir, 10_000) {
        Some(startup::Claim::AlreadyOpen) => return,
        Some(startup::Claim::First(instance)) => Some(instance),
        None => None,
    };
    hosted_tunnel::sweep_orphaned_helpers_at_startup(&data_dir);
    let profile = open_profile(root).unwrap_or_else(|failure| failure.exit());
    let window_failure =
        move || -> ! { startup::StartFailure::new("MP_START_WINDOW", Some(&data_dir)).exit() };
    let setup_failure = window_failure.clone();
    let built = configure_plugins(tauri::Builder::default())
        .setup(move |app| {
            if open_window(app, profile).is_err() {
                setup_failure();
            }
            if let Some(instance) = instance.as_mut() {
                let handle = app.handle().clone();
                instance.on_started_again(move || bring_to_front(&handle));
            }
            // Its lock must outlive the window, so it stays until the process ends.
            std::mem::forget(instance);
            Ok(())
        })
        // CloseRequested is handled while AppState and its native receiver are
        // still alive. A plain window close must revoke the unlock epoch and
        // retire the exact owned capture descriptor just like explicit Lock.
        .on_window_event(|window, event| {
            if matches!(event, tauri::WindowEvent::CloseRequested { .. }) {
                shutdown_owner_session(&window.state::<AppState>());
            }
        })
        .invoke_handler(tauri::generate_handler![
            get_security_status,
            mcp_commands::get_local_mcp_status,
            mcp_commands::start_local_mcp,
            mcp_commands::stop_local_mcp,
            mcp_commands::issue_local_mcp_reader,
            mcp_commands::revoke_local_mcp_client,
            mcp_commands::grant_local_mcp_client_sources,
            mcp_commands::revoke_local_mcp_client_sources,
            mcp_commands::revoke_all_local_mcp_client_sources,
            mcp_commands::list_local_mcp_client_sources,
            mcp_commands::list_local_mcp_grantable_chats,
            mcp_commands::get_web_sharing,
            mcp_commands::list_web_sharing_chats,
            mcp_commands::confirm_web_sharing,
            mcp_commands::set_private_chats,
            mcp_commands::get_chat_private,
            mcp_commands::set_chat_private,
            mcp_commands::list_local_mcp_clients,
            hosted_tunnel::get_hosted_tunnel_status,
            hosted_tunnel::start_hosted_tunnel,
            hosted_tunnel::stop_hosted_tunnel,
            cloud_gateway::get_cloud_gateway_status,
            sign_in_notice::set_sign_in_notice_text,
            cloud_gateway::check_cloud_gateway_setup,
            cloud_gateway::start_cloud_gateway,
            cloud_gateway::stop_cloud_gateway,
            cloud_gateway::register_cloud_client,
            cloud_gateway::list_cloud_clients,
            cloud_gateway::revoke_cloud_client,
            cloud_gateway::reset_cloud_client_pause,
            cloud_gateway::list_cloud_sign_ins,
            cloud_gateway::approve_cloud_sign_in,
            cloud_gateway::deny_cloud_sign_in,
            initialize_security,
            vault_commands::begin_vault_setup,
            vault_commands::resume_vault_setup,
            vault_commands::reset_password_with_recovery,
            vault_commands::change_password,
            auto_lock::note_user_activity,
            auto_lock::get_auto_lock_settings,
            auto_lock::set_lock_with_windows,
            vault_commands::create_vault_online_backup,
            state_migration_commands::get_vault_state_migration_status,
            state_migration_commands::migrate_vault_state_with_backup,
            vault_commands::confirm_vault_setup,
            vault_commands::cancel_vault_setup,
            unlock_security,
            lock_security,
            list_document_roots,
            stage_document_root,
            document_picker::pick_document_source,
            document_picker::pick_backup_folder,
            approve_document_root,
            revoke_document_root,
            refresh_document_root_index,
            pause_document_root_refresh,
            search_document_index,
            preview_document_source,
            list_conversations,
            read_conversation,
            list_memory_inspection,
            get_memory_inspection,
            resolve_memory_evidence_chats,
            resolve_curated_node_chats,
            list_snapshots,
            export_markdown,
            get_asset,
            get_setup,
            register_extension,
            replace_extension_registration,
            import_legacy,
            import_generic_text,
            forget_commands::preview_source_forget,
            forget_commands::confirm_source_forget,
            forget_commands::get_source_forget_progress,
            constellation_commands::read_constellation,
            constellation_commands::read_constellation_node,
            constellation_commands::list_curated_memories,
            constellation_commands::list_staged_generations,
            constellation_commands::review_staged_generation,
            constellation_commands::resolve_staged_package_chats,
            constellation_commands::publish_staged_generation,
            constellation_commands::reject_staged_generation,
            constellation_commands::remove_package_member,
            import_commands::pick_import_source,
            import_commands::inspect_import_source,
            import_commands::start_import,
            import_commands::start_import_batch,
            import_commands::cancel_import,
            refresh_archive_index,
            rebuild_archive_index,
            get_archive_index_stats,
            storage_use::get_storage_use,
            storage_use::clear_app_cache,
            read_archive_hive,
            search_archive_index,
            search_retrieval,
            fetch_retrieval,
            build_retrieval_context,
            inspect_retrieval,
            inspect_retrieval_context,
            inspect_retrieval_fetch
        ])
        .build(tauri::generate_context!());
    built
        .unwrap_or_else(|_| window_failure())
        .run(|app, event| {
            // Also cover application-level exits that do not originate from a
            // webview window close. This is idempotent after CloseRequested.
            if matches!(event, tauri::RunEvent::Exit) {
                shutdown_owner_session(&app.state::<AppState>());
            }
        });
}

#[cfg(test)]
mod document_authority_regression_tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    fn setup() -> (
        tempfile::TempDir,
        SecurityGate,
        Arc<Mutex<()>>,
        Arc<AtomicBool>,
        PathBuf,
        String,
    ) {
        let home = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(home.path().join("security.json")).unwrap();
        security.initialize(b"concurrency-test-secret").unwrap();
        let db_path = home.path().join("state.sqlite3");
        let db = StateStore::open(&db_path).unwrap();
        let folder = home.path().join("docs");
        std::fs::create_dir(&folder).unwrap();
        let id = db.register_document_root(&folder).unwrap().id;
        (
            home,
            security,
            Arc::new(Mutex::new(())),
            Arc::new(AtomicBool::new(true)),
            db_path,
            id,
        )
    }

    #[test]
    fn approval_in_progress_commits_before_lock_can_complete() {
        let (_home, security, gate, ready, db_path, root_id) = setup();
        let lease = security.require_unlocked().unwrap();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker_gate = gate.clone();
        let worker_ready = ready.clone();
        let worker_security = security.clone();
        let approval = std::thread::spawn(move || {
            with_document_authority(&worker_gate, &worker_ready, &worker_security, lease, || {
                entered_tx.send(()).unwrap(); // holding the production gate
                release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                let db = StateStore::open(db_path).unwrap();
                db.approve_document_root(&root_id)
                    .map_err(|e| e.to_string())
            })
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let lock_gate = gate.clone();
        let lock_ready = ready.clone();
        let lock_security = security.clone();
        let (starting_tx, starting_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let locking = std::thread::spawn(move || {
            starting_tx.send(()).unwrap();
            let status = lock_document_authority(&lock_gate, &lock_ready, &lock_security);
            done_tx.send(status).unwrap();
        });
        starting_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        // A Lock must not return while the approval holds the same gate.
        assert!(done_rx.recv_timeout(Duration::from_millis(100)).is_err());
        release_tx.send(()).unwrap();
        assert!(approval.join().unwrap().is_ok());
        assert!(
            done_rx
                .recv_timeout(Duration::from_secs(10))
                .unwrap()
                .locked
        );
        locking.join().unwrap();
        assert!(security.status().locked);
    }

    #[test]
    fn approval_queued_before_lock_is_denied_after_epoch_revocation() {
        let (_home, security, gate, ready, db_path, root_id) = setup();
        let lease = security.require_unlocked().unwrap();
        // Hold the exact gate Lock uses, then queue an approval with a live lease.
        let lock_guard = gate.lock().unwrap();
        let worker_gate = gate.clone();
        let worker_ready = ready.clone();
        let worker_security = security.clone();
        let db_path_for_worker = db_path.clone();
        let id_for_worker = root_id.clone();
        let (queued_tx, queued_rx) = mpsc::channel();
        let approval = std::thread::spawn(move || {
            queued_tx.send(()).unwrap();
            with_document_authority(&worker_gate, &worker_ready, &worker_security, lease, || {
                let db = StateStore::open(db_path_for_worker).unwrap();
                db.approve_document_root(&id_for_worker)
                    .map_err(|e| e.to_string())
            })
        });
        queued_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        // Revoke the epoch while owning the Lock gate, before releasing it.
        ready.store(false, Ordering::Release);
        assert!(security.lock().locked);
        drop(lock_guard);
        assert!(approval.join().unwrap().is_err());
        let db = StateStore::open(db_path).unwrap();
        assert_eq!(
            db.document_root(&root_id).unwrap().unwrap().approval_state,
            "pending",
            "queued approval must never persist after Lock"
        );
    }
}

#[cfg(test)]
pub(crate) mod shutdown_race_regression_tests {
    use super::*;
    use mind_place_capture_host::ipc::SessionDescriptor;
    use mind_place_security::vault::{CryptoVault, RecoverySecret, VaultManifest};
    use std::{sync::mpsc, thread, time::Duration};

    const PASSWORD: &[u8] = b"synthetic-shutdown-concurrent-unlock";

    pub(crate) struct Fixture {
        pub(crate) state: AppState,
        writer: Arc<VaultCaptureStore>,
        lease: UnlockLease,
        manifest: VaultManifest,
        recovery: RecoverySecret,
        _home: tempfile::TempDir,
    }

    impl Fixture {
        pub(crate) fn new() -> Self {
            let home = tempfile::tempdir().unwrap();
            let archive_root = home.path().join("archive-v1");
            let vault_root = home.path().join("encrypted-vault-v1");
            let security = SecurityGate::open(home.path().join("security-v1.json")).unwrap();
            security.initialize(PASSWORD).unwrap();
            let lease = security.require_unlocked().unwrap();
            let (crypto, recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
            manifest.persist_new(&vault_root).unwrap();
            let writer =
                Arc::new(VaultCaptureStore::open(&vault_root, crypto, &security, lease).unwrap());
            let state = AppState {
                store: None,
                archive_root,
                vault_root: vault_root.clone(),
                pending_vault: Arc::new(Mutex::new(None)),
                vault: Arc::new(Mutex::new(None)),
                native_capture: Arc::new(Mutex::new(None)),
                security,
                owner_unlock_gate: Arc::new(Mutex::new(())),
                shutdown_requested: Arc::new(AtomicBool::new(false)),
                state_path: vault_root.join("state.sqlite3"),
                index_path: vault_root.join("index.sqlite3"),
                archive_index_write_gate: Arc::new(Mutex::new(())),
                authority_ready: Arc::new(AtomicBool::new(false)),
                document_authority_gate: Arc::new(Mutex::new(())),
                document_refresh: Arc::new(DocumentRefreshRegistry::default()),
                mcp: Arc::new(Mutex::new(None)),
                hosted: Arc::new(Mutex::new(None)),
                gateway: Arc::new(Mutex::new(None)),
                gateway_oauth: Arc::new(Mutex::new(None)),
                gateway_sessions: Arc::new(std::sync::atomic::AtomicU64::new(0)),
                running_import: Arc::new(Mutex::new(None)),
                picking_dialog: import_commands::PickingDialog::default(),
                forget_intents: forget_commands::ForgetIntents::default(),
                extension_path: PathBuf::new(),
                host_path: PathBuf::new(),
                legacy_path: home.path().join("sessions"),
            };
            Self {
                state,
                writer,
                lease,
                manifest,
                recovery,
                _home: home,
            }
        }

        pub(crate) fn publish(&self) -> Result<(), String> {
            publish_owner_capture(
                self.state.archive_root.clone(),
                self.writer.clone(),
                &self.state.security,
                self.lease,
                &self.state.document_authority_gate,
                &self.state.archive_index_write_gate,
                &self.state.shutdown_requested,
                &self.state.native_capture,
                &self.state.vault,
                &self.state.authority_ready,
            )
        }

        pub(crate) fn descriptor_path(&self) -> PathBuf {
            self._home.path().join("capture-ipc-v1.json")
        }

        fn assert_closed(&self) {
            assert!(self.state.shutdown_requested.load(Ordering::Acquire));
            assert!(self.state.security.status().locked);
            assert!(!self.state.authority_ready.load(Ordering::Acquire));
            assert!(self.state.native_capture.lock().unwrap().is_none());
            assert!(self.state.vault.lock().unwrap().is_none());
            assert!(!self.descriptor_path().exists());
            assert!(VaultManifest::read(&self.state.vault_root).is_ok());
        }

        fn restart_and_unlock(&self) {
            // Independent synthetic re-open of the same preserved vault.
            let security = SecurityGate::open(self._home.path().join("security-v1.json")).unwrap();
            security.unlock(PASSWORD).unwrap();
            let lease = security.require_unlocked().unwrap();
            let manifest = VaultManifest::read(&self.state.vault_root).unwrap();
            assert_eq!(
                serde_json::to_value(&manifest).unwrap(),
                serde_json::to_value(&self.manifest).unwrap(),
            );
            let vault =
                CryptoVault::restore_with_recovery(&security, lease, &manifest, &self.recovery)
                    .unwrap();
            let writer = Arc::new(
                VaultCaptureStore::open(&self.state.vault_root, vault, &security, lease).unwrap(),
            );
            let receiver = native_capture_ipc::NativeCaptureIpc::start(
                self.state.archive_root.clone(),
                writer,
                security.clone(),
                lease,
                Arc::new(Mutex::new(())),
            )
            .unwrap();
            let first = SessionDescriptor::read(&self.state.archive_root).unwrap();
            assert_ne!(first.port, 0);
            drop(receiver);
            assert!(!self.descriptor_path().exists());
            security.lock();
            assert!(security.unlock(b"synthetic-incorrect-password").is_err());
        }
    }

    #[test]
    fn shutdown_before_ipc_publication_denies_password_unlock() {
        let fixture = Fixture::new();
        shutdown_owner_session(&fixture.state);
        assert_eq!(fixture.publish().unwrap_err(), "MP_APP_SHUTTING_DOWN");
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn ordinary_close_during_password_unlock_drains_publication() {
        let fixture = Fixture::new();
        let publisher_state = fixture.state.clone();
        let writer = fixture.writer.clone();
        let lease = fixture.lease;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let publisher = thread::spawn(move || {
            publish_owner_capture_with_hook(
                publisher_state.archive_root.clone(),
                writer,
                &publisher_state.security,
                lease,
                &publisher_state.document_authority_gate,
                &publisher_state.archive_index_write_gate,
                &publisher_state.shutdown_requested,
                &publisher_state.native_capture,
                &publisher_state.vault,
                &publisher_state.authority_ready,
                || {
                    entered_tx.send(()).unwrap(); // production gate held
                    release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                },
            )
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let closer_state = fixture.state.clone();
        let (close_started_tx, close_started_rx) = mpsc::channel();
        let closer = thread::spawn(move || {
            close_started_tx.send(()).unwrap();
            shutdown_owner_session(&closer_state);
        });
        close_started_rx
            .recv_timeout(Duration::from_secs(10))
            .unwrap();
        release_tx.send(()).unwrap();
        assert!(publisher.join().unwrap().is_ok());
        closer.join().unwrap();
        fixture.assert_closed();
        // Repeated CloseRequested / RunEvent::Exit must not reactivate capture.
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn app_exit_during_recovery_publication_drains_receiver() {
        let fixture = Fixture::new();
        let writer = {
            let vault = CryptoVault::restore_with_recovery(
                &fixture.state.security,
                fixture.lease,
                &fixture.manifest,
                &fixture.recovery,
            )
            .unwrap();
            Arc::new(
                VaultCaptureStore::open(
                    &fixture.state.vault_root,
                    vault,
                    &fixture.state.security,
                    fixture.lease,
                )
                .unwrap(),
            )
        };
        let state = fixture.state.clone();
        let lease = fixture.lease;
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let recovering = thread::spawn(move || {
            publish_owner_capture_with_hook(
                state.archive_root.clone(),
                writer,
                &state.security,
                lease,
                &state.document_authority_gate,
                &state.archive_index_write_gate,
                &state.shutdown_requested,
                &state.native_capture,
                &state.vault,
                &state.authority_ready,
                || {
                    entered_tx.send(()).unwrap();
                    release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                },
            )
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let closer_state = fixture.state.clone();
        let exit = thread::spawn(move || shutdown_owner_session(&closer_state));
        release_tx.send(()).unwrap();
        assert!(recovering.join().unwrap().is_ok());
        exit.join().unwrap();
        fixture.assert_closed();
        assert_eq!(fixture.publish().unwrap_err(), "MP_APP_SHUTTING_DOWN");
    }

    #[test]
    fn shutdown_after_publication_and_explicit_lock_then_exit() {
        let fixture = Fixture::new();
        fixture.publish().unwrap();
        let original = SessionDescriptor::read(&fixture.state.archive_root).unwrap();
        assert!(fixture.descriptor_path().exists());
        // Overlapping owner app cannot clobber the existing capability.
        let bytes = std::fs::read(fixture.descriptor_path()).unwrap();
        assert!(native_capture_ipc::NativeCaptureIpc::start(
            fixture.state.archive_root.clone(),
            fixture.writer.clone(),
            fixture.state.security.clone(),
            fixture.lease,
            Arc::new(Mutex::new(())),
        )
        .is_err());
        assert_eq!(std::fs::read(fixture.descriptor_path()).unwrap(), bytes);
        assert_ne!(original.port, 0);
        assert!(teardown_owner_session(&fixture.state).locked);
        shutdown_owner_session(&fixture.state);
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn concurrent_reauthentication_preserves_active_native_receiver() {
        let fixture = Fixture::new();
        fixture.publish().unwrap();
        let descriptor = std::fs::read(fixture.descriptor_path()).unwrap();
        let owner_epoch = fixture.lease.epoch();
        let first_state = fixture.state.clone();
        let second_state = fixture.state.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let first = thread::spawn(move || {
            let _attempt = first_state.owner_unlock_gate.lock().unwrap();
            assert_eq!(
                first_state.security.unlock(PASSWORD).unwrap().epoch,
                owner_epoch
            );
            assert!(owner_session_present(
                &first_state.native_capture,
                &first_state.vault
            ));
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let second = thread::spawn(move || {
            let _attempt = second_state.owner_unlock_gate.lock().unwrap();
            assert_eq!(
                second_state.security.unlock(PASSWORD).unwrap().epoch,
                owner_epoch
            );
            assert!(owner_session_present(
                &second_state.native_capture,
                &second_state.vault
            ));
        });
        release_tx.send(()).unwrap();
        first.join().unwrap();
        second.join().unwrap();
        assert!(fixture.state.security.validate_lease(fixture.lease).is_ok());
        assert!(fixture.state.authority_ready.load(Ordering::Acquire));
        assert_eq!(
            std::fs::read(fixture.descriptor_path()).unwrap(),
            descriptor
        );
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn stale_worker_and_wrong_password_cannot_revoke_native_owner() {
        let fixture = Fixture::new();
        let stale = fixture.lease;
        fixture.state.security.lock();
        fixture.state.security.unlock(PASSWORD).unwrap();
        let current = fixture.state.security.require_unlocked().unwrap();
        assert_ne!(stale.epoch(), current.epoch());
        let crypto = CryptoVault::restore_with_recovery(
            &fixture.state.security,
            current,
            &fixture.manifest,
            &fixture.recovery,
        )
        .unwrap();
        let writer = Arc::new(
            VaultCaptureStore::open(
                &fixture.state.vault_root,
                crypto,
                &fixture.state.security,
                current,
            )
            .unwrap(),
        );
        publish_owner_capture(
            fixture.state.archive_root.clone(),
            writer,
            &fixture.state.security,
            current,
            &fixture.state.document_authority_gate,
            &fixture.state.archive_index_write_gate,
            &fixture.state.shutdown_requested,
            &fixture.state.native_capture,
            &fixture.state.vault,
            &fixture.state.authority_ready,
        )
        .unwrap();
        let descriptor = std::fs::read(fixture.descriptor_path()).unwrap();
        assert!(!fixture.state.security.lock_if_lease(stale));
        for _ in 0..3 {
            assert!(fixture
                .state
                .security
                .unlock(b"wrong-synthetic-password")
                .is_err());
            assert!(fixture.state.security.validate_lease(current).is_ok());
        }
        assert!(fixture.state.security.status().retry_after_ms > 0);
        assert_eq!(
            std::fs::read(fixture.descriptor_path()).unwrap(),
            descriptor
        );
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn password_and_recovery_reauthentication_share_one_owner_gate() {
        let fixture = Fixture::new();
        fixture.publish().unwrap();
        let descriptor = std::fs::read(fixture.descriptor_path()).unwrap();
        let first_state = fixture.state.clone();
        let recovery_state = fixture.state.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let password_worker = thread::spawn(move || {
            let _attempt = first_state.owner_unlock_gate.lock().unwrap();
            let epoch = first_state.security.status().epoch;
            reject_superseded_unlock(&first_state.security, epoch).unwrap();
            assert_eq!(first_state.security.unlock(PASSWORD).unwrap().epoch, epoch);
            entered_tx.send(()).unwrap();
            release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let recovery_worker = thread::spawn(move || {
            let epoch = recovery_state.security.status().epoch;
            let _attempt = recovery_state.owner_unlock_gate.lock().unwrap();
            reject_superseded_unlock(&recovery_state.security, epoch).unwrap();
            assert_eq!(
                recovery_state.security.unlock(PASSWORD).unwrap().epoch,
                epoch
            );
            assert!(owner_session_present(
                &recovery_state.native_capture,
                &recovery_state.vault
            ));
        });
        release_tx.send(()).unwrap();
        password_worker.join().unwrap();
        recovery_worker.join().unwrap();
        assert!(fixture.state.security.validate_lease(fixture.lease).is_ok());
        assert_eq!(
            std::fs::read(fixture.descriptor_path()).unwrap(),
            descriptor
        );
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
    }

    #[test]
    fn explicit_lock_supersedes_queued_password_or_recovery_request() {
        let fixture = Fixture::new();
        fixture.publish().unwrap();
        let request_epoch = fixture.state.security.status().epoch;
        let stale_state = fixture.state.clone();
        let (queued_tx, queued_rx) = mpsc::channel();
        let (resume_tx, resume_rx) = mpsc::channel();
        let pending = thread::spawn(move || {
            queued_tx.send(()).unwrap();
            resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
            let _attempt = stale_state.owner_unlock_gate.lock().unwrap();
            reject_superseded_unlock(&stale_state.security, request_epoch)
        });
        queued_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(teardown_owner_session(&fixture.state).locked);
        resume_tx.send(()).unwrap();
        assert_eq!(pending.join().unwrap().unwrap_err(), "MP_UNLOCK_SUPERSEDED");
        assert!(fixture.state.native_capture.lock().unwrap().is_none());
        shutdown_owner_session(&fixture.state);
        fixture.assert_closed();
        fixture.restart_and_unlock();
    }

    #[test]
    fn replaced_descriptor_remains_untouched_on_shutdown() {
        let fixture = Fixture::new();
        fixture.publish().unwrap();
        // A foreign owner that is still alive: its loopback listener answers.
        let foreign_owner = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let foreign =
            SessionDescriptor::new(foreign_owner.local_addr().unwrap().port(), &[0x7d; 32]);
        std::fs::write(
            fixture.descriptor_path(),
            serde_json::to_vec(&foreign).unwrap(),
        )
        .unwrap();
        shutdown_owner_session(&fixture.state);
        assert_eq!(
            SessionDescriptor::read(&fixture.state.archive_root).unwrap(),
            foreign,
        );
        assert!(fixture.state.security.status().locked);
        assert!(fixture.publish().is_err());
        assert_eq!(
            SessionDescriptor::read(&fixture.state.archive_root).unwrap(),
            foreign,
        );
        drop(foreign_owner);
    }

    #[test]
    fn runtime_webview_acl_refuses_plugin_dialog_and_fs_commands() {
        let app = configure_plugins(tauri::test::mock_builder())
            .build(tauri::generate_context!())
            .expect("mock runtime app builds cleanly");
        let webview = tauri::WebviewWindowBuilder::new(&app, "main", tauri::WebviewUrl::default())
            .build()
            .expect("main test webview builds");
        let url: tauri::Url = if cfg!(any(windows, target_os = "android")) {
            "http://tauri.localhost"
        } else {
            "tauri://localhost"
        }
        .parse()
        .unwrap();
        for cmd in [
            "plugin:dialog|open",
            "plugin:dialog|save",
            "plugin:dialog|message",
            "plugin:fs|read_text_file",
        ] {
            let err = tauri::test::get_ipc_response(
                &webview,
                tauri::webview::InvokeRequest {
                    cmd: cmd.into(),
                    callback: tauri::ipc::CallbackFn(0),
                    error: tauri::ipc::CallbackFn(1),
                    url: url.clone(),
                    body: tauri::ipc::InvokeBody::default(),
                    headers: Default::default(),
                    invoke_key: tauri::test::INVOKE_KEY.to_string(),
                },
            )
            .unwrap_err();
            let rendered = err.to_string().to_lowercase();
            assert!(
                rendered.contains("not allowed")
                    || rendered.contains("permission")
                    || rendered.contains("acl")
                    || rendered.contains("denied"),
                "expected ACL denial for {cmd}, got: {rendered}"
            );
        }
    }
}

#[cfg(test)]
mod data_dir_guardrail_tests {
    use super::require_nested_data_dir;
    use std::path::Path;

    #[test]
    fn a_data_directory_directly_under_a_drive_root_is_refused() {
        let root = if cfg!(windows) { "D:\\" } else { "/" };
        let shallow = Path::new(root).join("foo");
        let nested = Path::new(root).join("mp-test").join("archive-v1");
        let message = require_nested_data_dir(&shallow).unwrap_err();
        assert!(message.contains("at least two directories deep"));
        assert!(require_nested_data_dir(&nested).is_ok());
    }
}
