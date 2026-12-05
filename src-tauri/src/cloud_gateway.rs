//! MP-R1-WP08 / MP-ADR-018: owner controls for the cloud-tier remote gateway
//! (Tailscale Funnel -> loopback cloud listener -> read-only cloud tier).
//! Trusted desktop commands only; never reachable through MCP or the gateway.
//!
//! Lifecycle (T11): the gateway runs only while unlocked, only while the local
//! MCP server runs, and only after the owner's affirmative consent for this
//! session. Lock, Stop, local MCP stop, a dead Funnel process or a closed
//! listener stops both halves and revokes every gateway token, code and
//! pending sign-in. Starting again needs fresh consent. Registrations persist.
use super::{begin_unlocked, finish_unlocked, legacy_archive, owner_vault, AppState};
use crate::hosted_tunnel::{self, ContainedFunnel};
use mind_place_integration::cloud_transport::{
    CloudGatewayConfig, CloudGatewayServer, OwnerConsent, CLOUD_GATEWAY_PORT,
};
use mind_place_integration::funnel::{self, FunnelProblem, PortState};
use mind_place_integration::oauth::{
    self, registry, ClientClass, ClientMode, ConnectionFacts, GatewayHost, Limits, OAuthCore,
    PendingRequestView, SystemClock,
};
use mind_place_integration::ClientAuthority;
use serde::Serialize;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::State;

const WATCH_INTERVAL: Duration = Duration::from_millis(250);

/// One running gateway session: the cloud listener and the Funnel process.
pub(crate) struct GatewaySession {
    server: CloudGatewayServer,
    funnel: ContainedFunnel,
    host: GatewayHost,
    session_id: u64,
}

#[derive(Serialize)]
pub(super) struct GatewayStatus {
    running: bool,
    /// `https://<name>.ts.net/mcp`, for the Details view and for pasting into
    /// the client. `None` while stopped.
    address: Option<String>,
    /// Sign-ins waiting for the owner's decision.
    waiting: usize,
}

#[derive(Serialize)]
pub(super) struct GatewaySetupCheck {
    ready: bool,
    /// Stable `MP_FUNNEL_*` code; the UI shows plain words for it.
    problem: Option<&'static str>,
    address: Option<String>,
}

#[derive(Serialize)]
pub(super) struct RegisteredCloudClient {
    id: String,
    display_name: String,
    class: ClientClass,
    mode: ClientMode,
    /// Shown once. Never stored in clear text.
    client_id: String,
    /// Shown once; `None` for a public-mode client.
    client_secret: Option<String>,
}

#[derive(Serialize)]
pub(super) struct CloudClientView {
    id: String,
    display_name: String,
    class: ClientClass,
    mode: ClientMode,
    state: String,
    /// The per-client traffic breaker tripped; only the owner resets it.
    paused: bool,
    /// What the gateway saw of the latest sign-in (L-gate evidence).
    facts: Option<ConnectionFacts>,
}

fn stopped() -> GatewayStatus {
    GatewayStatus {
        running: false,
        address: None,
        waiting: 0,
    }
}

fn data_dir(state: &AppState) -> std::path::PathBuf {
    state
        .archive_root
        .parent()
        .unwrap_or(&state.archive_root)
        .to_path_buf()
}

fn current_oauth(state: &AppState) -> Option<Arc<OAuthCore>> {
    state
        .gateway_oauth
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
}

/// One authorization core per public name, kept across sessions so a tripped
/// breaker stays tripped until the owner resets it (T10).
fn oauth_for(state: &AppState, host: &GatewayHost) -> Arc<OAuthCore> {
    let mut slot = state
        .gateway_oauth
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(existing) = slot.as_ref().filter(|core| core.host() == host) {
        return existing.clone();
    }
    let core = Arc::new(OAuthCore::new(
        host.clone(),
        Arc::new(SystemClock::default()),
        Limits::default(),
    ));
    *slot = Some(core.clone());
    core
}

fn problem_text(problem: FunnelProblem) -> String {
    format!("{problem}:Tailscale is not ready")
}

/// Stops the gateway: Funnel first (no new public traffic), then the
/// listener (revokes every token, code and pending sign-in). Idempotent and
/// safe on every Lock/exit path; never blocks on the network.
pub(crate) fn stop(state: &AppState) {
    stop_session(state, None);
}

fn stop_session(state: &AppState, expected: Option<u64>) {
    let session = {
        let mut slot = state.gateway.lock().unwrap_or_else(|e| e.into_inner());
        if expected.is_some_and(|id| slot.as_ref().is_none_or(|s| s.session_id != id)) {
            return;
        }
        slot.take()
    };
    let Some(session) = session else {
        return;
    };
    let GatewaySession { server, funnel, .. } = session;
    let cli = funnel.cli().to_path_buf();
    let port = funnel.local_port();
    drop(funnel);
    server.stop();
    if let Some(core) = current_oauth(state) {
        core.revoke_all();
    }
    // The foreground Funnel entry ends with its process; remove it explicitly
    // as well, off the calling thread (the CLI call is bounded).
    std::thread::spawn(move || {
        let _ = funnel::remove_our_funnel(&cli, port);
    });
}

/// Stops the session when either half dies, without any UI polling.
fn watch_session(state: AppState, session_id: u64) {
    std::thread::spawn(move || loop {
        std::thread::sleep(WATCH_INTERVAL);
        let dead = {
            let mut slot = state.gateway.lock().unwrap_or_else(|e| e.into_inner());
            match slot.as_mut() {
                Some(session) if session.session_id == session_id => {
                    !session.server.is_active() || !session.funnel.running()
                }
                _ => break,
            }
        };
        if dead || state.security.status().locked {
            stop_session(&state, Some(session_id));
            break;
        }
    });
}

#[tauri::command]
pub(super) fn get_cloud_gateway_status(state: State<'_, AppState>) -> GatewayStatus {
    if state.security.status().locked || !state.authority_ready.load(Ordering::Acquire) {
        return stopped();
    }
    let mut slot = state.gateway.lock().unwrap_or_else(|e| e.into_inner());
    let Some(session) = slot.as_mut() else {
        return stopped();
    };
    if !session.server.is_active() || !session.funnel.running() {
        let id = session.session_id;
        drop(slot);
        stop_session(&state, Some(id));
        return stopped();
    }
    let waiting = session
        .server
        .oauth()
        .pending_requests(&state.security)
        .map(|list| list.len())
        .unwrap_or(0);
    GatewayStatus {
        running: true,
        address: Some(session.host.resource()),
        waiting,
    }
}

/// Reads the Tailscale prerequisites (installed, signed in, MagicDNS, HTTPS,
/// Funnel allowed, port free) and the public name. Changes nothing.
#[tauri::command]
pub(super) async fn check_cloud_gateway_setup(
    state: State<'_, AppState>,
) -> Result<GatewaySetupCheck, String> {
    let lease = begin_unlocked(&state)?;
    let result = tauri::async_runtime::spawn_blocking(|| -> Result<GatewayHost, FunnelProblem> {
        let cli = hosted_tunnel::trusted_tailscale_cli()?;
        let host = funnel::read_gateway_host(&cli)?;
        match funnel::read_port_state(&cli, CLOUD_GATEWAY_PORT)? {
            PortState::Taken => Err(FunnelProblem::PortInUse),
            PortState::Free | PortState::OursLeftover => Ok(host),
        }
    })
    .await
    .map_err(|_| "MP_FUNNEL_CLI_FAILED:Check failed".to_owned())?;
    finish_unlocked(&state, lease)?;
    Ok(match result {
        Ok(host) => GatewaySetupCheck {
            ready: true,
            problem: None,
            address: Some(host.resource()),
        },
        Err(problem) => GatewaySetupCheck {
            ready: false,
            problem: Some(problem.code()),
            address: None,
        },
    })
}

/// Starts the gateway after the owner's explicit consent for this session.
#[tauri::command]
pub(super) async fn start_cloud_gateway(
    state: State<'_, AppState>,
    acknowledged_public_access: bool,
) -> Result<GatewayStatus, String> {
    let lease = begin_unlocked(&state)?;
    if !acknowledged_public_access {
        return Err("MP_GATEWAY_CONSENT:Confirm remote access first".into());
    }
    if state
        .gateway
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some()
    {
        return Err("MP_GATEWAY_ACTIVE:Remote access is already on".into());
    }
    // T11: the gateway lives inside the local MCP session and shares its
    // store turn, so the two listeners never touch the archive at once.
    let turn = state
        .mcp
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|server| server.store_turn())
        .ok_or_else(|| "MP_GATEWAY_LOCAL:Start local MCP first".to_owned())?;

    let host = tauri::async_runtime::spawn_blocking(|| -> Result<GatewayHost, FunnelProblem> {
        let cli = hosted_tunnel::trusted_tailscale_cli()?;
        let host = funnel::read_gateway_host(&cli)?;
        match funnel::read_port_state(&cli, CLOUD_GATEWAY_PORT)? {
            PortState::Taken => return Err(FunnelProblem::PortInUse),
            PortState::OursLeftover => funnel::remove_our_funnel(&cli, CLOUD_GATEWAY_PORT)?,
            PortState::Free => {}
        }
        Ok(host)
    })
    .await
    .map_err(|_| "MP_FUNNEL_CLI_FAILED:Check failed".to_owned())?
    .map_err(problem_text)?;
    state
        .security
        .validate_lease(lease)
        .map_err(super::security_error)?;

    let oauth = oauth_for(&state, &host);
    let consent =
        OwnerConsent::given(&state.security).map_err(|_| "MP_LOCKED:Locked".to_owned())?;
    let server = if let Some(vault) = owner_vault(&state) {
        CloudGatewayServer::start_vault(
            vault,
            state.security.clone(),
            oauth.clone(),
            consent,
            turn,
            CloudGatewayConfig::default(),
        )
        .await
    } else {
        CloudGatewayServer::start_legacy(
            legacy_archive(&state)?,
            state.state_path.clone(),
            state.index_path.clone(),
            state.security.clone(),
            oauth.clone(),
            consent,
            turn,
            CloudGatewayConfig::default(),
        )
        .await
    }
    .map_err(|_| "MP_GATEWAY_BIND:The remote access port is unavailable".to_owned())?;

    let dir = data_dir(&state);
    let funnel = match tauri::async_runtime::spawn_blocking(move || {
        hosted_tunnel::launch_funnel(&dir, CLOUD_GATEWAY_PORT)
    })
    .await
    {
        Ok(Ok(funnel)) => funnel,
        Ok(Err(error)) => {
            server.stop();
            return Err(error);
        }
        Err(_) => {
            server.stop();
            return Err("MP_FUNNEL_SPAWN:Could not start Tailscale Funnel".into());
        }
    };
    if let Err(error) = finish_unlocked(&state, lease) {
        drop(funnel);
        server.stop();
        return Err(error);
    }
    let session_id = state.gateway_sessions.fetch_add(1, Ordering::AcqRel) + 1;
    let address = host.resource();
    {
        let mut slot = state.gateway.lock().unwrap_or_else(|e| e.into_inner());
        if slot.is_some() {
            drop(slot);
            drop(funnel);
            server.stop();
            return Err("MP_GATEWAY_ACTIVE:Remote access is already on".into());
        }
        *slot = Some(GatewaySession {
            server,
            funnel,
            host,
            session_id,
        });
    }
    watch_session(state.inner().clone(), session_id);
    Ok(GatewayStatus {
        running: true,
        address: Some(address),
        waiting: 0,
    })
}

#[tauri::command]
pub(super) fn stop_cloud_gateway(state: State<'_, AppState>) -> Result<GatewayStatus, String> {
    let lease = begin_unlocked(&state)?;
    stop(&state);
    finish_unlocked(&state, lease)?;
    Ok(stopped())
}

fn parse_class(value: &str) -> Result<ClientClass, String> {
    match value {
        "claude" => Ok(ClientClass::Claude),
        "gemini_app" => Ok(ClientClass::GeminiApp),
        _ => Err("MP_GATEWAY_CLIENT:Unknown app type".into()),
    }
}

fn parse_mode(value: &str) -> Result<ClientMode, String> {
    match value {
        "confidential" => Ok(ClientMode::Confidential),
        "public" => Ok(ClientMode::Public),
        _ => Err("MP_GATEWAY_CLIENT:Unknown sign-in type".into()),
    }
}

/// Registers an app. The client id and secret are returned once; only
/// hashes are stored (D2). Works whether or not the gateway is running.
#[tauri::command]
pub(super) async fn register_cloud_client(
    state: State<'_, AppState>,
    display_name: String,
    class: String,
    mode: String,
) -> Result<RegisteredCloudClient, String> {
    let class = parse_class(&class)?;
    let mode = parse_mode(&mode)?;
    let display_name = display_name.trim().to_owned();
    if display_name.is_empty() || display_name.chars().count() > 64 {
        return Err("MP_GATEWAY_CLIENT:Choose a name up to 64 characters".into());
    }
    let lease = begin_unlocked(&state)?;
    super::mcp_commands::with_owner_authority(&state, lease, move |authority, security| {
        let issued = oauth::register_cloud_client(authority, security, &display_name, class, mode)
            .map_err(|_| "MP_GATEWAY_CLIENT:Cannot register app".to_owned())?;
        Ok(RegisteredCloudClient {
            id: issued.record.id.clone(),
            display_name: issued.record.display_name.clone(),
            class,
            mode,
            client_id: issued.client_id().to_owned(),
            client_secret: issued.client_secret().map(str::to_owned),
        })
    })
    .await
}

#[tauri::command]
pub(super) async fn list_cloud_clients(
    state: State<'_, AppState>,
) -> Result<Vec<CloudClientView>, String> {
    let lease = begin_unlocked(&state)?;
    let core = current_oauth(&state);
    let facts = core
        .as_ref()
        .and_then(|core| core.connection_facts(&state.security).ok())
        .unwrap_or_default();
    let records =
        super::mcp_commands::with_owner_authority(&state, lease, |authority, security| {
            oauth::list_cloud_clients(authority, security)
                .map_err(|_| "MP_GATEWAY_CLIENT:Could not list apps".to_owned())
        })
        .await?;
    Ok(records
        .into_iter()
        .map(|record| CloudClientView {
            paused: core
                .as_ref()
                .is_some_and(|core| core.breaker_open(&record.id)),
            facts: facts
                .iter()
                .find(|(id, _)| *id == record.id)
                .map(|(_, f)| f.clone()),
            id: record.id,
            display_name: record.display_name,
            class: record.class,
            mode: record.mode,
            state: record.state,
        })
        .collect())
}

/// Terminal revoke: the registration, and every token, code and pending
/// sign-in it holds, end at once.
#[tauri::command]
pub(super) async fn revoke_cloud_client(
    state: State<'_, AppState>,
    client_id: String,
) -> Result<(), String> {
    if registry::parse_state_id(&client_id).is_none() {
        return Err("MP_GATEWAY_CLIENT:Unknown app".into());
    }
    let lease = begin_unlocked(&state)?;
    let core = current_oauth(&state);
    super::mcp_commands::with_owner_authority(&state, lease, move |authority, security| {
        let revoked = match core {
            Some(core) => core.revoke_client(authority, security, &client_id),
            None => ClientAuthority::new(authority, security).revoke(&client_id),
        };
        revoked.map_err(|_| "MP_GATEWAY_CLIENT:Could not revoke app".to_owned())
    })
    .await
}

#[tauri::command]
pub(super) fn reset_cloud_client_pause(
    state: State<'_, AppState>,
    client_id: String,
) -> Result<bool, String> {
    let lease = begin_unlocked(&state)?;
    let reset = match current_oauth(&state) {
        Some(core) => core
            .reset_breaker(&state.security, &client_id)
            .map_err(|_| "MP_GATEWAY_CLIENT:Could not resume app".to_owned())?,
        None => false,
    };
    finish_unlocked(&state, lease)?;
    Ok(reset)
}

fn session_oauth(state: &AppState) -> Option<Arc<OAuthCore>> {
    state
        .gateway
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|session| session.server.oauth().clone())
}

/// Sign-ins waiting for the owner (T13). No redirect URI, challenge or
/// client id is included.
#[tauri::command]
pub(super) fn list_cloud_sign_ins(
    state: State<'_, AppState>,
) -> Result<Vec<PendingRequestView>, String> {
    let lease = begin_unlocked(&state)?;
    let list = match session_oauth(&state) {
        Some(core) => core
            .pending_requests(&state.security)
            .map_err(|_| "MP_GATEWAY_SIGN_IN:Unavailable".to_owned())?,
        None => Vec::new(),
    };
    finish_unlocked(&state, lease)?;
    Ok(list)
}

#[tauri::command]
pub(super) async fn approve_cloud_sign_in(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<(), String> {
    let lease = begin_unlocked(&state)?;
    let core = session_oauth(&state)
        .ok_or_else(|| "MP_GATEWAY_SIGN_IN:Remote access is off".to_owned())?;
    super::mcp_commands::with_owner_authority(&state, lease, move |authority, security| {
        core.approve(authority, security, &request_id)
            .map_err(|_| "MP_GATEWAY_SIGN_IN:This sign-in is no longer waiting".to_owned())
    })
    .await
}

#[tauri::command]
pub(super) fn deny_cloud_sign_in(
    state: State<'_, AppState>,
    request_id: String,
) -> Result<(), String> {
    let lease = begin_unlocked(&state)?;
    if let Some(core) = session_oauth(&state) {
        core.deny(&state.security, &request_id)
            .map_err(|_| "MP_GATEWAY_SIGN_IN:This sign-in is no longer waiting".to_owned())?;
    }
    finish_unlocked(&state, lease)
}
