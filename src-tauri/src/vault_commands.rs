//! Owner-local MP-9B recovery ceremony for *new synthetic/empty installs*.
//! This does not enable legacy archive, native capture or plaintext fallback.
//! No remote MCP endpoints call these commands.
use super::AppState;
use mind_place_security::vault::RecoverySecret;
use mind_place_security::{vault_first_run::FirstRunJournal, SecurityError};
use mind_place_state::vault_bootstrap::PreparedFirstRunVault;
use std::sync::{Arc, Mutex};
use tauri::State;
use zeroize::Zeroizing;

pub(super) type PendingVault = Arc<Mutex<Option<PreparedFirstRunVault>>>;

#[tauri::command]
pub(super) async fn begin_vault_setup(
    state: State<'_, AppState>,
    secret: String,
) -> Result<String, String> {
    if state.store.is_some() {
        return Err("MP_VAULT_LEGACY_MIGRATION_REQUIRED".into());
    }
    let security = state.security.clone();
    let pending = state.pending_vault.clone();
    let vault_root = state.vault_root.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let secret = Zeroizing::new(secret);
        let mut slot = pending.lock().unwrap_or_else(|error| error.into_inner());
        if slot.is_some() {
            return Err("MP_VAULT_CEREMONY_ALREADY_ACTIVE".to_owned());
        }
        if vault_root.exists() {
            return Err("MP_VAULT_EXISTS:never overwrite an existing vault".to_owned());
        }
        // A durable authenticated intent MUST precede the verifier. Otherwise
        // a crash creates an indistinguishable orphan verifier and missing vault.
        let configured = security.status().configured;
        // Checked before anything is written, so a short password cannot
        // leave an intent that only it could resume.
        if !configured && secret.chars().count() < mind_place_security::MIN_NEW_SECRET_CHARS {
            return Err(super::security_error(SecurityError::WeakSecret));
        }
        if configured {
            security
                .unlock(secret.as_bytes())
                .map_err(|error| format!("{}:{}", error.code(), error))?;
        }
        if let Err(error) =
            FirstRunJournal::ensure_start(&vault_root, secret.as_bytes(), configured)
        {
            security.lock();
            return Err(format!("{}:{}", error.code(), error));
        }
        if !configured {
            if let Err(error) = security.initialize(secret.as_bytes()) {
                security.lock();
                return Err(format!("{}:{}", error.code(), error));
            }
        }
        let lease = security
            .require_unlocked()
            .map_err(|error| format!("{}:{}", error.code(), error))?;
        let prepared = match PreparedFirstRunVault::prepare(
            &vault_root,
            &security,
            lease,
            secret.as_bytes(),
        ) {
            Ok(prepared) => prepared,
            Err(error) => {
                security.lock();
                return Err(format!("{}:{}", error.code(), error));
            }
        };
        let display_only = prepared.recovery_code();
        *slot = Some(prepared);
        Ok(display_only.as_str().to_owned())
    })
    .await
    .map_err(|_| "MP_VAULT_SETUP_WORKER_FAILED".to_owned())?
}

#[tauri::command]
pub(super) fn resume_vault_setup(state: State<'_, AppState>) -> Result<String, String> {
    state
        .security
        .require_unlocked()
        .map_err(|error| format!("{}:{}", error.code(), error))?;
    let guard = state
        .pending_vault
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    let prepared = guard
        .as_ref()
        .ok_or_else(|| "MP_VAULT_CEREMONY_NOT_STARTED".to_owned())?;
    Ok(prepared.recovery_code().as_str().to_owned())
}

#[tauri::command]
pub(super) async fn confirm_vault_setup(
    state: State<'_, AppState>,
    code: String,
) -> Result<(), String> {
    let security = state.security.clone();
    let pending = state.pending_vault.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let code = Zeroizing::new(code);
        let mut slot = pending.lock().unwrap_or_else(|error| error.into_inner());
        let setup = slot
            .as_ref()
            .ok_or_else(|| "MP_VAULT_CEREMONY_NOT_STARTED".to_owned())?;
        let lease = security
            .require_unlocked()
            .map_err(|error| format!("{}:{}", error.code(), error))?;
        // Wrong code leaves the in-memory proposal intact. Successful
        // publication clears the secret by dropping PreparedFirstRunVault.
        setup
            .confirm_and_provision(code.as_str(), &security, lease)
            .map_err(|error| format!("{}:{}", error.code(), error))?;
        slot.take();
        // Until *all* production adapters are ported to the keyed vault,
        // never signal authority_ready or allow legacy archive access.
        security.lock();
        Ok(())
    })
    .await
    .map_err(|_| "MP_VAULT_SETUP_WORKER_FAILED".to_owned())?
}

/// Forgotten password, or this vault moved to another computer: the offline
/// recovery code sets a new password. Locked gate only; it does not unlock.
#[tauri::command]
pub(super) async fn reset_password_with_recovery(
    state: State<'_, AppState>,
    code: String,
    new_password: String,
) -> Result<(), String> {
    let code = Zeroizing::new(code);
    let new_password = Zeroizing::new(new_password);
    if state.store.is_some() {
        return Err("MP_VAULT_LEGACY_MIGRATION_REQUIRED".into());
    }
    let security = state.security.clone();
    let owner_unlock_gate = state.owner_unlock_gate.clone();
    let root = state.vault_root.clone();
    let holder = state.vault.clone();
    let native_capture = state.native_capture.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _attempt = owner_unlock_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if !security.status().locked || super::owner_session_present(&native_capture, &holder) {
            return Err("MP_VAULT_IPC_SESSION_ALREADY_PRESENT".to_owned());
        }
        let recovery = RecoverySecret::from_export_code(code.as_str())
            .map_err(|_| "MP_VAULT_RECOVERY_CODE".to_owned())?;
        security
            .reset_password_with_recovery(&recovery, new_password.as_bytes(), &root)
            .map_err(super::security_error)
    })
    .await
    .map_err(|_| "MP_VAULT_RECOVERY_WORKER_FAILED".to_owned())?
}

/// Change the password from Settings. The session stays open.
#[tauri::command]
pub(super) async fn change_password(
    state: State<'_, AppState>,
    current_password: String,
    new_password: String,
) -> Result<(), String> {
    let current = Zeroizing::new(current_password);
    let new = Zeroizing::new(new_password);
    let lease = super::begin_unlocked(&state)?;
    let security = state.security.clone();
    let owner_unlock_gate = state.owner_unlock_gate.clone();
    // An older, unencrypted profile has only the password check.
    let root = state.store.is_none().then(|| state.vault_root.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let _attempt = owner_unlock_gate
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        // MP_SECURITY_CHANGE_PENDING: decided, finished at the next unlock.
        security
            .change_password(lease, current.as_bytes(), new.as_bytes(), root.as_deref())
            .map_err(super::security_error)
    })
    .await
    .map_err(|_| "MP_VAULT_PASSWORD_WORKER_FAILED".to_owned())?
}

#[tauri::command]
pub(super) async fn create_vault_online_backup(
    state: State<'_, AppState>,
    destination: String,
    generation: u64,
) -> Result<mind_place_security::vault_backup::BackupMetadata, String> {
    if state.store.is_some() {
        return Err("MP_VAULT_ENCRYPTED_OWNER_ONLY".into());
    }
    if generation == 0 {
        return Err("MP_VAULT_INVALID_GENERATION".into());
    }
    let path = std::path::PathBuf::from(destination);
    if !path.is_absolute() {
        return Err("MP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED".into());
    }
    let lease = super::begin_unlocked(&state)?;
    let adapter = state
        .vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .clone()
        .ok_or_else(|| "MP_VAULT_NOT_READY".to_owned())?;
    let security = state.security.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let _busy = super::auto_lock::hold_idle_lock();
        security
            .validate_lease(lease)
            .map_err(|error| format!("{}:{}", error.code(), error))?;
        adapter
            .online_backup(&path, generation)
            .map_err(|error| format!("{}:{}", error.code(), error))
    })
    .await
    .map_err(|_| "MP_VAULT_BACKUP_WORKER_FAILED".to_owned())??;
    super::finish_unlocked(&state, lease)?;
    Ok(result)
}

#[tauri::command]
pub(super) fn cancel_vault_setup(state: State<'_, AppState>) -> Result<(), String> {
    state
        .pending_vault
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .take();
    // MP-9C: any lease revocation reachable during a live vault session is
    // serialized with in-flight owner forget commits via the Lock gate.
    let _lock_authority = state
        .document_authority_gate
        .lock()
        .unwrap_or_else(|error| error.into_inner());
    state.security.lock();
    Ok(())
}
