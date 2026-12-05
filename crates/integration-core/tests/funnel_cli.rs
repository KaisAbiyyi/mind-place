//! Synthetic Funnel adapter test with a fake Tailscale CLI (MP-R1-WP08 2d).
//! `harness = false`: this binary is both the test runner and, when
//! `MP_FAKE_TAILSCALE` is set, the fake CLI. The runner copies itself to
//! `<temp>/Tailscale/tailscale(.exe)` and drives it through the real
//! validation and the bounded runner. No real Tailscale, account or network.
use mind_place_integration::cloud_transport::CLOUD_GATEWAY_PORT;
use mind_place_integration::funnel::{
    expected_cli_path, read_gateway_host, read_port_state, remove_our_funnel, run_cli,
    validate_cli, FunnelProblem, PortState,
};
use std::path::Path;
use std::time::{Duration, Instant};

const MODE: &str = "MP_FAKE_TAILSCALE";
const ARGV_LOG: &str = "MP_FAKE_TAILSCALE_ARGV_LOG";

fn fake_cli(mode: &str) -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Ok(log) = std::env::var(ARGV_LOG) {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(log)
        {
            let _ = writeln!(file, "{}", args.join(" "));
        }
    }
    let joined = args.join(" ");
    match (mode, joined.as_str()) {
        ("hang", _) => {
            std::thread::sleep(Duration::from_secs(60));
            0
        }
        ("flood", _) => {
            let chunk = vec![b'x'; 1024 * 1024];
            let mut out = std::io::stdout();
            for _ in 0..8 {
                use std::io::Write;
                if out.write_all(&chunk).is_err() {
                    break;
                }
            }
            0
        }
        ("signed_out", "status --json") => {
            println!(r#"{{"BackendState":"NeedsLogin","Self":{{"DNSName":""}}}}"#);
            1
        }
        (_, "status --json") => {
            println!(
                r#"{{"BackendState":"Running","CurrentTailnet":{{"MagicDNSEnabled":true}},"Self":{{"DNSName":"machine.example-tailnet.ts.net.","Capabilities":["https://tailscale.com/cap/https","https://tailscale.com/cap/funnel"]}}}}"#
            );
            0
        }
        ("taken", "funnel status --json") => {
            println!(
                r#"{{"Web":{{"machine.example-tailnet.ts.net:443":{{"Handlers":{{"/":{{"Proxy":"http://127.0.0.1:3000"}}}}}}}}}}"#
            );
            0
        }
        (_, "funnel status --json") => {
            println!("{{}}");
            0
        }
        // A Tailscale version that only takes the target-less `off` form.
        ("targetless_off", "funnel --yes --https=443 http://127.0.0.1:43732 off") => 2,
        ("targetless_off", "funnel --yes --https=443 off") => 0,
        // A Tailscale version that refuses both forms.
        ("no_off", _) => 2,
        // Documented form (kb/1311): `off` after the original flags and target.
        (_, "funnel --yes --https=443 http://127.0.0.1:43732 off") => 0,
        _ => 2,
    }
}

type Case = (&'static str, fn(&Path) -> Result<(), String>);

fn check(condition: bool, what: &str) -> Result<(), String> {
    condition.then_some(()).ok_or_else(|| what.to_owned())
}

fn with_mode(mode: &str) {
    // Single-threaded runner: setting the variable before each spawn is safe.
    std::env::set_var(MODE, mode);
}

fn reads_host_from_validated_cli(root: &Path) -> Result<(), String> {
    with_mode("ok");
    let cli = validate_cli(root).map_err(|e| e.to_string())?;
    let host = read_gateway_host(&cli).map_err(|e| e.to_string())?;
    check(
        host.as_str() == "machine.example-tailnet.ts.net",
        "runtime host",
    )?;
    check(
        read_port_state(&cli, CLOUD_GATEWAY_PORT) == Ok(PortState::Free),
        "port free",
    )?;
    check(
        remove_our_funnel(&cli, CLOUD_GATEWAY_PORT).is_ok(),
        "off accepted",
    )?;
    with_mode("targetless_off");
    check(
        remove_our_funnel(&cli, CLOUD_GATEWAY_PORT).is_ok(),
        "target-less off used as the fallback",
    )?;
    with_mode("no_off");
    check(
        remove_our_funnel(&cli, CLOUD_GATEWAY_PORT) == Err(FunnelProblem::CliFailed),
        "both off forms refused is reported",
    )
}

fn friendly_problems(root: &Path) -> Result<(), String> {
    let cli = validate_cli(root).map_err(|e| e.to_string())?;
    with_mode("signed_out");
    check(
        read_gateway_host(&cli) == Err(FunnelProblem::SignedOut),
        "signed out",
    )?;
    with_mode("taken");
    check(
        read_port_state(&cli, CLOUD_GATEWAY_PORT) == Ok(PortState::Taken),
        "port taken",
    )?;
    check(
        validate_cli(&root.join("elsewhere")) == Err(FunnelProblem::NotInstalled),
        "not installed",
    )
}

fn hung_cli_is_killed_within_deadline(root: &Path) -> Result<(), String> {
    with_mode("hang");
    let cli = validate_cli(root).map_err(|e| e.to_string())?;
    let started = Instant::now();
    let result = run_cli(
        &cli,
        &["status".into(), "--json".into()],
        Duration::from_millis(500),
        1024,
    );
    check(
        matches!(result, Err(FunnelProblem::CliTimedOut)),
        "timeout reported",
    )?;
    check(
        started.elapsed() < Duration::from_secs(5),
        "killed promptly",
    )
}

fn oversized_output_is_refused(root: &Path) -> Result<(), String> {
    with_mode("flood");
    let cli = validate_cli(root).map_err(|e| e.to_string())?;
    let result = run_cli(
        &cli,
        &["status".into(), "--json".into()],
        Duration::from_secs(10),
        64 * 1024,
    );
    check(
        matches!(result, Err(FunnelProblem::CliFailed)),
        "output cap",
    )
}

fn argv_never_carries_secrets_or_hostnames(root: &Path) -> Result<(), String> {
    let log = root.join("argv.log");
    std::env::set_var(ARGV_LOG, &log);
    with_mode("ok");
    let cli = validate_cli(root).map_err(|e| e.to_string())?;
    let _ = read_gateway_host(&cli);
    let _ = read_port_state(&cli, CLOUD_GATEWAY_PORT);
    let _ = remove_our_funnel(&cli, CLOUD_GATEWAY_PORT);
    std::env::remove_var(ARGV_LOG);
    let text = std::fs::read_to_string(&log).map_err(|e| e.to_string())?;
    check(text.lines().count() == 3, "three calls logged")?;
    for line in text.lines() {
        check(
            !line.contains("mpg_") && !line.contains("mpc_") && !line.contains("ts.net"),
            "secret-free argv",
        )?;
    }
    Ok(())
}

fn main() {
    if let Ok(mode) = std::env::var(MODE) {
        std::process::exit(fake_cli(&mode));
    }
    let temp = tempfile::tempdir().expect("tempdir");
    let target = expected_cli_path(temp.path());
    std::fs::create_dir_all(target.parent().unwrap()).expect("install dir");
    std::fs::copy(std::env::current_exe().expect("exe"), &target).expect("copy fake cli");
    let cases: [Case; 5] = [
        (
            "funnel_reads_host_from_validated_cli",
            reads_host_from_validated_cli,
        ),
        ("funnel_friendly_problems", friendly_problems),
        (
            "funnel_hung_cli_is_killed_within_deadline",
            hung_cli_is_killed_within_deadline,
        ),
        (
            "funnel_oversized_output_is_refused",
            oversized_output_is_refused,
        ),
        (
            "funnel_argv_never_carries_secrets_or_hostnames",
            argv_never_carries_secrets_or_hostnames,
        ),
    ];
    let filter: Vec<String> = std::env::args()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .collect();
    let mut failed = 0;
    let mut ran = 0;
    for (name, case) in cases {
        if !filter.is_empty() && !filter.iter().any(|f| name.contains(f.as_str())) {
            continue;
        }
        ran += 1;
        match case(temp.path()) {
            Ok(()) => println!("test {name} ... ok"),
            Err(why) => {
                failed += 1;
                println!("test {name} ... FAILED ({why})");
            }
        }
    }
    std::env::remove_var(MODE);
    println!(
        "test result: {}. {} passed; {failed} failed",
        if failed == 0 { "ok" } else { "FAILED" },
        ran - failed
    );
    if failed > 0 {
        std::process::exit(1);
    }
}
