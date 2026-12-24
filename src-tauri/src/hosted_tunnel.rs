//! Owner-operated outbound-only hosted MCP bridge via the official tunnel-client.
//! Never expose the local MCP port publicly or run a tunnel while locked.
//!
//! MP-SEC-10 lifetime containment:
//! 1. On Windows, the supervisor and bundled `tunnel-client.exe` run inside a
//!    `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object with no breakaway allowed.
//! 2. The desktop app writes a periodic heartbeat over the supervisor's stdin
//!    pipe; pipe EOF, missed heartbeats (> 1 s), or parent exit immediately
//!    terminates and reaps the helper process even without Drop.
//! 3. On startup, Mind Place sweeps orphaned Mind Place helpers (never touching
//!    unrelated processes such as Chat On Steroids) and revokes any orphaned
//!    ephemeral hosted tunnel credentials on unlock / local MCP startup.
use super::{begin_unlocked, finish_unlocked, AppState};
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_index::IndexError;
use mind_place_integration::funnel::{self, FunnelProblem};
use mind_place_integration::ClientAuthority;
use mind_place_security::{SecurityGate, UnlockLease};
use mind_place_state::{StateError, StateStore};
use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use tauri::State;
use zeroize::{Zeroize, Zeroizing};

const MCP_ORIGIN: &str = "http://127.0.0.1:43731/mcp";
const HEADER_REF: &str = "Authorization: env:MIND_PLACE_HOSTED_BEARER";
const CLIENT_NAME: &str = mind_place_integration::clients::HOSTED_TUNNEL_CLIENT_NAME;
const SUPERVISOR_FLAG: &str = "--hosted-tunnel-supervisor";
const RUNTIME_MARKER_FILE: &str = "hosted-tunnel-runtime.json";
const PENDING_REVOKES_FILE: &str = "hosted-tunnel-pending-revokes.json";
const HEARTBEAT_INTERVAL: Duration = Duration::from_millis(1_000);
const HEARTBEAT_TICK: Duration = Duration::from_millis(50);
const HEARTBEAT_TIMEOUT_MS: u64 = 4_000;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_STATE_FILE_BYTES: u64 = 64 * 1024;
const MAX_PENDING_REVOKES: usize = 256;

const STRIPPED_ENV_VARS: &[&str] = &[
    "TUNNEL_CLIENT_CONFIG",
    "TUNNEL_CLIENT_PROFILE",
    "TUNNEL_CLIENT_PROFILE_FILE",
    "TUNNEL_CLIENT_PROFILE_DIR",
    "CONTROL_PLANE_BASE_URL",
    "CONTROL_PLANE_URL_PATH",
    "CONTROL_PLANE_EXTRA_HEADERS",
    "OPENAI_API_KEY",
    "OPENAI_ADMIN_KEY",
    "MCP_COMMAND",
    "HARPOON_TARGETS",
    "HARPOON_ALLOW_PLAINTEXT_HTTP",
    "CLOUDFLARED_MANAGED",
    "CLOUDFLARED_TUNNEL_TOKEN",
    "CLOUDFLARED_TOKEN",
    "CLOUDFLARED_PATH",
    "HARPOON_ADDITIONAL_TRANSPORTS",
    "HARPOON_CAPTURE_PAYLOADS",
    "HARPOON_HTTP_PROXY",
    "MCP_OAUTH_TRUSTED_ORIGINS",
    "MCP_FORWARD_TRACE_CONTEXT",
    "LOG_FILE",
    "TRACING_FILE",
    "HEALTH_URL_FILE",
];

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct RuntimeMarker {
    version: u32,
    parent_pid: u32,
    parent_create_time: u64,
    supervisor_pid: u32,
    supervisor_create_time: u64,
    supervisor_exe: String,
    helper_pid: Option<u32>,
    helper_create_time: Option<u64>,
    helper_exe: String,
    client_id: String,
}

#[derive(Serialize)]
struct SupervisorHandshakeRef<'a> {
    parent_pid: u32,
    parent_create_time: u64,
    tunnel_id: &'a str,
    api_key: &'a str,
    credential: &'a str,
    heartbeat_timeout_ms: u64,
}

#[derive(Deserialize)]
struct SupervisorHandshake {
    parent_pid: u32,
    parent_create_time: u64,
    tunnel_id: String,
    api_key: String,
    credential: String,
    heartbeat_timeout_ms: u64,
}

impl Drop for SupervisorHandshake {
    fn drop(&mut self) {
        self.tunnel_id.zeroize();
        self.api_key.zeroize();
        self.credential.zeroize();
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub(crate) struct StartupSweepReport {
    pub(crate) terminated_processes: usize,
    pub(crate) queued_revocations: usize,
}

/// Process and identity are owned by the unlocked desktop, not by remote MCP.
pub(crate) struct HostedTunnel {
    supervisor: Child,
    job: Option<os::WinJobObject>,
    heartbeat_stop: Arc<AtomicBool>,
    heartbeat_thread: Option<std::thread::JoinHandle<()>>,
    client_id: String,
    tunnel_id: String,
    runtime_marker_dir: Option<PathBuf>,
}

impl HostedTunnel {
    fn running(&mut self) -> bool {
        matches!(self.supervisor.try_wait(), Ok(None))
    }

    fn stop_heartbeat(&mut self) {
        self.heartbeat_stop.store(true, Ordering::Release);
        if let Some(thread) = self.heartbeat_thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for HostedTunnel {
    fn drop(&mut self) {
        self.stop_heartbeat();
        if let Some(job) = self.job.take() {
            job.terminate(1);
            drop(job);
        }
        let _ = self.supervisor.kill();
        let _ = self.supervisor.wait();
    }
}

#[derive(Serialize)]
pub(super) struct HostedTunnelStatus {
    /// Means the local helper process is alive, not that ChatGPT is connected.
    running: bool,
    tunnel_id: Option<String>,
    connection_verified: bool,
    /// Whether this build ships the helper. Release 1 does not, and then the
    /// Connections page has nothing to offer here.
    packaged: bool,
}

/// Presence only. Its identity is checked when it is started.
fn helper_is_packaged() -> bool {
    std::env::current_exe().is_ok_and(|app| {
        app.with_file_name(if cfg!(windows) {
            "tunnel-client.exe"
        } else {
            "tunnel-client"
        })
        .is_file()
    })
}

fn stopped() -> HostedTunnelStatus {
    HostedTunnelStatus {
        running: false,
        tunnel_id: None,
        connection_verified: false,
        packaged: helper_is_packaged(),
    }
}

fn valid_segment(segment: &str, len: usize) -> bool {
    segment.len() == len
        && segment
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
}

/// tunnel-client IDs have either a bare 32-character body or a four-character namespace.
fn valid_tunnel_id(id: &str) -> bool {
    let Some(suffix) = id.strip_prefix("tunnel_") else {
        return false;
    };
    valid_segment(suffix, 32)
        || suffix
            .split_once('_')
            .is_some_and(|(ns, rest)| valid_segment(ns, 4) && valid_segment(rest, 32))
}

fn valid_runtime_key(key: &str) -> bool {
    (16..=2048).contains(&key.len())
        && key.starts_with("sk-")
        && key.bytes().all(|b| b.is_ascii_graphic())
}

pub(super) fn data_dir_from_state(state: &AppState) -> &Path {
    state.archive_root.parent().unwrap_or(&state.archive_root)
}

fn strip_inherited_control_vars(command: &mut Command) {
    // Only the application's minimal config may define MCP channels. Inherited
    // user profiles or admin/Harpoon settings must never extend the exposed catalog.
    for name in STRIPPED_ENV_VARS {
        command.env_remove(name);
    }
}

/// Fixed adjacent binary, never a shell command, URL, user-controlled executable path
/// or auto-downloaded code. Refuse symlinks escaping the app directory.
fn trusted_client_binary() -> Result<(PathBuf, File), String> {
    let app = std::env::current_exe().map_err(|_| "MP_TUNNEL_BINARY:Cannot locate app")?;
    let parent = app
        .parent()
        .ok_or("MP_TUNNEL_BINARY:Cannot locate app directory")?;
    adjacent_client_binary(parent)
}

fn adjacent_client_binary(parent: &Path) -> Result<(PathBuf, File), String> {
    let expected = parent.join(if cfg!(windows) {
        "tunnel-client.exe"
    } else {
        "tunnel-client"
    });
    let actual = expected
        .canonicalize()
        .map_err(|_| "MP_TUNNEL_BINARY:Bundled helper missing; repair or reinstall Mind Place")?;
    let trusted_parent = parent
        .canonicalize()
        .map_err(|_| "MP_TUNNEL_BINARY:Cannot verify app directory")?;
    if actual.parent() != Some(trusted_parent.as_path()) || !actual.is_file() {
        return Err("MP_TUNNEL_BINARY:Untrusted helper path".into());
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ only: no writes/deletes during use.
    }
    let mut file = options
        .open(&actual)
        .map_err(|_| "MP_TUNNEL_BINARY:Cannot open bundled helper; repair Mind Place")?;
    #[cfg(windows)]
    {
        use sha2::{Digest, Sha256};
        let pin: serde_json::Value =
            serde_json::from_str(include_str!("../../scripts/tunnel-client.lock.json"))
                .map_err(|_| "MP_TUNNEL_INTEGRITY:Invalid compiled helper pin")?;
        let expected_size = pin["executable"]["bytes"]
            .as_u64()
            .ok_or("MP_TUNNEL_INTEGRITY:Missing compiled helper size")?;
        let expected_hash = pin["executable"]["sha256"]
            .as_str()
            .ok_or("MP_TUNNEL_INTEGRITY:Missing compiled helper checksum")?;
        let metadata = file
            .metadata()
            .map_err(|_| "MP_TUNNEL_INTEGRITY:Cannot inspect bundled helper")?;
        if !metadata.is_file() || metadata.len() != expected_size {
            return Err(
                "MP_TUNNEL_INTEGRITY:Bundled helper damaged; repair or reinstall Mind Place".into(),
            );
        }
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 65536];
        let mut total = 0_u64;
        loop {
            let read = file
                .read(&mut buffer)
                .map_err(|_| "MP_TUNNEL_INTEGRITY:Cannot verify bundled helper")?;
            if read == 0 {
                break;
            }
            total += read as u64;
            if total > expected_size {
                return Err("MP_TUNNEL_INTEGRITY:Bundled helper size changed".into());
            }
            hasher.update(&buffer[..read]);
        }
        if total != expected_size || format!("{:x}", hasher.finalize()) != expected_hash {
            return Err("MP_TUNNEL_INTEGRITY:Bundled helper checksum mismatch; repair or reinstall Mind Place".into());
        }
    }
    Ok((actual, file))
}

fn build_client_command(
    binary: PathBuf,
    config: &Path,
    id: &str,
    api_key: &str,
    credential: &str,
) -> Command {
    // Sensitive values go only into the child environment (and are never echoed).
    // Static MCP headers are resolved ONLY at the local origin by tunnel-client.
    // An upstream-provided Authorization header may override the static header;
    // Phase 3B still authenticates every actual bearer and denies unknown grants.
    let bearer = Zeroizing::new(format!("Bearer {credential}"));
    let mut command = Command::new(binary);
    strip_inherited_control_vars(&mut command);
    command
        .arg("run")
        .arg("--config")
        .arg(config)
        .arg("--health.listen-addr=127.0.0.1:0")
        .arg("--log.level=warn")
        .arg("--log.format=struct-text")
        .env("CONTROL_PLANE_TUNNEL_ID", id)
        .env("CONTROL_PLANE_API_KEY", api_key)
        .env("MCP_SERVER_URL", MCP_ORIGIN)
        .env("MCP_EXTRA_HEADERS", HEADER_REF)
        .env("MCP_DISCOVERY_EXTRA_HEADERS", HEADER_REF)
        .env("MIND_PLACE_HOSTED_BEARER", bearer.as_str())
        .env("HEALTH_LISTEN_ADDR", "127.0.0.1:0")
        .env("ALLOW_REMOTE_UI", "false")
        .env("OPEN_WEB_UI", "false")
        .env("LOG_HTTP_RAW_UNSAFE", "false")
        .env("TRACING_ENABLED", "false")
        .env("ADMIN_UI_OPEN_BROWSER", "false")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

fn build_supervisor_command(supervisor_bin: &Path, supervisor_args: &[&str]) -> Command {
    let mut command = Command::new(supervisor_bin);
    strip_inherited_control_vars(&mut command);
    command
        .args(supervisor_args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    command
}

struct LaunchedSupervisedHelper {
    supervisor: Child,
    job: Option<os::WinJobObject>,
    heartbeat_stop: Arc<AtomicBool>,
    heartbeat_thread: std::thread::JoinHandle<()>,
    supervisor_pid: u32,
    supervisor_create_time: u64,
    helper_pid: Option<u32>,
    helper_create_time: Option<u64>,
}

fn read_line_with_timeout<R: Read + Send + 'static>(
    mut reader: R,
    timeout: Duration,
    max_bytes: usize,
) -> Result<(String, R), String> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        let mut raw = Zeroizing::new(Vec::new());
        let mut byte = [0u8; 1];
        loop {
            match reader.read(&mut byte) {
                Ok(0) => {
                    let _ = tx.send(Err("MP_TUNNEL_SPAWN:Helper closed handshake".to_owned()));
                    return;
                }
                Ok(_) => {
                    if raw.len() >= max_bytes {
                        let _ = tx.send(Err("MP_TUNNEL_SPAWN:Handshake exceeded limit".to_owned()));
                        return;
                    }
                    if byte[0] == b'\n' {
                        break;
                    }
                    raw.push(byte[0]);
                }
                Err(_) => {
                    let _ = tx.send(Err("MP_TUNNEL_SPAWN:Failed reading handshake".to_owned()));
                    return;
                }
            }
        }
        if raw.last() == Some(&b'\r') {
            raw.pop();
        }
        let taken = std::mem::take(&mut *raw);
        let line = match String::from_utf8(taken) {
            Ok(text) => text,
            Err(err) => {
                drop(Zeroizing::new(err.into_bytes()));
                let _ = tx.send(Err("MP_TUNNEL_SPAWN:Invalid UTF-8 handshake".to_owned()));
                return;
            }
        };
        let _ = tx.send(Ok((line, reader)));
    });
    rx.recv_timeout(timeout)
        .map_err(|_| "MP_TUNNEL_SPAWN:Helper startup timed out".to_owned())?
}

fn spawn_heartbeat_writer(
    mut stdin: ChildStdin,
    stop: Arc<AtomicBool>,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        while !stop.load(Ordering::Acquire) {
            if stdin.write_all(b"hb\n").is_err() || stdin.flush().is_err() {
                break;
            }
            let started = Instant::now();
            while started.elapsed() < HEARTBEAT_INTERVAL {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                std::thread::sleep(HEARTBEAT_TICK);
            }
        }
    })
}

fn parse_ready_line(line: &str) -> Result<(u32, Option<u64>), String> {
    if let Some(rest) = line.strip_prefix("READY:") {
        let (pid_str, ct_str) = rest
            .split_once(':')
            .ok_or_else(|| "MP_TUNNEL_SPAWN:Malformed helper handshake".to_owned())?;
        let pid: u32 = pid_str
            .parse()
            .map_err(|_| "MP_TUNNEL_SPAWN:Invalid helper PID".to_owned())?;
        let ct: u64 = ct_str
            .parse()
            .map_err(|_| "MP_TUNNEL_SPAWN:Invalid helper timestamp".to_owned())?;
        if pid == 0 {
            return Err("MP_TUNNEL_SPAWN:Missing helper PID".to_owned());
        }
        return Ok((pid, (ct != 0).then_some(ct)));
    }
    if let Some(err) = line.strip_prefix("ERR:") {
        return Err(err.to_owned());
    }
    Err("MP_TUNNEL_SPAWN:Unexpected helper handshake".to_owned())
}

fn read_supervisor_ready_line<R: Read + Send + 'static>(
    mut reader: R,
    allow_test_banner: bool,
) -> Result<String, String> {
    if !allow_test_banner {
        return read_line_with_timeout(reader, HANDSHAKE_TIMEOUT, 512).map(|(line, _)| line);
    }
    let deadline = Instant::now() + HANDSHAKE_TIMEOUT;
    for _ in 0..8 {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("MP_TUNNEL_SPAWN:Helper startup timed out".to_owned());
        }
        let (line, next) = read_line_with_timeout(reader, remaining, 512)?;
        reader = next;
        if line.starts_with("READY:") || line.starts_with("ERR:") {
            return Ok(line);
        }
    }
    Err("MP_TUNNEL_SPAWN:Unexpected helper handshake".to_owned())
}

fn launch_supervised_with_target(
    supervisor_bin: &Path,
    supervisor_args: &[&str],
    id: &str,
    api_key: &str,
    credential: &str,
    assign_job: bool,
    heartbeat_timeout_ms: u64,
) -> Result<LaunchedSupervisedHelper, String> {
    let parent_pid = std::process::id();
    let parent_create_time = os::process_create_time(parent_pid).unwrap_or(0);
    let handshake = SupervisorHandshakeRef {
        parent_pid,
        parent_create_time,
        tunnel_id: id,
        api_key,
        credential,
        heartbeat_timeout_ms,
    };
    launch_supervised_payload(supervisor_bin, supervisor_args, &handshake, assign_job)
}

/// Spawns `supervisor_bin` inside a kill-on-close Job Object, sends one JSON
/// handshake line over stdin (never argv), waits for `READY:<pid>:<ct>` and
/// starts the parent heartbeat. Shared by every contained helper.
fn launch_supervised_payload<T: Serialize>(
    supervisor_bin: &Path,
    supervisor_args: &[&str],
    handshake: &T,
    assign_job: bool,
) -> Result<LaunchedSupervisedHelper, String> {
    let job = if assign_job {
        Some(
            os::WinJobObject::create_kill_on_close()
                .map_err(|_| "MP_TUNNEL_SPAWN:Cannot create Windows Job Object".to_owned())?,
        )
    } else {
        None
    };

    let mut supervisor = build_supervisor_command(supervisor_bin, supervisor_args)
        .spawn()
        .map_err(|_| "MP_TUNNEL_SPAWN:Could not start helper supervisor".to_owned())?;

    if let Some(job_ref) = job.as_ref() {
        if job_ref.assign_process(&supervisor).is_err() {
            let _ = supervisor.kill();
            let _ = supervisor.wait();
            return Err("MP_TUNNEL_SPAWN:Cannot contain helper in Job Object".to_owned());
        }
    }

    let supervisor_pid = supervisor.id();
    let supervisor_create_time = os::process_create_time(supervisor_pid).unwrap_or(0);
    let mut stdin = supervisor
        .stdin
        .take()
        .ok_or_else(|| "MP_TUNNEL_SPAWN:Missing supervisor stdin".to_owned())?;
    let stdout = supervisor
        .stdout
        .take()
        .ok_or_else(|| "MP_TUNNEL_SPAWN:Missing supervisor stdout".to_owned())?;

    let mut payload = Zeroizing::new(
        serde_json::to_string(handshake)
            .map_err(|_| "MP_TUNNEL_SPAWN:Cannot encode helper handshake".to_owned())?,
    );
    payload.push('\n');
    let write_res = stdin
        .write_all(payload.as_bytes())
        .and_then(|()| stdin.flush());
    drop(payload);
    if write_res.is_err() {
        drop(stdin);
        let _ = supervisor.kill();
        let _ = supervisor.wait();
        return Err("MP_TUNNEL_SPAWN:Could not send helper handshake".to_owned());
    }

    let ready_line = match read_supervisor_ready_line(
        stdout,
        cfg!(test) && supervisor_args.contains(&"--exact"),
    ) {
        Ok(line) => line,
        Err(error) => {
            drop(stdin);
            let _ = supervisor.kill();
            let _ = supervisor.wait();
            return Err(error);
        }
    };

    let (helper_pid, helper_create_time) = match parse_ready_line(&ready_line) {
        Ok(parsed) => parsed,
        Err(error) => {
            drop(stdin);
            let _ = supervisor.kill();
            let _ = supervisor.wait();
            return Err(error);
        }
    };

    let heartbeat_stop = Arc::new(AtomicBool::new(false));
    let heartbeat_thread = spawn_heartbeat_writer(stdin, heartbeat_stop.clone());
    Ok(LaunchedSupervisedHelper {
        supervisor,
        job,
        heartbeat_stop,
        heartbeat_thread,
        supervisor_pid,
        supervisor_create_time,
        helper_pid: Some(helper_pid),
        helper_create_time,
    })
}

fn launch_client(
    id: &str,
    api_key: &str,
    credential: &str,
) -> Result<(LaunchedSupervisedHelper, PathBuf, PathBuf), String> {
    // Verify the bundled binary before spawning the supervisor so missing/tampered
    // errors preserve the exact MP_TUNNEL_BINARY / MP_TUNNEL_INTEGRITY codes.
    let (helper_exe, _preflight_guard) = trusted_client_binary()?;
    drop(_preflight_guard);
    let supervisor_exe =
        std::env::current_exe().map_err(|_| "MP_TUNNEL_BINARY:Cannot locate app".to_owned())?;
    let launched = launch_supervised_with_target(
        &supervisor_exe,
        &[SUPERVISOR_FLAG],
        id,
        api_key,
        credential,
        true,
        HEARTBEAT_TIMEOUT_MS,
    )?;
    Ok((launched, supervisor_exe, helper_exe))
}

fn write_supervisor_error(stdout: &mut impl Write, message: &str) {
    let _ = writeln!(stdout, "ERR:{message}");
    let _ = stdout.flush();
}

/// Runs inside `mind-place.exe --hosted-tunnel-supervisor` (before Tauri initializes)
/// or inside the test fixture harness. Never reads secrets from CLI arguments or disk.
fn run_supervisor_loop<S, G>(spawn_child: S) -> i32
where
    S: FnOnce(&Path, &str, &str, &str) -> Result<(Child, G), String>,
{
    let mut stdout = std::io::stdout();
    let (raw_line, stdin_reader) =
        match read_line_with_timeout(std::io::stdin(), HANDSHAKE_TIMEOUT, 16 * 1024) {
            Ok(pair) => pair,
            Err(err) => {
                write_supervisor_error(&mut stdout, &err);
                return 1;
            }
        };
    let raw_line = Zeroizing::new(raw_line);
    let hs: SupervisorHandshake = match serde_json::from_str(&raw_line) {
        Ok(parsed) => parsed,
        Err(_) => {
            write_supervisor_error(&mut stdout, "MP_TUNNEL_SPAWN:Invalid supervisor handshake");
            return 1;
        }
    };
    drop(raw_line);

    let parent_pid = hs.parent_pid;
    let parent_create_time = hs.parent_create_time;
    let heartbeat_timeout_ms = hs.heartbeat_timeout_ms;

    if parent_pid == 0
        || !valid_tunnel_id(&hs.tunnel_id)
        || !valid_runtime_key(&hs.api_key)
        || hs.credential.is_empty()
        || !(200..=10_000).contains(&heartbeat_timeout_ms)
    {
        write_supervisor_error(&mut stdout, "MP_TUNNEL_CONFIG:Invalid tunnel configuration");
        return 1;
    }

    if !os::is_parent_alive(parent_pid, parent_create_time) {
        write_supervisor_error(&mut stdout, "MP_TUNNEL_SPAWN:Parent exited before launch");
        return 1;
    }

    // Private temporary file contains NO secrets: settings arrive via child environment.
    // Keeping this handle alive prevents accidental profile substitution on disk.
    let mut config = match tempfile::NamedTempFile::new() {
        Ok(file) => file,
        Err(_) => {
            write_supervisor_error(
                &mut stdout,
                "MP_TUNNEL_CONFIG:Cannot create isolated profile",
            );
            return 1;
        }
    };
    if config.write_all(b"config_version: 1\n").is_err() || config.as_file().sync_all().is_err() {
        write_supervisor_error(
            &mut stdout,
            "MP_TUNNEL_CONFIG:Cannot write isolated profile",
        );
        return 1;
    }

    let child_res = spawn_child(config.path(), &hs.tunnel_id, &hs.api_key, &hs.credential);
    drop(hs);

    let (child, _binary_guard) = match child_res {
        Ok(pair) => pair,
        Err(err) => {
            write_supervisor_error(&mut stdout, &err);
            return 1;
        }
    };

    let exit_code = supervise_child(
        child,
        stdout,
        stdin_reader,
        parent_pid,
        parent_create_time,
        heartbeat_timeout_ms,
    );
    drop(_binary_guard);
    drop(config);
    exit_code
}

/// MP-SEC-10 supervision shared by every helper this module contains (the
/// hosted tunnel-client and the MP-R1-WP08 Tailscale Funnel process): report
/// READY, then kill and reap the child on pipe EOF, a stale heartbeat or
/// parent exit. Runs inside the supervisor process, itself inside the
/// kill-on-close Job Object.
fn supervise_child<R: Read + Send + 'static>(
    mut child: Child,
    mut stdout: std::io::Stdout,
    mut stdin_reader: R,
    parent_pid: u32,
    parent_create_time: u64,
    heartbeat_timeout_ms: u64,
) -> i32 {
    let child_pid = child.id();
    let child_create_time = os::process_create_time(child_pid).unwrap_or(0);
    if writeln!(stdout, "READY:{child_pid}:{child_create_time}").is_err() || stdout.flush().is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return 1;
    }
    drop(stdout);

    let started = Instant::now();
    let last_hb_ms = Arc::new(AtomicU64::new(0));
    let pipe_closed = Arc::new(AtomicBool::new(false));
    let reader_last_hb = last_hb_ms.clone();
    let reader_closed = pipe_closed.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 64];
        loop {
            match stdin_reader.read(&mut buf) {
                Ok(0) | Err(_) => {
                    reader_closed.store(true, Ordering::Release);
                    break;
                }
                Ok(_) => {
                    let elapsed = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
                    reader_last_hb.store(elapsed, Ordering::Release);
                }
            }
        }
    });

    let mut exit_code = 1;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                exit_code = status.code().unwrap_or(1);
                break;
            }
            Ok(None) => {}
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
        }
        let elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        let stale_heartbeat =
            elapsed_ms.saturating_sub(last_hb_ms.load(Ordering::Acquire)) > heartbeat_timeout_ms;
        if pipe_closed.load(Ordering::Acquire)
            || stale_heartbeat
            || !os::is_parent_alive(parent_pid, parent_create_time)
        {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(HEARTBEAT_TICK);
    }
    exit_code
}

/// Entry point checked at the very top of `main()`. Returns `Some(exit_code)`
/// when invoked as the internal `--hosted-tunnel-supervisor`.
pub(crate) fn maybe_run_supervisor_from_args() -> Option<i32> {
    let mut args = std::env::args_os();
    let _exe = args.next();
    let flag = args.next();
    if args.next().is_some() {
        return None;
    }
    if flag.as_deref() == Some(OsStr::new(FUNNEL_SUPERVISOR_FLAG)) {
        return Some(run_funnel_supervisor());
    }
    if flag.as_deref() != Some(OsStr::new(SUPERVISOR_FLAG)) {
        return None;
    }
    let code = run_supervisor_loop(|config_path, tunnel_id, api_key, credential| {
        let (binary, guard) = trusted_client_binary()?;
        let child = build_client_command(binary, config_path, tunnel_id, api_key, credential)
            .spawn()
            .map_err(|_| "MP_TUNNEL_SPAWN:Could not start installed tunnel-client".to_owned())?;
        Ok((child, guard))
    });
    Some(code)
}

fn read_bounded_regular_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_STATE_FILE_BYTES {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

fn write_atomic_json<T: Serialize>(dir: &Path, filename: &str, value: &T) -> Result<(), String> {
    if fs::create_dir_all(dir).is_err() {
        return Err("MP_TUNNEL_STATE:Cannot prepare runtime state directory".into());
    }
    let target = dir.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&target) {
        if meta.file_type().is_symlink() {
            return Err("MP_TUNNEL_STATE:Refusing symlinked runtime state file".into());
        }
    }
    let encoded = serde_json::to_vec(value)
        .map_err(|_| "MP_TUNNEL_STATE:Cannot serialize runtime state".to_owned())?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)
        .map_err(|_| "MP_TUNNEL_STATE:Cannot stage runtime state".to_owned())?;
    temp.write_all(&encoded)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|_| "MP_TUNNEL_STATE:Cannot write runtime state".to_owned())?;
    temp.persist(&target)
        .map_err(|_| "MP_TUNNEL_STATE:Cannot commit runtime state".to_owned())?;
    Ok(())
}

fn remove_regular_file_if_present(path: &Path) {
    if let Ok(meta) = fs::symlink_metadata(path) {
        if meta.file_type().is_file() {
            let _ = fs::remove_file(path);
        }
    }
}

fn record_runtime_marker(data_dir: &Path, marker: &RuntimeMarker) -> Result<(), String> {
    write_atomic_json(data_dir, RUNTIME_MARKER_FILE, marker)
}

fn clear_runtime_marker_if_matches(data_dir: &Path, client_id: &str) {
    let path = data_dir.join(RUNTIME_MARKER_FILE);
    let matches = read_bounded_regular_json::<RuntimeMarker>(&path)
        .is_none_or(|marker| marker.client_id == client_id);
    if matches {
        remove_regular_file_if_present(&path);
    }
}

fn read_pending_revokes(data_dir: &Path) -> Vec<String> {
    let path = data_dir.join(PENDING_REVOKES_FILE);
    read_bounded_regular_json::<Vec<String>>(&path).unwrap_or_default()
}

fn queue_pending_revoke(data_dir: &Path, client_id: &str) {
    let mut ids = read_pending_revokes(data_dir);
    if !ids.iter().any(|existing| existing == client_id) {
        if ids.len() >= MAX_PENDING_REVOKES {
            ids.remove(0);
        }
        ids.push(client_id.to_owned());
        let _ = write_atomic_json(data_dir, PENDING_REVOKES_FILE, &ids);
    }
}

fn remove_from_pending_revokes(data_dir: &Path, removed: &[&str]) {
    let path = data_dir.join(PENDING_REVOKES_FILE);
    if fs::symlink_metadata(&path).is_err() {
        return;
    }
    let mut ids = read_pending_revokes(data_dir);
    ids.retain(|id| !removed.iter().any(|target| target == id));
    if ids.is_empty() {
        remove_regular_file_if_present(&path);
    } else {
        let _ = write_atomic_json(data_dir, PENDING_REVOKES_FILE, &ids);
    }
}

/// Sweeps orphaned Mind Place runtime markers and their processes without opening
/// the encrypted database. Safe to run while locked at startup.
fn sweep_runtime_marker_at_startup(data_dir: &Path) -> StartupSweepReport {
    sweep_marker_file(data_dir, RUNTIME_MARKER_FILE)
}

/// Shared marker sweep: terminates the recorded supervisor and helper only
/// when PID, creation time and image path all match, and queues a revocation
/// only when the marker names a credential (the Funnel marker never does).
fn sweep_marker_file(data_dir: &Path, marker_file: &str) -> StartupSweepReport {
    let mut report = StartupSweepReport::default();
    let marker_path = data_dir.join(marker_file);
    let Ok(meta) = fs::symlink_metadata(&marker_path) else {
        return report;
    };
    if !meta.file_type().is_file() {
        return report;
    }
    let Some(marker) = read_bounded_regular_json::<RuntimeMarker>(&marker_path) else {
        remove_regular_file_if_present(&marker_path);
        return report;
    };
    if marker.parent_pid != std::process::id()
        && os::is_process_alive(marker.parent_pid, marker.parent_create_time)
    {
        // Another live Mind Place desktop owns this helper; do not touch it.
        return report;
    }

    if marker.supervisor_pid > 0 {
        let sup_exe =
            (!marker.supervisor_exe.is_empty()).then(|| PathBuf::from(&marker.supervisor_exe));
        if os::terminate_verified_process(
            marker.supervisor_pid,
            (marker.supervisor_create_time != 0).then_some(marker.supervisor_create_time),
            sup_exe.as_deref(),
        ) {
            report.terminated_processes += 1;
        }
    }
    if let Some(helper_pid) = marker.helper_pid {
        let helper_exe = (!marker.helper_exe.is_empty()).then(|| PathBuf::from(&marker.helper_exe));
        if os::terminate_verified_process(
            helper_pid,
            marker.helper_create_time,
            helper_exe.as_deref(),
        ) {
            report.terminated_processes += 1;
        }
    }
    if !marker.client_id.is_empty() {
        queue_pending_revoke(data_dir, &marker.client_id);
        report.queued_revocations += 1;
    }
    remove_regular_file_if_present(&marker_path);
    report
}

/// Runs at desktop startup before unlock:
/// 1. Terminates any orphaned supervisor/helper recorded in `hosted-tunnel-runtime.json`.
/// 2. On Windows, terminates any unmarked orphaned `tunnel-client.exe` living in a
///    Mind Place directory (adjacent to `mind-place.exe`) whose parent is gone,
///    never touching Chat On Steroids or any unrelated client.
pub(crate) fn sweep_orphaned_helpers_at_startup(data_dir: &Path) -> StartupSweepReport {
    let mut report = sweep_runtime_marker_at_startup(data_dir);
    report.terminated_processes += os::sweep_unmarked_mind_place_tunnel_helpers();
    report.terminated_processes += sweep_funnel_marker_at_startup(data_dir);
    report
}

/// Pure predicate deciding whether a Windows `tunnel-client.exe` process belongs
/// to an orphaned Mind Place instance rather than Chat On Steroids or a live parent.
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
fn should_sweep_tunnel_candidate(
    exe_name: &str,
    pid: u32,
    current_pid: u32,
    parent_pid: u32,
    same_user_sid: bool,
    dir_has_mind_place_exe: bool,
    dir_has_cos_exe: bool,
    parent_alive_and_older: bool,
) -> bool {
    pid != 0
        && pid != current_pid
        && parent_pid != current_pid
        && exe_name.eq_ignore_ascii_case("tunnel-client.exe")
        && same_user_sid
        && dir_has_mind_place_exe
        && !dir_has_cos_exe
        && !parent_alive_and_older
}

pub(crate) fn active_client_id(state: &AppState) -> Option<String> {
    state
        .hosted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .map(|tunnel| tunnel.client_id.clone())
}

/// Revokes all orphaned ephemeral hosted tunnel credentials in `store`, excluding
/// `active_client_id` and any live sibling Mind Place instance's marker.
/// Never touches unrelated user/ChatGPT/CoS clients.
pub(crate) fn revoke_orphaned_credentials_in_store(
    store: &StateStore,
    data_dir: &Path,
    active_client_id: Option<&str>,
) -> Result<usize, String> {
    let mut exclude: Vec<String> = active_client_id.into_iter().map(str::to_owned).collect();
    let marker_path = data_dir.join(RUNTIME_MARKER_FILE);
    if let Some(marker) = read_bounded_regular_json::<RuntimeMarker>(&marker_path) {
        let marker_is_live_other = marker.parent_pid != std::process::id()
            && os::is_process_alive(marker.parent_pid, marker.parent_create_time);
        let marker_is_excluded = exclude.iter().any(|id| id == &marker.client_id);
        if marker_is_live_other {
            if !marker_is_excluded {
                exclude.push(marker.client_id);
            }
        } else if marker_is_excluded {
            // Active in-process tunnel owns this runtime marker; keep both intact.
        } else {
            if !marker.client_id.is_empty() {
                let _ = store
                    .revoke_client_if_active(&marker.client_id)
                    .map_err(|_| "MP_TUNNEL_REVOKE:Cannot revoke stale hosted client".to_owned())?;
            }
            remove_regular_file_if_present(&marker_path);
        }
    }

    let pending = read_pending_revokes(data_dir);
    let mut revoked_pending = Vec::new();
    let mut total_revoked = 0usize;
    for id in &pending {
        if exclude.iter().any(|live| live == id) {
            continue;
        }
        if store
            .revoke_client_if_active(id)
            .map_err(|_| "MP_TUNNEL_REVOKE:Cannot revoke stale hosted client".to_owned())?
        {
            total_revoked += 1;
        }
        revoked_pending.push(id.as_str());
    }

    let exclude_refs: Vec<&str> = exclude.iter().map(String::as_str).collect();
    let named_revoked = store
        .revoke_clients_by_display_name(CLIENT_NAME, &exclude_refs)
        .map_err(|_| "MP_TUNNEL_REVOKE:Cannot revoke stale hosted clients".to_owned())?;
    total_revoked += named_revoked.len();

    if !revoked_pending.is_empty() {
        remove_from_pending_revokes(data_dir, &revoked_pending);
    }
    Ok(total_revoked)
}

pub(crate) fn revoke_orphaned_credentials_for_vault(
    vault: &VaultCaptureStore,
    vault_root: &Path,
    data_dir: &Path,
    active_client_id: Option<&str>,
) -> Result<(), String> {
    if !vault_root.join("state.sqlite3").exists() {
        return Ok(());
    }
    match vault.open_state_store() {
        Ok(store) => {
            revoke_orphaned_credentials_in_store(&store, data_dir, active_client_id)?;
            Ok(())
        }
        Err(IndexError::State(StateError::MigrationRequired { .. })) => Ok(()),
        Err(error) => Err(format!("{}:{}", error.code(), error)),
    }
}

pub(crate) async fn revoke_orphaned_credentials_for_state(
    state: &AppState,
    lease: UnlockLease,
) -> Result<(), String> {
    let active_id = active_client_id(state);
    let data_dir = data_dir_from_state(state).to_path_buf();
    let security = state.security.clone();
    let vault = super::owner_vault(state);
    let state_path = state.state_path.clone();
    let db_path = if vault.is_some() {
        state.vault_root.join("state.sqlite3")
    } else {
        state_path.clone()
    };
    if !db_path.exists() {
        return Ok(());
    }
    tauri::async_runtime::spawn_blocking(move || {
        security
            .validate_lease(lease)
            .map_err(super::security_error)?;
        let store = open_state_with_busy_retry(&security, lease, || {
            super::open_owner_state(&vault, &state_path)
        })?;
        revoke_orphaned_credentials_in_store(&store, &data_dir, active_id.as_deref())?;
        security
            .validate_lease(lease)
            .map_err(super::security_error)?;
        Ok::<(), String>(())
    })
    .await
    .map_err(|_| "MP_TUNNEL_REVOKE:Authority unavailable".to_owned())??;
    Ok(())
}

fn open_state_with_busy_retry(
    security: &SecurityGate,
    lease: UnlockLease,
    mut open: impl FnMut() -> mind_place_index::Result<StateStore>,
) -> Result<StateStore, String> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        security
            .validate_lease(lease)
            .map_err(super::security_error)?;
        match open() {
            Ok(store) => return Ok(store),
            Err(IndexError::State(StateError::Busy)) => {
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err("MP_TUNNEL_REVOKE:Authority unavailable".to_owned());
                }
                std::thread::sleep(remaining.min(Duration::from_millis(25)));
            }
            Err(error) => return Err(format!("{}:{}", error.code(), error)),
        }
    }
}

fn revoke_ephemeral(state: &AppState, client_id: &str) -> Result<(), String> {
    let data_dir = data_dir_from_state(state);
    let revoked = super::open_owner_state(&super::owner_vault(state), &state.state_path)
        .ok()
        .and_then(|store| store.revoke_client_if_active(client_id).ok());
    if revoked.is_none() {
        // The persisted grant is not known to be revoked. Lock the entire
        // reader authority instead of leaving a still-valid hosted token.
        // Keep the pending revocation recorded so the next unlock revokes it.
        queue_pending_revoke(data_dir, client_id);
        // MP-9C: revoke under the Lock gate so it serializes with in-flight
        // owner forget commits (no caller holds this gate here).
        let _lock_authority = state
            .document_authority_gate
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        state.authority_ready.store(false, Ordering::Release);
        state.security.lock();
        drop(_lock_authority);
        state.mcp.lock().unwrap_or_else(|e| e.into_inner()).take();
        return Err("MP_TUNNEL_REVOKE:Authority unavailable; Mind Place locked".into());
    }
    clear_runtime_marker_if_matches(data_dir, client_id);
    remove_from_pending_revokes(data_dir, &[client_id]);
    Ok(())
}

/// The expected ID prevents an old monitor from closing a newly started tunnel.
/// Drop/kill the child before revoking its credential.
fn stop_client(state: &AppState, expected_id: Option<&str>) -> Result<(), String> {
    let previous = {
        let mut guard = state.hosted.lock().unwrap_or_else(|e| e.into_inner());
        if expected_id
            .is_some_and(|id| guard.as_ref().is_none_or(|current| current.client_id != id))
        {
            return Ok(());
        }
        guard.take()
    };
    if let Some(tunnel) = previous {
        let client_id = tunnel.client_id.clone();
        let marker_dir = tunnel.runtime_marker_dir.clone();
        drop(tunnel);
        let result = revoke_ephemeral(state, &client_id);
        if result.is_ok() {
            if let Some(dir) = marker_dir {
                clear_runtime_marker_if_matches(&dir, &client_id);
            }
        }
        return result;
    }
    Ok(())
}

pub(crate) fn stop_and_revoke(state: &AppState) -> Result<(), String> {
    stop_client(state, None)
}

/// No user status polling is required to revoke a dead helper's credential.
/// A matching client identity is mandatory so a stale monitor cannot kill a
/// later owner-approved session. This never calls the network.
fn watch_helper(state: AppState, expected_id: String) {
    std::thread::spawn(move || loop {
        std::thread::sleep(std::time::Duration::from_millis(250));
        let dead = {
            let mut guard = state.hosted.lock().unwrap_or_else(|e| e.into_inner());
            match guard.as_mut() {
                Some(tunnel) if tunnel.client_id == expected_id => !tunnel.running(),
                _ => break,
            }
        };
        if dead {
            let _ = stop_client(&state, Some(&expected_id));
            break;
        }
    });
}

pub(crate) fn is_active_client(state: &AppState, id: &str) -> bool {
    state
        .hosted
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|hosted| hosted.client_id == id)
}

#[tauri::command]
pub(super) fn get_hosted_tunnel_status(state: State<'_, AppState>) -> HostedTunnelStatus {
    if state.security.status().locked || !state.authority_ready.load(Ordering::Acquire) {
        return stopped();
    }
    let mut guard = state.hosted.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(tunnel) = guard.as_mut() {
        if tunnel.running() {
            return HostedTunnelStatus {
                running: true,
                tunnel_id: Some(tunnel.tunnel_id.clone()),
                connection_verified: false,
                packaged: true,
            };
        }
    }
    // A dead helper must not leave a live automatic read credential.
    let dead_id = guard.as_ref().map(|tunnel| tunnel.client_id.clone());
    drop(guard);
    if let Some(id) = dead_id {
        let _ = stop_client(&state, Some(&id));
    }
    stopped()
}

#[tauri::command]
pub(super) fn start_hosted_tunnel(
    state: State<'_, AppState>,
    tunnel_id: String,
    api_key: String,
    acknowledged_remote_access: bool,
) -> Result<HostedTunnelStatus, String> {
    let api_key = Zeroizing::new(api_key);
    let lease = begin_unlocked(&state)?;
    if !acknowledged_remote_access {
        return Err("MP_TUNNEL_CONSENT:Confirm remote read access first".into());
    }
    if !valid_tunnel_id(&tunnel_id) || !valid_runtime_key(&api_key) {
        return Err("MP_TUNNEL_CONFIG:Invalid tunnel ID or runtime API key".into());
    }
    let mut guard = state.hosted.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_some() {
        return Err("MP_TUNNEL_ACTIVE:Stop the previous tunnel first".into());
    }
    if state
        .mcp
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_none()
    {
        return Err("MP_TUNNEL_LOCAL:Start local MCP before starting the tunnel".into());
    }
    let data_dir = data_dir_from_state(&state).to_path_buf();
    let authority = super::open_owner_state(&super::owner_vault(&state), &state.state_path)
        .map_err(|_| "MP_TUNNEL_AUTHORITY:Cannot open authority".to_string())?;
    let _ = revoke_orphaned_credentials_in_store(&authority, &data_dir, None)?;
    let issued = ClientAuthority::new(&authority, &state.security)
        .issue_ephemeral_hosted_tunnel()
        .map_err(|_| "MP_TUNNEL_AUTHORITY:Cannot create read-only client".to_string())?;
    let client_id = issued.client.id.clone();
    let (launched, supervisor_exe, helper_exe) =
        match launch_client(&tunnel_id, &api_key, issued.credential()) {
            Ok(process) => process,
            Err(error) => {
                let _ = revoke_ephemeral(&state, &client_id);
                return Err(error);
            }
        };
    let parent_pid = std::process::id();
    let marker = RuntimeMarker {
        version: 1,
        parent_pid,
        parent_create_time: os::process_create_time(parent_pid).unwrap_or(0),
        supervisor_pid: launched.supervisor_pid,
        supervisor_create_time: launched.supervisor_create_time,
        supervisor_exe: supervisor_exe.display().to_string(),
        helper_pid: launched.helper_pid,
        helper_create_time: launched.helper_create_time,
        helper_exe: helper_exe.display().to_string(),
        client_id: client_id.clone(),
    };
    let tunnel = HostedTunnel {
        supervisor: launched.supervisor,
        job: launched.job,
        heartbeat_stop: launched.heartbeat_stop,
        heartbeat_thread: Some(launched.heartbeat_thread),
        client_id: client_id.clone(),
        tunnel_id: tunnel_id.clone(),
        runtime_marker_dir: Some(data_dir.clone()),
    };
    if let Err(error) = record_runtime_marker(&data_dir, &marker) {
        drop(tunnel);
        let _ = revoke_ephemeral(&state, &client_id);
        return Err(error);
    }
    if let Err(error) = finish_unlocked(&state, lease) {
        drop(tunnel);
        let _ = revoke_ephemeral(&state, &client_id);
        return Err(error);
    }
    *guard = Some(tunnel);
    drop(guard);
    watch_helper(state.inner().clone(), client_id);
    Ok(HostedTunnelStatus {
        running: true,
        tunnel_id: Some(tunnel_id),
        connection_verified: false,
        packaged: true,
    })
}

#[tauri::command]
pub(super) fn stop_hosted_tunnel(state: State<'_, AppState>) -> Result<HostedTunnelStatus, String> {
    let lease = begin_unlocked(&state)?;
    stop_and_revoke(&state)?;
    finish_unlocked(&state, lease)?;
    Ok(stopped())
}

// ---------------------------------------------------------------------------
// MP-R1-WP08 (MP-ADR-018 T14): the Tailscale Funnel process for the cloud-tier
// gateway runs under exactly the containment above: the same supervisor
// binary (`mind-place.exe --cloud-funnel-supervisor`), the same kill-on-close
// Job Object, the same stdin heartbeat and the same marker-based orphan
// sweep. The handshake carries no secret. The CLI is the owner-installed
// Tailscale client at its fixed install path, validated by
// `mind_place_integration::funnel::validate_cli`: no PATH search, no download,
// no shell. There is no unmarked sweep for `tailscale.exe`: the owner's own
// Tailscale processes are never touched.

const FUNNEL_SUPERVISOR_FLAG: &str = "--cloud-funnel-supervisor";
const FUNNEL_MARKER_FILE: &str = "cloud-funnel-runtime.json";

#[derive(Serialize, Deserialize)]
struct FunnelHandshake {
    parent_pid: u32,
    parent_create_time: u64,
    heartbeat_timeout_ms: u64,
    local_port: u16,
}

/// Program-files root that holds the owner's Tailscale install. Windows x64
/// is the qualified target; elsewhere the gateway reports "not installed".
pub(crate) fn tailscale_install_root() -> Option<PathBuf> {
    #[cfg(windows)]
    {
        ["ProgramW6432", "ProgramFiles"]
            .iter()
            .filter_map(std::env::var_os)
            .map(PathBuf::from)
            .find(|path| path.is_absolute())
    }
    #[cfg(not(windows))]
    {
        None
    }
}

pub(crate) fn trusted_tailscale_cli() -> Result<PathBuf, FunnelProblem> {
    let root = tailscale_install_root().ok_or(FunnelProblem::NotInstalled)?;
    funnel::validate_cli(&root)
}

/// Read-only handle that denies writers while the process runs.
fn open_shared_read(path: &Path) -> Result<File, String> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.share_mode(1); // FILE_SHARE_READ only.
    }
    options
        .open(path)
        .map_err(|_| "MP_FUNNEL_UNTRUSTED_INSTALL:Cannot open Tailscale".to_owned())
}

fn run_funnel_supervisor() -> i32 {
    let mut stdout = std::io::stdout();
    let (raw_line, stdin_reader) =
        match read_line_with_timeout(std::io::stdin(), HANDSHAKE_TIMEOUT, 4 * 1024) {
            Ok(pair) => pair,
            Err(err) => {
                write_supervisor_error(&mut stdout, &err);
                return 1;
            }
        };
    let Ok(hs) = serde_json::from_str::<FunnelHandshake>(&raw_line) else {
        write_supervisor_error(&mut stdout, "MP_FUNNEL_SPAWN:Invalid supervisor handshake");
        return 1;
    };
    if hs.parent_pid == 0
        || hs.local_port == 0
        || hs.local_port == mind_place_integration::mcp::MCP_PORT
        || !(200..=10_000).contains(&hs.heartbeat_timeout_ms)
    {
        write_supervisor_error(&mut stdout, "MP_FUNNEL_SPAWN:Invalid Funnel configuration");
        return 1;
    }
    if !os::is_parent_alive(hs.parent_pid, hs.parent_create_time) {
        write_supervisor_error(&mut stdout, "MP_FUNNEL_SPAWN:Parent exited before launch");
        return 1;
    }
    let cli = match trusted_tailscale_cli() {
        Ok(cli) => cli,
        Err(problem) => {
            write_supervisor_error(&mut stdout, &format!("{}:Tailscale unavailable", problem));
            return 1;
        }
    };
    let guard = match open_shared_read(&cli) {
        Ok(guard) => guard,
        Err(err) => {
            write_supervisor_error(&mut stdout, &err);
            return 1;
        }
    };
    let mut command = Command::new(&cli);
    command
        .args(funnel::funnel_args(hs.local_port))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let child = match command.spawn() {
        Ok(child) => child,
        Err(_) => {
            write_supervisor_error(
                &mut stdout,
                "MP_FUNNEL_SPAWN:Could not start Tailscale Funnel",
            );
            return 1;
        }
    };
    let code = supervise_child(
        child,
        stdout,
        stdin_reader,
        hs.parent_pid,
        hs.parent_create_time,
        hs.heartbeat_timeout_ms,
    );
    // A foreground Funnel entry should end with its process; remove it
    // explicitly as well (best effort, bounded).
    let _ = funnel::remove_our_funnel(&cli, hs.local_port);
    drop(guard);
    code
}

/// The running, contained Funnel process. Drop stops it.
pub(crate) struct ContainedFunnel {
    supervisor: Child,
    job: Option<os::WinJobObject>,
    heartbeat_stop: Arc<AtomicBool>,
    heartbeat_thread: Option<std::thread::JoinHandle<()>>,
    marker_dir: PathBuf,
    cli: PathBuf,
    local_port: u16,
    /// False once `stop_for_cleanup` hands the marker to a `FunnelCleanup`.
    clear_marker_on_drop: bool,
}

/// What is left after the Funnel process is stopped: our Funnel entry and the
/// runtime marker. `run` removes the entry first and only then the marker, so
/// if the app exits in between, the next start's sweep still finds the marker
/// and removes the entry.
pub(crate) struct FunnelCleanup {
    /// `None` when no marker was handed over (a launch that failed).
    marker: Option<(PathBuf, u32)>,
    cli: PathBuf,
    local_port: u16,
}

impl FunnelCleanup {
    /// Only our Funnel entry, for a launch that failed after the process may
    /// already have added it. The CLI path is revalidated here.
    pub(crate) fn entry_only(local_port: u16) -> Option<Self> {
        trusted_tailscale_cli().ok().map(|cli| Self {
            marker: None,
            cli,
            local_port,
        })
    }

    pub(crate) fn run(self) {
        let _ = funnel::remove_our_funnel(&self.cli, self.local_port);
        if let Some((dir, supervisor_pid)) = &self.marker {
            clear_funnel_marker_if_ours(dir, *supervisor_pid);
        }
    }
}

/// Removes the Funnel marker only if it still describes this supervisor, so a
/// newer session's marker is never removed.
fn clear_funnel_marker_if_ours(marker_dir: &Path, supervisor_pid: u32) {
    let marker = marker_dir.join(FUNNEL_MARKER_FILE);
    let ours = read_bounded_regular_json::<RuntimeMarker>(&marker)
        .is_none_or(|m| m.supervisor_pid == supervisor_pid);
    if ours {
        remove_regular_file_if_present(&marker);
    }
}

impl ContainedFunnel {
    /// Stops the process now and keeps the marker for the returned cleanup.
    pub(crate) fn stop_for_cleanup(mut self) -> FunnelCleanup {
        self.clear_marker_on_drop = false;
        let cleanup = FunnelCleanup {
            marker: Some((self.marker_dir.clone(), self.supervisor.id())),
            cli: self.cli.clone(),
            local_port: self.local_port,
        };
        drop(self);
        cleanup
    }
    pub(crate) fn running(&mut self) -> bool {
        matches!(self.supervisor.try_wait(), Ok(None))
    }
}

impl Drop for ContainedFunnel {
    fn drop(&mut self) {
        self.heartbeat_stop.store(true, Ordering::Release);
        if let Some(thread) = self.heartbeat_thread.take() {
            let _ = thread.join();
        }
        if let Some(job) = self.job.take() {
            job.terminate(1);
            drop(job);
        }
        let _ = self.supervisor.kill();
        let _ = self.supervisor.wait();
        if self.clear_marker_on_drop {
            clear_funnel_marker_if_ours(&self.marker_dir, self.supervisor.id());
        }
    }
}

/// Starts `tailscale funnel` (foreground) for `local_port` under the shared
/// containment and records the runtime marker for the orphan sweep.
pub(crate) fn launch_funnel(data_dir: &Path, local_port: u16) -> Result<ContainedFunnel, String> {
    let cli =
        trusted_tailscale_cli().map_err(|problem| format!("{problem}:Tailscale unavailable"))?;
    let supervisor_exe =
        std::env::current_exe().map_err(|_| "MP_FUNNEL_SPAWN:Cannot locate app".to_owned())?;
    let parent_pid = std::process::id();
    let parent_create_time = os::process_create_time(parent_pid).unwrap_or(0);
    let handshake = FunnelHandshake {
        parent_pid,
        parent_create_time,
        heartbeat_timeout_ms: HEARTBEAT_TIMEOUT_MS,
        local_port,
    };
    let launched =
        launch_supervised_payload(&supervisor_exe, &[FUNNEL_SUPERVISOR_FLAG], &handshake, true)?;
    let marker = RuntimeMarker {
        version: 1,
        parent_pid,
        parent_create_time,
        supervisor_pid: launched.supervisor_pid,
        supervisor_create_time: launched.supervisor_create_time,
        supervisor_exe: supervisor_exe.display().to_string(),
        helper_pid: launched.helper_pid,
        helper_create_time: launched.helper_create_time,
        helper_exe: cli.display().to_string(),
        client_id: String::new(),
    };
    let funnel = ContainedFunnel {
        supervisor: launched.supervisor,
        job: launched.job,
        heartbeat_stop: launched.heartbeat_stop,
        heartbeat_thread: Some(launched.heartbeat_thread),
        marker_dir: data_dir.to_path_buf(),
        cli,
        local_port,
        clear_marker_on_drop: true,
    };
    write_atomic_json(data_dir, FUNNEL_MARKER_FILE, &marker)?;
    Ok(funnel)
}

/// Startup: an orphaned Funnel marker (its parent is gone) means the process
/// may still serve. Terminate it (verified PID, creation time, image path)
/// and remove our Funnel entry in the background.
fn sweep_funnel_marker_at_startup(data_dir: &Path) -> usize {
    sweep_funnel_marker_with(data_dir, || {
        std::thread::spawn(|| {
            if let Ok(cli) = trusted_tailscale_cli() {
                let _ = funnel::remove_our_funnel(
                    &cli,
                    mind_place_integration::cloud_transport::CLOUD_GATEWAY_PORT,
                );
            }
        });
    })
}

fn sweep_funnel_marker_with(data_dir: &Path, remove_entry: impl FnOnce()) -> usize {
    let path = data_dir.join(FUNNEL_MARKER_FILE);
    if fs::symlink_metadata(&path).is_err() {
        return 0;
    }
    let Some(marker) = read_bounded_regular_json::<RuntimeMarker>(&path) else {
        remove_regular_file_if_present(&path);
        return 0;
    };
    let report = sweep_marker_file(data_dir, FUNNEL_MARKER_FILE);
    // Marker gone = it was orphaned (not a live sibling's): remove our entry.
    if fs::symlink_metadata(&path).is_err() && !marker.helper_exe.is_empty() {
        remove_entry();
    }
    report.terminated_processes
}

#[cfg(windows)]
mod os {
    use std::ffi::{c_void, OsString};
    use std::io;
    use std::mem::size_of;
    use std::os::windows::ffi::OsStringExt;
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
    use std::path::{Path, PathBuf};
    use std::process::Child;
    use windows_sys::Win32::Foundation::{
        LocalFree, FILETIME, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::Authorization::ConvertSidToStringSidW;
    use windows_sys::Win32::Security::{GetTokenInformation, TokenUser, TOKEN_QUERY, TOKEN_USER};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
        JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    };
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, GetProcessTimes, OpenProcess, OpenProcessToken,
        QueryFullProcessImageNameW, TerminateProcess, WaitForSingleObject, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE,
    };

    struct LocalAllocation(*mut c_void);
    impl Drop for LocalAllocation {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe { LocalFree(self.0) };
            }
        }
    }

    pub(super) struct WinJobObject(OwnedHandle);

    impl WinJobObject {
        pub(super) fn create_kill_on_close() -> io::Result<Self> {
            unsafe {
                let raw = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if raw.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let handle = OwnedHandle::from_raw_handle(raw as RawHandle);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                if SetInformationJobObject(
                    handle.as_raw_handle() as HANDLE,
                    JobObjectExtendedLimitInformation,
                    (&raw const info).cast(),
                    size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(handle))
            }
        }

        pub(super) fn assign_process(&self, child: &Child) -> io::Result<()> {
            unsafe {
                if AssignProcessToJobObject(
                    self.0.as_raw_handle() as HANDLE,
                    child.as_raw_handle() as HANDLE,
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            }
        }

        pub(super) fn terminate(&self, exit_code: u32) {
            unsafe {
                let _ = TerminateJobObject(self.0.as_raw_handle() as HANDLE, exit_code);
            }
        }
    }

    impl Drop for WinJobObject {
        fn drop(&mut self) {
            self.terminate(1);
        }
    }

    fn filetime_to_u64(ft: FILETIME) -> u64 {
        ((ft.dwHighDateTime as u64) << 32) | (ft.dwLowDateTime as u64)
    }

    fn open_process_checked(access: u32, pid: u32) -> Option<OwnedHandle> {
        if pid == 0 {
            return None;
        }
        unsafe {
            let raw = OpenProcess(access, 0, pid);
            if raw.is_null() {
                None
            } else {
                Some(OwnedHandle::from_raw_handle(raw as RawHandle))
            }
        }
    }

    fn process_create_time_from_handle(handle: &OwnedHandle) -> Option<u64> {
        unsafe {
            let mut created = std::mem::zeroed::<FILETIME>();
            let mut exit = std::mem::zeroed::<FILETIME>();
            let mut kernel = std::mem::zeroed::<FILETIME>();
            let mut user = std::mem::zeroed::<FILETIME>();
            if GetProcessTimes(
                handle.as_raw_handle() as HANDLE,
                &mut created,
                &mut exit,
                &mut kernel,
                &mut user,
            ) == 0
            {
                return None;
            }
            Some(filetime_to_u64(created))
        }
    }

    pub(super) fn process_create_time(pid: u32) -> Option<u64> {
        let handle = open_process_checked(PROCESS_QUERY_LIMITED_INFORMATION, pid)?;
        process_create_time_from_handle(&handle)
    }

    fn process_image_path_from_handle(handle: &OwnedHandle) -> Option<PathBuf> {
        let mut buf = vec![0u16; 4096];
        let mut len = buf.len() as u32;
        unsafe {
            if QueryFullProcessImageNameW(
                handle.as_raw_handle() as HANDLE,
                PROCESS_NAME_WIN32,
                buf.as_mut_ptr(),
                &mut len,
            ) == 0
            {
                return None;
            }
        }
        Some(PathBuf::from(OsString::from_wide(&buf[..len as usize])))
    }

    fn handle_user_sid(process: HANDLE) -> Option<String> {
        unsafe {
            let mut raw_token = std::ptr::null_mut();
            if OpenProcessToken(process, TOKEN_QUERY, &mut raw_token) == 0 {
                return None;
            }
            let token = OwnedHandle::from_raw_handle(raw_token as RawHandle);
            let mut required = 0u32;
            GetTokenInformation(
                token.as_raw_handle() as HANDLE,
                TokenUser,
                std::ptr::null_mut(),
                0,
                &mut required,
            );
            if required == 0 || required > 4096 {
                return None;
            }
            let mut buffer = vec![0usize; (required as usize).div_ceil(size_of::<usize>())];
            if GetTokenInformation(
                token.as_raw_handle() as HANDLE,
                TokenUser,
                buffer.as_mut_ptr().cast(),
                required,
                &mut required,
            ) == 0
            {
                return None;
            }
            let token_user = &*buffer.as_ptr().cast::<TOKEN_USER>();
            let mut sid = std::ptr::null_mut();
            if ConvertSidToStringSidW(token_user.User.Sid, &mut sid) == 0 {
                return None;
            }
            let _alloc = LocalAllocation(sid.cast());
            let len = (0..256).take_while(|&i| *sid.add(i) != 0).count();
            if len == 256 {
                return None;
            }
            String::from_utf16(std::slice::from_raw_parts(sid, len)).ok()
        }
    }

    fn current_user_sid() -> Option<String> {
        unsafe { handle_user_sid(GetCurrentProcess()) }
    }

    pub(super) fn is_process_alive(pid: u32, expected_create_time: u64) -> bool {
        let Some(handle) =
            open_process_checked(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_SYNCHRONIZE, pid)
        else {
            return false;
        };
        unsafe {
            if WaitForSingleObject(handle.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 {
                return false;
            }
        }
        if expected_create_time != 0 {
            return process_create_time_from_handle(&handle) == Some(expected_create_time);
        }
        true
    }

    pub(super) fn is_parent_alive(parent_pid: u32, parent_create_time: u64) -> bool {
        is_process_alive(parent_pid, parent_create_time)
    }

    fn exe_paths_match(actual: &Path, expected: &Path) -> bool {
        if let (Ok(a), Ok(e)) = (
            std::fs::canonicalize(actual),
            std::fs::canonicalize(expected),
        ) {
            return a == e;
        }
        actual
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.to_string_lossy())
    }

    pub(super) fn terminate_verified_process(
        pid: u32,
        expected_create_time: Option<u64>,
        expected_exe: Option<&Path>,
    ) -> bool {
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        let Some(handle) = open_process_checked(
            PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_TERMINATE | PROCESS_SYNCHRONIZE,
            pid,
        ) else {
            return false;
        };
        unsafe {
            if WaitForSingleObject(handle.as_raw_handle() as HANDLE, 0) == WAIT_OBJECT_0 {
                return false;
            }
        }
        if let Some(expected_ct) = expected_create_time.filter(|ct| *ct != 0) {
            if process_create_time_from_handle(&handle) != Some(expected_ct) {
                return false;
            }
        }
        if let Some(expected_path) = expected_exe {
            let Some(actual_path) = process_image_path_from_handle(&handle) else {
                return false;
            };
            if !exe_paths_match(&actual_path, expected_path) {
                return false;
            }
        }
        unsafe {
            if TerminateProcess(handle.as_raw_handle() as HANDLE, 1) == 0 {
                return false;
            }
            let _ = WaitForSingleObject(handle.as_raw_handle() as HANDLE, 2_000);
        }
        true
    }

    fn is_real_regular_file(path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.file_type().is_file() && !meta.file_type().is_symlink())
    }

    fn is_real_directory(path: &Path) -> bool {
        std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.file_type().is_dir() && !meta.file_type().is_symlink())
    }

    pub(super) fn is_mind_place_only_helper_dir(dir: &Path) -> bool {
        is_real_directory(dir)
            && is_real_regular_file(&dir.join("mind-place.exe"))
            && std::fs::symlink_metadata(dir.join("cos.exe")).is_err()
            && std::fs::symlink_metadata(dir.join("chat-on-steroids.exe")).is_err()
    }

    pub(super) fn sweep_unmarked_mind_place_tunnel_helpers() -> usize {
        let Some(my_sid) = current_user_sid() else {
            return 0;
        };
        let my_pid = std::process::id();
        let snapshot = unsafe {
            let raw = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if raw == INVALID_HANDLE_VALUE || raw.is_null() {
                return 0;
            }
            OwnedHandle::from_raw_handle(raw as RawHandle)
        };

        let mut entries = Vec::new();
        let mut active_pids = std::collections::HashSet::new();
        unsafe {
            let mut pe = PROCESSENTRY32W {
                dwSize: size_of::<PROCESSENTRY32W>() as u32,
                ..std::mem::zeroed()
            };
            if Process32FirstW(snapshot.as_raw_handle() as HANDLE, &mut pe) == 0 {
                return 0;
            }
            loop {
                let len = pe
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(pe.szExeFile.len());
                let exe = String::from_utf16_lossy(&pe.szExeFile[..len]);
                active_pids.insert(pe.th32ProcessID);
                if exe.eq_ignore_ascii_case("tunnel-client.exe") {
                    entries.push((pe.th32ProcessID, pe.th32ParentProcessID, exe));
                }
                if Process32NextW(snapshot.as_raw_handle() as HANDLE, &mut pe) == 0 {
                    break;
                }
            }
        }

        let mut terminated = 0usize;
        for (pid, parent_pid, exe_name) in entries {
            let Some(handle) = open_process_checked(PROCESS_QUERY_LIMITED_INFORMATION, pid) else {
                continue;
            };
            let same_sid =
                handle_user_sid(handle.as_raw_handle() as HANDLE).is_some_and(|sid| sid == my_sid);
            let Some(child_ct) = process_create_time_from_handle(&handle) else {
                continue;
            };
            let Some(image_path) = process_image_path_from_handle(&handle) else {
                continue;
            };
            let Some(dir) = image_path.parent() else {
                continue;
            };
            let has_mp = is_mind_place_only_helper_dir(dir);
            let has_cos = std::fs::symlink_metadata(dir.join("cos.exe")).is_ok()
                || std::fs::symlink_metadata(dir.join("chat-on-steroids.exe")).is_ok();
            let parent_alive_and_older = active_pids.contains(&parent_pid)
                && process_create_time(parent_pid).is_some_and(|pt| pt <= child_ct);
            if super::should_sweep_tunnel_candidate(
                &exe_name,
                pid,
                my_pid,
                parent_pid,
                same_sid,
                has_mp,
                has_cos,
                parent_alive_and_older,
            ) && terminate_verified_process(pid, Some(child_ct), Some(&image_path))
            {
                terminated += 1;
            }
        }
        terminated
    }
}

#[cfg(not(windows))]
mod os {
    use std::io;
    use std::path::Path;
    use std::process::Child;

    pub(super) struct WinJobObject;
    impl WinJobObject {
        pub(super) fn create_kill_on_close() -> io::Result<Self> {
            Ok(Self)
        }
        pub(super) fn assign_process(&self, _child: &Child) -> io::Result<()> {
            Ok(())
        }
        pub(super) fn terminate(&self, _exit_code: u32) {}
    }

    #[cfg(target_os = "linux")]
    fn linux_stat_state_and_start(pid: u32) -> Option<(char, u64)> {
        let text = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let rparen = text.rfind(')')?;
        let rest = text.get(rparen + 2..)?;
        let mut fields = rest.split_whitespace();
        let state = fields.next()?.chars().next()?;
        let start = fields.nth(18)?.parse::<u64>().ok()?;
        Some((state, start))
    }

    pub(super) fn process_create_time(pid: u32) -> Option<u64> {
        if pid == 0 {
            return None;
        }
        #[cfg(target_os = "linux")]
        {
            linux_stat_state_and_start(pid)
                .and_then(|(state, start)| (state != 'Z' && state != 'X').then_some(start))
        }
        #[cfg(not(target_os = "linux"))]
        {
            if unsafe { libc::kill(pid as libc::pid_t, 0) } == 0 {
                Some(1)
            } else {
                None
            }
        }
    }

    pub(super) fn is_process_alive(pid: u32, expected_create_time: u64) -> bool {
        if pid == 0 {
            return false;
        }
        #[cfg(target_os = "linux")]
        if let Some((state, start)) = linux_stat_state_and_start(pid) {
            if state == 'Z' || state == 'X' {
                return false;
            }
            if expected_create_time != 0 && start != expected_create_time {
                return false;
            }
            return true;
        }
        let _ = expected_create_time;
        unsafe { libc::kill(pid as libc::pid_t, 0) == 0 }
    }

    pub(super) fn is_parent_alive(parent_pid: u32, parent_create_time: u64) -> bool {
        let ppid_matches = unsafe { libc::getppid() } == parent_pid as libc::pid_t;
        ppid_matches && is_process_alive(parent_pid, parent_create_time)
    }

    pub(super) fn terminate_verified_process(
        pid: u32,
        expected_create_time: Option<u64>,
        expected_exe: Option<&Path>,
    ) -> bool {
        if pid == 0 || pid == std::process::id() {
            return false;
        }
        if let Some(expected_ct) = expected_create_time.filter(|ct| *ct != 0) {
            if process_create_time(pid) != Some(expected_ct) {
                return false;
            }
        }
        if let Some(expected_path) = expected_exe {
            if let Ok(actual) = std::fs::read_link(format!("/proc/{pid}/exe")) {
                if let (Ok(a), Ok(e)) = (
                    std::fs::canonicalize(&actual),
                    std::fs::canonicalize(expected_path),
                ) {
                    if a != e {
                        return false;
                    }
                }
            }
        }
        if unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) } != 0 {
            return false;
        }
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if !is_process_alive(pid, expected_create_time.unwrap_or(0)) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        !is_process_alive(pid, expected_create_time.unwrap_or(0))
    }

    pub(super) fn sweep_unmarked_mind_place_tunnel_helpers() -> usize {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::{
        should_sweep_tunnel_candidate, valid_runtime_key, valid_tunnel_id, HEADER_REF, MCP_ORIGIN,
    };

    fn test_app_state(
        dir: &Path,
        db_path: PathBuf,
        security: mind_place_security::SecurityGate,
        hosted: Option<super::HostedTunnel>,
    ) -> super::AppState {
        super::AppState {
            store: Some(mind_place_archive::ArchiveStore::open(dir.join("archive-v1")).unwrap()),
            archive_root: dir.join("archive-v1"),
            vault_root: dir.join("encrypted-vault-v1"),
            pending_vault: std::sync::Arc::new(std::sync::Mutex::new(None)),
            vault: std::sync::Arc::new(std::sync::Mutex::new(None)),
            native_capture: std::sync::Arc::new(std::sync::Mutex::new(None)),
            security,
            owner_unlock_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            shutdown_requested: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            state_path: db_path,
            index_path: dir.join("index.sqlite3"),
            archive_index_write_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            authority_ready: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            document_authority_gate: std::sync::Arc::new(std::sync::Mutex::new(())),
            document_refresh: std::sync::Arc::new(crate::DocumentRefreshRegistry::default()),
            mcp: std::sync::Arc::new(std::sync::Mutex::new(None)),
            hosted: std::sync::Arc::new(std::sync::Mutex::new(hosted)),
            gateway: std::sync::Arc::new(std::sync::Mutex::new(None)),
            gateway_oauth: std::sync::Arc::new(std::sync::Mutex::new(None)),
            gateway_sessions: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            running_import: std::sync::Arc::new(std::sync::Mutex::new(None)),
            picking_dialog: crate::import_commands::PickingDialog::default(),
            forget_intents: crate::forget_commands::ForgetIntents::default(),
            extension_path: dir.join("extension"),
            host_path: dir.join("host"),
            legacy_path: dir.join("legacy"),
        }
    }

    use std::path::{Path, PathBuf};

    #[test]
    #[cfg(windows)]
    fn phase_3f_rejects_tampered_adjacent_helper() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("tunnel-client.exe"),
            b"not the official executable",
        )
        .unwrap();
        assert!(super::adjacent_client_binary(dir.path()).is_err());
    }

    #[test]
    #[cfg(windows)]
    fn phase_3f_pinned_helper_is_accepted_and_locked_against_replacement() {
        let dir = tempfile::tempdir().unwrap();
        assert!(super::adjacent_client_binary(dir.path()).is_err());
        // Cargo's test executable lives in debug/deps; the real app is in debug.
        let staged = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/debug");
        let (official, _guard) = super::adjacent_client_binary(&staged).unwrap();
        let copy = dir.path().join("tunnel-client.exe");
        std::fs::copy(official, &copy).unwrap();
        let (_, guard) = super::adjacent_client_binary(dir.path()).unwrap();
        let version = std::process::Command::new(&copy)
            .arg("--version")
            .output()
            .unwrap();
        assert!(version.status.success());
        assert!(String::from_utf8_lossy(&version.stdout).contains("0.0.16"));
        assert!(std::fs::OpenOptions::new().write(true).open(&copy).is_err());
        drop(guard);
        // Same-size corruption must be detected by digest, not only metadata.
        let mut altered = std::fs::OpenOptions::new().write(true).open(&copy).unwrap();
        std::io::Write::write_all(&mut altered, b"bad-image").unwrap();
        drop(altered);
        assert!(super::adjacent_client_binary(dir.path()).is_err());
    }

    #[test]
    fn accepts_only_documented_tunnel_identifiers() {
        assert!(valid_tunnel_id(&format!("tunnel_{}", "a".repeat(32))));
        assert!(valid_tunnel_id(&format!("tunnel_ab12_{}", "9".repeat(32))));
        for invalid in [
            "tunnel_test",
            "tunnel_",
            "tunnel_AA",
            "tunnel_abc_123",
            "tunnel_ab12_1111",
            "../tunnel",
            "tunnel_abc\n",
            "tunnel_ABC",
        ] {
            assert!(!valid_tunnel_id(invalid), "{invalid}");
        }
    }

    #[test]
    fn runtime_key_cannot_contain_shell_or_header_controls() {
        assert!(valid_runtime_key("sk-proj_long_runtime_key"));
        for invalid in [
            "sk-short",
            "Bearer abcdefghijklmnop",
            "sk-key\r\ninjected: true",
            "sk-hello world123",
        ] {
            assert!(!valid_runtime_key(invalid));
        }
    }

    #[test]
    fn bridge_configuration_is_loopback_only_and_secret_indirect() {
        assert_eq!(MCP_ORIGIN, "http://127.0.0.1:43731/mcp");
        assert_eq!(HEADER_REF, "Authorization: env:MIND_PLACE_HOSTED_BEARER");
        assert!(!HEADER_REF.contains("mpc_v1_"));
    }

    #[test]
    fn subprocess_argv_has_no_runtime_key_or_archive_token() {
        let key = "sk-proj_private_example_key_123";
        let credential = "mpc_v1_private_example";
        let command = super::build_client_command(
            std::path::PathBuf::from("tunnel-client"),
            std::path::Path::new("isolated-runtime.yaml"),
            &format!("tunnel_{}", "a".repeat(32)),
            key,
            credential,
        );
        let argv = command
            .get_args()
            .map(|s| s.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert_eq!(argv[0], "run");
        assert_eq!(argv[1], "--config");
        assert_eq!(argv[2], "isolated-runtime.yaml");
        // Bundled tunnel-client v0.0.16 exits before polling if warn level
        // is supplied without an explicit supported log format.
        assert!(argv.contains(&"--log.level=warn".to_string()));
        assert!(argv.contains(&"--log.format=struct-text".to_string()));
        assert!(argv
            .iter()
            .all(|part| !part.contains(key) && !part.contains(credential)));
        let env = command
            .get_envs()
            .filter_map(|(k, v)| {
                v.map(|v| {
                    (
                        k.to_string_lossy().to_string(),
                        v.to_string_lossy().to_string(),
                    )
                })
            })
            .collect::<std::collections::HashMap<_, _>>();
        assert_eq!(
            env.get("CONTROL_PLANE_API_KEY").map(String::as_str),
            Some(key)
        );
        assert_eq!(
            env.get("MIND_PLACE_HOSTED_BEARER").map(String::as_str),
            Some("Bearer mpc_v1_private_example")
        );
        assert_eq!(
            env.get("MCP_SERVER_URL").map(String::as_str),
            Some(MCP_ORIGIN)
        );
        assert_eq!(
            env.get("MCP_EXTRA_HEADERS").map(String::as_str),
            Some(HEADER_REF)
        );
        assert_eq!(
            env.get("MCP_DISCOVERY_EXTRA_HEADERS").map(String::as_str),
            Some(HEADER_REF)
        );
        assert_eq!(
            env.get("HEALTH_LISTEN_ADDR").map(String::as_str),
            Some("127.0.0.1:0")
        );
        for denied in [
            "OPENAI_ADMIN_KEY",
            "HARPOON_TARGETS",
            "TUNNEL_CLIENT_PROFILE",
        ] {
            assert!(command
                .get_envs()
                .any(|(key, value)| key == denied && value.is_none()));
        }
    }

    #[test]
    #[ignore = "Only launched as a short-lived subprocess fixture"]
    fn phase_3e_exited_mock_helper() {
        // Intentionally exits at once. Does not connect to OpenAI or bind a socket.
    }

    #[test]
    #[ignore = "Only launched as a sleeping subprocess fixture"]
    fn mp_sec_10_sleeping_mock_helper() {
        // Stays alive until terminated by Job Object, supervisor heartbeat, or orphan sweep.
        for _ in 0..300 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    #[test]
    fn mp_r1_wp08_funnel_handshake_carries_no_secret_or_hostname() {
        let handshake = super::FunnelHandshake {
            parent_pid: 1,
            parent_create_time: 2,
            heartbeat_timeout_ms: super::HEARTBEAT_TIMEOUT_MS,
            local_port: mind_place_integration::cloud_transport::CLOUD_GATEWAY_PORT,
        };
        let value = serde_json::to_value(&handshake).unwrap();
        let mut keys: Vec<_> = value.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "heartbeat_timeout_ms",
                "local_port",
                "parent_create_time",
                "parent_pid"
            ]
        );
        let args = mind_place_integration::funnel::funnel_args(handshake.local_port);
        assert!(!args.iter().any(|a| a == "--bg"));
        assert!(args
            .iter()
            .all(|a| !a.contains("ts.net") && !a.contains("mpg_")));
        assert_ne!(handshake.local_port, mind_place_integration::mcp::MCP_PORT);
    }

    /// Review fix (#248 P1.3): a stopped session's cleanup removes the
    /// Funnel marker only if it still describes that session's supervisor,
    /// so a newer session's marker survives a late cleanup.
    #[test]
    fn mp_r1_wp08_funnel_cleanup_never_removes_a_newer_marker() {
        let dir = tempfile::tempdir().unwrap();
        let marker = |supervisor_pid: u32| super::RuntimeMarker {
            version: 1,
            parent_pid: std::process::id(),
            parent_create_time: 0,
            supervisor_pid,
            supervisor_create_time: 0,
            supervisor_exe: String::new(),
            helper_pid: None,
            helper_create_time: None,
            helper_exe: String::new(),
            client_id: String::new(),
        };
        let path = dir.path().join(super::FUNNEL_MARKER_FILE);
        super::write_atomic_json(dir.path(), super::FUNNEL_MARKER_FILE, &marker(222)).unwrap();
        super::clear_funnel_marker_if_ours(dir.path(), 111);
        assert!(path.exists(), "a newer session's marker is kept");
        super::clear_funnel_marker_if_ours(dir.path(), 222);
        assert!(!path.exists(), "our own marker is removed");
    }

    #[test]
    fn mp_r1_wp08_funnel_orphan_sweep_terminates_helper_and_queues_no_revocation() {
        let dir = tempfile::tempdir().unwrap();
        let exe = std::env::current_exe().unwrap();
        let mut orphan = std::process::Command::new(&exe)
            .args([
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_sleeping_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let orphan_pid = orphan.id();
        let orphan_ct = super::os::process_create_time(orphan_pid).unwrap_or(0);
        let mut dead_parent = std::process::Command::new(&exe)
            .args([
                "--exact",
                "hosted_tunnel::tests::phase_3e_exited_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead_parent_pid = dead_parent.id();
        let dead_parent_ct = super::os::process_create_time(dead_parent_pid).unwrap_or(0);
        assert!(dead_parent.wait().unwrap().success());
        super::write_atomic_json(
            dir.path(),
            super::FUNNEL_MARKER_FILE,
            &super::RuntimeMarker {
                version: 1,
                parent_pid: dead_parent_pid,
                parent_create_time: dead_parent_ct,
                supervisor_pid: 0,
                supervisor_create_time: 0,
                supervisor_exe: String::new(),
                helper_pid: Some(orphan_pid),
                helper_create_time: (orphan_ct != 0).then_some(orphan_ct),
                helper_exe: exe.display().to_string(),
                client_id: String::new(),
            },
        )
        .unwrap();
        let mut removed = false;
        let terminated = super::sweep_funnel_marker_with(dir.path(), || removed = true);
        assert_eq!(terminated, 1);
        assert!(removed, "our Funnel entry is removed after an orphan sweep");
        assert!(!dir.path().join(super::FUNNEL_MARKER_FILE).exists());
        assert!(!dir.path().join(super::PENDING_REVOKES_FILE).exists());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut exited = false;
        while std::time::Instant::now() < deadline {
            if orphan.try_wait().unwrap().is_some() {
                exited = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        if !exited {
            let _ = orphan.kill();
        }
        assert!(exited, "orphaned Funnel helper must be terminated");
        // No marker: nothing to do, nothing removed.
        let mut called = false;
        assert_eq!(
            super::sweep_funnel_marker_with(dir.path(), || called = true),
            0
        );
        assert!(!called);
    }

    #[test]
    #[ignore = "Only launched as a supervisor subprocess fixture"]
    fn mp_sec_10_supervisor_fixture() {
        use std::io::Write;
        // Separate libtest's "--nocapture" header line from the strict READY: line.
        println!();
        let _ = std::io::stdout().flush();
        let code = super::run_supervisor_loop(|_config_path, _tunnel_id, _api_key, _credential| {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "hosted_tunnel::tests::mp_sec_10_sleeping_mock_helper",
                    "--ignored",
                ])
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .map_err(|_| "MP_TUNNEL_SPAWN:Mock child failed".to_owned())?;
            let guard = std::fs::File::open(std::env::current_exe().unwrap())
                .map_err(|_| "MP_TUNNEL_BINARY:Mock guard failed".to_owned())?;
            Ok((child, guard))
        });
        std::process::exit(code);
    }

    #[test]
    #[ignore = "Only launched as a mock parent subprocess fixture"]
    fn mp_sec_10_mock_parent_fixture() {
        use std::io::Write;
        let assign_job = std::env::var("MP_SEC10_TEST_ASSIGN_JOB").as_deref() != Ok("0");
        let exe = std::env::current_exe().unwrap();
        let launched = super::launch_supervised_with_target(
            &exe,
            &[
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_supervisor_fixture",
                "--ignored",
                "--nocapture",
            ],
            &format!("tunnel_{}", "d".repeat(32)),
            "sk-proj_mock_parent_key_123",
            "mpc_v1_mock_parent_token",
            assign_job,
            super::HEARTBEAT_TIMEOUT_MS,
        )
        .unwrap();
        let helper_pid = launched.helper_pid.unwrap();
        let helper_ct = launched.helper_create_time.unwrap_or(0);
        println!(
            "\nMOCK_PARENT_READY:{}:{}:{}:{}",
            launched.supervisor_pid, launched.supervisor_create_time, helper_pid, helper_ct
        );
        std::io::stdout().flush().unwrap();
        // Wait until the test harness force-kills this parent process (Drop must NOT run).
        let _keep_launched = launched;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(10));
        }
    }

    #[test]
    fn phase_3e_detects_unexpected_helper_exit_without_reporting_remote_connection() {
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hosted_tunnel::tests::phase_3e_exited_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut hosted = super::HostedTunnel {
            supervisor: child,
            job: None,
            heartbeat_stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            heartbeat_thread: None,
            client_id: "client:v1:simulated".into(),
            tunnel_id: format!("tunnel_{}", "a".repeat(32)),
            runtime_marker_dir: None,
        };
        assert!(hosted.supervisor.wait().unwrap().success());
        assert!(
            !hosted.running(),
            "dead helper must be reaped by status polling"
        );
        let status = super::stopped();
        assert!(!status.running);
        assert!(!status.connection_verified);
        assert!(status.tunnel_id.is_none());
        // Drop also reaps/kills the child and cannot restart it.
        drop(hosted);
    }

    #[test]
    fn phase_3e_watchdog_revokes_crashed_helpers_read_identity_without_ui_poll() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.sqlite3");
        let db = mind_place_state::StateStore::open(&state_path).unwrap();
        let security =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"phase-3e-test-secret").unwrap();
        let issued = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue(
                "Crash-only hosted identity",
                &[mind_place_state::ClientCapability::Read],
            )
            .unwrap();
        let id = issued.client.id.clone();
        let credential = issued.credential().to_owned();
        let child = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hosted_tunnel::tests::phase_3e_exited_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let hosted = super::HostedTunnel {
            supervisor: child,
            job: None,
            heartbeat_stop: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            heartbeat_thread: None,
            client_id: id,
            tunnel_id: format!("tunnel_{}", "c".repeat(32)),
            runtime_marker_dir: None,
        };
        let state = test_app_state(dir.path(), state_path, security.clone(), Some(hosted));
        super::watch_helper(state.clone(), issued.client.id.clone());
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            let stopped = state.hosted.lock().unwrap().is_none();
            let revoked = mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(&credential, mind_place_state::ClientCapability::Read)
                .is_err();
            if stopped && revoked {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(
            state.hosted.lock().unwrap().is_none(),
            "crashed helper was not reaped"
        );
        assert!(
            mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(&credential, mind_place_state::ClientCapability::Read)
                .is_err(),
            "orphan hosted credential retained read access after helper exit"
        );
    }

    #[test]
    fn phase_3e_helper_cannot_inherit_admin_or_public_forwarding_configuration() {
        let command = super::build_client_command(
            std::path::PathBuf::from("tunnel-client"),
            std::path::Path::new("isolated.yaml"),
            &format!("tunnel_{}", "b".repeat(32)),
            "sk-proj_example_runtime_token",
            "mpc_v1_test_only",
        );
        let removed = [
            "OPENAI_ADMIN_KEY",
            "CONTROL_PLANE_EXTRA_HEADERS",
            "CONTROL_PLANE_BASE_URL",
            "TUNNEL_CLIENT_CONFIG",
            "TUNNEL_CLIENT_PROFILE",
            "TUNNEL_CLIENT_PROFILE_DIR",
            "MCP_COMMAND",
            "HARPOON_TARGETS",
            "HARPOON_ALLOW_PLAINTEXT_HTTP",
            "HARPOON_ADDITIONAL_TRANSPORTS",
            "HARPOON_CAPTURE_PAYLOADS",
            "MCP_OAUTH_TRUSTED_ORIGINS",
            "LOG_FILE",
            "TRACING_FILE",
            "CLOUDFLARED_TUNNEL_TOKEN",
        ];
        for name in removed {
            assert!(
                command
                    .get_envs()
                    .any(|(key, value)| key == name && value.is_none()),
                "unsafe inherited variable not explicitly removed: {name}"
            );
        }
        let argv = command
            .get_args()
            .map(|a| a.to_string_lossy().to_string())
            .collect::<Vec<_>>();
        assert!(argv
            .iter()
            .all(|part| !part.starts_with("http://") && !part.starts_with("https://")));
        assert!(command.get_envs().any(|(key, value)| {
            key == "MCP_SERVER_URL" && value == Some(std::ffi::OsStr::new(super::MCP_ORIGIN))
        }));
        for name in [
            "ALLOW_REMOTE_UI",
            "OPEN_WEB_UI",
            "LOG_HTTP_RAW_UNSAFE",
            "TRACING_ENABLED",
        ] {
            assert!(command.get_envs().any(|(key, value)| {
                key == name && value == Some(std::ffi::OsStr::new("false"))
            }));
        }
    }

    fn run_force_kill_parent_containment_case(assign_job: bool) {
        use std::io::{BufRead, BufReader};
        let mut parent = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_mock_parent_fixture",
                "--ignored",
                "--nocapture",
            ])
            .env(
                "MP_SEC10_TEST_ASSIGN_JOB",
                if assign_job { "1" } else { "0" },
            )
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let stdout = parent.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        loop {
            line.clear();
            let n = reader.read_line(&mut line).unwrap();
            assert!(n > 0, "mock parent exited before printing READY");
            if let Some(rest) = line.trim().strip_prefix("MOCK_PARENT_READY:") {
                let parts: Vec<&str> = rest.split(':').collect();
                assert_eq!(parts.len(), 4);
                let sup_pid: u32 = parts[0].parse().unwrap();
                let sup_ct: u64 = parts[1].parse().unwrap();
                let helper_pid: u32 = parts[2].parse().unwrap();
                let helper_ct: u64 = parts[3].parse().unwrap();
                assert!(super::os::is_process_alive(sup_pid, sup_ct));
                assert!(super::os::is_process_alive(helper_pid, helper_ct));

                // Force-kill the parent WITHOUT Drop (simulates TerminateProcess / crash).
                parent.kill().unwrap();
                let _ = parent.wait();
                let kill_started = std::time::Instant::now();
                let timeout = std::time::Duration::from_secs(2);
                while kill_started.elapsed() < timeout {
                    let sup_dead = !super::os::is_process_alive(sup_pid, sup_ct);
                    let helper_dead = !super::os::is_process_alive(helper_pid, helper_ct);
                    if sup_dead && helper_dead {
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
                let sup_alive = super::os::is_process_alive(sup_pid, sup_ct);
                let helper_alive = super::os::is_process_alive(helper_pid, helper_ct);
                // Clean up in case of failure before asserting.
                let _ = super::os::terminate_verified_process(helper_pid, Some(helper_ct), None);
                let _ = super::os::terminate_verified_process(sup_pid, Some(sup_ct), None);
                panic!(
                    "assign_job={assign_job}: orphan survived >2s after parent force-kill \
                     (supervisor_alive={sup_alive}, helper_alive={helper_alive})"
                );
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for mock parent"
            );
        }
    }

    #[test]
    fn mp_sec_10_force_killing_parent_removes_helper_within_2_seconds_via_job_object_and_heartbeat()
    {
        run_force_kill_parent_containment_case(true);
    }

    #[test]
    fn mp_sec_10_parent_heartbeat_alone_removes_helper_within_2_seconds_when_parent_dies() {
        run_force_kill_parent_containment_case(false);
    }

    #[test]
    fn mp_sec_10_stopping_heartbeat_without_killing_parent_exits_helper_within_2_seconds() {
        let exe = std::env::current_exe().unwrap();
        let mut launched = super::launch_supervised_with_target(
            &exe,
            &[
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_supervisor_fixture",
                "--ignored",
                "--nocapture",
            ],
            &format!("tunnel_{}", "e".repeat(32)),
            "sk-proj_heartbeat_stop_key_123",
            "mpc_v1_heartbeat_stop_token",
            false,
            400,
        )
        .unwrap();
        let helper_pid = launched.helper_pid.unwrap();
        let helper_ct = launched.helper_create_time.unwrap_or(0);
        assert!(super::os::is_process_alive(helper_pid, helper_ct));

        // Stop sending heartbeats (closing the heartbeat pipe).
        launched
            .heartbeat_stop
            .store(true, std::sync::atomic::Ordering::Release);
        let _ = launched.heartbeat_thread.join();

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if !super::os::is_process_alive(helper_pid, helper_ct)
                && matches!(launched.supervisor.try_wait(), Ok(Some(_)))
            {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = super::os::terminate_verified_process(helper_pid, Some(helper_ct), None);
        let _ = launched.supervisor.kill();
        let _ = launched.supervisor.wait();
        panic!("helper stayed alive >2s after heartbeat stopped");
    }

    #[test]
    fn mp_sec_10_startup_sweep_terminates_orphans_revokes_ephemeral_only_and_leaves_cos_untouched()
    {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.sqlite3");
        let db = mind_place_state::StateStore::open(&state_path).unwrap();
        let security =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        security
            .initialize(b"mp-sec-10-startup-sweep-secret")
            .unwrap();

        let orphan_hosted = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue_ephemeral_hosted_tunnel()
            .unwrap();
        let legacy_hosted = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue_ephemeral_hosted_tunnel()
            .unwrap();
        let unrelated_chatgpt = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue("ChatGPT", &[mind_place_state::ClientCapability::Read])
            .unwrap();
        let unrelated_cos = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue(
                "Chat On Steroids",
                &[mind_place_state::ClientCapability::Read],
            )
            .unwrap();

        // Spawn an uncontained orphan mock helper and an unrelated CoS-like helper.
        let exe = std::env::current_exe().unwrap();
        let mut orphan_proc = std::process::Command::new(&exe)
            .args([
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_sleeping_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut cos_proc = std::process::Command::new(&exe)
            .args([
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_sleeping_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();

        let orphan_pid = orphan_proc.id();
        let orphan_ct = super::os::process_create_time(orphan_pid).unwrap_or(0);
        let cos_pid = cos_proc.id();
        let cos_ct = super::os::process_create_time(cos_pid).unwrap_or(0);

        // Simulate a dead parent PID by using an exited short-lived process PID.
        let mut dead_parent = std::process::Command::new(&exe)
            .args([
                "--exact",
                "hosted_tunnel::tests::phase_3e_exited_mock_helper",
                "--ignored",
            ])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let dead_parent_pid = dead_parent.id();
        let dead_parent_ct = super::os::process_create_time(dead_parent_pid).unwrap_or(0);
        assert!(dead_parent.wait().unwrap().success());

        super::record_runtime_marker(
            dir.path(),
            &super::RuntimeMarker {
                version: 1,
                parent_pid: dead_parent_pid,
                parent_create_time: dead_parent_ct,
                supervisor_pid: 0,
                supervisor_create_time: 0,
                supervisor_exe: String::new(),
                helper_pid: Some(orphan_pid),
                helper_create_time: (orphan_ct != 0).then_some(orphan_ct),
                helper_exe: exe.display().to_string(),
                client_id: orphan_hosted.client.id.clone(),
            },
        )
        .unwrap();

        let report = super::sweep_orphaned_helpers_at_startup(dir.path());
        assert_eq!(report.terminated_processes, 1);
        assert_eq!(report.queued_revocations, 1);
        let _ = orphan_proc.wait();
        assert!(!super::os::is_process_alive(orphan_pid, orphan_ct));
        assert!(
            super::os::is_process_alive(cos_pid, cos_ct),
            "unrelated CoS process must never be terminated"
        );
        let _ = cos_proc.kill();
        let _ = cos_proc.wait();

        // Simulate unlock / fresh MCP startup credential sweep.
        let revoked_count =
            super::revoke_orphaned_credentials_in_store(&db, dir.path(), None).unwrap();
        assert_eq!(revoked_count, 2);

        // Both the crashed marker credential and an unmarked legacy hosted credential are denied.
        assert!(mind_place_integration::ClientAuthority::new(&db, &security)
            .authorize(
                orphan_hosted.credential(),
                mind_place_state::ClientCapability::Read
            )
            .is_err());
        assert!(mind_place_integration::ClientAuthority::new(&db, &security)
            .authorize(
                legacy_hosted.credential(),
                mind_place_state::ClientCapability::Read
            )
            .is_err());

        // Unrelated owner/ChatGPT/CoS clients stay authorized!
        assert_eq!(
            mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(
                    unrelated_chatgpt.credential(),
                    mind_place_state::ClientCapability::Read
                )
                .unwrap(),
            unrelated_chatgpt.client.id
        );
        assert_eq!(
            mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(
                    unrelated_cos.credential(),
                    mind_place_state::ClientCapability::Read
                )
                .unwrap(),
            unrelated_cos.client.id
        );
    }

    #[test]
    fn mp_sec_10_candidate_filter_isolates_cos_and_live_instances() {
        // Legacy orphan in Mind Place directory (dead parent) -> sweep.
        assert!(should_sweep_tunnel_candidate(
            "tunnel-client.exe",
            4564,
            13628,
            21896,
            true,
            true,
            false,
            false
        ));
        // Unrelated Chat On Steroids tunnel-client.exe (no mind-place.exe beside it) -> NEVER sweep.
        assert!(!should_sweep_tunnel_candidate(
            "tunnel-client.exe",
            19436,
            13628,
            9999,
            true,
            false,
            true,
            false
        ));
        // Even if cos.exe wasn't detected, missing mind-place.exe refuses sweep.
        assert!(!should_sweep_tunnel_candidate(
            "tunnel-client.exe",
            19436,
            13628,
            9999,
            true,
            false,
            false,
            false
        ));
        // Live sibling Mind Place instance (parent alive and older) -> NEVER sweep.
        assert!(!should_sweep_tunnel_candidate(
            "tunnel-client.exe",
            22200,
            30000,
            13628,
            true,
            true,
            false,
            true
        ));
        // Different user SID -> NEVER sweep.
        assert!(!should_sweep_tunnel_candidate(
            "tunnel-client.exe",
            4564,
            13628,
            21896,
            false,
            true,
            false,
            false
        ));
    }

    #[cfg(windows)]
    #[test]
    fn mp_sec_10_directory_guard_distinguishes_mind_place_from_cos_dir() {
        let mp_dir = tempfile::tempdir().unwrap();
        std::fs::write(mp_dir.path().join("mind-place.exe"), b"stub").unwrap();
        std::fs::write(mp_dir.path().join("tunnel-client.exe"), b"stub").unwrap();
        assert!(super::os::is_mind_place_only_helper_dir(mp_dir.path()));

        let cos_dir = tempfile::tempdir().unwrap();
        std::fs::write(cos_dir.path().join("cos.exe"), b"stub").unwrap();
        std::fs::write(cos_dir.path().join("tunnel-client.exe"), b"stub").unwrap();
        assert!(!super::os::is_mind_place_only_helper_dir(cos_dir.path()));
    }

    #[test]
    fn mp_sec_10_normal_stop_and_revoke_clears_runtime_marker_and_denies_old_credential() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.sqlite3");
        let db = mind_place_state::StateStore::open(&state_path).unwrap();
        let security =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        security
            .initialize(b"mp-sec-10-normal-stop-secret")
            .unwrap();
        let issued = mind_place_integration::ClientAuthority::new(&db, &security)
            .issue_ephemeral_hosted_tunnel()
            .unwrap();
        let exe = std::env::current_exe().unwrap();
        let launched = super::launch_supervised_with_target(
            &exe,
            &[
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_supervisor_fixture",
                "--ignored",
                "--nocapture",
            ],
            &format!("tunnel_{}", "f".repeat(32)),
            "sk-proj_normal_stop_key_123",
            issued.credential(),
            true,
            super::HEARTBEAT_TIMEOUT_MS,
        )
        .unwrap();
        let helper_pid = launched.helper_pid.unwrap();
        let helper_ct = launched.helper_create_time.unwrap_or(0);
        let parent_pid = std::process::id();
        super::record_runtime_marker(
            dir.path(),
            &super::RuntimeMarker {
                version: 1,
                parent_pid,
                parent_create_time: super::os::process_create_time(parent_pid).unwrap_or(0),
                supervisor_pid: launched.supervisor_pid,
                supervisor_create_time: launched.supervisor_create_time,
                supervisor_exe: exe.display().to_string(),
                helper_pid: Some(helper_pid),
                helper_create_time: (helper_ct != 0).then_some(helper_ct),
                helper_exe: exe.display().to_string(),
                client_id: issued.client.id.clone(),
            },
        )
        .unwrap();
        let hosted = super::HostedTunnel {
            supervisor: launched.supervisor,
            job: launched.job,
            heartbeat_stop: launched.heartbeat_stop,
            heartbeat_thread: Some(launched.heartbeat_thread),
            client_id: issued.client.id.clone(),
            tunnel_id: format!("tunnel_{}", "f".repeat(32)),
            runtime_marker_dir: Some(dir.path().to_path_buf()),
        };
        let state = test_app_state(dir.path(), state_path, security.clone(), Some(hosted));
        super::stop_and_revoke(&state).unwrap();
        assert!(!super::os::is_process_alive(helper_pid, helper_ct));
        assert!(!dir.path().join(super::RUNTIME_MARKER_FILE).exists());
        assert!(mind_place_integration::ClientAuthority::new(&db, &security)
            .authorize(
                issued.credential(),
                mind_place_state::ClientCapability::Read
            )
            .is_err());
    }

    fn post_local_mcp_rpc(
        endpoint_host: &str,
        token: &str,
        method: &str,
        params: serde_json::Value,
    ) -> String {
        let name_header = if method == "tools/call" {
            format!(
                "Mcp-Name: {}\r\n",
                params
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .unwrap_or_default()
            )
        } else {
            String::new()
        };
        let body =
            serde_json::json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: {endpoint_host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {token}\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{name_header}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        );
        use std::io::{Read, Write};
        use std::time::Duration;
        let mut stream = std::net::TcpStream::connect(endpoint_host).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(20)))
            .unwrap();
        stream.write_all(request.as_bytes()).unwrap();
        stream.flush().unwrap();
        let mut response = String::new();
        stream.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn mp_sec_10_revoked_credential_denied_by_live_mcp_server_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let archive =
            mind_place_archive::ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let conv_id = "11111111-2222-4333-8444-555555555555";
        archive
            .save(mind_place_archive::Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: conv_id.into(),
                source_url: format!("https://chatgpt.com/c/{conv_id}"),
                title: "Orphan Revocation".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-02T01:00:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![mind_place_archive::Message {
                    id: "m1".into(),
                    role: "user".into(),
                    text: "sapphire phoenix evidence".into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        let state_path = dir.path().join("state.sqlite3");
        let index_path = dir.path().join("index.sqlite3");
        let db = mind_place_state::StateStore::open(&state_path).unwrap();
        let index = mind_place_index::IndexStore::open(&index_path).unwrap();
        index.sync(&archive, &db).unwrap();

        let security =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"mp-sec-10-live-mcp-pass").unwrap();

        let probe = mind_place_integration::IntegrationCore::new(&archive, &index, &security)
            .execute_batch(
                &mind_place_integration::ToolBatch {
                    calls: vec![mind_place_integration::ToolCall {
                        name: mind_place_integration::ToolName::MemorySearch,
                        arguments: serde_json::json!({"queries": ["sapphire phoenix"]}),
                    }],
                },
                || Ok(()),
            )
            .unwrap();
        let source_id = probe.results[0].result["hits"][0]["source_id"]
            .as_str()
            .unwrap()
            .to_owned();

        let authority = mind_place_integration::ClientAuthority::new(&db, &security);
        let orphan_hosted = authority.issue_ephemeral_hosted_tunnel().unwrap();
        authority
            .grant_read_sources(&orphan_hosted.client.id, std::slice::from_ref(&source_id))
            .unwrap();
        let unrelated_chatgpt = authority
            .issue("ChatGPT Web", &[mind_place_state::ClientCapability::Read])
            .unwrap();
        authority
            .grant_read_sources(
                &unrelated_chatgpt.client.id,
                std::slice::from_ref(&source_id),
            )
            .unwrap();

        super::record_runtime_marker(
            dir.path(),
            &super::RuntimeMarker {
                version: 1,
                parent_pid: 999_999_999,
                parent_create_time: 1,
                supervisor_pid: 999_999_998,
                supervisor_create_time: 1,
                supervisor_exe: String::new(),
                helper_pid: None,
                helper_create_time: None,
                helper_exe: String::new(),
                client_id: orphan_hosted.client.id.clone(),
            },
        )
        .unwrap();

        let sweep = super::sweep_orphaned_helpers_at_startup(dir.path());
        assert_eq!(sweep.queued_revocations, 1);
        let revoked = super::revoke_orphaned_credentials_in_store(&db, dir.path(), None).unwrap();
        assert_eq!(revoked, 1);

        let orphan_token = orphan_hosted.credential().to_owned();
        let unrelated_token = unrelated_chatgpt.credential().to_owned();
        tauri::async_runtime::block_on(async move {
            let server = mind_place_integration::transport::LocalMcpServer::start(
                archive, security, state_path, index_path,
            )
            .await
            .unwrap();
            let host = server
                .endpoint()
                .strip_prefix("http://")
                .unwrap()
                .strip_suffix("/mcp")
                .unwrap()
                .to_owned();
            let meta = serde_json::json!({
                "io.modelcontextprotocol/protocolVersion": mind_place_integration::mcp::MODERN,
                "io.modelcontextprotocol/clientCapabilities": {}
            });
            let params = serde_json::json!({
                "_meta": meta,
                "name": "memory_search",
                "arguments": {"queries": ["sapphire phoenix"]}
            });

            let denied_host = host.clone();
            let denied_params = params.clone();
            let denied = tauri::async_runtime::spawn_blocking(move || {
                post_local_mcp_rpc(&denied_host, &orphan_token, "tools/call", denied_params)
            })
            .await
            .unwrap();
            assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
            assert!(!denied.contains(&source_id));

            let allowed = tauri::async_runtime::spawn_blocking(move || {
                post_local_mcp_rpc(&host, &unrelated_token, "tools/call", params)
            })
            .await
            .unwrap();
            assert!(allowed.starts_with("HTTP/1.1 200"), "{allowed}");
            assert!(allowed.contains(&source_id), "{allowed}");

            server.stop();
        });
    }

    #[test]
    fn mp_sec_10_live_in_process_tunnel_not_revoked_by_mcp_start_or_reentry() {
        let dir = tempfile::tempdir().unwrap();
        let state_path = dir.path().join("state.sqlite3");
        let db = mind_place_state::StateStore::open(&state_path).unwrap();
        let security =
            mind_place_security::SecurityGate::open(dir.path().join("security.json")).unwrap();
        security
            .initialize(b"mp-sec-10-live-tunnel-secret")
            .unwrap();
        let lease = security.require_unlocked().unwrap();

        let authority = mind_place_integration::ClientAuthority::new(&db, &security);
        let active_issued = authority.issue_ephemeral_hosted_tunnel().unwrap();
        let stale_issued = authority.issue_ephemeral_hosted_tunnel().unwrap();
        let chatgpt_issued = authority
            .issue("ChatGPT Web", &[mind_place_state::ClientCapability::Read])
            .unwrap();

        let exe = std::env::current_exe().unwrap();
        let launched = super::launch_supervised_with_target(
            &exe,
            &[
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_supervisor_fixture",
                "--ignored",
                "--nocapture",
            ],
            &format!("tunnel_{}", "a".repeat(32)),
            "sk-proj_live_in_proc_key_123",
            active_issued.credential(),
            true,
            super::HEARTBEAT_TIMEOUT_MS,
        )
        .unwrap();
        let parent_pid = std::process::id();
        super::record_runtime_marker(
            dir.path(),
            &super::RuntimeMarker {
                version: 1,
                parent_pid,
                parent_create_time: super::os::process_create_time(parent_pid).unwrap_or(0),
                supervisor_pid: launched.supervisor_pid,
                supervisor_create_time: launched.supervisor_create_time,
                supervisor_exe: exe.display().to_string(),
                helper_pid: launched.helper_pid,
                helper_create_time: launched.helper_create_time,
                helper_exe: exe.display().to_string(),
                client_id: active_issued.client.id.clone(),
            },
        )
        .unwrap();

        let hosted = super::HostedTunnel {
            supervisor: launched.supervisor,
            job: launched.job,
            heartbeat_stop: launched.heartbeat_stop,
            heartbeat_thread: Some(launched.heartbeat_thread),
            client_id: active_issued.client.id.clone(),
            tunnel_id: format!("tunnel_{}", "a".repeat(32)),
            runtime_marker_dir: Some(dir.path().to_path_buf()),
        };
        let state = test_app_state(dir.path(), state_path, security.clone(), Some(hosted));
        let sweep_state = state.clone();
        tauri::async_runtime::block_on(async move {
            super::revoke_orphaned_credentials_for_state(&sweep_state, lease)
                .await
                .unwrap();
        });

        // Active in-process tunnel credential and runtime marker must remain intact.
        assert_eq!(
            mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(
                    active_issued.credential(),
                    mind_place_state::ClientCapability::Read
                )
                .unwrap(),
            active_issued.client.id
        );
        assert!(dir.path().join(super::RUNTIME_MARKER_FILE).exists());

        // Stale ephemeral orphan is still revoked, while unrelated ChatGPT stays enabled.
        assert!(mind_place_integration::ClientAuthority::new(&db, &security)
            .authorize(
                stale_issued.credential(),
                mind_place_state::ClientCapability::Read
            )
            .is_err());
        assert_eq!(
            mind_place_integration::ClientAuthority::new(&db, &security)
                .authorize(
                    chatgpt_issued.credential(),
                    mind_place_state::ClientCapability::Read
                )
                .unwrap(),
            chatgpt_issued.client.id
        );

        super::stop_and_revoke(&state).unwrap();
    }

    #[test]
    fn mp_sec_10_hung_parent_holding_pipe_open_exits_helper_on_heartbeat_timeout() {
        use std::io::Write;
        let exe = std::env::current_exe().unwrap();
        let mut supervisor = super::build_supervisor_command(
            &exe,
            &[
                "--exact",
                "hosted_tunnel::tests::mp_sec_10_supervisor_fixture",
                "--ignored",
                "--nocapture",
            ],
        )
        .spawn()
        .unwrap();
        let mut stdin = supervisor.stdin.take().unwrap();
        let stdout = supervisor.stdout.take().unwrap();
        let parent_pid = std::process::id();
        let handshake = super::SupervisorHandshakeRef {
            parent_pid,
            parent_create_time: super::os::process_create_time(parent_pid).unwrap_or(0),
            tunnel_id: &format!("tunnel_{}", "b".repeat(32)),
            api_key: "sk-proj_hung_parent_key_123",
            credential: "mpc_v1_hung_parent_token",
            heartbeat_timeout_ms: 400,
        };
        let payload = serde_json::to_string(&handshake).unwrap();
        writeln!(stdin, "{payload}").unwrap();
        stdin.flush().unwrap();

        let ready_line = super::read_supervisor_ready_line(stdout, true).unwrap();
        let (helper_pid, helper_ct) = super::parse_ready_line(&ready_line).unwrap();
        assert!(super::os::is_process_alive(
            helper_pid,
            helper_ct.unwrap_or(0)
        ));

        // Keep `stdin` open with no heartbeats written to simulate a hung parent process.
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if !super::os::is_process_alive(helper_pid, helper_ct.unwrap_or(0))
                && matches!(supervisor.try_wait(), Ok(Some(_)))
            {
                drop(stdin);
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
        let _ = super::os::terminate_verified_process(helper_pid, helper_ct, None);
        let _ = supervisor.kill();
        let _ = supervisor.wait();
        panic!("helper survived >2s while hung parent held stdin open without heartbeats");
    }
}
