//! MP-UI2-BG-03 (G3): native folder picker for Sources.
//!
//! The owner chooses a folder in the OS dialog, which Rust opens. The picked
//! path never passes through the webview: it is checked here and staged as a
//! *pending* document root. Nothing is approved, scanned or read. Approval
//! (`approve_document_root`), indexing and revocation keep their existing
//! commands and semantics (Stage -> Approve -> Index; revoke is terminal).
//!
//! Desktop-only owner command: needs an unlocked lease before the dialog, again
//! after it closes (the owner may lock while it is open) and around the write;
//! never part of the MCP tool catalog. Errors carry a stable code and fixed
//! text only, never the picked path.
use super::{begin_unlocked, finish_unlocked, open_owner_state, owner_vault, AppState};
use crate::import_commands::{claim_native_dialog, is_remote_drive};
use mind_place_security::{SecurityGate, UnlockLease};
use mind_place_state::{DocumentRoot, StateStore};
use std::path::Path;
use tauri::{AppHandle, Manager, State};
use tauri_plugin_dialog::DialogExt;

const BUSY: &str = "MP_SOURCE_PICKER_BUSY:A folder picker is already open";
const NOT_LOCAL: &str = "MP_SOURCE_NOT_LOCAL:Choose a folder on this computer";
const NETWORK: &str = "MP_SOURCE_NETWORK:Network drives are not supported";
const BACKUP_FOLDER: &str = "MP_BACKUP_FOLDER:Choose another folder for the backup";
const WORKER: &str = "MP_SOURCE_WORKER:Folder picker failed";
const LOCKED: &str = "MP_LOCKED:Mind Place is locked";

fn stage_error(error: mind_place_state::StateError) -> String {
    // Fixed text per code: an I/O or SQL message could echo the folder name.
    let text = match error.code() {
        "MP_STATE_UNSAFE_PATH" => "This folder cannot be added (linked or system folder)",
        "MP_STATE_INVALID_VALUE" => "This folder cannot be added",
        _ => "The folder could not be added",
    };
    format!("{}:{text}", error.code())
}

/// Validates a folder picked in the native dialog and stages it as pending.
/// The remote-drive check is injected so tests run on every platform.
pub(crate) fn stage_picked_folder(
    gate: &SecurityGate,
    lease: UnlockLease,
    open_state: impl FnOnce() -> Result<StateStore, String>,
    path: &Path,
    remote_check: &dyn Fn(&Path) -> bool,
) -> Result<DocumentRoot, String> {
    gate.validate_lease(lease).map_err(|_| LOCKED.to_owned())?;
    if !path.is_absolute() || path.to_str().is_none() {
        return Err(NOT_LOCAL.into());
    }
    if remote_check(path) {
        return Err(NETWORK.into());
    }
    let db = open_state()?;
    // register_document_root canonicalizes, refuses unsafe/linked paths,
    // non-directories and restaging a revoked root.
    let root = db.register_document_root(path).map_err(stage_error)?;
    gate.validate_lease(lease).map_err(|_| LOCKED.to_owned())?;
    Ok(root)
}

/// Returns `None` when the owner closes the dialog without choosing a folder.
#[tauri::command]
pub(super) async fn pick_document_source(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<DocumentRoot>, String> {
    let lease = begin_unlocked(&state)?;
    let dialog_guard = claim_native_dialog(&state.picking_dialog).ok_or_else(|| BUSY.to_owned())?;
    let security = state.security.clone();
    let db_path = state.state_path.clone();
    let vault = owner_vault(&state);
    let root = tauri::async_runtime::spawn_blocking(move || {
        let _dialog_guard = dialog_guard;
        security
            .validate_lease(lease)
            .map_err(|_| LOCKED.to_owned())?;
        let mut dialog = app.dialog().file();
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let Some(picked) = dialog.blocking_pick_folder() else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|_| NOT_LOCAL.to_owned())?;
        stage_picked_folder(
            &security,
            lease,
            || {
                open_owner_state(&vault, &db_path)
                    .map_err(|e| format!("{}:Owner state unavailable", e.code()))
            },
            &path,
            &is_remote_drive,
        )
        .map(Some)
    })
    .await
    .map_err(|_| WORKER.to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(root)
}

/// The folder the owner picked for one backup. It is only handed back to the
/// backup form: nothing is staged, approved, scanned, written or remembered, and
/// the backup commands still check the destination themselves.
fn picked_backup_folder(
    gate: &SecurityGate,
    lease: UnlockLease,
    path: &Path,
) -> Result<String, String> {
    gate.validate_lease(lease).map_err(|_| LOCKED.to_owned())?;
    match path.to_str() {
        Some(text) if path.is_absolute() => Ok(text.to_owned()),
        _ => Err(BACKUP_FOLDER.into()),
    }
}

/// Returns `None` when the owner closes the dialog without choosing a folder.
#[tauri::command]
pub(super) async fn pick_backup_folder(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<Option<String>, String> {
    let lease = begin_unlocked(&state)?;
    let dialog_guard = claim_native_dialog(&state.picking_dialog).ok_or_else(|| BUSY.to_owned())?;
    let security = state.security.clone();
    let folder = tauri::async_runtime::spawn_blocking(move || {
        let _dialog_guard = dialog_guard;
        security
            .validate_lease(lease)
            .map_err(|_| LOCKED.to_owned())?;
        let mut dialog = app.dialog().file();
        if let Some(window) = app.get_webview_window("main") {
            dialog = dialog.set_parent(&window);
        }
        let Some(picked) = dialog.blocking_pick_folder() else {
            return Ok(None);
        };
        let path = picked.into_path().map_err(|_| BACKUP_FOLDER.to_owned())?;
        picked_backup_folder(&security, lease, &path).map(Some)
    })
    .await
    .map_err(|_| WORKER.to_owned())??;
    finish_unlocked(&state, lease)?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mind_place_security::SecurityGate;

    fn unlocked() -> (tempfile::TempDir, SecurityGate, UnlockLease) {
        let dir = tempfile::tempdir().unwrap();
        let gate = SecurityGate::open(dir.path().join("security.json")).unwrap();
        gate.initialize(b"document-picker-test-secret").unwrap();
        let lease = gate.require_unlocked().unwrap();
        (dir, gate, lease)
    }

    fn open(dir: &Path) -> impl FnOnce() -> Result<StateStore, String> + '_ {
        move || StateStore::open(dir.join("state.sqlite3")).map_err(|e| e.code().to_owned())
    }

    #[test]
    fn picked_folder_is_staged_pending_and_never_approved() {
        let (dir, gate, lease) = unlocked();
        let folder = dir.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        let root =
            stage_picked_folder(&gate, lease, open(dir.path()), &folder, &|_| false).unwrap();
        assert_eq!(root.approval_state, "pending");
        let db = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        assert_eq!(db.list_document_roots().unwrap().len(), 1);
    }

    #[test]
    fn network_drive_relative_path_and_file_are_refused_without_echoing_the_path() {
        let (dir, gate, lease) = unlocked();
        let folder = dir.path().join("secret-project-name");
        std::fs::create_dir(&folder).unwrap();
        let error =
            stage_picked_folder(&gate, lease, open(dir.path()), &folder, &|_| true).unwrap_err();
        assert!(error.starts_with("MP_SOURCE_NETWORK:"));
        let error = stage_picked_folder(
            &gate,
            lease,
            open(dir.path()),
            Path::new("relative"),
            &|_| false,
        )
        .unwrap_err();
        assert!(error.starts_with("MP_SOURCE_NOT_LOCAL:"));
        let file = folder.join("a.txt");
        std::fs::write(&file, b"x").unwrap();
        let error =
            stage_picked_folder(&gate, lease, open(dir.path()), &file, &|_| false).unwrap_err();
        assert!(error.starts_with("MP_STATE_INVALID_VALUE:"), "{error}");
        assert!(!error.contains("secret-project-name"));
    }

    #[test]
    fn revoked_folder_cannot_be_restaged_by_picking_it_again() {
        let (dir, gate, lease) = unlocked();
        let folder = dir.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        let root =
            stage_picked_folder(&gate, lease, open(dir.path()), &folder, &|_| false).unwrap();
        let db = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        db.revoke_document_root(&root.id).unwrap();
        let error =
            stage_picked_folder(&gate, lease, open(dir.path()), &folder, &|_| false).unwrap_err();
        assert!(error.starts_with("MP_STATE_INVALID_VALUE:"));
    }

    #[test]
    fn a_lock_while_the_dialog_was_open_stages_nothing() {
        let (dir, gate, lease) = unlocked();
        let folder = dir.path().join("notes");
        std::fs::create_dir(&folder).unwrap();
        gate.lock();
        let error =
            stage_picked_folder(&gate, lease, open(dir.path()), &folder, &|_| false).unwrap_err();
        assert!(error.starts_with("MP_LOCKED:"));
        assert!(
            !dir.path().join("state.sqlite3").exists(),
            "no state opened after Lock"
        );
    }

    #[test]
    fn a_backup_folder_is_returned_without_granting_or_writing_anything() {
        let (dir, gate, lease) = unlocked();
        let folder = dir.path().join("backups");
        std::fs::create_dir(&folder).unwrap();
        let picked = picked_backup_folder(&gate, lease, &folder).unwrap();
        assert_eq!(Path::new(&picked), folder);
        assert!(!dir.path().join("state.sqlite3").exists());
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 0);

        let error = picked_backup_folder(&gate, lease, Path::new("relative")).unwrap_err();
        assert!(error.starts_with("MP_BACKUP_FOLDER:") && !error.contains("relative"));
        gate.lock();
        let error = picked_backup_folder(&gate, lease, &folder).unwrap_err();
        assert!(error.starts_with("MP_LOCKED:"));
    }
}
