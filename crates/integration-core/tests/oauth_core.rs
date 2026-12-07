//! MP-R1-WP08 step 2b: the socketless cloud-tier OAuth core (MP-ADR-018).
//! Gate C cases C2–C7 and C14 at the core level, plus T11 and T13.
//! Deterministic: an injected `ManualClock`, no sleeps, no sockets, synthetic
//! clients only.
use mind_place_integration::oauth::{
    pkce_s256, AuthorizeError, AuthorizeRequest, Budget, ClientClass, ClientMode, ConnectionFacts,
    ConsentDecision, ConsentOutcome, GatewayHost, LimitDecision, LimitKey, Limits, ManualClock,
    OAuthCore, RegisteredClient, TokenAuthMethod, TokenError, TokenRequest, TokenResponse, Window,
    ACCESS_TOKEN_TTL_MS, AUTH_CODE_TTL_MS, CONSENT_NOTICE_PREFIX, MAX_STATE_PARAM_LEN,
    PENDING_TTL_MS, REFRESH_TOKEN_TTL_MS,
};
use mind_place_integration::ClientAuthority;
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use std::sync::Arc;
use zeroize::Zeroizing;

const HOST: &str = "machine.example-tailnet.ts.net";
const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
const GEMINI_CB: &str =
    "https://oauth-redirect.googleusercontent.com/r/user_bound_custom-mcp-example1";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

struct Harness {
    _dir: tempfile::TempDir,
    state: StateStore,
    security: SecurityGate,
    clock: Arc<ManualClock>,
    core: OAuthCore,
}

impl Harness {
    fn new() -> Self {
        Self::with_limits(Limits::default())
    }

    fn with_limits(limits: Limits) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp8-oauth").unwrap();
        let clock = Arc::new(ManualClock::default());
        let core = OAuthCore::new(GatewayHost::parse(HOST).unwrap(), clock.clone(), limits);
        Self {
            _dir: dir,
            state,
            security,
            clock,
            core,
        }
    }

    fn register(&self, class: ClientClass, mode: ClientMode) -> RegisteredClient {
        self.core
            .register_client(&self.state, &self.security, "Synthetic client", class, mode)
            .unwrap()
    }

    fn authorize_req(&self, client: &RegisteredClient, redirect: &str) -> AuthorizeRequest {
        AuthorizeRequest {
            response_type: Some("code".into()),
            client_id: Some(client.client_id().into()),
            redirect_uri: Some(redirect.into()),
            code_challenge: pkce_s256(VERIFIER),
            code_challenge_method: Some("S256".into()),
            state: Some("opaque state/1".into()),
            scope: None,
            resource: None,
        }
    }

    /// authorize -> owner approves -> code from the redirect.
    fn code_for(&self, client: &RegisteredClient, request: &AuthorizeRequest) -> String {
        let handle = self
            .core
            .authorize(&self.state, &self.security, request)
            .unwrap();
        self.core
            .approve(&self.state, &self.security, &handle.id)
            .unwrap();
        let ConsentOutcome::Redirect(url) = handle.outcome.borrow().clone() else {
            panic!("approval must redirect");
        };
        let redirect = request.redirect_uri.as_deref().unwrap();
        assert!(
            url.starts_with(&format!("{redirect}?code=mpg_ac_v1_")),
            "{url}"
        );
        assert!(url.contains("&state=opaque%20state%2F1"));
        assert!(url.contains("&iss=https%3A%2F%2Fmachine.example-tailnet.ts.net"));
        let _ = client;
        url.split("code=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap()
            .to_owned()
    }

    fn exchange(
        &self,
        client: &RegisteredClient,
        code: &str,
        verifier: &str,
        redirect: &str,
    ) -> Result<TokenResponse, TokenError> {
        self.core.token(
            &self.state,
            &self.security,
            &code_request(client, code, verifier, redirect),
        )
    }

    fn connect(&self, client: &RegisteredClient, redirect: &str) -> TokenResponse {
        let code = self.code_for(client, &self.authorize_req(client, redirect));
        self.exchange(client, &code, VERIFIER, redirect).unwrap()
    }

    fn refresh(&self, client: &RegisteredClient, token: &str) -> Result<TokenResponse, TokenError> {
        let mut request = auth_for(client);
        request.grant_type = Some("refresh_token".into());
        request.refresh_token = Some(Zeroizing::new(token.into()));
        self.core.token(&self.state, &self.security, &request)
    }

    fn valid(&self, access: &str) -> bool {
        self.core
            .validate_access_token(&self.security, access)
            .is_some()
    }
}

/// Client authentication exactly as registered: `client_secret_post` for a
/// confidential client, `none` for a public one.
fn auth_for(client: &RegisteredClient) -> TokenRequest {
    TokenRequest {
        grant_type: None,
        code: None,
        redirect_uri: None,
        code_verifier: None,
        refresh_token: None,
        resource: None,
        client_id: Some(client.client_id().into()),
        client_secret: client.client_secret().map(|s| Zeroizing::new(s.into())),
        basic: None,
    }
}

fn code_request(
    client: &RegisteredClient,
    code: &str,
    verifier: &str,
    redirect: &str,
) -> TokenRequest {
    let mut request = auth_for(client);
    request.grant_type = Some("authorization_code".into());
    request.code = Some(Zeroizing::new(code.into()));
    request.code_verifier = Some(Zeroizing::new(verifier.into()));
    request.redirect_uri = Some(redirect.into());
    request
}

#[test]
fn registration_shows_credentials_once_and_stores_only_hashes() {
    let h = Harness::new();
    let conf = h.register(ClientClass::Claude, ClientMode::Confidential);
    assert!(conf.client_id().starts_with("mpg_v1_cs_"));
    assert!(conf.client_secret().unwrap().starts_with("mpg_cs_v1_"));
    let public = h.register(ClientClass::GeminiApp, ClientMode::Public);
    assert!(public.client_id().starts_with("mpg_v1_gp_"));
    assert!(public.client_secret().is_none());

    let listed = h.core.list_clients(&h.state, &h.security).unwrap();
    assert_eq!(listed.len(), 2);
    let text = serde_json::to_string(&listed).unwrap();
    assert!(!text.contains(conf.client_id()));
    assert!(!text.contains(conf.client_secret().unwrap()));
    assert!(!text.contains(public.client_id()));
    // A cloud registration is not curation-grantable and cannot be given an
    // mpc_v1_ credential (D5, T12).
    let owner = ClientAuthority::new(&h.state, &h.security);
    assert!(owner
        .grant_curation_topic(&conf.record.id, "topic:v1:alpha")
        .is_err());
    assert!(owner.rotate(&conf.record.id).is_err());
    // Registration needs an unlocked lease.
    h.security.lock();
    assert!(h
        .core
        .register_client(
            &h.state,
            &h.security,
            "x",
            ClientClass::Claude,
            ClientMode::Confidential
        )
        .is_err());
}

#[test]
fn metadata_is_exact_and_lists_none_only_while_a_public_client_exists() {
    let h = Harness::new();
    let prm = h.core.protected_resource_metadata();
    assert_eq!(prm["resource"], format!("https://{HOST}/mcp"));
    assert_eq!(
        prm["authorization_servers"],
        serde_json::json!([format!("https://{HOST}")])
    );
    let methods = |h: &Harness| {
        h.core.authorization_server_metadata(&h.state).unwrap()
            ["token_endpoint_auth_methods_supported"]
            .clone()
    };
    let asm = h.core.authorization_server_metadata(&h.state).unwrap();
    assert_eq!(asm["issuer"], format!("https://{HOST}"));
    assert_eq!(
        asm["code_challenge_methods_supported"],
        serde_json::json!(["S256"])
    );
    assert_eq!(asm["response_types_supported"], serde_json::json!(["code"]));
    // D2 amendment: advertised for the Gemini app, but the endpoint refuses.
    assert_eq!(
        asm["registration_endpoint"],
        format!("https://{HOST}/register")
    );
    assert_eq!(
        methods(&h),
        serde_json::json!(["client_secret_basic", "client_secret_post"])
    );
    h.register(ClientClass::Claude, ClientMode::Confidential);
    assert_eq!(
        methods(&h),
        serde_json::json!(["client_secret_basic", "client_secret_post"])
    );
    let public = h.register(ClientClass::Claude, ClientMode::Public);
    assert_eq!(
        methods(&h),
        serde_json::json!(["client_secret_basic", "client_secret_post", "none"])
    );
    h.core
        .revoke_client(&h.state, &h.security, &public.record.id)
        .unwrap();
    assert_eq!(
        methods(&h),
        serde_json::json!(["client_secret_basic", "client_secret_post"])
    );
}

#[test]
fn c2_pkce_plain_missing_or_wrong_verifier_issues_nothing() {
    let h = Harness::new();
    let client = h.register(ClientClass::Claude, ClientMode::Confidential);
    for (method, challenge) in [
        (Some("plain"), pkce_s256(VERIFIER)),
        (None, pkce_s256(VERIFIER)),
        (Some("S256"), None),
        (Some("S256"), Some("too-short".to_owned())),
    ] {
        let mut request = h.authorize_req(&client, CLAUDE_CB);
        request.code_challenge_method = method.map(str::to_owned);
        request.code_challenge = challenge;
        match h.core.authorize(&h.state, &h.security, &request) {
            Err(AuthorizeError::Redirect(url)) => {
                assert!(
                    url.starts_with(&format!("{CLAUDE_CB}?error=invalid_request")),
                    "{url}"
                );
                assert!(!url.contains("code="));
            }
            other => panic!("expected an error redirect, got {:?}", other.err()),
        }
    }
    assert_eq!(h.core.live_counts(), (0, 0, 0, 0));
    // Wrong verifier at /token: refused, code burned, no tokens.
    let code = h.code_for(&client, &h.authorize_req(&client, CLAUDE_CB));
    let wrong = "a".repeat(43);
    assert_eq!(
        h.exchange(&client, &code, &wrong, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    assert_eq!(
        h.exchange(&client, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    assert_eq!(h.core.live_counts(), (0, 0, 0, 0));
}

#[test]
fn c3_redirect_not_on_the_class_allow_list_never_redirects() {
    let h = Harness::new();
    let claude = h.register(ClientClass::Claude, ClientMode::Confidential);
    let gemini = h.register(ClientClass::GeminiApp, ClientMode::Confidential);
    let cases = [
        (&claude, GEMINI_CB),
        (&claude, "https://claude.ai/api/mcp/auth_callback/x"),
        (&claude, "https://claude.ai/api/mcp/auth_callback?x=1"),
        (&gemini, CLAUDE_CB),
        (&gemini, "https://oauth-redirect.googleusercontent.com/r"),
        (&gemini, "https://oauth-redirect.googleusercontent.com/rapp"),
        (&gemini, "https://evil.test/r/app"),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/app?x=1",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/app#x",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/a%2Fb",
        ),
        (
            &gemini,
            "https://oauth-redirect.googleusercontent.com/r/../a/x",
        ),
    ];
    for (client, redirect) in cases {
        let request = h.authorize_req(client, redirect);
        assert_eq!(
            h.core.authorize(&h.state, &h.security, &request).err(),
            Some(AuthorizeError::NoRedirect("invalid_redirect_uri")),
            "{redirect}"
        );
    }
    let mut missing = h.authorize_req(&claude, CLAUDE_CB);
    missing.redirect_uri = None;
    assert_eq!(
        h.core.authorize(&h.state, &h.security, &missing).err(),
        Some(AuthorizeError::NoRedirect("invalid_redirect_uri"))
    );
    let mut unknown = h.authorize_req(&claude, CLAUDE_CB);
    unknown.client_id = Some(format!("mpg_v1_cs_{}", "0".repeat(32)));
    assert_eq!(
        h.core.authorize(&h.state, &h.security, &unknown).err(),
        Some(AuthorizeError::NoRedirect("invalid_client"))
    );
    assert_eq!(h.core.live_counts().0, 0);
    // The allowed forms work.
    h.connect(&gemini, GEMINI_CB);
    h.connect(&claude, CLAUDE_CB);
}

#[test]
fn long_opaque_state_from_the_gemini_app_is_accepted_and_echoed() {
    let h = Harness::new();
    let gemini = h.register(ClientClass::GeminiApp, ClientMode::Confidential);
    // Gate L (2026-12-06): the Gemini app sends a ~1000-character state.
    let long = "AMskz5-_".repeat(125);
    let mut request = h.authorize_req(&gemini, GEMINI_CB);
    request.state = Some(long.clone());
    let handle = h
        .core
        .authorize(&h.state, &h.security, &request)
        .expect("a Gemini-sized state must not be refused");
    h.core.approve(&h.state, &h.security, &handle.id).unwrap();
    let ConsentOutcome::Redirect(url) = handle.outcome.borrow().clone() else {
        panic!("approval must redirect");
    };
    assert!(
        url.contains(&format!("&state={long}")),
        "state is echoed unchanged"
    );

    let mut too_long = h.authorize_req(&gemini, GEMINI_CB);
    too_long.state = Some("a".repeat(MAX_STATE_PARAM_LEN + 1));
    assert_eq!(
        h.core.authorize(&h.state, &h.security, &too_long).err(),
        Some(AuthorizeError::NoRedirect("invalid_request"))
    );
}

#[test]
fn c4_replayed_code_is_refused_and_revokes_the_first_tokens() {
    let h = Harness::new();
    let client = h.register(ClientClass::Claude, ClientMode::Confidential);
    let code = h.code_for(&client, &h.authorize_req(&client, CLAUDE_CB));
    let first = h.exchange(&client, &code, VERIFIER, CLAUDE_CB).unwrap();
    assert!(h.valid(first.access_token()));
    assert_eq!(
        h.exchange(&client, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    assert!(!h.valid(first.access_token()));
    assert_eq!(
        h.refresh(&client, first.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    // An expired code is refused too.
    let late = h.code_for(&client, &h.authorize_req(&client, CLAUDE_CB));
    h.clock.advance(AUTH_CODE_TTL_MS);
    assert_eq!(
        h.exchange(&client, &late, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
}

#[test]
fn c5_expiry_revocation_and_refresh_policy_per_class() {
    let h = Harness::new();
    // Expired access token.
    let claude = h.register(ClientClass::Claude, ClientMode::Confidential);
    let tokens = h.connect(&claude, CLAUDE_CB);
    assert_eq!(tokens.expires_in_secs, ACCESS_TOKEN_TTL_MS / 1000);
    assert!(ACCESS_TOKEN_TTL_MS <= 15 * 60_000 && ACCESS_TOKEN_TTL_MS > 5 * 60_000);
    h.clock.advance(ACCESS_TOKEN_TTL_MS - 1);
    assert!(h.valid(tokens.access_token()));
    h.clock.advance(1);
    assert!(!h.valid(tokens.access_token()));

    // Claude: rotation, reuse revokes the family with invalid_grant.
    let tokens = h.connect(&claude, CLAUDE_CB);
    let next = h.refresh(&claude, tokens.refresh_token()).unwrap();
    assert!(next.rotated);
    assert_ne!(next.refresh_token(), tokens.refresh_token());
    assert!(h.valid(next.access_token()));
    assert_eq!(
        h.refresh(&claude, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    assert!(!h.valid(next.access_token()));
    assert!(!h.valid(tokens.access_token()));
    assert_eq!(
        h.refresh(&claude, next.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );

    // Gemini confidential: no rotation, same token, expiry extended.
    let gemini = h.register(ClientClass::GeminiApp, ClientMode::Confidential);
    let tokens = h.connect(&gemini, GEMINI_CB);
    h.clock.advance(REFRESH_TOKEN_TTL_MS - 1);
    let again = h.refresh(&gemini, tokens.refresh_token()).unwrap();
    assert!(!again.rotated);
    assert_eq!(again.refresh_token(), tokens.refresh_token());
    h.clock.advance(REFRESH_TOKEN_TTL_MS - 1);
    let still = h.refresh(&gemini, tokens.refresh_token()).unwrap();
    assert_eq!(still.refresh_token(), tokens.refresh_token());
    h.clock.advance(REFRESH_TOKEN_TTL_MS);
    assert_eq!(
        h.refresh(&gemini, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );

    // Revoked registration: every token dies at once.
    let tokens = h.connect(&claude, CLAUDE_CB);
    h.core
        .revoke_client(&h.state, &h.security, &claude.record.id)
        .unwrap();
    assert!(!h.valid(tokens.access_token()));
    assert_eq!(
        h.refresh(&claude, tokens.refresh_token()).err(),
        Some(TokenError::InvalidClient)
    );
}

#[test]
fn c6_cross_client_and_resource_binding() {
    let h = Harness::new();
    let a = h.register(ClientClass::Claude, ClientMode::Confidential);
    let b = h.register(ClientClass::Claude, ClientMode::Confidential);
    // B presents A's code: refused, and the code is burned.
    let code = h.code_for(&a, &h.authorize_req(&a, CLAUDE_CB));
    assert_eq!(
        h.exchange(&b, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    assert_eq!(
        h.exchange(&a, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    // B presents A's refresh token.
    let tokens = h.connect(&a, CLAUDE_CB);
    assert_eq!(
        h.refresh(&b, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    assert!(h.refresh(&a, tokens.refresh_token()).is_ok());

    // resource: missing (above) accepted; equal accepted; different refused.
    let canonical = format!("https://{HOST}/mcp");
    let mut equal = h.authorize_req(&a, CLAUDE_CB);
    equal.resource = Some(canonical.clone());
    let code = h.code_for(&a, &equal);
    let mut request = code_request(&a, &code, VERIFIER, CLAUDE_CB);
    request.resource = Some(canonical.clone());
    assert!(h.core.token(&h.state, &h.security, &request).is_ok());
    for other in [
        format!("https://{HOST}/mcp/"),
        format!("https://{HOST}"),
        "https://other.example-tailnet.ts.net/mcp".to_owned(),
    ] {
        let mut different = h.authorize_req(&a, CLAUDE_CB);
        different.resource = Some(other.clone());
        match h.core.authorize(&h.state, &h.security, &different) {
            Err(AuthorizeError::Redirect(url)) => assert!(url.contains("error=invalid_target")),
            other => panic!("{:?}", other.err()),
        }
        let code = h.code_for(&a, &h.authorize_req(&a, CLAUDE_CB));
        let mut request = code_request(&a, &code, VERIFIER, CLAUDE_CB);
        request.resource = Some(other.clone());
        assert_eq!(
            h.core.token(&h.state, &h.security, &request).err(),
            Some(TokenError::InvalidTarget)
        );
        let mut refresh = auth_for(&a);
        refresh.grant_type = Some("refresh_token".into());
        refresh.refresh_token = Some(Zeroizing::new(tokens.refresh_token().into()));
        refresh.resource = Some(other);
        assert_eq!(
            h.core.token(&h.state, &h.security, &refresh).err(),
            Some(TokenError::InvalidTarget)
        );
    }
    // A token minted by a gateway for another resource (host) is unknown here.
    let other_gateway = OAuthCore::new(
        GatewayHost::parse("other.example-tailnet.ts.net").unwrap(),
        h.clock.clone(),
        Limits::default(),
    );
    let foreign_code = {
        let handle = other_gateway
            .authorize(&h.state, &h.security, &h.authorize_req(&a, CLAUDE_CB))
            .unwrap();
        other_gateway
            .approve(&h.state, &h.security, &handle.id)
            .unwrap();
        let ConsentOutcome::Redirect(url) = handle.outcome.borrow().clone() else {
            panic!()
        };
        url.split("code=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap()
            .to_owned()
    };
    let foreign = other_gateway
        .token(
            &h.state,
            &h.security,
            &code_request(&a, &foreign_code, VERIFIER, CLAUDE_CB),
        )
        .unwrap();
    assert!(!h.valid(foreign.access_token()));
    assert_eq!(
        h.exchange(&a, &foreign_code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
}

#[test]
fn c7_rate_limits_and_breaker_are_per_client() {
    let tight = Window {
        max_requests: 3,
        window_ms: 60_000,
    };
    let limits = Limits {
        token: tight,
        egress_bytes: 1_000,
        ..Limits::default()
    };
    let h = Harness::with_limits(limits);
    let a = h.register(ClientClass::Claude, ClientMode::Confidential);
    let b = h.register(ClientClass::Claude, ClientMode::Confidential);
    let ta = h.connect(&a, CLAUDE_CB); // 1 token request for A
    let tb = h.connect(&b, CLAUDE_CB); // 1 for B
    let mut current = ta.refresh_token().to_owned();
    for _ in 0..2 {
        current = h.refresh(&a, &current).unwrap().refresh_token().to_owned();
    }
    assert_eq!(h.refresh(&a, &current).err(), Some(TokenError::RateLimited));
    // B is unaffected.
    assert!(h.refresh(&b, tb.refresh_token()).is_ok());
    // The window passes.
    h.clock.advance(60_000);
    assert!(h.refresh(&a, &current).is_ok());

    // Egress breaker trips for A only and stays tripped until the owner resets it.
    assert_eq!(
        h.core.record_egress(&a.record.id, 600),
        LimitDecision::Allowed
    );
    assert_eq!(
        h.core.record_egress(&a.record.id, 600),
        LimitDecision::BreakerOpen
    );
    assert!(h.core.breaker_open(&a.record.id));
    assert_eq!(
        h.core
            .check_limit(LimitKey::Client(a.record.id.clone()), Budget::Mcp),
        LimitDecision::BreakerOpen
    );
    assert_eq!(
        h.core
            .check_limit(LimitKey::Client(b.record.id.clone()), Budget::Mcp),
        LimitDecision::Allowed
    );
    h.core.revoke_all();
    assert!(
        h.core.breaker_open(&a.record.id),
        "lock does not reset a breaker"
    );
    assert!(h.core.reset_breaker(&h.security, &a.record.id).unwrap());
    assert!(!h.core.breaker_open(&a.record.id));
}

#[test]
fn c14_client_authentication_per_registration_mode() {
    let h = Harness::new();
    let conf = h.register(ClientClass::Claude, ClientMode::Confidential);
    let public = h.register(ClientClass::Claude, ClientMode::Public);
    let wrong_secret = format!("mpg_cs_v1_{}", "0".repeat(64));

    let code = h.code_for(&conf, &h.authorize_req(&conf, CLAUDE_CB));
    let base = || code_request(&conf, &code, VERIFIER, CLAUDE_CB);
    // No secret: a confidential client never downgrades to `none`.
    let mut none = base();
    none.client_secret = None;
    assert_eq!(
        h.core.token(&h.state, &h.security, &none).err(),
        Some(TokenError::InvalidClient)
    );
    // Wrong secret (post and basic).
    let mut wrong = base();
    wrong.client_secret = Some(Zeroizing::new(wrong_secret.clone()));
    assert_eq!(
        h.core.token(&h.state, &h.security, &wrong).err(),
        Some(TokenError::InvalidClient)
    );
    let mut wrong_basic = base();
    wrong_basic.client_secret = None;
    wrong_basic.basic = Some((
        conf.client_id().into(),
        Zeroizing::new(wrong_secret.clone()),
    ));
    assert_eq!(
        h.core.token(&h.state, &h.security, &wrong_basic).err(),
        Some(TokenError::InvalidClient)
    );
    // Two methods at once, or mismatched ids.
    let mut both = base();
    both.basic = Some((
        conf.client_id().into(),
        Zeroizing::new(conf.client_secret().unwrap().into()),
    ));
    assert_eq!(
        h.core.token(&h.state, &h.security, &both).err(),
        Some(TokenError::InvalidRequest)
    );
    let mut mismatch = base();
    mismatch.client_secret = None;
    mismatch.client_id = Some(public.client_id().into());
    mismatch.basic = Some((
        conf.client_id().into(),
        Zeroizing::new(conf.client_secret().unwrap().into()),
    ));
    assert_eq!(
        h.core.token(&h.state, &h.security, &mismatch).err(),
        Some(TokenError::InvalidRequest)
    );
    // The failed attempts did not consume the code: client authentication
    // happens before the code is looked up. Basic works.
    let mut basic = base();
    basic.client_secret = None;
    basic.client_id = None;
    basic.basic = Some((
        conf.client_id().into(),
        Zeroizing::new(conf.client_secret().unwrap().into()),
    ));
    assert!(h.core.token(&h.state, &h.security, &basic).is_ok());

    // Public mode: no secret + valid PKCE works; a secret is refused.
    let code = h.code_for(&public, &h.authorize_req(&public, CLAUDE_CB));
    let mut with_secret = code_request(&public, &code, VERIFIER, CLAUDE_CB);
    with_secret.client_secret = Some(Zeroizing::new(wrong_secret));
    assert_eq!(
        h.core.token(&h.state, &h.security, &with_secret).err(),
        Some(TokenError::InvalidClient)
    );
    let tokens = h.exchange(&public, &code, VERIFIER, CLAUDE_CB).unwrap();
    // Public clients always rotate, in both classes.
    let next = h.refresh(&public, tokens.refresh_token()).unwrap();
    assert!(next.rotated);
    assert_eq!(
        h.refresh(&public, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    assert!(!h.valid(next.access_token()));
    let gemini_public = h.register(ClientClass::GeminiApp, ClientMode::Public);
    let tokens = h.connect(&gemini_public, GEMINI_CB);
    let next = h.refresh(&gemini_public, tokens.refresh_token()).unwrap();
    assert!(next.rotated);
    assert_eq!(
        h.refresh(&gemini_public, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    // Unsupported grant and an unknown client.
    let mut grant = auth_for(&conf);
    grant.grant_type = Some("password".into());
    assert_eq!(
        h.core.token(&h.state, &h.security, &grant).err(),
        Some(TokenError::UnsupportedGrantType)
    );
    let mut unknown = auth_for(&conf);
    unknown.grant_type = Some("refresh_token".into());
    unknown.client_id = Some(format!("mpg_v1_cs_{}", "0".repeat(32)));
    assert_eq!(
        h.core.token(&h.state, &h.security, &unknown).err(),
        Some(TokenError::InvalidClient)
    );
}

#[test]
fn t13_consent_is_local_bound_and_deniable() {
    let h = Harness::new();
    let client = h.register(ClientClass::Claude, ClientMode::Confidential);
    let handle = h
        .core
        .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
        .unwrap();
    assert_eq!(*handle.outcome.borrow(), ConsentOutcome::Waiting);
    let views = h.core.pending_requests(&h.security).unwrap();
    assert_eq!(views.len(), 1);
    let shown = serde_json::to_string(&views).unwrap();
    assert!(!shown.contains("claude.ai") && !shown.contains("code_challenge"));
    assert!(!shown.contains(client.client_id()));
    h.core.deny(&h.security, &handle.id).unwrap();
    let ConsentOutcome::Redirect(url) = handle.outcome.borrow().clone() else {
        panic!()
    };
    assert!(url.starts_with(&format!("{CLAUDE_CB}?error=access_denied")));
    assert!(h.core.approve(&h.state, &h.security, &handle.id).is_err());

    // A pending request expires; approval after revocation fails.
    let late = h
        .core
        .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
        .unwrap();
    h.clock.advance(5 * 60_000);
    assert!(h.core.pending_requests(&h.security).unwrap().is_empty());
    assert_eq!(*late.outcome.borrow(), ConsentOutcome::Closed);
    let revoked = h
        .core
        .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
        .unwrap();
    ClientAuthority::new(&h.state, &h.security)
        .set_enabled(&client.record.id, false)
        .unwrap();
    assert!(h.core.approve(&h.state, &h.security, &revoked.id).is_err());
    assert_eq!(*revoked.outcome.borrow(), ConsentOutcome::Closed);
    // A disabled client cannot start a request or use its tokens' refresh.
    assert_eq!(
        h.core
            .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
            .err(),
        Some(AuthorizeError::NoRedirect("invalid_client"))
    );
}

#[test]
fn t11_lock_and_revoke_all_invalidate_everything() {
    let h = Harness::new();
    let client = h.register(ClientClass::Claude, ClientMode::Confidential);
    let tokens = h.connect(&client, CLAUDE_CB);
    let code = h.code_for(&client, &h.authorize_req(&client, CLAUDE_CB));
    let waiting = h
        .core
        .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
        .unwrap();
    // Lock alone (epoch change) kills every token and code, even before the
    // lifecycle calls revoke_all.
    h.security.lock();
    assert!(!h.valid(tokens.access_token()));
    assert_eq!(
        h.core
            .authorize(&h.state, &h.security, &h.authorize_req(&client, CLAUDE_CB))
            .err(),
        Some(AuthorizeError::Locked)
    );
    assert_eq!(
        h.exchange(&client, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::Locked)
    );
    h.security.unlock(b"synthetic-wp8-oauth").unwrap();
    assert!(!h.valid(tokens.access_token()));
    assert_eq!(
        h.refresh(&client, tokens.refresh_token()).err(),
        Some(TokenError::InvalidGrant)
    );
    assert_eq!(
        h.exchange(&client, &code, VERIFIER, CLAUDE_CB).err(),
        Some(TokenError::InvalidGrant)
    );
    assert!(h.core.approve(&h.state, &h.security, &waiting.id).is_err());
    // After unlock the owner reconnects; revoke_all clears that too.
    let fresh = h.connect(&client, CLAUDE_CB);
    assert!(h.valid(fresh.access_token()));
    h.core.revoke_all();
    assert_eq!(h.core.live_counts(), (0, 0, 0, 0));
    assert!(!h.valid(fresh.access_token()));
    // Registrations persist across lock (T11).
    assert_eq!(h.core.list_clients(&h.state, &h.security).unwrap().len(), 1);
    let _ = ClientCapability::Read;
}

/// L-gate evidence (risks b, d, f; T3): what the gateway saw of a sign-in.
/// No secret is recorded; facts survive a lock and die with the client.
#[test]
fn connection_facts_record_redirect_auth_method_and_resource() {
    let h = Harness::new();
    let claude = h.register(ClientClass::Claude, ClientMode::Confidential);
    let gemini = h.register(ClientClass::GeminiApp, ClientMode::Public);
    let facts = |id: &str| {
        h.core
            .connection_facts(&h.security)
            .unwrap()
            .into_iter()
            .find(|(client, _)| client == id)
            .map(|(_, f)| f)
    };
    assert_eq!(facts(&claude.record.id), None);

    // Claude: no resource at /authorize, secret in the body, resource at /token.
    let code = h.code_for(&claude, &h.authorize_req(&claude, CLAUDE_CB));
    let after_approve = facts(&claude.record.id).unwrap();
    assert_eq!(after_approve.redirect_uri.as_deref(), Some(CLAUDE_CB));
    assert_eq!(after_approve.authorize_sent_resource, Some(false));
    assert!(after_approve.approved && !after_approve.token_called);
    let mut exchange = code_request(&claude, &code, VERIFIER, CLAUDE_CB);
    exchange.resource = Some(format!("https://{HOST}/mcp"));
    let tokens = h.core.token(&h.state, &h.security, &exchange).unwrap();
    let after_token = facts(&claude.record.id).unwrap();
    assert!(after_token.token_called);
    assert_eq!(
        after_token.token_auth_method,
        Some(TokenAuthMethod::ClientSecretPost)
    );
    assert_eq!(after_token.token_sent_resource, Some(true));
    assert!(!after_token.refreshed);
    h.refresh(&claude, tokens.refresh_token()).unwrap();
    assert!(facts(&claude.record.id).unwrap().refreshed);

    // Gemini public: authorize with resource, the client never comes back
    // to /token (risk b) -> token_called stays false.
    let mut request = h.authorize_req(&gemini, GEMINI_CB);
    request.resource = Some(format!("https://{HOST}/mcp"));
    let _code = h.code_for(&gemini, &request);
    let waiting = facts(&gemini.record.id).unwrap();
    assert_eq!(waiting.authorize_sent_resource, Some(true));
    assert_eq!(waiting.redirect_uri.as_deref(), Some(GEMINI_CB));
    assert!(waiting.approved && !waiting.token_called);

    // Facts hold no credential material.
    let dump = format!("{:?}", h.core.connection_facts(&h.security).unwrap());
    for secret in [
        claude.client_secret().unwrap(),
        tokens.access_token(),
        tokens.refresh_token(),
        VERIFIER,
        code.as_str(),
    ] {
        assert!(!dump.contains(secret));
    }
    assert!(!dump.contains(claude.client_id()));

    // A lock keeps them (the owner reads them for the evidence), revoke drops them.
    h.core.revoke_all();
    assert!(facts(&claude.record.id).is_some());
    h.core
        .revoke_client(&h.state, &h.security, &claude.record.id)
        .unwrap();
    assert_eq!(facts(&claude.record.id), None);
    let _ = ConnectionFacts::default();
}

/// Review fix (#246 P1): only a registered, enabled client gets its own limit
/// key. Made-up ids, however well formed, share the anonymous budget, so they
/// can neither fill the limiter's key table nor starve a real client.
#[test]
fn limit_key_is_per_client_only_for_registered_enabled_clients() {
    let tight = Window {
        max_requests: 2,
        window_ms: 60_000,
    };
    let h = Harness::with_limits(Limits {
        token: tight,
        ..Limits::default()
    });
    let real = h.register(ClientClass::Claude, ClientMode::Confidential);
    assert_eq!(
        OAuthCore::limit_key_for(&h.state, Some(real.client_id())),
        LimitKey::Client(real.record.id.clone())
    );
    assert_eq!(
        OAuthCore::limit_key_for(&h.state, None),
        LimitKey::Anonymous
    );
    let fake = |n: u32| format!("mpg_v1_cs_{n:032x}");
    assert_eq!(
        OAuthCore::limit_key_for(&h.state, Some(&fake(1))),
        LimitKey::Anonymous
    );
    // Flood /token with well-formed, unregistered ids: they exhaust only the
    // anonymous budget.
    let mut flood = auth_for(&real);
    flood.client_secret = None;
    flood.grant_type = Some("authorization_code".into());
    let mut limited = false;
    for n in 0..64 {
        flood.client_id = Some(fake(n));
        if h.core.token(&h.state, &h.security, &flood).err() == Some(TokenError::RateLimited) {
            limited = true;
        }
    }
    assert!(limited, "the anonymous budget is finite");
    // The real client still has its own budget.
    assert!(h
        .connect(&real, CLAUDE_CB)
        .access_token()
        .starts_with("mpg_at_v1_"));
    // A revoked client is no longer "registered".
    h.core
        .revoke_client(&h.state, &h.security, &real.record.id)
        .unwrap();
    assert_eq!(
        OAuthCore::limit_key_for(&h.state, Some(real.client_id())),
        LimitKey::Anonymous
    );
}

/// Review fix (#246 P2): a blank secret (`client_secret=` or `Basic id:`) is
/// no secret. A public client connects that way; a confidential client is
/// still refused.
#[test]
fn empty_secret_counts_as_no_secret() {
    let h = Harness::new();
    let public = h.register(ClientClass::Claude, ClientMode::Public);
    let code = h.code_for(&public, &h.authorize_req(&public, CLAUDE_CB));
    let mut blank_post = code_request(&public, &code, VERIFIER, CLAUDE_CB);
    blank_post.client_secret = Some(Zeroizing::new(String::new()));
    assert!(h.core.token(&h.state, &h.security, &blank_post).is_ok());

    let code = h.code_for(&public, &h.authorize_req(&public, CLAUDE_CB));
    let mut blank_basic = code_request(&public, &code, VERIFIER, CLAUDE_CB);
    blank_basic.client_id = None;
    blank_basic.basic = Some((public.client_id().into(), Zeroizing::new(String::new())));
    assert!(h.core.token(&h.state, &h.security, &blank_basic).is_ok());
    // Re-review #251 P2: `Basic <id>:` with an empty secret is recorded as no method.
    let public_facts = h
        .core
        .connection_facts(&h.security)
        .unwrap()
        .into_iter()
        .find(|(id, _)| id == &public.record.id)
        .map(|(_, f)| f)
        .unwrap();
    assert_eq!(public_facts.token_auth_method, Some(TokenAuthMethod::None));
    assert!(public_facts.token_called && !public_facts.token_auth_refused);

    let conf = h.register(ClientClass::Claude, ClientMode::Confidential);
    let code = h.code_for(&conf, &h.authorize_req(&conf, CLAUDE_CB));
    let mut blank = code_request(&conf, &code, VERIFIER, CLAUDE_CB);
    blank.client_secret = Some(Zeroizing::new(String::new()));
    assert_eq!(
        h.core.token(&h.state, &h.security, &blank).err(),
        Some(TokenError::InvalidClient)
    );
}

/// Review fix (#248 P1.2): a registered client that comes back to `/token`
/// with the wrong method is recorded as "came back, refused", not as "never
/// came back". Risk (f) must not read as risk (b).
#[test]
fn refused_token_attempt_is_recorded_as_called() {
    let h = Harness::new();
    let conf = h.register(ClientClass::Claude, ClientMode::Confidential);
    let facts = || {
        h.core
            .connection_facts(&h.security)
            .unwrap()
            .into_iter()
            .find(|(id, _)| id == &conf.record.id)
            .map(|(_, f)| f)
            .unwrap()
    };
    let code = h.code_for(&conf, &h.authorize_req(&conf, CLAUDE_CB));
    let mut no_secret = code_request(&conf, &code, VERIFIER, CLAUDE_CB);
    no_secret.client_secret = None;
    assert_eq!(
        h.core.token(&h.state, &h.security, &no_secret).err(),
        Some(TokenError::InvalidClient)
    );
    let refused = facts();
    assert!(refused.token_called && refused.token_auth_refused);
    assert_eq!(refused.token_auth_method, Some(TokenAuthMethod::None));
    // The code was not consumed; the right method then works and clears the flag.
    h.exchange(&conf, &code, VERIFIER, CLAUDE_CB).unwrap();
    let accepted = facts();
    assert!(accepted.token_called && !accepted.token_auth_refused);
    assert_eq!(
        accepted.token_auth_method,
        Some(TokenAuthMethod::ClientSecretPost)
    );
    // An unregistered id leaves no facts behind.
    let mut stranger = code_request(&conf, &code, VERIFIER, CLAUDE_CB);
    stranger.client_secret = None;
    stranger.client_id = Some(format!("mpg_v1_cs_{}", "b".repeat(32)));
    let before = h.core.connection_facts(&h.security).unwrap().len();
    let _ = h.core.token(&h.state, &h.security, &stranger);
    assert_eq!(h.core.connection_facts(&h.security).unwrap().len(), before);
}

/// Re-review #251 item 3: the page reloads its app list only when this
/// counter moves, so every change it shows must move it.
#[test]
fn changes_counter_moves_when_the_app_list_may_change() {
    let h = Harness::new();
    let conf = h.register(ClientClass::Claude, ClientMode::Confidential);
    let start = h.core.changes();
    let code = h.code_for(&conf, &h.authorize_req(&conf, CLAUDE_CB));
    let after_sign_in = h.core.changes();
    assert!(after_sign_in > start, "sign-in facts move it");
    h.exchange(&conf, &code, VERIFIER, CLAUDE_CB).unwrap();
    let after_token = h.core.changes();
    assert!(after_token > after_sign_in, "token facts move it");
    assert_eq!(h.core.changes(), after_token, "reading does not move it");
    assert!(!h.core.reset_breaker(&h.security, &conf.record.id).unwrap());
    assert_eq!(
        h.core.changes(),
        after_token,
        "a no-op reset does not move it"
    );
    h.core
        .revoke_client(&h.state, &h.security, &conf.record.id)
        .unwrap();
    assert!(h.core.changes() > after_token, "revoke moves it");
}

/// MP-R1-WP09: the quick-action sign-in notification. One ticket per pending
/// request, bound to that request and the unlock epoch, single use, expires
/// with the request, fails closed when locked or after an epoch change, and
/// carries only the owner-given app name (T13, T15).
#[test]
fn consent_notice_is_bound_single_use_and_fails_closed() {
    let h = Harness::new();
    let client = h.register(ClientClass::GeminiApp, ClientMode::Confidential);
    let other = h.register(ClientClass::Claude, ClientMode::Confidential);
    let ask = |c: &RegisteredClient, cb: &str| {
        h.core
            .authorize(&h.state, &h.security, &h.authorize_req(c, cb))
            .unwrap()
    };

    // Allow through the notification: exactly the bound request is approved.
    let first = ask(&client, GEMINI_CB);
    let bystander = ask(&other, CLAUDE_CB);
    let notice = h.core.consent_notice(&h.security, &first.id).unwrap();
    assert!(notice.ticket.starts_with(CONSENT_NOTICE_PREFIX));
    assert_eq!(notice.app_name, "Synthetic client");
    assert_eq!(notice.expires_in_ms, PENDING_TTL_MS);
    let shown = format!("{notice:?}");
    assert!(!shown.contains(notice.ticket.as_str()));
    assert!(!shown.contains(&first.id));
    // A second notice for the same request is refused.
    assert!(h.core.consent_notice(&h.security, &first.id).is_err());
    h.core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow,
        )
        .unwrap();
    let ConsentOutcome::Redirect(url) = first.outcome.borrow().clone() else {
        panic!("allow must redirect");
    };
    assert!(url.contains("code=mpg_ac_v1_"));
    assert_eq!(*bystander.outcome.borrow(), ConsentOutcome::Waiting);
    // Single use: the same ticket never acts twice.
    assert!(h
        .core
        .resolve_consent_notice(&h.state, &h.security, &notice.ticket, ConsentDecision::Deny)
        .is_err());

    // Deny through the notification.
    let notice = h.core.consent_notice(&h.security, &bystander.id).unwrap();
    h.core
        .resolve_consent_notice(&h.state, &h.security, &notice.ticket, ConsentDecision::Deny)
        .unwrap();
    let ConsentOutcome::Redirect(url) = bystander.outcome.borrow().clone() else {
        panic!("deny must redirect");
    };
    assert!(url.contains("error=access_denied"));

    // Unknown, malformed and forged tickets do nothing.
    let waiting = ask(&client, GEMINI_CB);
    let _notice = h.core.consent_notice(&h.security, &waiting.id).unwrap();
    for forged in [
        "",
        "mpg_cn_v1_",
        "mpg_ac_v1_0000",
        &format!("{CONSENT_NOTICE_PREFIX}{}", "0".repeat(43)),
    ] {
        assert!(h
            .core
            .resolve_consent_notice(&h.state, &h.security, forged, ConsentDecision::Allow)
            .is_err());
    }
    assert_eq!(*waiting.outcome.borrow(), ConsentOutcome::Waiting);

    // Decided in the app first: the notification can no longer act.
    let notice = h.core.consent_notice(&h.security, &waiting.id).err();
    assert!(notice.is_some(), "already issued");
    h.core.deny(&h.security, &waiting.id).unwrap();

    let decided = ask(&client, GEMINI_CB);
    let notice = h.core.consent_notice(&h.security, &decided.id).unwrap();
    h.core.approve(&h.state, &h.security, &decided.id).unwrap();
    assert!(h
        .core
        .resolve_consent_notice(&h.state, &h.security, &notice.ticket, ConsentDecision::Deny)
        .is_err());

    // Expires with the request.
    let late = ask(&client, GEMINI_CB);
    let notice = h.core.consent_notice(&h.security, &late.id).unwrap();
    h.clock.advance(PENDING_TTL_MS);
    assert!(h
        .core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow
        )
        .is_err());
    assert_eq!(*late.outcome.borrow(), ConsentOutcome::Closed);

    // Locked: refused while locked, and dead after unlock (new epoch).
    let locked = ask(&client, GEMINI_CB);
    let notice = h.core.consent_notice(&h.security, &locked.id).unwrap();
    h.security.lock();
    assert!(h
        .core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow
        )
        .is_err());
    assert!(h.core.consent_notice(&h.security, &locked.id).is_err());
    h.security.unlock(b"synthetic-wp8-oauth").unwrap();
    assert!(h
        .core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow
        )
        .is_err());
    assert_eq!(*locked.outcome.borrow(), ConsentOutcome::Closed);

    // revoke_all (stop, helper exit) kills the ticket with its request.
    let stopped = ask(&client, GEMINI_CB);
    let notice = h.core.consent_notice(&h.security, &stopped.id).unwrap();
    h.core.revoke_all();
    assert!(h
        .core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow
        )
        .is_err());
    // A disabled client's request cannot be approved through a notice.
    let disabled = ask(&client, GEMINI_CB);
    let notice = h.core.consent_notice(&h.security, &disabled.id).unwrap();
    ClientAuthority::new(&h.state, &h.security)
        .set_enabled(&client.record.id, false)
        .unwrap();
    assert!(h
        .core
        .resolve_consent_notice(
            &h.state,
            &h.security,
            &notice.ticket,
            ConsentDecision::Allow
        )
        .is_err());
    assert_eq!(*disabled.outcome.borrow(), ConsentOutcome::Closed);
}
