//! MP-R1-WP08 step 2b: the cloud-tier OAuth authorization server core
//! (MP-ADR-018 D2, D3, T1–T5, T8–T11, T13, T15). **No sockets.** The cloud
//! listener (step 2c) parses HTTP and calls into this module.
//!
//! Storage: client registrations are persistent state client records (see
//! `registry`). Pending consent requests, authorization codes, access tokens
//! and refresh tokens live **in memory only**, keyed by SHA-256 hashes, and
//! are bound to the unlock epoch: lock, stop or helper exit calls
//! [`OAuthCore::revoke_all`], and an epoch change alone already invalidates
//! every one of them. After a lock the owner reconnects each client (T11).
//!
//! Time comes from an injectable [`Clock`], so every expiry and rate-limit
//! test is deterministic.
pub mod limits;
pub mod redirect;
pub mod registry;

pub use limits::{Budget, LimitDecision, LimitKey, Limits, Window};
pub use registry::{
    parse_client_id, registered_client, CloudClientRecord, ParsedClientId, RegisteredClient,
    CLIENT_ID_PREFIX, CLIENT_SECRET_PREFIX,
};

use crate::mcp::{CloudAuthenticator, CloudPrincipal};
use crate::{IntegrationError, Result};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use tokio::sync::watch;
use zeroize::Zeroizing;

/// T9: access-token lifetime. The ADR ceiling is 15 minutes; this gateway
/// uses the ceiling. Claude refreshes proactively up to 5 minutes before
/// expiry (T6), so 15 minutes leaves a 10-minute working window.
pub const ACCESS_TOKEN_TTL_MS: u64 = 15 * 60_000;
/// Authorization codes are single-use and short-lived.
pub const AUTH_CODE_TTL_MS: u64 = 60_000;
/// How long a consent request waits for the owner.
pub const PENDING_TTL_MS: u64 = 5 * 60_000;
/// Refresh-token idle lifetime (also bounded by the unlock epoch).
pub const REFRESH_TOKEN_TTL_MS: u64 = 24 * 3_600_000;

pub const ACCESS_TOKEN_PREFIX: &str = "mpg_at_v1_";
pub const REFRESH_TOKEN_PREFIX: &str = "mpg_rt_v1_";
pub const AUTH_CODE_PREFIX: &str = "mpg_ac_v1_";
/// MP-R1-WP09: opaque one-time ticket behind a Windows sign-in notification.
pub const CONSENT_NOTICE_PREFIX: &str = "mpg_cn_v1_";

pub const MAX_PENDING: usize = 16;
pub const MAX_PENDING_PER_CLIENT: usize = 4;
pub const MAX_CODES: usize = 256;
pub const MAX_TOKENS: usize = 4096;
/// Opaque client `state`, echoed back unchanged. The Gemini app sends about
/// 1000 characters (Gate L, 2026-12-06), so this matches the transport's
/// per-parameter bound; at most `MAX_PENDING` are held at once.
pub const MAX_STATE_PARAM_LEN: usize = 2048;
pub const MAX_SCOPE_PARAM_LEN: usize = 256;

/// Client class (D3, T8). Decides the redirect allow-list and refresh rotation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientClass {
    Claude,
    GeminiApp,
}

/// Token-endpoint authentication mode, fixed at registration (T5, risk f).
/// There is no default: the owner picks one explicitly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientMode {
    /// `client_secret_basic` or `client_secret_post`.
    Confidential,
    /// Token endpoint auth method `none`; PKCE is the only proof at `/token`.
    Public,
}

// ---------------------------------------------------------------- clock

/// Milliseconds from an arbitrary, monotonic origin.
pub trait Clock: Send + Sync {
    fn now_ms(&self) -> u64;
}

pub struct SystemClock {
    origin: std::time::Instant,
}
impl Default for SystemClock {
    fn default() -> Self {
        Self {
            origin: std::time::Instant::now(),
        }
    }
}
impl Clock for SystemClock {
    fn now_ms(&self) -> u64 {
        u64::try_from(self.origin.elapsed().as_millis()).unwrap_or(u64::MAX)
    }
}

/// A clock that only moves when told to (tests).
#[derive(Default)]
pub struct ManualClock(AtomicU64);
impl ManualClock {
    pub fn advance(&self, ms: u64) {
        self.0.fetch_add(ms, Ordering::SeqCst);
    }
}
impl Clock for ManualClock {
    fn now_ms(&self) -> u64 {
        self.0.load(Ordering::SeqCst)
    }
}

// ---------------------------------------------------------------- host

/// The runtime public host name (D1: read from the Tailscale CLI, never
/// hard-coded or stored). Validated as a lowercase DNS name under `ts.net`,
/// without a port.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GatewayHost(String);
impl GatewayHost {
    pub fn parse(host: &str) -> Result<Self> {
        let host = host.strip_suffix('.').unwrap_or(host);
        let labels: Vec<&str> = host.split('.').collect();
        let valid = host.len() <= 253
            && host.ends_with(".ts.net")
            // `<machine>.<tailnet-name>.ts.net` (D1).
            && labels.len() >= 4
            && labels.iter().all(|label| {
                !label.is_empty()
                    && label.len() <= 63
                    && !label.starts_with('-')
                    && !label.ends_with('-')
                    && label
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
            });
        if !valid {
            return Err(IntegrationError::InvalidRequest);
        }
        Ok(Self(host.to_owned()))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
    /// The issuer and the only authorization server (T1).
    pub fn issuer(&self) -> String {
        format!("https://{}", self.0)
    }
    /// The canonical resource: the MCP URL exactly (T1, T3).
    pub fn resource(&self) -> String {
        format!("https://{}/mcp", self.0)
    }
}

// ---------------------------------------------------------------- helpers

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Lookup key of a bearer value this process issued (authorization code,
/// access token, refresh token, notification ticket).
///
/// Plain SHA-256 is the right function here, and a password hash would not be:
/// every accepted value is `prefix` + 64 hex digits, 256 bits taken from the
/// operating system's random generator by [`random_token`], so there is nothing
/// to guess offline. No password, PIN, name or other owner-chosen text can get
/// here: any other shape is refused before hashing. The owner password is
/// handled only by `mind-place-security` (Argon2id).
fn random_token_hash(prefix: &str, token: &str) -> Option<String> {
    let digits = token.strip_prefix(prefix)?;
    if digits.len() != 64
        || !digits
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return None;
    }
    Some(hex(&Sha256::digest(token.as_bytes())))
}

fn random_token(prefix: &str) -> Result<Zeroizing<String>> {
    random_token_from(prefix, |bytes| getrandom::fill(bytes).map_err(|_| ()))
}

/// The generator is a parameter only so a test can prove that a token is
/// exactly its output and that a failing generator issues nothing.
fn random_token_from(
    prefix: &str,
    fill: impl FnOnce(&mut [u8]) -> std::result::Result<(), ()>,
) -> Result<Zeroizing<String>> {
    let mut bytes = Zeroizing::new([0u8; 32]);
    fill(bytes.as_mut()).map_err(|_| IntegrationError::CredentialGeneration)?;
    Ok(Zeroizing::new(format!("{prefix}{}", hex(bytes.as_ref()))))
}

fn random_id() -> Result<String> {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).map_err(|_| IntegrationError::CredentialGeneration)?;
    Ok(hex(&bytes))
}

fn base64url_nopad(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (u32::from(chunk[0]) << 16)
            | (u32::from(*chunk.get(1).unwrap_or(&0)) << 8)
            | u32::from(*chunk.get(2).unwrap_or(&0));
        let emit = chunk.len() + 1;
        for i in 0..emit {
            out.push(ALPHABET[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn is_pkce_charset(value: &str) -> bool {
    value
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~'))
}

/// RFC 7636: S256 challenge of a verifier. `None` for a malformed verifier.
pub fn pkce_s256(verifier: &str) -> Option<String> {
    if !(43..=128).contains(&verifier.len()) || !is_pkce_charset(verifier) {
        return None;
    }
    Some(base64url_nopad(&Sha256::digest(verifier.as_bytes())))
}

fn valid_challenge(challenge: &str) -> bool {
    challenge.len() == 43
        && challenge
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

/// Percent-encodes everything outside the RFC 3986 unreserved set.
pub fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for b in value.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------- errors

/// `/authorize` failures. `NoRedirect` is shown to the browser as an error
/// page and never redirects (unknown client or redirect URI not on the
/// allow-list, RFC 6749 §4.1.2.1). `Redirect` carries the error redirect for
/// a request whose client and redirect URI were already validated.
#[derive(Debug, PartialEq, Eq)]
pub enum AuthorizeError {
    Locked,
    RateLimited,
    NoRedirect(&'static str),
    Redirect(String),
    Busy,
}

/// `/token` failures with their RFC 6749 §5.2 / RFC 8707 error codes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenError {
    InvalidRequest,
    InvalidClient,
    InvalidGrant,
    UnsupportedGrantType,
    InvalidTarget,
    RateLimited,
    Locked,
    ServerError,
}
impl TokenError {
    pub fn code(self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::InvalidClient => "invalid_client",
            Self::InvalidGrant => "invalid_grant",
            Self::UnsupportedGrantType => "unsupported_grant_type",
            Self::InvalidTarget => "invalid_target",
            Self::RateLimited | Self::Locked => "temporarily_unavailable",
            Self::ServerError => "server_error",
        }
    }
    pub fn status(self) -> u16 {
        match self {
            Self::InvalidClient => 401,
            Self::RateLimited => 429,
            Self::Locked => 503,
            Self::ServerError => 500,
            _ => 400,
        }
    }
}

// ---------------------------------------------------------------- requests

/// Parsed `/authorize` query. Every field is optional on the wire; the core
/// decides what is missing.
#[derive(Clone, Debug, Default)]
pub struct AuthorizeRequest {
    pub response_type: Option<String>,
    pub client_id: Option<String>,
    pub redirect_uri: Option<String>,
    pub code_challenge: Option<String>,
    pub code_challenge_method: Option<String>,
    pub state: Option<String>,
    pub scope: Option<String>,
    pub resource: Option<String>,
}

/// How the client authenticated at `/token`, as the listener parsed it.
pub struct TokenRequest {
    pub grant_type: Option<String>,
    pub code: Option<Zeroizing<String>>,
    pub redirect_uri: Option<String>,
    pub code_verifier: Option<Zeroizing<String>>,
    pub refresh_token: Option<Zeroizing<String>>,
    pub resource: Option<String>,
    /// `client_id` form field.
    pub client_id: Option<String>,
    /// `client_secret` form field (`client_secret_post`).
    pub client_secret: Option<Zeroizing<String>>,
    /// `Authorization: Basic` credentials (`client_secret_basic`).
    pub basic: Option<(String, Zeroizing<String>)>,
}

/// Successful `/token` response. Not Debug/Clone.
pub struct TokenResponse {
    access_token: Zeroizing<String>,
    refresh_token: Zeroizing<String>,
    pub expires_in_secs: u64,
    /// True when the refresh token in this response differs from the one
    /// presented (always for the authorization-code grant).
    pub rotated: bool,
}
impl TokenResponse {
    pub fn access_token(&self) -> &str {
        &self.access_token
    }
    pub fn refresh_token(&self) -> &str {
        &self.refresh_token
    }
    /// RFC 6749 §5.1 body.
    pub fn to_json(&self) -> Zeroizing<String> {
        Zeroizing::new(
            json!({
                "access_token": self.access_token.as_str(),
                "token_type": "Bearer",
                "expires_in": self.expires_in_secs,
                "refresh_token": self.refresh_token.as_str(),
            })
            .to_string(),
        )
    }
}

/// The owner's view of a waiting consent request (T13). No secrets, no
/// redirect URI, no challenge.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct PendingRequestView {
    pub id: String,
    pub client_id: String,
    pub client_name: String,
    pub class: ClientClass,
    pub waiting_ms: u64,
}

/// MP-R1-WP09: what a quick-action sign-in notification may carry. Only the
/// owner-given app name is meant to be shown (T15); the ticket is an opaque,
/// single-use handle kept in process memory for the Allow/Deny action and is
/// never displayed, logged or put on a command line.
pub struct ConsentNotice {
    pub ticket: Zeroizing<String>,
    pub app_name: String,
    /// Time left before the request (and so the ticket) expires.
    pub expires_in_ms: u64,
}

impl std::fmt::Debug for ConsentNotice {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsentNotice")
            .field("ticket", &"..")
            .field("app_name", &self.app_name)
            .field("expires_in_ms", &self.expires_in_ms)
            .finish()
    }
}

/// The owner's quick action on a sign-in notification.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConsentDecision {
    Allow,
    Deny,
}

/// What the browser waiting on `/authorize` gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConsentOutcome {
    Waiting,
    /// 302 to this URL (it carries the code by protocol).
    Redirect(String),
    /// Expired or revoked before a decision; no redirect.
    Closed,
}

/// Handle to a created consent request. The id is a local handle for the
/// owner UI; the public side only holds the receiver.
pub struct PendingHandle {
    pub id: String,
    pub outcome: watch::Receiver<ConsentOutcome>,
}

/// How a client authenticated at `/token` (risk f evidence).
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum TokenAuthMethod {
    ClientSecretBasic,
    ClientSecretPost,
    None,
}

/// What the gateway saw of one client's latest sign-in, for the owner's L
/// gate evidence (MP-ADR-018 risks b, d, f and T3). In memory only, never
/// persisted, and it holds no secret: the redirect URI is public by protocol.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize)]
pub struct ConnectionFacts {
    /// Redirect URI of the latest valid `/authorize` request (risk d).
    pub redirect_uri: Option<String>,
    /// Whether that `/authorize` request carried `resource` (T3).
    pub authorize_sent_resource: Option<bool>,
    /// The owner approved it.
    pub approved: bool,
    /// The client came back to `/token` (risk b), whether or not client
    /// authentication then accepted it (see `token_auth_refused`).
    pub token_called: bool,
    /// How it tried to authenticate there (risk f).
    pub token_auth_method: Option<TokenAuthMethod>,
    /// Client authentication at `/token` refused it (for example a
    /// confidential client that sent no secret). `token_called` stays true.
    pub token_auth_refused: bool,
    /// Whether that `/token` request carried `resource` (T3).
    pub token_sent_resource: Option<bool>,
    /// A refresh succeeded at least once.
    pub refreshed: bool,
}

/// Bound on remembered clients (registrations are few; this caps memory).
const MAX_FACTS: usize = 64;

/// A live, validated access token.
#[derive(Clone, Debug)]
pub struct AccessGrant {
    pub client_id: String,
    pub principal: CloudPrincipal,
}

// ---------------------------------------------------------------- records

struct Pending {
    client_state_id: String,
    client_name: String,
    class: ClientClass,
    redirect_uri: String,
    challenge: String,
    state_param: Option<String>,
    epoch: u64,
    created_ms: u64,
    sender: watch::Sender<ConsentOutcome>,
    /// MP-R1-WP09: hash of the one notification ticket issued for this
    /// request, if any. It lives and dies with the request (expiry, lock,
    /// epoch change, revoke, approve, deny).
    notice_ticket: Option<String>,
}

struct Code {
    client_state_id: String,
    redirect_uri: String,
    challenge: String,
    epoch: u64,
    expires_ms: u64,
    /// Set once redeemed: the family to revoke if the code is replayed.
    redeemed_family: Option<u64>,
}

struct Access {
    client_state_id: String,
    credential_hash: String,
    family: u64,
    epoch: u64,
    expires_ms: u64,
}

struct Refresh {
    client_state_id: String,
    class: ClientClass,
    resource: String,
    family: u64,
    epoch: u64,
    expires_ms: u64,
    /// A rotated-out token: presenting it again revokes the family.
    rotated: bool,
}

#[derive(Default)]
struct Inner {
    pending: HashMap<String, Pending>,
    codes: HashMap<String, Code>,
    access: HashMap<String, Access>,
    refresh: HashMap<String, Refresh>,
    next_family: u64,
}

impl Inner {
    fn revoke_family(&mut self, family: u64) {
        self.access.retain(|_, a| a.family != family);
        self.refresh.retain(|_, r| r.family != family);
    }

    fn revoke_client(&mut self, client_state_id: &str) {
        self.access
            .retain(|_, a| a.client_state_id != client_state_id);
        self.refresh
            .retain(|_, r| r.client_state_id != client_state_id);
        self.codes
            .retain(|_, c| c.client_state_id != client_state_id);
        self.pending.retain(|_, p| {
            let keep = p.client_state_id != client_state_id;
            if !keep {
                let _ = p.sender.send(ConsentOutcome::Closed);
            }
            keep
        });
    }

    fn purge(&mut self, now_ms: u64, epoch: Option<u64>) {
        let live = |e: u64| epoch == Some(e);
        self.pending.retain(|_, p| {
            let keep = live(p.epoch) && now_ms < p.created_ms.saturating_add(PENDING_TTL_MS);
            if !keep {
                let _ = p.sender.send(ConsentOutcome::Closed);
            }
            keep
        });
        self.codes
            .retain(|_, c| live(c.epoch) && now_ms < c.expires_ms);
        self.access
            .retain(|_, a| live(a.epoch) && now_ms < a.expires_ms);
        self.refresh
            .retain(|_, r| live(r.epoch) && now_ms < r.expires_ms);
    }

    fn clear(&mut self) {
        for pending in self.pending.values() {
            let _ = pending.sender.send(ConsentOutcome::Closed);
        }
        self.pending.clear();
        self.codes.clear();
        self.access.clear();
        self.refresh.clear();
    }
}

struct AuthedClient {
    state_id: String,
    class: ClientClass,
    mode: ClientMode,
    credential_hash: String,
}

// ---------------------------------------------------------------- registry API

/// Owner-only: register a client while no gateway runs (registrations are
/// persistent; the id and secret are returned once).
pub fn register_cloud_client(
    state: &StateStore,
    security: &SecurityGate,
    display_name: &str,
    class: ClientClass,
    mode: ClientMode,
) -> Result<RegisteredClient> {
    registry::register(state, security, display_name, class, mode)
}

/// Owner-only: registered cloud clients (any state), no credential material.
pub fn list_cloud_clients(
    state: &StateStore,
    security: &SecurityGate,
) -> Result<Vec<CloudClientRecord>> {
    let lease = security.require_unlocked()?;
    let clients = registry::list(state)?;
    security.validate_lease(lease)?;
    Ok(clients)
}

// ---------------------------------------------------------------- core

/// The authorization server for one gateway session. Create it when the
/// gateway starts (after owner consent), drop it or call `revoke_all` when
/// the gateway stops.
pub struct OAuthCore {
    host: GatewayHost,
    clock: Arc<dyn Clock>,
    inner: Mutex<Inner>,
    limiter: Mutex<limits::Limiter>,
    facts: Mutex<HashMap<String, ConnectionFacts>>,
    /// Bumped whenever something the owner's app list shows may have changed
    /// (sign-in facts, a tripped or reset breaker, a revoke). The UI reloads
    /// the list only when this moves, instead of on every status poll.
    changes: AtomicU64,
}

impl OAuthCore {
    pub fn new(host: GatewayHost, clock: Arc<dyn Clock>, limits: Limits) -> Self {
        Self {
            host,
            clock,
            inner: Mutex::new(Inner::default()),
            limiter: Mutex::new(limits::Limiter::new(limits)),
            facts: Mutex::new(HashMap::new()),
            changes: AtomicU64::new(0),
        }
    }

    /// A counter that moves whenever the owner's app list may have changed.
    /// Only its movement matters, not its value.
    pub fn changes(&self) -> u64 {
        self.changes.load(Ordering::Acquire)
    }

    fn changed(&self) {
        self.changes.fetch_add(1, Ordering::AcqRel);
    }

    fn note(&self, client_state_id: &str, update: impl FnOnce(&mut ConnectionFacts)) {
        if let Ok(mut facts) = self.facts.lock() {
            if !facts.contains_key(client_state_id) && facts.len() >= MAX_FACTS {
                return;
            }
            update(facts.entry(client_state_id.to_owned()).or_default());
        }
        self.changed();
    }

    /// Owner-only: the latest sign-in facts per client state id. They survive
    /// `revoke_all` (so the owner can read them after a lock) and are dropped
    /// when the client is revoked.
    pub fn connection_facts(
        &self,
        security: &SecurityGate,
    ) -> Result<Vec<(String, ConnectionFacts)>> {
        let lease = security.require_unlocked()?;
        let mut list: Vec<_> = self
            .facts
            .lock()
            .map_err(|_| IntegrationError::Locked)?
            .iter()
            .map(|(id, f)| (id.clone(), f.clone()))
            .collect();
        security.validate_lease(lease)?;
        list.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(list)
    }

    pub fn host(&self) -> &GatewayHost {
        &self.host
    }

    fn inner(&self) -> Result<MutexGuard<'_, Inner>> {
        // A poisoned lock fails closed.
        self.inner.lock().map_err(|_| IntegrationError::Locked)
    }

    fn now(&self) -> u64 {
        self.clock.now_ms()
    }

    // ------------------------------------------------------------ limits

    /// T10: draw one request from `budget` for `key`.
    pub fn check_limit(&self, key: LimitKey, budget: Budget) -> LimitDecision {
        match self.limiter.lock() {
            Ok(mut limiter) => limiter.check(key, budget, self.now()),
            Err(_) => LimitDecision::BreakerOpen,
        }
    }

    /// T10: account `/mcp` response bytes to a client; may trip its breaker.
    pub fn record_egress(&self, client_id: &str, bytes: u64) -> LimitDecision {
        match self.limiter.lock() {
            Ok(mut limiter) => {
                let key = LimitKey::Client(client_id.to_owned());
                let was_open = limiter.breaker_open(&key);
                let decision = limiter.record_egress(key, bytes, self.now());
                if !was_open && decision == LimitDecision::BreakerOpen {
                    self.changed();
                }
                decision
            }
            Err(_) => LimitDecision::BreakerOpen,
        }
    }

    pub fn breaker_open(&self, client_id: &str) -> bool {
        self.limiter
            .lock()
            .map(|l| l.breaker_open(&LimitKey::Client(client_id.to_owned())))
            .unwrap_or(true)
    }

    /// Owner action: close a tripped breaker.
    pub fn reset_breaker(&self, security: &SecurityGate, client_id: &str) -> Result<bool> {
        let lease = security.require_unlocked()?;
        let reset = self
            .limiter
            .lock()
            .map_err(|_| IntegrationError::Locked)?
            .reset_breaker(&LimitKey::Client(client_id.to_owned()));
        if reset {
            self.changed();
        }
        security.validate_lease(lease)?;
        Ok(reset)
    }

    /// The limit key for a presented client id. Only a client that is
    /// registered and enabled gets its own budget; any other id, however well
    /// formed, shares the anonymous one. Otherwise unauthenticated callers
    /// could fill the limiter's bounded key table with made-up ids and push
    /// real clients that have not been seen yet into the anonymous bucket.
    pub fn limit_key_for(state: &StateStore, client_id: Option<&str>) -> LimitKey {
        client_id
            .and_then(|id| registered_client(state, id))
            .map(|parsed| LimitKey::Client(parsed.state_id))
            .unwrap_or(LimitKey::Anonymous)
    }

    // ------------------------------------------------------------ registry

    /// Owner-only: register a client. The id and secret are returned once.
    pub fn register_client(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        display_name: &str,
        class: ClientClass,
        mode: ClientMode,
    ) -> Result<RegisteredClient> {
        register_cloud_client(state, security, display_name, class, mode)
    }

    /// Owner-only: registered cloud clients (any state), no credential material.
    pub fn list_clients(
        &self,
        state: &StateStore,
        security: &SecurityGate,
    ) -> Result<Vec<CloudClientRecord>> {
        list_cloud_clients(state, security)
    }

    /// Owner-only: terminally revoke a registration and every token, code and
    /// pending request it holds.
    pub fn revoke_client(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        client_state_id: &str,
    ) -> Result<()> {
        if registry::parse_state_id(client_state_id).is_none() {
            return Err(mind_place_state::StateError::InvalidValue.into());
        }
        // Purge first so no token outlives the registration, even briefly.
        self.inner()?.revoke_client(client_state_id);
        if let Ok(mut facts) = self.facts.lock() {
            facts.remove(client_state_id);
        }
        self.changed();
        crate::ClientAuthority::new(state, security).revoke(client_state_id)?;
        self.inner()?.revoke_client(client_state_id);
        Ok(())
    }

    /// T11: lock, stop, local MCP stop or helper exit. Revokes every pending
    /// request, code, access token and refresh token, and resets rate
    /// counters. Tripped breakers stay tripped (only the owner resets them).
    pub fn revoke_all(&self) {
        match self.inner.lock() {
            Ok(mut inner) => inner.clear(),
            Err(poisoned) => {
                // Poisoned: replace the contents wholesale. The error already
                // holds the guard, so use it; locking again here would
                // deadlock this thread.
                *poisoned.into_inner() = Inner::default();
                self.inner.clear_poison();
            }
        }
        if let Ok(mut limiter) = self.limiter.lock() {
            limiter.clear_counters();
        }
    }

    /// Counts of live records, for tests and the owner's status view.
    pub fn live_counts(&self) -> (usize, usize, usize, usize) {
        self.inner
            .lock()
            .map(|i| {
                (
                    i.pending.len(),
                    i.codes.len(),
                    i.access.len(),
                    i.refresh.len(),
                )
            })
            .unwrap_or_default()
    }

    // ------------------------------------------------------------ metadata

    /// RFC 9728 protected-resource metadata (T1).
    pub fn protected_resource_metadata(&self) -> Value {
        json!({
            "resource": self.host.resource(),
            "authorization_servers": [self.host.issuer()],
            "bearer_methods_supported": ["header"],
            "resource_name": "Mind Place"
        })
    }

    /// RFC 8414 metadata, also served as `openid-configuration` (T2).
    /// `registration_endpoint` is advertised only because the Gemini app
    /// refuses metadata without one (MP-ADR-018 D2 amendment, 2026-12-06);
    /// the endpoint always refuses, so Dynamic Client Registration stays off
    /// and clients are still pre-registered by the owner. `none` is advertised
    /// only while at least one enabled public-mode client is registered (T5).
    pub fn authorization_server_metadata(&self, state: &StateStore) -> Result<Value> {
        let any_public = registry::list(state)?
            .iter()
            .any(|c| c.mode == ClientMode::Public && c.state == "enabled");
        let mut methods = vec!["client_secret_basic", "client_secret_post"];
        if any_public {
            methods.push("none");
        }
        let issuer = self.host.issuer();
        Ok(json!({
            "issuer": issuer,
            "authorization_endpoint": format!("{issuer}/authorize"),
            "token_endpoint": format!("{issuer}/token"),
            "registration_endpoint": format!("{issuer}/register"),
            "response_types_supported": ["code"],
            "grant_types_supported": ["authorization_code", "refresh_token"],
            "code_challenge_methods_supported": ["S256"],
            "token_endpoint_auth_methods_supported": methods,
            "authorization_response_iss_parameter_supported": true
        }))
    }

    // ------------------------------------------------------------ authorize

    fn error_redirect(&self, redirect_uri: &str, error: &str, state: Option<&str>) -> String {
        let mut url = format!(
            "{redirect_uri}?error={error}&iss={}",
            percent_encode(&self.host.issuer())
        );
        if let Some(state) = state {
            url.push_str("&state=");
            url.push_str(&percent_encode(state));
        }
        url
    }

    /// `/authorize` (T3, T4, T13, D3). Never shows a login form or archive
    /// data: a valid request becomes a pending consent request that only the
    /// owner can approve or deny through the local API.
    pub fn authorize(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        request: &AuthorizeRequest,
    ) -> std::result::Result<PendingHandle, AuthorizeError> {
        let lease = security
            .require_unlocked()
            .map_err(|_| AuthorizeError::Locked)?;
        let key = Self::limit_key_for(state, request.client_id.as_deref());
        if self.check_limit(key, Budget::Authorize) != LimitDecision::Allowed {
            return Err(AuthorizeError::RateLimited);
        }
        let parsed = request
            .client_id
            .as_deref()
            .and_then(parse_client_id)
            .ok_or(AuthorizeError::NoRedirect("invalid_client"))?;
        let record = state
            .client(&parsed.state_id)
            .ok()
            .flatten()
            .filter(|c| c.state == "enabled")
            .ok_or(AuthorizeError::NoRedirect("invalid_client"))?;
        let redirect_uri = request
            .redirect_uri
            .as_deref()
            .filter(|uri| redirect::redirect_allowed(parsed.class, uri))
            .ok_or(AuthorizeError::NoRedirect("invalid_redirect_uri"))?;
        // From here the redirect URI is trusted for error responses.
        let state_param = request.state.as_deref();
        if state_param.is_some_and(|s| s.len() > MAX_STATE_PARAM_LEN || s.contains('\0')) {
            return Err(AuthorizeError::NoRedirect("invalid_request"));
        }
        let fail = |error: &str| {
            Err(AuthorizeError::Redirect(self.error_redirect(
                redirect_uri,
                error,
                state_param,
            )))
        };
        if request.response_type.as_deref() != Some("code") {
            return fail("unsupported_response_type");
        }
        // T4: S256 only. A missing method would mean `plain` (RFC 7636).
        if request.code_challenge_method.as_deref() != Some("S256") {
            return fail("invalid_request");
        }
        let Some(challenge) = request
            .code_challenge
            .as_deref()
            .filter(|c| valid_challenge(c))
        else {
            return fail("invalid_request");
        };
        if request
            .scope
            .as_deref()
            .is_some_and(|s| s.len() > MAX_SCOPE_PARAM_LEN)
        {
            return fail("invalid_scope");
        }
        // T3: missing resource = canonical; any other value is refused.
        if request
            .resource
            .as_deref()
            .is_some_and(|r| r != self.host.resource())
        {
            return fail("invalid_target");
        }
        let now = self.now();
        let mut inner = self.inner().map_err(|_| AuthorizeError::Busy)?;
        inner.purge(now, Some(lease.epoch()));
        let for_client = inner
            .pending
            .values()
            .filter(|p| p.client_state_id == parsed.state_id)
            .count();
        if inner.pending.len() >= MAX_PENDING || for_client >= MAX_PENDING_PER_CLIENT {
            return Err(AuthorizeError::Busy);
        }
        let id = random_id().map_err(|_| AuthorizeError::Busy)?;
        let (sender, outcome) = watch::channel(ConsentOutcome::Waiting);
        let sent_resource = request.resource.is_some();
        self.note(&parsed.state_id, |f| {
            *f = ConnectionFacts {
                redirect_uri: Some(redirect_uri.to_owned()),
                authorize_sent_resource: Some(sent_resource),
                ..ConnectionFacts::default()
            };
        });
        inner.pending.insert(
            id.clone(),
            Pending {
                client_state_id: parsed.state_id,
                client_name: record.display_name,
                class: parsed.class,
                redirect_uri: redirect_uri.to_owned(),
                challenge: challenge.to_owned(),
                state_param: state_param.map(str::to_owned),
                epoch: lease.epoch(),
                created_ms: now,
                sender,
                notice_ticket: None,
            },
        );
        drop(inner);
        if security.validate_lease(lease).is_err() {
            self.revoke_all();
            return Err(AuthorizeError::Locked);
        }
        Ok(PendingHandle { id, outcome })
    }

    /// Owner-only: consent requests waiting for a decision.
    pub fn pending_requests(&self, security: &SecurityGate) -> Result<Vec<PendingRequestView>> {
        let lease = security.require_unlocked()?;
        let now = self.now();
        let mut inner = self.inner()?;
        inner.purge(now, Some(lease.epoch()));
        let mut views: Vec<_> = inner
            .pending
            .iter()
            .map(|(id, p)| PendingRequestView {
                id: id.clone(),
                client_id: p.client_state_id.clone(),
                client_name: p.client_name.clone(),
                class: p.class,
                waiting_ms: now.saturating_sub(p.created_ms),
            })
            .collect();
        drop(inner);
        security.validate_lease(lease)?;
        views.sort_by(|a, b| b.waiting_ms.cmp(&a.waiting_ms).then(a.id.cmp(&b.id)));
        Ok(views)
    }

    /// Owner-only (T13): approve exactly the recorded client, redirect URI,
    /// PKCE challenge and (canonical) resource. Issues a single-use code.
    pub fn approve(&self, state: &StateStore, security: &SecurityGate, id: &str) -> Result<()> {
        let lease = security.require_unlocked()?;
        let now = self.now();
        let mut inner = self.inner()?;
        inner.purge(now, Some(lease.epoch()));
        let pending = inner
            .pending
            .remove(id)
            .ok_or(IntegrationError::AccessDenied)?;
        let enabled = state
            .client(&pending.client_state_id)
            .ok()
            .flatten()
            .is_some_and(|c| c.state == "enabled");
        if !enabled {
            let _ = pending.sender.send(ConsentOutcome::Closed);
            return Err(IntegrationError::AccessDenied);
        }
        inner.codes.retain(|_, c| now < c.expires_ms);
        if inner.codes.len() >= MAX_CODES {
            let _ = pending.sender.send(ConsentOutcome::Closed);
            return Err(IntegrationError::ResourceLimit);
        }
        let code = random_token(AUTH_CODE_PREFIX)?;
        inner.codes.insert(
            random_token_hash(AUTH_CODE_PREFIX, &code)
                .ok_or(IntegrationError::CredentialGeneration)?,
            Code {
                client_state_id: pending.client_state_id.clone(),
                redirect_uri: pending.redirect_uri.clone(),
                challenge: pending.challenge.clone(),
                epoch: lease.epoch(),
                expires_ms: now + AUTH_CODE_TTL_MS,
                redeemed_family: None,
            },
        );
        let mut url = format!(
            "{}?code={}&iss={}",
            pending.redirect_uri,
            code.as_str(),
            percent_encode(&self.host.issuer())
        );
        if let Some(state_param) = &pending.state_param {
            url.push_str("&state=");
            url.push_str(&percent_encode(state_param));
        }
        drop(inner);
        security.validate_lease(lease)?;
        self.note(&pending.client_state_id, |f| f.approved = true);
        let _ = pending.sender.send(ConsentOutcome::Redirect(url));
        Ok(())
    }

    /// MP-R1-WP09: issue the single notification ticket for one pending
    /// request. Fails closed while locked, for an unknown or expired request,
    /// and when a ticket was already issued for it (one notification per
    /// request, so a second toast can never carry a second live ticket).
    pub fn consent_notice(&self, security: &SecurityGate, id: &str) -> Result<ConsentNotice> {
        let lease = security.require_unlocked()?;
        let now = self.now();
        let ticket = random_token(CONSENT_NOTICE_PREFIX)?;
        let mut inner = self.inner()?;
        inner.purge(now, Some(lease.epoch()));
        let pending = inner
            .pending
            .get_mut(id)
            .ok_or(IntegrationError::AccessDenied)?;
        if pending.notice_ticket.is_some() || pending.epoch != lease.epoch() {
            return Err(IntegrationError::AccessDenied);
        }
        pending.notice_ticket = Some(
            random_token_hash(CONSENT_NOTICE_PREFIX, &ticket)
                .ok_or(IntegrationError::CredentialGeneration)?,
        );
        let notice = ConsentNotice {
            app_name: pending.client_name.clone(),
            expires_in_ms: pending
                .created_ms
                .saturating_add(PENDING_TTL_MS)
                .saturating_sub(now),
            ticket,
        };
        drop(inner);
        security.validate_lease(lease)?;
        Ok(notice)
    }

    /// MP-R1-WP09: the owner pressed Allow or Deny on a notification. The
    /// ticket is consumed first (single use), then the decision goes through
    /// the ordinary [`approve`](Self::approve) / [`deny`](Self::deny) path,
    /// which re-checks the unlock lease and epoch itself. Fails closed while
    /// locked, after an epoch change, after expiry, for a reused or unknown
    /// ticket, and when the request was already decided in the app.
    pub fn resolve_consent_notice(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        ticket: &str,
        decision: ConsentDecision,
    ) -> Result<()> {
        let lease = security.require_unlocked()?;
        let now = self.now();
        let hash = random_token_hash(CONSENT_NOTICE_PREFIX, ticket)
            .ok_or(IntegrationError::AccessDenied)?;
        let mut inner = self.inner()?;
        inner.purge(now, Some(lease.epoch()));
        let epoch = lease.epoch();
        let id = inner
            .pending
            .iter_mut()
            .find(|(_, p)| p.epoch == epoch && p.notice_ticket.as_deref() == Some(hash.as_str()))
            .map(|(id, p)| {
                p.notice_ticket = Some(String::new());
                id.clone()
            })
            .ok_or(IntegrationError::AccessDenied)?;
        drop(inner);
        security.validate_lease(lease)?;
        match decision {
            ConsentDecision::Allow => self.approve(state, security, &id),
            ConsentDecision::Deny => self.deny(security, &id),
        }
    }

    /// The waiting browser gave up (listener deadline): drop the request so
    /// the owner never approves a sign-in nobody is waiting for.
    pub fn abandon(&self, id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(pending) = inner.pending.remove(id) {
                let _ = pending.sender.send(ConsentOutcome::Closed);
            }
        }
    }

    /// Owner-only: deny. The browser is redirected with `access_denied`.
    pub fn deny(&self, security: &SecurityGate, id: &str) -> Result<()> {
        let lease = security.require_unlocked()?;
        let now = self.now();
        let mut inner = self.inner()?;
        inner.purge(now, Some(lease.epoch()));
        let pending = inner
            .pending
            .remove(id)
            .ok_or(IntegrationError::AccessDenied)?;
        drop(inner);
        let url = self.error_redirect(
            &pending.redirect_uri,
            "access_denied",
            pending.state_param.as_deref(),
        );
        let _ = pending.sender.send(ConsentOutcome::Redirect(url));
        Ok(())
    }

    // ------------------------------------------------------------ token

    /// T5: authenticate the client exactly as it was registered.
    fn authenticate_client(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        request: &TokenRequest,
    ) -> std::result::Result<AuthedClient, TokenError> {
        let body_secret = request
            .client_secret
            .as_deref()
            .map(String::as_str)
            .filter(|secret| !secret.is_empty());
        if request.basic.is_some() && body_secret.is_some() {
            // More than one authentication method (RFC 6749 §2.3).
            return Err(TokenError::InvalidRequest);
        }
        let client_id = match (&request.basic, &request.client_id) {
            (Some((basic_id, _)), Some(body_id)) if basic_id != body_id => {
                return Err(TokenError::InvalidRequest)
            }
            (Some((basic_id, _)), _) => basic_id.as_str(),
            (None, Some(body_id)) => body_id.as_str(),
            (None, None) => return Err(TokenError::InvalidClient),
        };
        let parsed = parse_client_id(client_id).ok_or(TokenError::InvalidClient)?;
        // Some clients send an empty secret (`client_secret=` or `Basic id:`)
        // when the secret field is left blank. An empty secret is no secret:
        // a public client may connect that way, and a confidential client
        // still fails below because it can never downgrade to `none`.
        let secret = request
            .basic
            .as_ref()
            .map(|(_, secret)| secret.as_str())
            .filter(|secret| !secret.is_empty())
            .or(body_secret);
        let credential_hash = match (parsed.mode, secret) {
            (ClientMode::Confidential, Some(secret)) => {
                registry::confidential_hash(client_id, secret).ok_or(TokenError::InvalidClient)?
            }
            // A confidential client can never downgrade to `none`.
            (ClientMode::Confidential, None) => return Err(TokenError::InvalidClient),
            (ClientMode::Public, None) => registry::public_hash(client_id),
            // The method is fixed at registration.
            (ClientMode::Public, Some(_)) => return Err(TokenError::InvalidClient),
        };
        let resolved = crate::ClientAuthority::new(state, security)
            .authorize_hash(&credential_hash, ClientCapability::Read)
            .map_err(|error| match error {
                IntegrationError::Locked => TokenError::Locked,
                _ => TokenError::InvalidClient,
            })?;
        if resolved != parsed.state_id {
            return Err(TokenError::InvalidClient);
        }
        Ok(AuthedClient {
            state_id: parsed.state_id,
            class: parsed.class,
            mode: parsed.mode,
            credential_hash,
        })
    }

    fn mint(
        &self,
        inner: &mut Inner,
        client: &AuthedClient,
        family: u64,
        epoch: u64,
        now: u64,
        refresh: Option<Zeroizing<String>>,
    ) -> std::result::Result<TokenResponse, TokenError> {
        if inner.access.len() >= MAX_TOKENS || inner.refresh.len() >= MAX_TOKENS {
            return Err(TokenError::ServerError);
        }
        let access = random_token(ACCESS_TOKEN_PREFIX).map_err(|_| TokenError::ServerError)?;
        inner.access.insert(
            random_token_hash(ACCESS_TOKEN_PREFIX, &access).ok_or(TokenError::ServerError)?,
            Access {
                client_state_id: client.state_id.clone(),
                credential_hash: client.credential_hash.clone(),
                family,
                epoch,
                expires_ms: now + ACCESS_TOKEN_TTL_MS,
            },
        );
        let (refresh_token, rotated) = match refresh {
            Some(kept) => (kept, false),
            None => {
                let fresh =
                    random_token(REFRESH_TOKEN_PREFIX).map_err(|_| TokenError::ServerError)?;
                inner.refresh.insert(
                    random_token_hash(REFRESH_TOKEN_PREFIX, &fresh)
                        .ok_or(TokenError::ServerError)?,
                    Refresh {
                        client_state_id: client.state_id.clone(),
                        class: client.class,
                        resource: self.host.resource(),
                        family,
                        epoch,
                        expires_ms: now + REFRESH_TOKEN_TTL_MS,
                        rotated: false,
                    },
                );
                (fresh, true)
            }
        };
        Ok(TokenResponse {
            access_token: access,
            refresh_token,
            expires_in_secs: ACCESS_TOKEN_TTL_MS / 1000,
            rotated,
        })
    }

    /// `/token` (T3, T4, T5, T8, T9).
    pub fn token(
        &self,
        state: &StateStore,
        security: &SecurityGate,
        request: &TokenRequest,
    ) -> std::result::Result<TokenResponse, TokenError> {
        let lease = security
            .require_unlocked()
            .map_err(|_| TokenError::Locked)?;
        let claimed = request
            .basic
            .as_ref()
            .map(|(id, _)| id.as_str())
            .or(request.client_id.as_deref());
        if self.check_limit(Self::limit_key_for(state, claimed), Budget::Token)
            != LimitDecision::Allowed
        {
            return Err(TokenError::RateLimited);
        }
        // L-gate evidence (risks b and f): record that a registered client
        // came back to `/token`, and how it tried to authenticate, before
        // client authentication can refuse it. Otherwise a client that uses
        // the wrong method would look like one that never called `/token`.
        let attempted = (request.grant_type.as_deref() == Some("authorization_code"))
            .then(|| claimed.and_then(|id| registered_client(state, id)))
            .flatten();
        if let Some(parsed) = &attempted {
            // An empty Basic secret is no secret, as in `authenticate_client`.
            let method = if request
                .basic
                .as_ref()
                .is_some_and(|(_, secret)| !secret.is_empty())
            {
                TokenAuthMethod::ClientSecretBasic
            } else if request
                .client_secret
                .as_deref()
                .is_some_and(|secret| !secret.is_empty())
            {
                TokenAuthMethod::ClientSecretPost
            } else {
                TokenAuthMethod::None
            };
            let sent_resource = request.resource.is_some();
            self.note(&parsed.state_id, |f| {
                f.token_called = true;
                f.token_auth_method = Some(method);
                f.token_sent_resource = Some(sent_resource);
                f.token_auth_refused = false;
            });
        }
        let client = match self.authenticate_client(state, security, request) {
            Ok(client) => client,
            Err(error) => {
                if let (Some(parsed), TokenError::InvalidClient) = (&attempted, &error) {
                    self.note(&parsed.state_id, |f| f.token_auth_refused = true);
                }
                return Err(error);
            }
        };
        // T3: missing resource = canonical; a different value is refused.
        if request
            .resource
            .as_deref()
            .is_some_and(|r| r != self.host.resource())
        {
            return Err(TokenError::InvalidTarget);
        }
        let now = self.now();
        let epoch = lease.epoch();
        let mut inner = self.inner().map_err(|_| TokenError::ServerError)?;
        inner.purge(now, Some(epoch));
        let response = match request.grant_type.as_deref() {
            Some("authorization_code") => {
                let (Some(code), Some(verifier), Some(redirect_uri)) = (
                    request.code.as_deref(),
                    request.code_verifier.as_deref(),
                    request.redirect_uri.as_deref(),
                ) else {
                    return Err(TokenError::InvalidRequest);
                };
                let Some(key) = random_token_hash(AUTH_CODE_PREFIX, code) else {
                    return Err(TokenError::InvalidGrant);
                };
                let Some(record) = inner.codes.get(&key) else {
                    return Err(TokenError::InvalidGrant);
                };
                if let Some(family) = record.redeemed_family {
                    // C4: replay. Revoke what the first use issued.
                    inner.codes.remove(&key);
                    inner.revoke_family(family);
                    return Err(TokenError::InvalidGrant);
                }
                let challenge_ok = pkce_s256(verifier)
                    .is_some_and(|c| constant_time_eq(c.as_bytes(), record.challenge.as_bytes()));
                if record.client_state_id != client.state_id
                    || record.redirect_uri != redirect_uri
                    || !challenge_ok
                {
                    // Burn the code on any mismatch: no second guess.
                    inner.codes.remove(&key);
                    return Err(TokenError::InvalidGrant);
                }
                let family = inner.next_family;
                inner.next_family += 1;
                if let Some(record) = inner.codes.get_mut(&key) {
                    record.redeemed_family = Some(family);
                }
                self.mint(&mut inner, &client, family, epoch, now, None)?
            }
            Some("refresh_token") => {
                let Some(presented) = request.refresh_token.as_ref() else {
                    return Err(TokenError::InvalidRequest);
                };
                let Some(key) = random_token_hash(REFRESH_TOKEN_PREFIX, presented) else {
                    return Err(TokenError::InvalidGrant);
                };
                let Some(record) = inner.refresh.get(&key) else {
                    return Err(TokenError::InvalidGrant);
                };
                if record.client_state_id != client.state_id
                    || record.class != client.class
                    || record.resource != self.host.resource()
                {
                    return Err(TokenError::InvalidGrant);
                }
                let family = record.family;
                if record.rotated {
                    // Reuse of an invalidated token: revoke the whole family.
                    inner.revoke_family(family);
                    return Err(TokenError::InvalidGrant);
                }
                // T8: Claude class and every public-mode client rotate; a
                // confidential Gemini client keeps its token (expiry extended).
                let rotate =
                    client.class == ClientClass::Claude || client.mode == ClientMode::Public;
                if rotate {
                    if let Some(record) = inner.refresh.get_mut(&key) {
                        record.rotated = true;
                    }
                    // Old access tokens of the family stay valid until expiry;
                    // the family is revoked only on reuse.
                    self.mint(&mut inner, &client, family, epoch, now, None)?
                } else {
                    if let Some(record) = inner.refresh.get_mut(&key) {
                        record.expires_ms = now + REFRESH_TOKEN_TTL_MS;
                    }
                    self.mint(
                        &mut inner,
                        &client,
                        family,
                        epoch,
                        now,
                        Some(Zeroizing::new(presented.as_str().to_owned())),
                    )?
                }
            }
            Some(_) => return Err(TokenError::UnsupportedGrantType),
            None => return Err(TokenError::InvalidRequest),
        };
        drop(inner);
        if security.validate_lease(lease).is_err() {
            self.revoke_all();
            return Err(TokenError::Locked);
        }
        if request.grant_type.as_deref() == Some("refresh_token") {
            self.note(&client.state_id, |f| f.refreshed = true);
        }
        Ok(response)
    }

    // ------------------------------------------------------------ access

    /// Validates a bearer presented at the cloud `/mcp` endpoint: a live
    /// gateway access token of the current unlock epoch, for the canonical
    /// resource. Never accepts `mpc_v1_` or any other credential form.
    pub fn validate_access_token(
        &self,
        security: &SecurityGate,
        bearer: &str,
    ) -> Option<AccessGrant> {
        let key = random_token_hash(ACCESS_TOKEN_PREFIX, bearer)?;
        let lease = security.require_unlocked().ok()?;
        let now = self.now();
        let mut inner = self.inner().ok()?;
        inner.purge(now, Some(lease.epoch()));
        let record = inner.access.get(&key)?;
        let grant = AccessGrant {
            client_id: record.client_state_id.clone(),
            principal: CloudPrincipal::new(record.credential_hash.clone()),
        };
        drop(inner);
        security.validate_lease(lease).ok()?;
        Some(grant)
    }

    /// The dispatch-side authenticator for `mcp::Tier::Cloud`.
    pub fn authenticator<'a>(&'a self, security: &'a SecurityGate) -> CloudTokens<'a> {
        CloudTokens {
            core: self,
            security,
        }
    }
}

/// `mcp::CloudAuthenticator` backed by the gateway's access tokens.
pub struct CloudTokens<'a> {
    core: &'a OAuthCore,
    security: &'a SecurityGate,
}
impl CloudAuthenticator for CloudTokens<'_> {
    fn resolve(&self, bearer: &str) -> Option<CloudPrincipal> {
        self.core
            .validate_access_token(self.security, bearer)
            .map(|grant| grant.principal)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pkce_s256_matches_rfc7636_appendix_b() {
        assert_eq!(
            pkce_s256("dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk").as_deref(),
            Some("E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM")
        );
        assert!(pkce_s256("short").is_none());
        assert!(pkce_s256(&"a".repeat(129)).is_none());
        assert!(pkce_s256(&format!("{}+", "a".repeat(43))).is_none());
    }

    #[test]
    fn hashed_tokens_are_exactly_the_random_generators_output() {
        for prefix in [
            ACCESS_TOKEN_PREFIX,
            REFRESH_TOKEN_PREFIX,
            AUTH_CODE_PREFIX,
            CONSENT_NOTICE_PREFIX,
        ] {
            // The token is the generator's 32 bytes and nothing else.
            let token = random_token_from(prefix, |bytes| {
                assert_eq!(bytes.len(), 32);
                bytes.iter_mut().enumerate().for_each(|(i, b)| *b = i as u8);
                Ok(())
            })
            .unwrap();
            let digits: String = (0u8..32).map(|b| format!("{b:02x}")).collect();
            assert_eq!(*token, format!("{prefix}{digits}"));
            // No generator output, no token.
            assert!(random_token_from(prefix, |_| Err(())).is_err());
            // The operating system's generator: accepted, and never repeated.
            let issued: std::collections::HashSet<String> = (0..64)
                .map(|_| {
                    random_token_hash(prefix, &random_token(prefix).unwrap())
                        .expect("an issued token has the hashed shape")
                })
                .collect();
            assert_eq!(issued.len(), 64);
            // Anything a person could choose is refused before hashing.
            for chosen in [
                "correct horse battery staple".to_owned(),
                "12345678".to_owned(),
                prefix.to_owned(),
                format!("{prefix}hunter2"),
                format!("{prefix}{}", "A".repeat(64)),
                format!("{prefix}{}", "a".repeat(63)),
                "a".repeat(64),
            ] {
                assert!(random_token_hash(prefix, &chosen).is_none(), "{chosen}");
            }
        }
    }

    #[test]
    fn host_validation() {
        let host = GatewayHost::parse("machine.tailnet-name.ts.net").unwrap();
        assert_eq!(host.resource(), "https://machine.tailnet-name.ts.net/mcp");
        assert_eq!(host.issuer(), "https://machine.tailnet-name.ts.net");
        for bad in [
            "",
            "ts.net",
            "x.ts.net",
            "machine.tailnet.ts.net:443",
            "Machine.tailnet.ts.net",
            "machine.example.com",
            "-a.tailnet.ts.net",
            "a..ts.net",
            "machine.tailnet.ts.net/mcp",
        ] {
            assert!(GatewayHost::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn revoke_all_recovers_from_a_poisoned_lock() {
        let core = Arc::new(OAuthCore::new(
            GatewayHost::parse("machine.tailnet-name.ts.net").unwrap(),
            Arc::new(ManualClock::default()),
            Limits::default(),
        ));
        core.inner.lock().unwrap().access.insert(
            "synthetic".to_owned(),
            Access {
                client_state_id: "client".to_owned(),
                credential_hash: "hash".to_owned(),
                family: 1,
                epoch: 1,
                expires_ms: 1,
            },
        );
        let holder = core.clone();
        let poisoner = std::thread::spawn(move || {
            let _guard = holder.inner.lock().unwrap();
            panic!("poison the state lock");
        });
        assert!(poisoner.join().is_err());
        assert!(core.inner.is_poisoned());

        // On its own thread, so a relock deadlock fails the test instead of
        // hanging the run.
        let (done, finished) = std::sync::mpsc::channel();
        let revoker = core.clone();
        std::thread::spawn(move || {
            revoker.revoke_all();
            let _ = done.send(());
        });
        finished
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("revoke_all hung or panicked on a poisoned lock");

        assert!(!core.inner.is_poisoned());
        assert_eq!(core.live_counts(), (0, 0, 0, 0));
    }

    #[test]
    fn percent_encoding_is_unreserved_only() {
        assert_eq!(percent_encode("a b&c=d/é"), "a%20b%26c%3Dd%2F%C3%A9");
    }
}
