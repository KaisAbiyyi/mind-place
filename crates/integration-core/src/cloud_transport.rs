//! MP-R1-WP08 step 2c: the cloud-tier listener (MP-ADR-018 T1, T2, T6, T7,
//! T11, T12, T15).
//!
//! A socket separate from the local `127.0.0.1:43731` listener (which is not
//! changed). It binds loopback on its own port; Tailscale Funnel forwards the
//! public `https://<machine>.<tailnet>.ts.net` name to it (step 2d).
//!
//! Routes: the RFC 9728 / RFC 8414 / OIDC discovery documents, `GET
//! /authorize` (creates a pending consent request and waits for the owner's
//! local decision; no login form, no archive data), `POST /token`
//! (form-encoded only), `POST /register` (always `403`: advertised for the
//! Gemini app, Dynamic Client Registration stays off) and `POST /mcp`
//! (Streamable HTTP, JSON replies, `mcp::Tier::Cloud`). `GET /mcp` is `405`;
//! nothing produces SSE.
//!
//! Every request is checked against the runtime Funnel host name. Browser
//! `Origin` is refused on `/mcp` and `/token`. Forwarding headers are never
//! read. Tokens are accepted only in the `Authorization` header. `mpc_v1_`
//! bearers are refused here, and gateway tokens are refused by the loopback
//! listener. There is no admin or write surface.
//!
//! The listener runs only while the unlock epoch of the owner's session
//! consent is live. A lock (seen by any request or by the watchdog), `stop`
//! or drop closes the listener, revokes every token, code and pending request
//! (`OAuthCore::revoke_all`), and makes in-flight requests fail closed.
use crate::mcp::{self, Tier, BODY_LIMIT, MCP_PORT};
use crate::oauth::{
    AuthorizeError, AuthorizeRequest, Budget, ConsentOutcome, LimitDecision, LimitKey, OAuthCore,
    TokenRequest, ACCESS_TOKEN_PREFIX,
};
use crate::transport::{acquire_dispatch_permit, exactly_one, ServerSource, StoreTurn};
use crate::IntegrationError;
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use hyper::header::{
    ACCEPT, AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, HOST, LOCATION, ORIGIN, WWW_AUTHENTICATE,
};
use hyper::service::service_fn;
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use mind_place_archive::ArchiveStore;
#[cfg(feature = "vault-mcp")]
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_index::IndexStore;
use mind_place_security::{SecurityGate, UnlockLease};
use mind_place_state::StateStore;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{Notify, Semaphore};
use zeroize::Zeroizing;

/// Default loopback port Funnel forwards to. Never the local MCP port.
pub const CLOUD_GATEWAY_PORT: u16 = 43732;
/// T6: Claude allows 10 s for discovery and token requests and 30 s for
/// refresh. The gateway's own deadlines stay well below.
pub const DISCOVERY_DEADLINE: Duration = Duration::from_secs(5);
pub const TOKEN_DEADLINE: Duration = Duration::from_secs(5);
pub const MCP_DEADLINE: Duration = Duration::from_secs(25);
/// How long a browser waits on `/authorize` for the owner's local decision.
pub const AUTHORIZE_WAIT: Duration = Duration::from_secs(110);
const CONNECTION_DEADLINE: Duration = Duration::from_secs(120);
/// A client must send its complete request head within this time. Without it a
/// silent client would hold one of `MAX_CONNECTIONS` for `CONNECTION_DEADLINE`,
/// which only the owner's decision on the sign-in page needs.
pub const HEADER_DEADLINE: Duration = Duration::from_secs(10);
const FORM_LIMIT: usize = 8 * 1024;
const MAX_PARAMS: usize = 32;
const MAX_PARAM_LEN: usize = 2048;
const MAX_CONNECTIONS: usize = 24;
const MAX_DISPATCH_TASKS: usize = 4;
const WATCHDOG_PERIOD: Duration = Duration::from_millis(200);

type Wire = Response<Full<Bytes>>;

/// Affirmative owner consent for one gateway session (T11). It is bound to
/// the unlock epoch it was given in: a lock ends it, and starting the gateway
/// again needs a new consent. Create it only from an explicit owner action.
pub struct OwnerConsent {
    lease: UnlockLease,
}
impl OwnerConsent {
    pub fn given(security: &SecurityGate) -> crate::Result<Self> {
        Ok(Self {
            lease: security.require_unlocked()?,
        })
    }
}

/// Test seam (not for production): runs inside the `/mcp` worker after
/// dispatch and before the reply leaves, so a test can lock mid-request.
pub type ReplyHook = Arc<dyn Fn() + Send + Sync>;

pub struct CloudGatewayConfig {
    /// Loopback port; `0` picks a free port (tests).
    pub port: u16,
    #[doc(hidden)]
    pub before_mcp_reply: Option<ReplyHook>,
}
impl Default for CloudGatewayConfig {
    fn default() -> Self {
        Self {
            port: CLOUD_GATEWAY_PORT,
            before_mcp_reply: None,
        }
    }
}

#[derive(Clone)]
struct Ctx {
    source: ServerSource,
    security: SecurityGate,
    oauth: Arc<OAuthCore>,
    lease: UnlockLease,
    active: Arc<AtomicBool>,
    shutdown: Arc<Notify>,
    dispatch_slots: Arc<Semaphore>,
    turn: StoreTurn,
    host: String,
    resource_metadata_url: String,
    hook: Option<ReplyHook>,
}

impl Ctx {
    fn live(&self) -> bool {
        self.active.load(Ordering::Acquire) && self.security.validate_lease(self.lease).is_ok()
    }

    /// T11: close the listener and revoke everything.
    fn close(&self) {
        close(&self.active, &self.shutdown, &self.oauth);
    }

    fn open_state(&self) -> Option<StateStore> {
        match &self.source {
            ServerSource::Legacy { state_path, .. } => StateStore::open(state_path).ok(),
            #[cfg(feature = "vault-mcp")]
            ServerSource::Vault(archive) => archive.open_state_store().ok(),
        }
    }
}

fn close(active: &AtomicBool, shutdown: &Notify, oauth: &OAuthCore) {
    active.store(false, Ordering::Release);
    shutdown.notify_waiters();
    shutdown.notify_one();
    oauth.revoke_all();
}

// ---------------------------------------------------------------- responses

fn respond(status: u16, content_type: &str, body: Vec<u8>) -> Wire {
    Response::builder()
        .status(StatusCode::from_u16(status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR))
        .header(CONTENT_TYPE, content_type)
        .header("cache-control", "no-store")
        .header("pragma", "no-cache")
        .header("x-content-type-options", "nosniff")
        .header("referrer-policy", "no-referrer")
        .header("x-frame-options", "DENY")
        .header(
            "content-security-policy",
            "default-src 'none'; frame-ancestors 'none'",
        )
        .header("connection", "close")
        .body(Full::new(Bytes::from(body)))
        .expect("static HTTP headers")
}

fn json_response(status: u16, value: &Value) -> Wire {
    respond(
        status,
        "application/json",
        serde_json::to_vec(value).unwrap_or_default(),
    )
}

fn empty(status: u16) -> Wire {
    respond(status, "application/json", Vec::new())
}

fn text(status: u16, message: &str) -> Wire {
    respond(
        status,
        "text/plain; charset=utf-8",
        message.as_bytes().to_vec(),
    )
}

fn oauth_error(status: u16, code: &str) -> Wire {
    json_response(status, &json!({ "error": code }))
}

/// RFC 7591 error for the always-refusing registration endpoint (D2).
fn registration_refused() -> Wire {
    json_response(
        403,
        &json!({
            "error": "invalid_client_metadata",
            "error_description": "Dynamic client registration is disabled. Add this app in Mind Place and enter its client ID and secret."
        }),
    )
}

fn rpc_error(status: u16, code: i32, message: &str) -> Wire {
    json_response(
        status,
        &json!({"jsonrpc":"2.0","id":null,"error":{"code":code,"message":message}}),
    )
}

fn with_header(mut response: Wire, name: hyper::header::HeaderName, value: &str) -> Wire {
    if let Ok(value) = hyper::header::HeaderValue::from_str(value) {
        response.headers_mut().insert(name, value);
    }
    response
}

fn redirect(url: &str) -> Wire {
    with_header(empty(302), LOCATION, url)
}

fn bearer_challenge(ctx: &Ctx, invalid_token: bool) -> Wire {
    let value = if invalid_token {
        format!(
            "Bearer error=\"invalid_token\", resource_metadata=\"{}\"",
            ctx.resource_metadata_url
        )
    } else {
        format!("Bearer resource_metadata=\"{}\"", ctx.resource_metadata_url)
    };
    with_header(
        rpc_error(401, -32001, "Unauthorized"),
        WWW_AUTHENTICATE,
        &value,
    )
}

// ---------------------------------------------------------------- parsing

/// `application/json`, optionally with `charset=utf-8`, compared the way
/// RFC 9110 §8.3 says: type, subtype and parameter names case-insensitively,
/// whitespace around `;` and `=` ignored, the charset value case-insensitive
/// and optionally quoted. Any other parameter or charset is refused.
fn is_json_media_type(value: &str) -> bool {
    let mut parts = value.split(';');
    let essence = parts.next().unwrap_or_default().trim();
    if !essence.eq_ignore_ascii_case("application/json") {
        return false;
    }
    let mut charset_seen = false;
    for parameter in parts {
        let Some((name, raw)) = parameter.split_once('=') else {
            return false;
        };
        let raw = raw.trim();
        let unquoted = raw
            .strip_prefix('"')
            .and_then(|v| v.strip_suffix('"'))
            .unwrap_or(raw);
        if charset_seen
            || !name.trim().eq_ignore_ascii_case("charset")
            || !unquoted.eq_ignore_ascii_case("utf-8")
        {
            return false;
        }
        charset_seen = true;
    }
    true
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Percent-decodes one `application/x-www-form-urlencoded` component.
/// Malformed escapes, invalid UTF-8 and NUL fail closed.
pub(crate) fn form_decode(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'+' => out.push(b' '),
            b'%' => {
                let high = hex_value(*bytes.get(at + 1)?)?;
                let low = hex_value(*bytes.get(at + 2)?)?;
                out.push(high << 4 | low);
                at += 2;
            }
            byte => out.push(byte),
        }
        at += 1;
    }
    let decoded = String::from_utf8(out).ok()?;
    (!decoded.contains('\0')).then_some(decoded)
}

/// Parses a query string or form body. Any parameter repeated, malformed or
/// oversized rejects the whole request (RFC 6749 §3.1, §3.2).
pub(crate) fn parse_params(raw: &str) -> Option<HashMap<String, Zeroizing<String>>> {
    let mut params = HashMap::new();
    if raw.is_empty() {
        return Some(params);
    }
    for pair in raw.split('&') {
        if params.len() >= MAX_PARAMS || pair.len() > MAX_PARAM_LEN {
            return None;
        }
        let (name, value) = pair.split_once('=')?;
        let name = form_decode(name)?;
        let value = Zeroizing::new(form_decode(value)?);
        if name.is_empty() || params.insert(name, value).is_some() {
            return None;
        }
    }
    Some(params)
}

fn base64_decode(input: &str) -> Option<Zeroizing<Vec<u8>>> {
    fn value(byte: u8) -> Option<u32> {
        Some(match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    }
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() % 4 != 0 || bytes.len() > 2048 {
        return None;
    }
    let mut out = Zeroizing::new(Vec::with_capacity(bytes.len() / 4 * 3));
    for (index, chunk) in bytes.chunks(4).enumerate() {
        let last = index == bytes.len() / 4 - 1;
        let pad = chunk.iter().rev().take_while(|b| **b == b'=').count();
        if pad > 2 || (pad > 0 && !last) {
            return None;
        }
        let mut n = 0u32;
        for (i, byte) in chunk.iter().enumerate() {
            let v = if i >= 4 - pad { 0 } else { value(*byte)? };
            n |= v << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if pad < 2 {
            out.push((n >> 8) as u8);
        }
        if pad < 1 {
            out.push(n as u8);
        }
    }
    Some(out)
}

/// `Authorization: Basic` per RFC 6749 §2.3.1 (id and secret are each
/// form-urlencoded before base64).
fn parse_basic(header: &str) -> Option<(String, Zeroizing<String>)> {
    let encoded = header.strip_prefix("Basic ")?;
    let decoded = base64_decode(encoded.trim())?;
    let text = std::str::from_utf8(&decoded).ok()?;
    let (id, secret) = text.split_once(':')?;
    Some((form_decode(id)?, Zeroizing::new(form_decode(secret)?)))
}

async fn read_body(body: Incoming, limit: usize) -> Result<Zeroizing<Vec<u8>>, Wire> {
    let mut body = body;
    let mut bytes = Zeroizing::new(Vec::new());
    while let Some(frame) = body.frame().await {
        let frame = frame.map_err(|_| empty(400))?;
        if let Ok(data) = frame.into_data() {
            if data.len() > limit.saturating_sub(bytes.len()) {
                return Err(empty(413));
            }
            bytes.extend_from_slice(&data);
        }
    }
    Ok(bytes)
}

fn content_length_ok(headers: &hyper::HeaderMap, limit: usize) -> bool {
    headers.get_all(CONTENT_LENGTH).iter().count() <= 1
        && !headers
            .get(CONTENT_LENGTH)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.parse::<usize>().ok())
            .is_some_and(|length| length > limit)
}

// ---------------------------------------------------------------- routing

async fn handle(request: Request<Incoming>, ctx: Ctx) -> Result<Wire, std::convert::Infallible> {
    Ok(route(request, ctx).await)
}

async fn route(request: Request<Incoming>, ctx: Ctx) -> Wire {
    if !ctx.live() {
        ctx.close();
        return empty(503);
    }
    // The runtime Funnel name is the only accepted Host. Forwarding headers
    // (X-Forwarded-Host, Forwarded, ...) are never consulted.
    if exactly_one(request.headers(), HOST) != Some(ctx.host.as_str()) {
        return empty(421);
    }
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let method = request.method().clone();
    match path.as_str() {
        "/.well-known/oauth-protected-resource"
        | "/.well-known/oauth-protected-resource/mcp"
        | "/.well-known/oauth-authorization-server"
        | "/.well-known/openid-configuration" => {
            if method != Method::GET {
                return with_header(empty(405), hyper::header::ALLOW, "GET");
            }
            if query.is_some() {
                return empty(400);
            }
            deadline(DISCOVERY_DEADLINE, discovery(&ctx, &path)).await
        }
        "/authorize" => {
            if method != Method::GET {
                return with_header(empty(405), hyper::header::ALLOW, "GET");
            }
            authorize(&ctx, query.as_deref().unwrap_or_default()).await
        }
        "/token" => {
            if method != Method::POST {
                return with_header(empty(405), hyper::header::ALLOW, "POST");
            }
            if request.headers().contains_key(ORIGIN) {
                return empty(403);
            }
            if query.is_some() {
                return oauth_error(400, "invalid_request");
            }
            deadline(TOKEN_DEADLINE, token(&ctx, request)).await
        }
        // MP-ADR-018 D2 amendment: advertised so the Gemini app accepts the
        // metadata, but Dynamic Client Registration stays off. Every request is
        // refused without reading the body or touching the store.
        "/register" => {
            if method != Method::POST {
                return with_header(empty(405), hyper::header::ALLOW, "POST");
            }
            if ctx
                .oauth
                .check_limit(LimitKey::Anonymous, Budget::Discovery)
                != LimitDecision::Allowed
            {
                return empty(429);
            }
            registration_refused()
        }
        "/mcp" => {
            if method != Method::POST {
                // T7: no SSE stream, no session endpoint.
                return with_header(empty(405), hyper::header::ALLOW, "POST");
            }
            if request.headers().contains_key(ORIGIN) {
                return empty(403);
            }
            // T15: tokens only in the Authorization header; any query
            // (including `access_token`) is refused.
            if query.is_some() {
                return rpc_error(400, -32600, "Invalid Request");
            }
            deadline(MCP_DEADLINE, mcp_post(&ctx, request)).await
        }
        _ => empty(404),
    }
}

async fn deadline(limit: Duration, work: impl std::future::Future<Output = Wire>) -> Wire {
    match tokio::time::timeout(limit, work).await {
        Ok(response) => response,
        Err(_) => empty(503),
    }
}

/// Runs a blocking store operation under the shared store turn.
async fn blocking<T: Send + 'static>(
    ctx: &Ctx,
    work: impl FnOnce(&Ctx) -> Option<T> + Send + 'static,
) -> Option<T> {
    let turn = ctx.turn.0.clone().lock_owned().await;
    let permit = acquire_dispatch_permit(&ctx.dispatch_slots).ok()?;
    let ctx = ctx.clone();
    tokio::task::spawn_blocking(move || {
        let _turn = turn;
        let _permit = permit;
        if !ctx.live() {
            return None;
        }
        work(&ctx)
    })
    .await
    .ok()
    .flatten()
}

async fn discovery(ctx: &Ctx, path: &str) -> Wire {
    if ctx
        .oauth
        .check_limit(LimitKey::Anonymous, Budget::Discovery)
        != LimitDecision::Allowed
    {
        return empty(429);
    }
    if path.starts_with("/.well-known/oauth-protected-resource") {
        return json_response(200, &ctx.oauth.protected_resource_metadata());
    }
    let metadata = blocking(ctx, |ctx| {
        let state = ctx.open_state()?;
        ctx.oauth.authorization_server_metadata(&state).ok()
    })
    .await;
    match metadata {
        Some(value) if ctx.live() => json_response(200, &value),
        _ => empty(503),
    }
}

async fn authorize(ctx: &Ctx, query: &str) -> Wire {
    let Some(params) = parse_params(query) else {
        return text(400, "This sign-in request is not valid.");
    };
    let get = |name: &str| params.get(name).map(|v| v.as_str().to_owned());
    let request = AuthorizeRequest {
        response_type: get("response_type"),
        client_id: get("client_id"),
        redirect_uri: get("redirect_uri"),
        code_challenge: get("code_challenge"),
        code_challenge_method: get("code_challenge_method"),
        state: get("state"),
        scope: get("scope"),
        resource: get("resource"),
    };
    let created = blocking(ctx, move |ctx| {
        let state = ctx.open_state()?;
        Some(ctx.oauth.authorize(&state, &ctx.security, &request))
    })
    .await;
    let handle = match created {
        None => return empty(503),
        Some(Err(AuthorizeError::NoRedirect(_))) => {
            return text(400, "This sign-in request was refused.")
        }
        Some(Err(AuthorizeError::Redirect(url))) => return redirect(&url),
        Some(Err(AuthorizeError::RateLimited)) => return empty(429),
        Some(Err(AuthorizeError::Locked | AuthorizeError::Busy)) => return empty(503),
        Some(Ok(handle)) => handle,
    };
    let id = handle.id.clone();
    let mut outcome = handle.outcome;
    let waited = tokio::time::timeout(AUTHORIZE_WAIT, async {
        loop {
            let current = outcome.borrow_and_update().clone();
            if current != ConsentOutcome::Waiting {
                return current;
            }
            if outcome.changed().await.is_err() {
                return ConsentOutcome::Closed;
            }
        }
    })
    .await;
    match waited {
        // Fail closed: a lock between approval and reply discloses nothing.
        Ok(ConsentOutcome::Redirect(url)) if ctx.live() => redirect(&url),
        Ok(ConsentOutcome::Redirect(_)) => {
            ctx.close();
            empty(503)
        }
        Ok(_) => text(
            403,
            "This sign-in request was closed. Start again from the app.",
        ),
        Err(_) => {
            ctx.oauth.abandon(&id);
            text(
                408,
                "This sign-in request was not approved in time. Start again from the app.",
            )
        }
    }
}

async fn token(ctx: &Ctx, request: Request<Incoming>) -> Wire {
    let content_type = exactly_one(request.headers(), CONTENT_TYPE)
        .map(|v| v.to_ascii_lowercase().replace(' ', ""));
    if !matches!(
        content_type.as_deref(),
        Some(
            "application/x-www-form-urlencoded" | "application/x-www-form-urlencoded;charset=utf-8"
        )
    ) {
        return oauth_error(415, "invalid_request");
    }
    if !content_length_ok(request.headers(), FORM_LIMIT) {
        return oauth_error(413, "invalid_request");
    }
    let basic = match request.headers().get_all(AUTHORIZATION).iter().count() {
        0 => None,
        1 => match exactly_one(request.headers(), AUTHORIZATION).and_then(parse_basic) {
            Some(credentials) => Some(credentials),
            None => return oauth_error(401, "invalid_client"),
        },
        _ => return oauth_error(400, "invalid_request"),
    };
    let body = match read_body(request.into_body(), FORM_LIMIT).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let Some(params) = std::str::from_utf8(&body).ok().and_then(parse_params) else {
        return oauth_error(400, "invalid_request");
    };
    let get = |name: &str| params.get(name).map(|v| v.as_str().to_owned());
    let secret = |name: &str| params.get(name).cloned();
    let used_basic = basic.is_some();
    let token_request = TokenRequest {
        grant_type: get("grant_type"),
        code: secret("code"),
        redirect_uri: get("redirect_uri"),
        code_verifier: secret("code_verifier"),
        refresh_token: secret("refresh_token"),
        resource: get("resource"),
        client_id: get("client_id"),
        client_secret: secret("client_secret"),
        basic,
    };
    let result = blocking(ctx, move |ctx| {
        let state = ctx.open_state()?;
        Some(
            ctx.oauth
                .token(&state, &ctx.security, &token_request)
                .map(|issued| issued.to_json()),
        )
    })
    .await;
    match result {
        Some(Ok(body)) if ctx.live() => respond(200, "application/json", body.as_bytes().to_vec()),
        Some(Ok(_)) | None => {
            if !ctx.live() {
                ctx.close();
            }
            oauth_error(503, "temporarily_unavailable")
        }
        Some(Err(error)) => {
            let response = oauth_error(error.status(), error.code());
            if error == crate::oauth::TokenError::InvalidClient && used_basic {
                with_header(response, WWW_AUTHENTICATE, "Basic realm=\"mind-place\"")
            } else {
                response
            }
        }
    }
}

async fn mcp_post(ctx: &Ctx, request: Request<Incoming>) -> Wire {
    // Authenticate before reading the body.
    let bearer = match request.headers().get_all(AUTHORIZATION).iter().count() {
        0 => return bearer_challenge(ctx, false),
        1 => match exactly_one(request.headers(), AUTHORIZATION)
            .and_then(|v| v.strip_prefix("Bearer "))
        {
            Some(token) if token.starts_with(ACCESS_TOKEN_PREFIX) => {
                Zeroizing::new(token.to_owned())
            }
            _ => return bearer_challenge(ctx, true),
        },
        _ => return bearer_challenge(ctx, true),
    };
    let Some(grant) = ctx.oauth.validate_access_token(&ctx.security, &bearer) else {
        return bearer_challenge(ctx, true);
    };
    let client = grant.client_id.clone();
    match ctx
        .oauth
        .check_limit(LimitKey::Client(client.clone()), Budget::Mcp)
    {
        LimitDecision::Allowed => {}
        _ => return rpc_error(429, -32003, "Rate limited"),
    }
    let headers = request.headers();
    if !exactly_one(headers, CONTENT_TYPE).is_some_and(is_json_media_type) {
        return empty(415);
    }
    // JSON is the only reply type; a client that refuses JSON gets a JSON
    // error, never an event stream (T7).
    if let Some(accept) = exactly_one(headers, ACCEPT) {
        let accept = accept.to_ascii_lowercase();
        if !accept.contains("application/json") && !accept.contains("*/*") {
            return rpc_error(406, -32600, "Not Acceptable");
        }
    } else if headers.get_all(ACCEPT).iter().count() > 1 {
        return rpc_error(406, -32600, "Not Acceptable");
    }
    if !content_length_ok(headers, BODY_LIMIT) {
        return empty(413);
    }
    let header = |name: &'static str| {
        exactly_one(headers, hyper::header::HeaderName::from_static(name)).map(str::to_owned)
    };
    let version = header("mcp-protocol-version").unwrap_or_else(|| mcp::FIRST_HTTP_LEGACY.into());
    let method = header("mcp-method");
    let name = header("mcp-name");
    let body = match read_body(request.into_body(), BODY_LIMIT).await {
        Ok(body) => body,
        Err(response) => return response,
    };
    let parsed = match serde_json::from_slice::<Value>(&body) {
        Ok(value) if !value.is_array() => value,
        _ => return rpc_error(400, -32700, "Parse error"),
    };
    let reply = blocking(ctx, move |ctx| {
        let authenticator = ctx.oauth.authenticator(&ctx.security);
        let tier = Tier::Cloud(&authenticator);
        let reply = match &ctx.source {
            ServerSource::Legacy {
                archive,
                state_path,
                index_path,
            } => {
                let state = StateStore::open(state_path).ok()?;
                // MP-9C: the plaintext legacy archive has no per-source
                // visibility gate; refuse while any tombstone exists.
                if !matches!(state.has_source_redactions(), Ok(false)) {
                    return None;
                }
                let index = IndexStore::open(index_path).ok()?;
                let core = crate::IntegrationCore::new(archive, &index, &ctx.security);
                mcp::dispatch(
                    &core,
                    &state,
                    tier,
                    &bearer,
                    parsed,
                    &version,
                    method.as_deref(),
                    name.as_deref(),
                )
            }
            #[cfg(feature = "vault-mcp")]
            ServerSource::Vault(archive) => {
                let _privacy = archive.disclosure_fence().ok()?;
                let state = archive.open_state_store().ok()?;
                let index = archive.open_index_store().ok()?;
                let core = crate::IntegrationCore::new_vault(archive, &index, &ctx.security);
                mcp::dispatch(
                    &core,
                    &state,
                    tier,
                    &bearer,
                    parsed,
                    &version,
                    method.as_deref(),
                    name.as_deref(),
                )
            }
        };
        // A connected agent is use: it postpones the idle lock (MP-SEC-13).
        if matches!(reply.status, 200 | 202) {
            ctx.security.note_use();
        }
        if let Some(hook) = &ctx.hook {
            hook();
        }
        // Fail closed: nothing leaves after a lock or stop.
        if !ctx.live() {
            return None;
        }
        Some(reply)
    })
    .await;
    let Some(reply) = reply else {
        if !ctx.live() {
            ctx.close();
        }
        return empty(503);
    };
    let response = crate::transport::wire(reply.status, reply.body);
    let bytes = http_body_util::BodyExt::collect(response.into_body())
        .await
        .map(|c| c.to_bytes())
        .unwrap_or_default();
    if !ctx.live() {
        ctx.close();
        return empty(503);
    }
    // T1: a 401 from dispatch (for example a client revoked straight through
    // `ClientAuthority` while its access token is still in memory) carries
    // the same challenge as every other 401 on this route.
    if reply.status == 401 {
        return bearer_challenge(ctx, true);
    }
    // T10: egress breaker per client; the reply that trips it is withheld.
    if ctx.oauth.record_egress(&client, bytes.len() as u64) != LimitDecision::Allowed {
        return rpc_error(429, -32003, "Rate limited");
    }
    let status = reply.status;
    respond(status, "application/json", bytes.to_vec())
}

// ---------------------------------------------------------------- server

/// The cloud-tier listener. `stop` or drop closes it and revokes every
/// gateway token, code and pending request.
pub struct CloudGatewayServer {
    active: Arc<AtomicBool>,
    shutdown: Arc<Notify>,
    oauth: Arc<OAuthCore>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    local_addr: SocketAddr,
}

impl CloudGatewayServer {
    #[allow(clippy::too_many_arguments)]
    pub async fn start_legacy(
        archive: ArchiveStore,
        state_path: PathBuf,
        index_path: PathBuf,
        security: SecurityGate,
        oauth: Arc<OAuthCore>,
        consent: OwnerConsent,
        turn: StoreTurn,
        config: CloudGatewayConfig,
    ) -> std::io::Result<Self> {
        Self::start_source(
            ServerSource::Legacy {
                archive,
                state_path,
                index_path,
            },
            security,
            oauth,
            consent,
            turn,
            config,
        )
        .await
    }

    #[cfg(feature = "vault-mcp")]
    pub async fn start_vault(
        archive: Arc<VaultCaptureStore>,
        security: SecurityGate,
        oauth: Arc<OAuthCore>,
        consent: OwnerConsent,
        turn: StoreTurn,
        config: CloudGatewayConfig,
    ) -> std::io::Result<Self> {
        Self::start_source(
            ServerSource::Vault(archive),
            security,
            oauth,
            consent,
            turn,
            config,
        )
        .await
    }

    async fn start_source(
        source: ServerSource,
        security: SecurityGate,
        oauth: Arc<OAuthCore>,
        consent: OwnerConsent,
        turn: StoreTurn,
        config: CloudGatewayConfig,
    ) -> std::io::Result<Self> {
        // The consent must belong to the current unlock epoch.
        security
            .validate_lease(consent.lease)
            .map_err(|_| std::io::Error::other(IntegrationError::Locked))?;
        if config.port == MCP_PORT {
            return Err(std::io::Error::other(IntegrationError::InvalidRequest));
        }
        // Loopback only. An occupied port fails; it never falls back.
        let listener = TcpListener::bind(SocketAddr::V4(SocketAddrV4::new(
            Ipv4Addr::LOCALHOST,
            config.port,
        )))
        .await?;
        let local_addr = listener.local_addr()?;
        let host = oauth.host().as_str().to_owned();
        let active = Arc::new(AtomicBool::new(true));
        let shutdown = Arc::new(Notify::new());
        let ctx = Ctx {
            source,
            security: security.clone(),
            oauth: oauth.clone(),
            lease: consent.lease,
            active: active.clone(),
            shutdown: shutdown.clone(),
            dispatch_slots: Arc::new(Semaphore::new(MAX_DISPATCH_TASKS)),
            turn,
            resource_metadata_url: format!(
                "https://{host}/.well-known/oauth-protected-resource/mcp"
            ),
            host,
            hook: config.before_mcp_reply,
        };
        let accept_ctx = ctx.clone();
        let accept = tokio::spawn(async move {
            let slots = Arc::new(Semaphore::new(MAX_CONNECTIONS));
            loop {
                tokio::select! {
                    biased;
                    _ = accept_ctx.shutdown.notified() => break,
                    connection = listener.accept() => {
                        let Ok((socket, peer)) = connection else { break };
                        if !accept_ctx.live() {
                            accept_ctx.close();
                            break;
                        }
                        if !peer.ip().is_loopback() {
                            continue;
                        }
                        let Ok(permit) = slots.clone().try_acquire_owned() else { continue };
                        let ctx = accept_ctx.clone();
                        tokio::spawn(async move {
                            let _permit = permit;
                            let svc = service_fn(move |request| handle(request, ctx.clone()));
                            let connection = hyper::server::conn::http1::Builder::new()
                                .keep_alive(false)
                                .timer(TokioTimer::new())
                                .header_read_timeout(HEADER_DEADLINE)
                                .serve_connection(TokioIo::new(socket), svc);
                            let _ = tokio::time::timeout(CONNECTION_DEADLINE, connection).await;
                        });
                    }
                }
            }
            // Dropping the listener here closes the socket.
            accept_ctx.close();
        });
        // T11: a lock closes the listener even when no request arrives.
        let watch_ctx = ctx.clone();
        let watchdog = tokio::spawn(async move {
            let mut tick = tokio::time::interval(WATCHDOG_PERIOD);
            loop {
                tick.tick().await;
                if !watch_ctx.live() {
                    watch_ctx.close();
                    break;
                }
            }
        });
        Ok(Self {
            active,
            shutdown,
            oauth,
            tasks: vec![accept, watchdog],
            local_addr,
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn is_active(&self) -> bool {
        self.active.load(Ordering::Acquire)
    }

    pub fn oauth(&self) -> &Arc<OAuthCore> {
        &self.oauth
    }

    /// T11: close the listener and revoke every token, code and pending
    /// request. Restarting needs a fresh `OwnerConsent`.
    pub fn stop(&self) {
        close(&self.active, &self.shutdown, &self.oauth);
        for task in &self.tasks {
            task.abort();
        }
    }
}

impl Drop for CloudGatewayServer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn form_parsing_rejects_duplicates_and_bad_escapes() {
        let params = parse_params("a=1&b=x+y%2Fz").unwrap();
        assert_eq!(params["a"].as_str(), "1");
        assert_eq!(params["b"].as_str(), "x y/z");
        for bad in ["a=1&a=2", "a", "a=%zz", "a=%4", "=1", "a=%00", "a=%ff"] {
            assert!(parse_params(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn basic_credentials_decode_per_rfc6749() {
        // "id%3Ax:s p" -> id "id:x", secret "s p"
        let (id, secret) = parse_basic("Basic aWQlM0F4OnMrcA==").unwrap();
        assert_eq!(id, "id:x");
        assert_eq!(secret.as_str(), "s p");
        for bad in [
            "Bearer abc",
            "Basic",
            "Basic !!!!",
            "Basic YQ",
            "Basic YWJj",
        ] {
            assert!(parse_basic(bad).is_none(), "{bad}");
        }
    }
}
