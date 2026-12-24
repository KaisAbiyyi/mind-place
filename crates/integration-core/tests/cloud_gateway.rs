//! MP-R1-WP08 step 2c: the cloud listener over a REAL loopback socket
//! (MP-ADR-018 gate C: C1, C3, C8–C13). Synthetic archive and clients only.
//! These tests never contact Tailscale, Anthropic or Google: the "Funnel"
//! here is the test sending the public Host header to the loopback port.
//!
//! Waiting is bounded polling on observable state (a pending request, the
//! listener flag); no assertion depends on timing except the C13 deadline
//! budgets, which are generous upper bounds.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::IndexStore;
use mind_place_integration::cloud_transport::{
    CloudGatewayConfig, CloudGatewayServer, OwnerConsent, ReplyHook,
};
use mind_place_integration::oauth::{
    pkce_s256, ClientClass, ClientMode, GatewayHost, Limits, OAuthCore, RegisteredClient,
    SystemClock,
};
use mind_place_integration::transport::{LocalMcpServer, StoreTurn};
use mind_place_integration::{mcp, ClientAuthority, IntegrationCore};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

const HOST: &str = "machine.example-tailnet.ts.net";
const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const SECRET_TEXT: &str = "amber eclipse knowledge";
const CONV: &str = "44444444-4444-4444-8444-444444444444";
/// C13 upper bounds, far below Claude's 10 s / 30 s (T6).
const DISCOVERY_BUDGET: Duration = Duration::from_secs(2);
const TOKEN_BUDGET: Duration = Duration::from_secs(2);

struct Fixture {
    temp: tempfile::TempDir,
    archive: ArchiveStore,
    _index: IndexStore,
    state: StateStore,
    security: SecurityGate,
    oauth: Arc<OAuthCore>,
    source: String,
}

impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(temp.path().join("archive-v1")).unwrap();
        let state = StateStore::open(temp.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(temp.path().join("index.sqlite3")).unwrap();
        archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: CONV.into(),
                source_url: format!("https://chatgpt.com/c/{CONV}"),
                title: "Gateway".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-05T11:00:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: "m1".into(),
                    role: "user".into(),
                    text: SECRET_TEXT.into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        index.sync(&archive, &state).unwrap();
        let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp8-gateway").unwrap();
        let probe = IntegrationCore::new(&archive, &index, &security)
            .execute_batch(
                &mind_place_integration::ToolBatch {
                    calls: vec![mind_place_integration::ToolCall {
                        name: mind_place_integration::ToolName::MemorySearch,
                        arguments: json!({"queries": ["amber eclipse"]}),
                    }],
                },
                || Ok(()),
            )
            .unwrap();
        let source = probe.results[0].result["hits"][0]["source_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let oauth = Arc::new(OAuthCore::new(
            GatewayHost::parse(HOST).unwrap(),
            Arc::new(SystemClock::default()),
            Limits::default(),
        ));
        Self {
            temp,
            archive,
            _index: index,
            state,
            security,
            oauth,
            source,
        }
    }

    fn register(&self, class: ClientClass, mode: ClientMode) -> RegisteredClient {
        let client = self
            .oauth
            .register_client(&self.state, &self.security, "Claude", class, mode)
            .unwrap();
        ClientAuthority::new(&self.state, &self.security)
            .grant_read_sources(&client.record.id, std::slice::from_ref(&self.source))
            .unwrap();
        client
    }

    fn client_count(&self) -> usize {
        self.oauth
            .list_clients(&self.state, &self.security)
            .unwrap()
            .len()
    }

    async fn start(&self, hook: Option<ReplyHook>) -> CloudGatewayServer {
        CloudGatewayServer::start_legacy(
            self.archive.clone(),
            self.state.path().to_owned(),
            self.temp.path().join("index.sqlite3"),
            self.security.clone(),
            self.oauth.clone(),
            OwnerConsent::given(&self.security).unwrap(),
            StoreTurn::default(),
            CloudGatewayConfig {
                port: 0,
                before_mcp_reply: hook,
            },
        )
        .await
        .unwrap()
    }
}

// ------------------------------------------------------------ raw HTTP

#[derive(Debug, Clone)]
struct Reply {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
}
impl Reply {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
    fn json(&self) -> Value {
        serde_json::from_str(&self.body).unwrap_or(Value::Null)
    }
}

fn send(addr: SocketAddr, raw: String) -> std::io::Result<Reply> {
    let mut stream = std::net::TcpStream::connect(addr)?;
    stream.set_read_timeout(Some(Duration::from_secs(30)))?;
    stream.write_all(raw.as_bytes())?;
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes)?;
    let text = String::from_utf8(bytes).map_err(std::io::Error::other)?;
    let (head, body) = text
        .split_once("\r\n\r\n")
        .ok_or_else(|| std::io::Error::other("no HTTP head"))?;
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .and_then(|l| l.split(' ').nth(1))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| std::io::Error::other("no status"))?;
    let headers = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .collect();
    Ok(Reply {
        status,
        headers,
        body: body.to_owned(),
    })
}

fn request(method: &str, path: &str, host: &str, headers: &[(&str, &str)], body: &str) -> String {
    let mut raw = format!("{method} {path} HTTP/1.1\r\nHost: {host}\r\n");
    for (name, value) in headers {
        raw.push_str(&format!("{name}: {value}\r\n"));
    }
    raw.push_str(&format!(
        "Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    ));
    raw
}

async fn call(addr: SocketAddr, raw: String) -> Reply {
    tokio::task::spawn_blocking(move || send(addr, raw).unwrap())
        .await
        .unwrap()
}

async fn timed(addr: SocketAddr, raw: String) -> (Reply, Duration) {
    let started = Instant::now();
    let reply = call(addr, raw).await;
    (reply, started.elapsed())
}

fn get(path: &str) -> String {
    request("GET", path, HOST, &[], "")
}

fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(A[((n >> (18 - 6 * i)) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn form(pairs: &[(&str, &str)]) -> String {
    pairs
        .iter()
        .map(|(k, v)| {
            format!(
                "{}={}",
                mind_place_integration::oauth::percent_encode(k),
                mind_place_integration::oauth::percent_encode(v)
            )
        })
        .collect::<Vec<_>>()
        .join("&")
}

fn token_post(body: &str, basic: Option<(&str, &str)>) -> String {
    let auth =
        basic.map(|(id, secret)| format!("Basic {}", base64(format!("{id}:{secret}").as_bytes())));
    let mut headers = vec![("Content-Type", "application/x-www-form-urlencoded")];
    if let Some(auth) = auth.as_deref() {
        headers.push(("Authorization", auth));
    }
    request("POST", "/token", HOST, &headers, body)
}

fn mcp_post(token: Option<&str>, method: &str, params: Value) -> String {
    let body = json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}).to_string();
    let auth = token.map(|t| format!("Bearer {t}"));
    let mut headers = vec![
        ("Content-Type", "application/json"),
        ("Accept", "application/json, text/event-stream"),
        ("MCP-Protocol-Version", mcp::CLAUDE_LEGACY),
    ];
    if let Some(auth) = auth.as_deref() {
        headers.push(("Authorization", auth));
    }
    request("POST", "/mcp", HOST, &headers, &body)
}

fn authorize_path(client: &RegisteredClient, redirect: &str) -> String {
    format!(
        "/authorize?{}",
        form(&[
            ("response_type", "code"),
            ("client_id", client.client_id()),
            ("redirect_uri", redirect),
            ("code_challenge", &pkce_s256(VERIFIER).unwrap()),
            ("code_challenge_method", "S256"),
            ("state", "xyz"),
        ])
    )
}

async fn wait_until(mut check: impl FnMut() -> bool) -> bool {
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(10) {
        if check() {
            return true;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    false
}

/// Browser hits /authorize; the owner approves locally; returns the code.
async fn sign_in(f: &Fixture, addr: SocketAddr, client: &RegisteredClient) -> String {
    let path = authorize_path(client, CLAUDE_CB);
    let browser = tokio::task::spawn_blocking(move || send(addr, get(&path)).unwrap());
    assert!(
        wait_until(|| f.oauth.pending_requests(&f.security).unwrap().len() == 1).await,
        "a pending request appears"
    );
    let id = f.oauth.pending_requests(&f.security).unwrap()[0].id.clone();
    f.oauth.approve(&f.state, &f.security, &id).unwrap();
    let reply = browser.await.unwrap();
    assert_eq!(reply.status, 302, "{reply:?}");
    let location = reply.header("location").unwrap().to_owned();
    assert!(location.starts_with(&format!("{CLAUDE_CB}?code=")));
    assert_eq!(reply.header("referrer-policy"), Some("no-referrer"));
    location
        .split("code=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_owned()
}

struct Tokens {
    access: String,
    refresh: String,
}

async fn exchange(addr: SocketAddr, client: &RegisteredClient, code: &str) -> (Tokens, Duration) {
    let body = form(&[
        ("grant_type", "authorization_code"),
        ("code", code),
        ("redirect_uri", CLAUDE_CB),
        ("code_verifier", VERIFIER),
    ]);
    let (reply, elapsed) = timed(
        addr,
        token_post(
            &body,
            Some((client.client_id(), client.client_secret().unwrap())),
        ),
    )
    .await;
    assert_eq!(reply.status, 200, "{reply:?}");
    assert_eq!(reply.header("cache-control"), Some("no-store"));
    let json = reply.json();
    assert_eq!(json["token_type"], "Bearer");
    (
        Tokens {
            access: json["access_token"].as_str().unwrap().to_owned(),
            refresh: json["refresh_token"].as_str().unwrap().to_owned(),
        },
        elapsed,
    )
}

// ------------------------------------------------------------ tests

#[tokio::test]
async fn c1_c13_discovery_full_flow_and_deadlines_over_a_real_socket() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    assert_ne!(addr.port(), mcp::MCP_PORT);
    assert!(addr.ip().is_loopback());

    let mut timings = Vec::new();
    for path in [
        "/.well-known/oauth-protected-resource",
        "/.well-known/oauth-protected-resource/mcp",
    ] {
        let (reply, elapsed) = timed(addr, get(path)).await;
        timings.push((path, elapsed));
        assert_eq!(reply.status, 200);
        let json = reply.json();
        assert_eq!(json["resource"], format!("https://{HOST}/mcp"));
        assert_eq!(
            json["authorization_servers"],
            json!([format!("https://{HOST}")])
        );
    }
    for path in [
        "/.well-known/oauth-authorization-server",
        "/.well-known/openid-configuration",
    ] {
        let (reply, elapsed) = timed(addr, get(path)).await;
        timings.push((path, elapsed));
        assert_eq!(reply.status, 200);
        let json = reply.json();
        assert_eq!(json["issuer"], format!("https://{HOST}"));
        assert_eq!(json["code_challenge_methods_supported"], json!(["S256"]));
        assert_eq!(
            json["registration_endpoint"],
            format!("https://{HOST}/register")
        );
    }
    // D2 amendment: the advertised registration endpoint always refuses and
    // never creates a client.
    let clients_before = f.client_count();
    let register = request(
        "POST",
        "/register",
        HOST,
        &[("Content-Type", "application/json")],
        r#"{"redirect_uris":["https://oauth-redirect.googleusercontent.com/r/x"]}"#,
    );
    let refused = call(addr, register).await;
    assert_eq!(refused.status, 403);
    assert_eq!(refused.json()["error"], "invalid_client_metadata");
    let wrong_method = call(addr, get("/register")).await;
    assert_eq!(wrong_method.status, 405);
    assert_eq!(wrong_method.header("allow"), Some("POST"));
    assert_eq!(f.client_count(), clients_before);
    // Unauthenticated /mcp: 401 with resource_metadata, never 200.
    let (unauth, elapsed) = timed(addr, mcp_post(None, "tools/list", json!({}))).await;
    timings.push(("/mcp unauthenticated", elapsed));
    assert_eq!(unauth.status, 401);
    assert_eq!(
        unauth.header("www-authenticate"),
        Some(format!(
            "Bearer resource_metadata=\"https://{HOST}/.well-known/oauth-protected-resource/mcp\""
        ))
        .as_deref()
    );

    let code = sign_in(&f, addr, &client).await;
    let (tokens, token_elapsed) = exchange(addr, &client, &code).await;
    timings.push(("/token code exchange", token_elapsed));

    let listed = call(
        addr,
        mcp_post(Some(&tokens.access), "tools/list", json!({})),
    )
    .await;
    assert_eq!(listed.status, 200, "{listed:?}");
    assert_eq!(listed.header("content-type"), Some("application/json"));
    let names: Vec<String> = listed.json()["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    let expected: Vec<String> = mcp::cloud_catalog()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(names, expected);
    let search = call(
        addr,
        mcp_post(
            Some(&tokens.access),
            "tools/call",
            json!({"name":"curated_topics","arguments":{}}),
        ),
    )
    .await;
    assert_eq!(search.status, 200, "{search:?}");
    assert!(search.body.contains("_mp_boundary"));
    // MP-R1-WP09: bulk context packing stays local-tier only; it is refused on
    // the cloud tier (raw search and fetch are allowed there only inside the
    // client's read grants).
    let raw = call(
        addr,
        mcp_post(
            Some(&tokens.access),
            "tools/call",
            json!({"name":"context_build","arguments":{"queries":["amber eclipse"]}}),
        ),
    )
    .await;
    assert_eq!(raw.status, 403, "{raw:?}");
    assert!(!raw.body.contains("amber"));

    // Refresh (Claude: rotated).
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &tokens.refresh),
    ]);
    let (refreshed, elapsed) = timed(
        addr,
        token_post(
            &body,
            Some((client.client_id(), client.client_secret().unwrap())),
        ),
    )
    .await;
    timings.push(("/token refresh", elapsed));
    assert_eq!(refreshed.status, 200);
    assert_ne!(refreshed.json()["refresh_token"], json!(tokens.refresh));

    for (name, elapsed) in &timings {
        eprintln!("C13 {name}: {} ms", elapsed.as_millis());
        let budget = if name.starts_with("/token") {
            TOKEN_BUDGET
        } else {
            DISCOVERY_BUDGET
        };
        assert!(*elapsed < budget, "{name} took {elapsed:?}");
    }
    drop(server);
}

#[tokio::test]
async fn c3_off_list_redirects_never_redirect_over_the_socket() {
    let f = Fixture::new();
    let claude = f.register(ClientClass::Claude, ClientMode::Confidential);
    let gemini = f.register(ClientClass::GeminiApp, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    for (client, redirect) in [
        (&claude, "https://claude.ai/api/mcp/auth_callback/x"),
        (
            &claude,
            "https://oauth-redirect.googleusercontent.com/r/app",
        ),
        (&gemini, "https://oauth-redirect.googleusercontent.com/r"),
        // Narrowed after Gate L: only /r/user_bound_custom-mcp-<id>.
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/app",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/a/app",
        ),
        (&gemini, "https://evil.test/r/app"),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/app?x=1",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/a%2Fb",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/../x",
        ),
    ] {
        let reply = call(addr, get(&authorize_path(client, redirect))).await;
        assert_eq!(reply.status, 400, "{redirect}");
        assert!(reply.header("location").is_none(), "{redirect}");
        assert!(reply
            .header("content-type")
            .unwrap()
            .starts_with("text/plain"));
    }
    // Duplicate parameters are refused outright.
    let dup = format!("{}&client_id=x", authorize_path(&claude, CLAUDE_CB));
    assert_eq!(call(addr, get(&dup)).await.status, 400);
    // PKCE plain: an error redirect, no code.
    let plain = authorize_path(&claude, CLAUDE_CB).replace("S256", "plain");
    let reply = call(addr, get(&plain)).await;
    assert_eq!(reply.status, 302);
    let location = reply.header("location").unwrap();
    assert!(location.starts_with(&format!("{CLAUDE_CB}?error=invalid_request")));
    assert!(!location.contains("code="));
    assert!(f.oauth.pending_requests(&f.security).unwrap().is_empty());
}

#[tokio::test]
async fn c9_host_origin_and_forwarding_headers() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    let list = || mcp_post(Some(&tokens.access), "tools/list", json!({}));

    for host in [
        "127.0.0.1",
        "other.example-tailnet.ts.net",
        "machine.example-tailnet.ts.net:443",
    ] {
        let raw = list().replacen(&format!("Host: {HOST}"), &format!("Host: {host}"), 1);
        assert_eq!(call(addr, raw).await.status, 421, "{host}");
    }
    // A forwarding header naming the right host does not rescue a wrong Host.
    let forwarded = list().replacen(
        &format!("Host: {HOST}\r\n"),
        &format!("Host: 127.0.0.1\r\nX-Forwarded-Host: {HOST}\r\nForwarded: host={HOST}\r\n"),
        1,
    );
    assert_eq!(call(addr, forwarded).await.status, 421);
    // Forwarding headers are tolerated (Funnel may add them) but never used.
    let with_xff = list().replacen(
        &format!("Host: {HOST}\r\n"),
        &format!("Host: {HOST}\r\nX-Forwarded-For: 203.0.113.9\r\nX-Forwarded-Proto: https\r\n"),
        1,
    );
    assert_eq!(call(addr, with_xff).await.status, 200);
    // Browser Origin on /mcp and /token.
    let origin = list().replacen(
        &format!("Host: {HOST}\r\n"),
        &format!("Host: {HOST}\r\nOrigin: https://evil.test\r\n"),
        1,
    );
    assert_eq!(call(addr, origin).await.status, 403);
    let token_origin = token_post("grant_type=refresh_token", None).replacen(
        &format!("Host: {HOST}\r\n"),
        &format!("Host: {HOST}\r\nOrigin: https://claude.ai\r\n"),
        1,
    );
    assert_eq!(call(addr, token_origin).await.status, 403);
    // Two Host headers.
    let two = list().replacen(
        &format!("Host: {HOST}\r\n"),
        &format!("Host: {HOST}\r\nHost: {HOST}\r\n"),
        1,
    );
    assert_ne!(call(addr, two).await.status, 200);
}

#[tokio::test]
async fn c10_no_admin_or_write_surface_and_no_cross_tier_credentials() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    // A curation grant slipped into state still opens nothing on the cloud tier.
    f.state
        .grant_client_curation_topic(&client.record.id, "topic:v1:alpha")
        .ok();
    let local = ClientAuthority::new(&f.state, &f.security)
        .issue("Local", &[ClientCapability::Read])
        .unwrap();
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;

    let listed = call(
        addr,
        mcp_post(Some(&tokens.access), "tools/list", json!({})),
    )
    .await;
    let count = listed.json()["result"]["tools"].as_array().unwrap().len();
    assert_eq!(count, mcp::cloud_catalog().len());
    for tool in mind_place_integration::write_tool_catalog() {
        let reply = call(
            addr,
            mcp_post(
                Some(&tokens.access),
                "tools/call",
                json!({"name": tool.name.as_str(), "arguments": {}}),
            ),
        )
        .await;
        assert_eq!(reply.status, 403);
    }
    // mpc_v1_ local bearer at the cloud listener.
    let reply = call(
        addr,
        mcp_post(Some(local.credential()), "tools/list", json!({})),
    )
    .await;
    assert_eq!(reply.status, 401);
    assert!(reply
        .header("www-authenticate")
        .unwrap()
        .contains("invalid_token"));
    // No owner, admin or listing routes exist.
    for path in [
        "/", "/admin", "/clients", "/approve", "/pending", "/mcp/sse",
    ] {
        assert_eq!(call(addr, get(path)).await.status, 404, "{path}");
    }
    // /register exists only to refuse (D2 amendment): never a listing or write surface.
    assert_eq!(call(addr, get("/register")).await.status, 405);
    // Cloud token at the loopback listener.
    let local_server = LocalMcpServer::start(
        f.archive.clone(),
        f.security.clone(),
        f.state.path().to_owned(),
        f.temp.path().join("index.sqlite3"),
    )
    .await
    .unwrap();
    let raw = mcp_post(Some(&tokens.access), "tools/list", json!({})).replacen(
        &format!("Host: {HOST}"),
        "Host: 127.0.0.1:43731",
        1,
    );
    let reply = call(SocketAddr::from(([127, 0, 0, 1], mcp::MCP_PORT)), raw).await;
    assert_eq!(reply.status, 401);
    local_server.stop();
    // The cloud listener refuses to start on the local port.
    let clash = CloudGatewayServer::start_legacy(
        f.archive.clone(),
        f.state.path().to_owned(),
        f.temp.path().join("index.sqlite3"),
        f.security.clone(),
        f.oauth.clone(),
        OwnerConsent::given(&f.security).unwrap(),
        StoreTurn::default(),
        CloudGatewayConfig {
            port: mcp::MCP_PORT,
            before_mcp_reply: None,
        },
    )
    .await;
    assert!(clash.is_err());
}

#[tokio::test]
async fn c11_no_sse_and_token_endpoint_media_types() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    let auth = format!("Bearer {}", tokens.access);
    let sse_get = request(
        "GET",
        "/mcp",
        HOST,
        &[("Accept", "text/event-stream"), ("Authorization", &auth)],
        "",
    );
    let reply = call(addr, sse_get).await;
    assert_eq!(reply.status, 405);
    let sse_only = mcp_post(Some(&tokens.access), "tools/list", json!({})).replace(
        "Accept: application/json, text/event-stream",
        "Accept: text/event-stream",
    );
    let reply = call(addr, sse_only).await;
    assert_eq!(reply.status, 406);
    assert_eq!(reply.header("content-type"), Some("application/json"));
    for reply in [
        call(
            addr,
            mcp_post(Some(&tokens.access), "tools/list", json!({})),
        )
        .await,
        call(addr, get("/.well-known/openid-configuration")).await,
    ] {
        assert!(!reply
            .header("content-type")
            .unwrap_or_default()
            .contains("event-stream"));
    }
    // /token: JSON body refused; form only.
    let json_token = request(
        "POST",
        "/token",
        HOST,
        &[("Content-Type", "application/json")],
        r#"{"grant_type":"refresh_token"}"#,
    );
    assert_eq!(call(addr, json_token).await.status, 415);
    // Token in a query string is refused, even with a valid header.
    let raw = mcp_post(Some(&tokens.access), "tools/list", json!({})).replacen(
        "POST /mcp ",
        &format!("POST /mcp?access_token={} ", tokens.access),
        1,
    );
    assert_eq!(call(addr, raw).await.status, 400);
    let raw = mcp_post(None, "tools/list", json!({})).replacen(
        "POST /mcp ",
        &format!("POST /mcp?access_token={} ", tokens.access),
        1,
    );
    assert_eq!(call(addr, raw).await.status, 400);
    // invalid_client over Basic carries a Basic challenge.
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &tokens.refresh),
    ]);
    let reply = call(
        addr,
        token_post(&body, Some((client.client_id(), "mpg_cs_v1_wrong"))),
    )
    .await;
    assert_eq!(reply.status, 401);
    assert_eq!(reply.json()["error"], "invalid_client");
    assert!(reply
        .header("www-authenticate")
        .unwrap()
        .starts_with("Basic"));
}

/// Review fixes for #247. P1: `/mcp` compares the JSON media type the way
/// RFC 9110 says (case, whitespace, quoted charset), so a vendor that sends
/// `charset=UTF-8` is not refused with 415. P2: a 401 that comes from
/// dispatch (client revoked straight through `ClientAuthority` while its
/// access token is still in memory) carries the T1 challenge.
#[tokio::test]
async fn mcp_media_type_is_normalized_and_every_401_carries_the_challenge() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    let with_type = |value: &str| {
        mcp_post(Some(&tokens.access), "tools/list", json!({})).replace(
            "Content-Type: application/json\r\n",
            &format!("Content-Type: {value}\r\n"),
        )
    };
    for accepted in [
        "application/json",
        "application/json; charset=utf-8",
        "application/json; charset=UTF-8",
        "application/json;charset=utf-8",
        "Application/JSON ; Charset = \"utf-8\"",
    ] {
        let reply = call(addr, with_type(accepted)).await;
        assert_eq!(reply.status, 200, "{accepted}");
    }
    for refused in [
        "text/json",
        "application/json; charset=latin-1",
        "application/json; boundary=x",
        "application/json; charset=utf-8; charset=utf-8",
        "application/jsonx",
    ] {
        let reply = call(addr, with_type(refused)).await;
        assert_eq!(reply.status, 415, "{refused}");
    }

    // Revoke through the client store only: the access token is still in
    // the OAuth core's memory, so dispatch is what refuses it.
    ClientAuthority::new(&f.state, &f.security)
        .revoke(&client.record.id)
        .unwrap();
    let reply = call(
        addr,
        mcp_post(Some(&tokens.access), "tools/list", json!({})),
    )
    .await;
    assert_eq!(reply.status, 401);
    let challenge = reply.header("www-authenticate").unwrap();
    assert!(
        challenge.starts_with("Bearer error=\"invalid_token\""),
        "{challenge}"
    );
    assert!(challenge.contains("resource_metadata=\""), "{challenge}");
}

#[tokio::test]
async fn c8_lock_stop_and_in_flight_requests_fail_closed() {
    // (a) In flight: the reply is computed, then the owner locks before it
    // leaves. Nothing is disclosed and everything is revoked.
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let gate = f.security.clone();
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let trigger = armed.clone();
    let hook: ReplyHook = Arc::new(move || {
        if trigger.load(std::sync::atomic::Ordering::SeqCst) {
            gate.lock();
        }
    });
    let server = f.start(Some(hook)).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    armed.store(true, std::sync::atomic::Ordering::SeqCst);
    let reply = call(
        addr,
        mcp_post(
            Some(&tokens.access),
            "tools/call",
            json!({"name":"memory_search","arguments":{"queries":["amber eclipse"]}}),
        ),
    )
    .await;
    assert_eq!(reply.status, 503);
    assert!(!reply.body.contains("amber"));
    assert!(wait_until(|| !server.is_active()).await);
    assert_eq!(f.oauth.live_counts(), (0, 0, 0, 0));
    // The listener is closed: a new connection is refused or gets 503.
    let after =
        tokio::task::spawn_blocking(move || send(addr, get("/.well-known/openid-configuration")))
            .await
            .unwrap();
    assert!(after.map(|r| r.status == 503).unwrap_or(true));
    // Unlocking again does not resurrect the session (fresh consent needed).
    f.security.unlock(b"synthetic-wp8-gateway").unwrap();
    assert!(!server.is_active());
    drop(server);

    // (b) Idle lock: the watchdog closes the listener without any request.
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    f.security.lock();
    assert!(wait_until(|| !server.is_active()).await);
    assert_eq!(f.oauth.live_counts(), (0, 0, 0, 0));
    f.security.unlock(b"synthetic-wp8-gateway").unwrap();
    assert!(f
        .oauth
        .validate_access_token(&f.security, &tokens.access)
        .is_none());
    drop(server);

    // (c) Stop with a browser waiting on /authorize: it gets no redirect.
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let path = authorize_path(&client, CLAUDE_CB);
    let browser = tokio::task::spawn_blocking(move || send(addr, get(&path)));
    assert!(wait_until(|| f.oauth.pending_requests(&f.security).unwrap().len() == 1).await);
    server.stop();
    let waited = browser.await.unwrap();
    if let Ok(reply) = waited {
        assert!(reply.header("location").is_none(), "{reply:?}");
        assert_ne!(reply.status, 302);
    }
    assert_eq!(f.oauth.live_counts(), (0, 0, 0, 0));
    assert!(!server.is_active());
    let refused =
        tokio::task::spawn_blocking(move || send(addr, get("/.well-known/openid-configuration")))
            .await
            .unwrap();
    assert!(refused.map(|r| r.status == 503).unwrap_or(true));
}

#[tokio::test]
async fn c12_no_secret_in_urls_logs_audit_or_files() {
    let f = Fixture::new();
    let client = f.register(ClientClass::Claude, ClientMode::Confidential);
    let server = f.start(None).await;
    let addr = server.local_addr();
    let code = sign_in(&f, addr, &client).await;
    let (tokens, _) = exchange(addr, &client, &code).await;
    let body = form(&[
        ("grant_type", "refresh_token"),
        ("refresh_token", &tokens.refresh),
    ]);
    let refreshed = call(
        addr,
        token_post(
            &body,
            Some((client.client_id(), client.client_secret().unwrap())),
        ),
    )
    .await;
    let refreshed_json = refreshed.json();
    let read = call(
        addr,
        mcp_post(
            Some(refreshed_json["access_token"].as_str().unwrap()),
            "tools/call",
            json!({"name":"curated_topics","arguments":{}}),
        ),
    )
    .await;
    assert_eq!(read.status, 200);
    let secrets = [
        client.client_secret().unwrap().to_owned(),
        tokens.access.clone(),
        tokens.refresh.clone(),
        refreshed_json["access_token"].as_str().unwrap().to_owned(),
        refreshed_json["refresh_token"].as_str().unwrap().to_owned(),
        VERIFIER.to_owned(),
        code.clone(),
    ];
    // The MCP reply never echoes a credential.
    for secret in &secrets {
        assert!(!read.body.contains(secret.as_str()));
    }
    // The audit is content-free.
    let audit =
        serde_json::to_string(&f.state.client_audit(&client.record.id, 200).unwrap()).unwrap();
    for secret in &secrets {
        assert!(!audit.contains(secret.as_str()));
    }
    assert!(!audit.contains(client.client_id()));
    // Nothing on disk holds a secret or the client id (state database, WAL,
    // index, archive): only hashes are stored.
    server.stop();
    let mut stack = vec![f.temp.path().to_owned()];
    let mut scanned = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let bytes = std::fs::read(&path).unwrap();
            let haystack = String::from_utf8_lossy(&bytes);
            scanned += 1;
            for secret in secrets
                .iter()
                .map(String::as_str)
                .chain([client.client_id()])
            {
                assert!(
                    !haystack.contains(secret),
                    "secret found in {}",
                    path.display()
                );
            }
        }
    }
    assert!(scanned > 0);
    // No secret is in this process's argv (the listener takes none; the
    // Tailscale adapter of step 2d has its own argv check).
    let argv = std::env::args().collect::<Vec<_>>().join(" ");
    for secret in &secrets {
        assert!(!argv.contains(secret.as_str()));
    }
}

/// MP-R1-WP09.8 S5: clients that connect and never finish their request head
/// fill every slot, but only until the header deadline. A real client is then
/// served, long before the connection deadline of the sign-in page.
#[tokio::test]
async fn silent_clients_cannot_hold_the_gateway_past_the_header_deadline() {
    let f = Fixture::new();
    let server = f.start(None).await;
    let addr = server.local_addr();
    let mut silent = Vec::new();
    for index in 0..24 {
        let mut stream = std::net::TcpStream::connect(addr).unwrap();
        // Half never send a byte; half stop in the middle of a header.
        if index % 2 == 0 {
            stream
                .write_all(b"GET /mcp HTTP/1.1\r\nHost: slow")
                .unwrap();
        }
        silent.push(stream);
    }
    let started = Instant::now();
    let path = "/.well-known/oauth-protected-resource/mcp";
    let mut refused = 0;
    let served = loop {
        let raw = get(path);
        let reply = tokio::task::spawn_blocking(move || send(addr, raw))
            .await
            .unwrap();
        match reply {
            Ok(reply) => break reply,
            Err(_) => refused += 1,
        }
        assert!(
            started.elapsed()
                < mind_place_integration::cloud_transport::HEADER_DEADLINE + Duration::from_secs(5),
            "silent clients still hold every slot"
        );
        tokio::time::sleep(Duration::from_millis(200)).await;
    };
    assert_eq!(served.status, 200);
    assert!(refused > 0, "the silent clients did fill every slot");
    drop(silent);
    server.stop();
}
