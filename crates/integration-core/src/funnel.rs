//! Tailscale Funnel helpers for the cloud-tier gateway (MP-ADR-018 D1, T14,
//! T15): binary validation, the runtime `*.ts.net` name, prerequisite
//! checks, argument lists and a bounded CLI runner.
//!
//! The CLI is the owner-installed Tailscale client at its fixed install
//! location. There is no `PATH` search, no download and no shell: every call
//! is `Command::new(<validated absolute path>)` with a fixed argument list
//! that never carries a secret. Process containment for the long-running
//! `funnel` process (Job Object, heartbeat, orphan sweep) lives in the
//! desktop app and reuses `src-tauri/src/hosted_tunnel.rs`.
use crate::oauth::GatewayHost;
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Public Funnel port (Funnel allows 443, 8443 and 10000).
pub const FUNNEL_PUBLIC_PORT: u16 = 443;
/// Upper bound for one short CLI call (`status`, `funnel status`, `off`).
pub const CLI_TIMEOUT: Duration = Duration::from_secs(10);
/// Upper bound for the output of one short CLI call.
pub const MAX_CLI_OUTPUT: usize = 4 * 1024 * 1024;
/// Install directory name under the platform program-files root.
pub const CLI_DIR_NAME: &str = "Tailscale";
#[cfg(windows)]
pub const CLI_FILE_NAME: &str = "tailscale.exe";
#[cfg(not(windows))]
pub const CLI_FILE_NAME: &str = "tailscale";

/// A prerequisite or CLI problem, reported to the owner as a stable code.
/// The desktop UI maps each code to plain EN/ID text; no CLI output is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FunnelProblem {
    /// No Tailscale client at the expected install location.
    NotInstalled,
    /// Something is there but it is not a plain file inside the install
    /// directory (link, junction, directory, other location).
    UntrustedInstall,
    /// Tailscale is installed but not connected.
    NotRunning,
    /// Tailscale needs the owner to sign in.
    SignedOut,
    /// MagicDNS is off for the tailnet.
    MagicDnsOff,
    /// HTTPS certificates are off for the tailnet.
    HttpsOff,
    /// The tailnet policy does not allow Funnel for this device.
    FunnelNotAllowed,
    /// Public port 443 is already served by something else.
    PortInUse,
    /// The device's `*.ts.net` name could not be read.
    NameUnreadable,
    /// The CLI failed or printed something unexpected.
    CliFailed,
    /// The CLI did not answer in time.
    CliTimedOut,
}

impl FunnelProblem {
    pub fn code(self) -> &'static str {
        match self {
            Self::NotInstalled => "MP_FUNNEL_NOT_INSTALLED",
            Self::UntrustedInstall => "MP_FUNNEL_UNTRUSTED_INSTALL",
            Self::NotRunning => "MP_FUNNEL_NOT_RUNNING",
            Self::SignedOut => "MP_FUNNEL_SIGNED_OUT",
            Self::MagicDnsOff => "MP_FUNNEL_MAGICDNS_OFF",
            Self::HttpsOff => "MP_FUNNEL_HTTPS_OFF",
            Self::FunnelNotAllowed => "MP_FUNNEL_NOT_ALLOWED",
            Self::PortInUse => "MP_FUNNEL_PORT_IN_USE",
            Self::NameUnreadable => "MP_FUNNEL_NAME_UNREADABLE",
            Self::CliFailed => "MP_FUNNEL_CLI_FAILED",
            Self::CliTimedOut => "MP_FUNNEL_CLI_TIMEOUT",
        }
    }
}

impl std::fmt::Display for FunnelProblem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.code())
    }
}

// ---------------------------------------------------------------- binary

/// The only accepted CLI location: `<install_root>/Tailscale/<CLI_FILE_NAME>`.
pub fn expected_cli_path(install_root: &Path) -> PathBuf {
    install_root.join(CLI_DIR_NAME).join(CLI_FILE_NAME)
}

/// Validates the owner-installed CLI and returns its canonical path. The
/// file must be a plain regular file (no link or junction) whose canonical
/// parent is the canonical install directory.
pub fn validate_cli(install_root: &Path) -> Result<PathBuf, FunnelProblem> {
    if !install_root.is_absolute() {
        return Err(FunnelProblem::UntrustedInstall);
    }
    let dir = install_root.join(CLI_DIR_NAME);
    let expected = dir.join(CLI_FILE_NAME);
    let meta = match fs::symlink_metadata(&expected) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(FunnelProblem::NotInstalled)
        }
        Err(_) => return Err(FunnelProblem::UntrustedInstall),
    };
    if !meta.file_type().is_file() {
        return Err(FunnelProblem::UntrustedInstall);
    }
    let dir_meta = fs::symlink_metadata(&dir).map_err(|_| FunnelProblem::UntrustedInstall)?;
    if !dir_meta.file_type().is_dir() {
        return Err(FunnelProblem::UntrustedInstall);
    }
    let canonical = expected
        .canonicalize()
        .map_err(|_| FunnelProblem::UntrustedInstall)?;
    let canonical_dir = dir
        .canonicalize()
        .map_err(|_| FunnelProblem::UntrustedInstall)?;
    if canonical.parent() != Some(canonical_dir.as_path())
        || !canonical
            .file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(CLI_FILE_NAME))
    {
        return Err(FunnelProblem::UntrustedInstall);
    }
    Ok(canonical)
}

// ---------------------------------------------------------------- arguments

/// Loopback target that Funnel forwards to (the cloud listener).
pub fn local_target(local_port: u16) -> String {
    format!("http://127.0.0.1:{local_port}")
}

/// `tailscale status --json`.
pub fn status_args() -> Vec<String> {
    vec!["status".into(), "--json".into()]
}

/// `tailscale funnel status --json`.
pub fn funnel_status_args() -> Vec<String> {
    vec!["funnel".into(), "status".into(), "--json".into()]
}

/// Foreground Funnel (no `--bg`): it lives only as long as the process.
pub fn funnel_args(local_port: u16) -> Vec<String> {
    vec![
        "funnel".into(),
        "--yes".into(),
        format!("--https={FUNNEL_PUBLIC_PORT}"),
        local_target(local_port),
    ]
}

/// Removes exactly the Funnel entry `funnel_args` created.
///
/// Tailscale's Funnel page (kb/1311, read 2026-12-05) gives the syntax as
/// `tailscale funnel --https=<port> <target> [off]` and says "you can add
/// `off` to the end of the command you used to turn it on". So `off` goes
/// after the target, with the original flags. The same page says that in
/// `off` commands the target is optional but all original flags are
/// required: `funnel_off_args_without_target` is that second form, used only
/// as a fallback.
pub fn funnel_off_args(local_port: u16) -> Vec<String> {
    let mut args = funnel_args(local_port);
    args.push("off".into());
    args
}

/// The documented target-less `off` form: original flags, no target.
pub fn funnel_off_args_without_target() -> Vec<String> {
    vec![
        "funnel".into(),
        "--yes".into(),
        format!("--https={FUNNEL_PUBLIC_PORT}"),
        "off".into(),
    ]
}

// ---------------------------------------------------------------- parsing

fn has_capability(caps: &[String], name: &str) -> bool {
    let long = format!("https://tailscale.com/cap/{name}");
    caps.iter().any(|cap| cap == name || *cap == long)
}

/// Capability names of this device, if the status JSON carries any. Both the
/// `Capabilities` list and the `CapMap` keys are read.
fn capabilities(me: &Value) -> Option<Vec<String>> {
    let mut caps = Vec::new();
    let mut seen = false;
    if let Some(list) = me.get("Capabilities").and_then(Value::as_array) {
        seen = true;
        caps.extend(list.iter().filter_map(Value::as_str).map(str::to_owned));
    }
    if let Some(map) = me.get("CapMap").and_then(Value::as_object) {
        seen = true;
        caps.extend(map.keys().cloned());
    }
    seen.then_some(caps)
}

/// Reads `tailscale status --json`: checks the prerequisites the JSON can
/// show and returns the device's `*.ts.net` name (D1, read at runtime and
/// never stored). Field names follow the Tailscale client's status JSON;
/// they are not documented on the Funnel pages, so any missing field fails
/// closed as `NameUnreadable` and the L gate confirms them.
pub fn parse_status(json: &[u8]) -> Result<GatewayHost, FunnelProblem> {
    let status: Value = serde_json::from_slice(json).map_err(|_| FunnelProblem::NameUnreadable)?;
    match status.get("BackendState").and_then(Value::as_str) {
        Some("Running") => {}
        Some("NeedsLogin" | "NeedsMachineAuth") => return Err(FunnelProblem::SignedOut),
        Some(_) => return Err(FunnelProblem::NotRunning),
        None => return Err(FunnelProblem::NameUnreadable),
    }
    if status
        .pointer("/CurrentTailnet/MagicDNSEnabled")
        .and_then(Value::as_bool)
        == Some(false)
    {
        return Err(FunnelProblem::MagicDnsOff);
    }
    let me = status.get("Self").ok_or(FunnelProblem::NameUnreadable)?;
    if let Some(caps) = capabilities(me) {
        if !has_capability(&caps, "https") {
            return Err(FunnelProblem::HttpsOff);
        }
        if !has_capability(&caps, "funnel") {
            return Err(FunnelProblem::FunnelNotAllowed);
        }
    }
    let dns = me
        .get("DNSName")
        .and_then(Value::as_str)
        .ok_or(FunnelProblem::NameUnreadable)?;
    let host = dns.strip_suffix('.').unwrap_or(dns).to_ascii_lowercase();
    if host.is_empty() {
        return Err(FunnelProblem::MagicDnsOff);
    }
    GatewayHost::parse(&host).map_err(|_| FunnelProblem::NameUnreadable)
}

/// Who serves public port 443 right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortState {
    Free,
    /// Only a leftover entry pointing at our own loopback target.
    OursLeftover,
    /// Something else is served there; never touched.
    Taken,
}

fn proxies_of(handlers: &Value) -> Vec<String> {
    handlers
        .as_object()
        .into_iter()
        .flat_map(|map| map.values())
        .filter_map(|handler| handler.get("Proxy").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

fn scan_config(config: &Value, target: &str, ours: &mut bool, taken: &mut bool) {
    let port = FUNNEL_PUBLIC_PORT.to_string();
    let suffix = format!(":{port}");
    if let Some(web) = config.get("Web").and_then(Value::as_object) {
        for (host_port, entry) in web {
            if !host_port.ends_with(&suffix) {
                continue;
            }
            let proxies = proxies_of(entry.get("Handlers").unwrap_or(&Value::Null));
            let handler_count = entry
                .get("Handlers")
                .and_then(Value::as_object)
                .map_or(0, |m| m.len());
            if handler_count > 0
                && proxies.len() == handler_count
                && proxies.iter().all(|p| p.trim_end_matches('/') == target)
            {
                *ours = true;
            } else {
                *taken = true;
            }
        }
    }
    if let Some(tcp) = config.get("TCP").and_then(Value::as_object) {
        if let Some(entry) = tcp.get(&port) {
            // A plain HTTPS entry belongs to the Web handler checked above;
            // any raw TCP forwarder is someone else's.
            let https_only = entry.get("HTTPS").and_then(Value::as_bool) == Some(true)
                && entry.get("TCPForward").is_none();
            if !https_only {
                *taken = true;
            }
        }
    }
}

/// Reads `tailscale funnel status --json` (a serve configuration). Our own
/// leftover entry is reported separately so it can be removed with
/// `funnel_off_args`; anything else on port 443 is never touched.
pub fn parse_funnel_status(json: &[u8], local_port: u16) -> Result<PortState, FunnelProblem> {
    let trimmed = String::from_utf8_lossy(json);
    if trimmed.trim().is_empty() {
        return Ok(PortState::Free);
    }
    let config: Value = serde_json::from_slice(json).map_err(|_| FunnelProblem::CliFailed)?;
    if !config.is_object() {
        return Err(FunnelProblem::CliFailed);
    }
    let target = local_target(local_port);
    let (mut ours, mut taken) = (false, false);
    scan_config(&config, &target, &mut ours, &mut taken);
    if let Some(sessions) = config.get("Foreground").and_then(Value::as_object) {
        for session in sessions.values() {
            scan_config(session, &target, &mut ours, &mut taken);
        }
    }
    Ok(if taken {
        PortState::Taken
    } else if ours {
        PortState::OursLeftover
    } else {
        PortState::Free
    })
}

// ---------------------------------------------------------------- runner

/// Output of one short CLI call.
pub struct CliOutput {
    pub success: bool,
    pub stdout: Vec<u8>,
}

/// Runs one short CLI call with a deadline and an output cap. No shell, no
/// stdin, stderr discarded (it is never shown or logged), no console window.
pub fn run_cli(
    cli: &Path,
    args: &[String],
    timeout: Duration,
    max_output: usize,
) -> Result<CliOutput, FunnelProblem> {
    let mut command = Command::new(cli);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    let mut child = command.spawn().map_err(|_| FunnelProblem::CliFailed)?;
    let Some(stdout) = child.stdout.take() else {
        let _ = child.kill();
        let _ = child.wait();
        return Err(FunnelProblem::CliFailed);
    };
    let cap = u64::try_from(max_output)
        .unwrap_or(u64::MAX)
        .saturating_add(1);
    let reader = std::thread::spawn(move || {
        let mut buffer = Vec::new();
        let _ = stdout.take(cap).read_to_end(&mut buffer);
        buffer
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FunnelProblem::CliTimedOut);
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(FunnelProblem::CliFailed);
            }
        }
    };
    let stdout = reader.join().map_err(|_| FunnelProblem::CliFailed)?;
    if stdout.len() > max_output {
        return Err(FunnelProblem::CliFailed);
    }
    Ok(CliOutput {
        success: status.success(),
        stdout,
    })
}

/// Validated CLI + `status --json` + parse: the runtime `*.ts.net` name.
pub fn read_gateway_host(cli: &Path) -> Result<GatewayHost, FunnelProblem> {
    let output = run_cli(cli, &status_args(), CLI_TIMEOUT, MAX_CLI_OUTPUT)?;
    // `status --json` can exit non-zero while still printing a valid state
    // (for example when signed out); the JSON decides.
    parse_status(&output.stdout)
}

/// Validated CLI + `funnel status --json` + parse.
pub fn read_port_state(cli: &Path, local_port: u16) -> Result<PortState, FunnelProblem> {
    let output = run_cli(cli, &funnel_status_args(), CLI_TIMEOUT, MAX_CLI_OUTPUT)?;
    if !output.success {
        return Err(FunnelProblem::CliFailed);
    }
    parse_funnel_status(&output.stdout, local_port)
}

/// Best effort: remove our Funnel entry. Used after the foreground process
/// ends and by the startup orphan sweep.
pub fn remove_our_funnel(cli: &Path, local_port: u16) -> Result<(), FunnelProblem> {
    // The documented form first; if this Tailscale version rejects it, the
    // documented target-less form. Neither touches another port's entry.
    let output = run_cli(cli, &funnel_off_args(local_port), CLI_TIMEOUT, 64 * 1024)?;
    if output.success {
        return Ok(());
    }
    let fallback = run_cli(
        cli,
        &funnel_off_args_without_target(),
        CLI_TIMEOUT,
        64 * 1024,
    )?;
    fallback
        .success
        .then_some(())
        .ok_or(FunnelProblem::CliFailed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cloud_transport::CLOUD_GATEWAY_PORT;
    use serde_json::json;

    fn status(value: Value) -> Result<GatewayHost, FunnelProblem> {
        parse_status(value.to_string().as_bytes())
    }

    fn running() -> Value {
        json!({
            "BackendState": "Running",
            "CurrentTailnet": {"MagicDNSEnabled": true},
            "Self": {
                "DNSName": "machine.example-tailnet.ts.net.",
                "Capabilities": ["https://tailscale.com/cap/https", "https://tailscale.com/cap/funnel"],
            }
        })
    }

    #[test]
    fn status_yields_runtime_host_without_trailing_dot() {
        let host = status(running()).unwrap();
        assert_eq!(host.as_str(), "machine.example-tailnet.ts.net");
        assert_eq!(
            host.resource(),
            "https://machine.example-tailnet.ts.net/mcp"
        );
        let mut caps_map = running();
        caps_map["Self"] = json!({
            "DNSName": "Machine.Example-Tailnet.ts.net.",
            "CapMap": {"https": null, "funnel": null},
        });
        assert_eq!(
            status(caps_map).unwrap().as_str(),
            "machine.example-tailnet.ts.net"
        );
        // No capability information at all: not refused here; Funnel itself
        // reports the problem when it starts.
        let mut bare = running();
        bare["Self"] = json!({"DNSName": "machine.example-tailnet.ts.net."});
        assert!(status(bare).is_ok());
    }

    #[test]
    fn status_maps_each_prerequisite_to_a_problem() {
        for (state, problem) in [
            ("NeedsLogin", FunnelProblem::SignedOut),
            ("NeedsMachineAuth", FunnelProblem::SignedOut),
            ("Stopped", FunnelProblem::NotRunning),
            ("Starting", FunnelProblem::NotRunning),
        ] {
            let mut value = running();
            value["BackendState"] = json!(state);
            assert_eq!(status(value), Err(problem), "{state}");
        }
        let mut no_dns = running();
        no_dns["CurrentTailnet"]["MagicDNSEnabled"] = json!(false);
        assert_eq!(status(no_dns), Err(FunnelProblem::MagicDnsOff));
        let mut no_https = running();
        no_https["Self"]["Capabilities"] = json!(["https://tailscale.com/cap/funnel"]);
        assert_eq!(status(no_https), Err(FunnelProblem::HttpsOff));
        let mut no_funnel = running();
        no_funnel["Self"]["Capabilities"] = json!(["https"]);
        assert_eq!(status(no_funnel), Err(FunnelProblem::FunnelNotAllowed));
        let mut empty_name = running();
        empty_name["Self"]["DNSName"] = json!("");
        assert_eq!(status(empty_name), Err(FunnelProblem::MagicDnsOff));
        for name in [
            "machine.local.",
            "machine.ts.net.",
            "evil.example.com.",
            "machine.example-tailnet.ts.net:443",
        ] {
            let mut value = running();
            value["Self"]["DNSName"] = json!(name);
            assert_eq!(status(value), Err(FunnelProblem::NameUnreadable), "{name}");
        }
        assert_eq!(
            parse_status(b"not json"),
            Err(FunnelProblem::NameUnreadable)
        );
        assert_eq!(status(json!({})), Err(FunnelProblem::NameUnreadable));
    }

    #[test]
    fn funnel_status_tells_ours_from_someone_elses() {
        let port = CLOUD_GATEWAY_PORT;
        let ours = format!("http://127.0.0.1:{port}");
        assert_eq!(parse_funnel_status(b"", port), Ok(PortState::Free));
        assert_eq!(parse_funnel_status(b"{}", port), Ok(PortState::Free));
        let leftover = json!({
            "TCP": {"443": {"HTTPS": true}},
            "Web": {"machine.example-tailnet.ts.net:443": {"Handlers": {"/": {"Proxy": ours}}}},
            "AllowFunnel": {"machine.example-tailnet.ts.net:443": true}
        });
        assert_eq!(
            parse_funnel_status(leftover.to_string().as_bytes(), port),
            Ok(PortState::OursLeftover)
        );
        let foreground = json!({"Foreground": {"session": leftover}});
        assert_eq!(
            parse_funnel_status(foreground.to_string().as_bytes(), port),
            Ok(PortState::OursLeftover)
        );
        for other in [
            json!({"Web": {"m.t.ts.net:443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3000"}}}}}),
            json!({"Web": {"m.t.ts.net:443": {"Handlers": {"/": {"Path": "C:/site"}}}}}),
            json!({"Web": {"m.t.ts.net:443": {"Handlers": {"/": {"Proxy": ours}, "/x": {"Text": "hi"}}}}}),
            json!({"TCP": {"443": {"TCPForward": "127.0.0.1:22"}}}),
        ] {
            assert_eq!(
                parse_funnel_status(other.to_string().as_bytes(), port),
                Ok(PortState::Taken),
                "{other}"
            );
        }
        // Other ports are not ours to judge.
        let other_port = json!({"Web": {"m.t.ts.net:8443": {"Handlers": {"/": {"Proxy": "http://127.0.0.1:3000"}}}}});
        assert_eq!(
            parse_funnel_status(other_port.to_string().as_bytes(), port),
            Ok(PortState::Free)
        );
        assert_eq!(
            parse_funnel_status(b"[1]", port),
            Err(FunnelProblem::CliFailed)
        );
    }

    #[test]
    fn arguments_are_fixed_loopback_and_secret_free() {
        let args = funnel_args(CLOUD_GATEWAY_PORT);
        assert_eq!(
            args,
            vec!["funnel", "--yes", "--https=443", "http://127.0.0.1:43732"]
        );
        assert!(!args.iter().any(|a| a == "--bg"));
        let off = funnel_off_args(CLOUD_GATEWAY_PORT);
        assert_eq!(off.last().map(String::as_str), Some("off"));
        for arg in args
            .iter()
            .chain(&off)
            .chain(&status_args())
            .chain(&funnel_status_args())
        {
            assert!(!arg.contains("mpg_") && !arg.contains("mpc_") && !arg.contains("ts.net"));
        }
    }

    #[test]
    fn cli_must_be_a_plain_file_in_the_install_directory() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(validate_cli(root.path()), Err(FunnelProblem::NotInstalled));
        assert_eq!(
            validate_cli(Path::new("relative")),
            Err(FunnelProblem::UntrustedInstall)
        );
        let dir = root.path().join(CLI_DIR_NAME);
        fs::create_dir_all(dir.join(CLI_FILE_NAME)).unwrap();
        assert_eq!(
            validate_cli(root.path()),
            Err(FunnelProblem::UntrustedInstall)
        );
        fs::remove_dir(dir.join(CLI_FILE_NAME)).unwrap();
        fs::write(dir.join(CLI_FILE_NAME), b"fake").unwrap();
        let path = validate_cli(root.path()).unwrap();
        assert!(path.is_absolute());
        assert_eq!(
            path.parent().unwrap(),
            dir.canonicalize().unwrap().as_path()
        );
    }
}
