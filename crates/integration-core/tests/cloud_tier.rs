//! MP-R1-WP08 step 2a: the explicit tier on `mcp::dispatch` (MP-ADR-018 D5,
//! T12). Synthetic data only, deterministic, no timing. Since step 2b the
//! cloud tier is driven by real registrations and gateway access tokens from
//! the socketless OAuth core. Tool counts are never hard-coded: expectations
//! are derived from `mcp::catalog()` and `write_tool_catalog()`.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    mcp::{self, Tier},
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, RegisteredClient, TokenRequest,
    },
    register_issued_plan, write_tool_catalog, ClientAuthority, IntegrationCore, IssuedClient,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, NewTopic, NewTopicMembership, StateStore, TopicMemberKind,
    TopicMemberRole,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::sync::Arc;
use zeroize::Zeroizing;

const CONV: &str = "33333333-3333-4333-8333-333333333333";
const TOPIC: &str = "topic:v1:alpha";
const MSG: &str = "Cloud tier message about gateway rate limiting and refresh rotation.";
const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    oauth: OAuthCore,
    source: String,
}

/// A registered cloud client and a live access token for it.
struct CloudClient {
    registered: RegisteredClient,
    access: String,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp8-passphrase").unwrap();
        archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: CONV.into(),
                source_url: format!("https://chatgpt.com/c/{CONV}"),
                title: "Cloud tier conversation".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-05T10:00:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: format!("msg-{CONV}-0"),
                    role: "user".into(),
                    text: MSG.into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        let source = conversation_source_id("chatgpt", CONV).unwrap();
        index.sync(&archive, &state).unwrap();
        state
            .create_topic(&NewTopic {
                id: TOPIC,
                slug: "alpha",
                name: "Alpha Architecture",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        state
            .add_topic_membership(&NewTopicMembership {
                id: "tm:v1:0",
                topic_id: TOPIC,
                member_kind: TopicMemberKind::Source,
                member_id: &source,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&source),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
        let oauth = OAuthCore::new(
            GatewayHost::parse("machine.example-tailnet.ts.net").unwrap(),
            Arc::new(ManualClock::default()),
            Limits::default(),
        );
        Self {
            _dir: dir,
            archive,
            state,
            index,
            security,
            oauth,
            source,
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    /// A local read client granted the source and the per-topic curation
    /// grant: the strongest grant set a local client can hold.
    fn local_curator(&self) -> IssuedClient {
        let issued = self
            .owner()
            .issue("Curator", &[ClientCapability::Read])
            .unwrap();
        self.owner()
            .grant_read_sources(&issued.client.id, std::slice::from_ref(&self.source))
            .unwrap();
        assert!(self
            .owner()
            .grant_curation_topic(&issued.client.id, TOPIC)
            .unwrap());
        issued
    }

    /// A registered cloud client with a read grant and a live access token.
    /// With `slipped_curation_grant`, a curation grant is written straight
    /// into state (the owner API refuses it for cloud clients), to prove the
    /// tier, not the grant, decides.
    fn cloud_client(&self, slipped_curation_grant: bool) -> CloudClient {
        let registered = self
            .oauth
            .register_client(
                &self.state,
                &self.security,
                "Claude",
                ClientClass::Claude,
                ClientMode::Confidential,
            )
            .unwrap();
        let id = registered.record.id.clone();
        self.owner()
            .grant_read_sources(&id, std::slice::from_ref(&self.source))
            .unwrap();
        if slipped_curation_grant {
            assert!(self.owner().grant_curation_topic(&id, TOPIC).is_err());
            assert!(self.state.grant_client_curation_topic(&id, TOPIC).unwrap());
            assert!(self.state.client_has_curation_grant(&id).unwrap());
        }
        let handle = self
            .oauth
            .authorize(
                &self.state,
                &self.security,
                &AuthorizeRequest {
                    response_type: Some("code".into()),
                    client_id: Some(registered.client_id().into()),
                    redirect_uri: Some(CLAUDE_CB.into()),
                    code_challenge: pkce_s256(VERIFIER),
                    code_challenge_method: Some("S256".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        self.oauth
            .approve(&self.state, &self.security, &handle.id)
            .unwrap();
        let ConsentOutcome::Redirect(url) = handle.outcome.borrow().clone() else {
            panic!("approval must redirect");
        };
        let code = url
            .split("code=")
            .nth(1)
            .unwrap()
            .split('&')
            .next()
            .unwrap();
        let tokens = self
            .oauth
            .token(
                &self.state,
                &self.security,
                &TokenRequest {
                    grant_type: Some("authorization_code".into()),
                    code: Some(Zeroizing::new(code.into())),
                    redirect_uri: Some(CLAUDE_CB.into()),
                    code_verifier: Some(Zeroizing::new(VERIFIER.into())),
                    refresh_token: None,
                    resource: None,
                    client_id: Some(registered.client_id().into()),
                    client_secret: registered.client_secret().map(|s| Zeroizing::new(s.into())),
                    basic: None,
                },
            )
            .unwrap();
        CloudClient {
            access: tokens.access_token().to_owned(),
            registered,
        }
    }

    fn call(
        &self,
        tier: Tier<'_>,
        bearer: &str,
        modern: bool,
        method: &str,
        mut params: Value,
    ) -> mcp::McpReply {
        let core = self.core();
        if modern {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                "io.modelcontextprotocol/clientCapabilities": {}
            });
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .map(str::to_owned);
            mcp::dispatch(
                &core,
                &self.state,
                tier,
                bearer,
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                mcp::MODERN,
                Some(method),
                name.as_deref().filter(|_| method == "tools/call"),
            )
        } else {
            // The handshake-era revision Claude clients negotiate.
            mcp::dispatch(
                &core,
                &self.state,
                tier,
                bearer,
                json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
                mcp::CLAUDE_LEGACY,
                None,
                None,
            )
        }
    }

    fn cloud(&self, bearer: &str, modern: bool, method: &str, params: Value) -> mcp::McpReply {
        let auth = self.oauth.authenticator(&self.security);
        self.call(Tier::Cloud(&auth), bearer, modern, method, params)
    }

    fn tool_names(&self, reply: mcp::McpReply) -> BTreeSet<String> {
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        names(&reply.body.unwrap()["result"]["tools"])
    }

    fn audit_len(&self, client_id: &str) -> usize {
        self.state.client_audit(client_id, 200).unwrap().len()
    }
}

fn names(tools: &Value) -> BTreeSet<String> {
    tools
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["name"].as_str().unwrap().to_owned())
        .collect()
}

fn read_names() -> BTreeSet<String> {
    names(&Value::Array(mcp::catalog()))
}

fn write_names() -> BTreeSet<String> {
    write_tool_catalog()
        .into_iter()
        .map(|t| t.name.as_str().to_owned())
        .collect()
}

#[test]
fn cloud_tier_lists_only_the_read_catalog_even_with_a_curation_grant() {
    let h = Harness::new();
    let curator = h.local_curator();
    let cloud = h.cloud_client(true);
    assert!(!write_names().is_empty());
    assert!(read_names().is_disjoint(&write_names()));
    for modern in [true, false] {
        // Local tier: unchanged, the grant opens the write catalog.
        let local = h.tool_names(h.call(
            Tier::Local,
            curator.credential(),
            modern,
            "tools/list",
            json!({}),
        ));
        let expected_local: BTreeSet<_> = read_names().union(&write_names()).cloned().collect();
        assert_eq!(local, expected_local, "local tier must be unchanged");
        // Cloud tier: a client that holds a curation grant sees read only.
        let listed = h.tool_names(h.cloud(&cloud.access, modern, "tools/list", json!({})));
        assert_eq!(listed, read_names());
        assert!(listed.is_disjoint(&write_names()));
    }
}

#[test]
fn cloud_tier_refuses_write_tools_before_any_authority_lookup_and_changes_nothing() {
    let h = Harness::new();
    let curator = h.local_curator();
    let cloud = h.cloud_client(true);
    let cloud_id = cloud.registered.record.id.clone();

    // A real plan, registered as a write run for the cloud client, so a write
    // would otherwise have somewhere to land.
    let plan = h.call(
        Tier::Local,
        curator.credential(),
        true,
        "tools/call",
        json!({"name":"curation_plan","arguments":{"topic":"alpha","include_covered":false}}),
    );
    assert_eq!(plan.status, 200, "{:?}", plan.body);
    let plan = plan.body.unwrap()["result"]["structuredContent"].clone();
    let mut plan_body = plan.clone();
    plan_body.as_object_mut().unwrap().remove("_mp_boundary");
    assert!(register_issued_plan(&h.state, &cloud_id, &plan_body));
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    let shard_id = plan["shards"][0]["shard_id"].as_str().unwrap().to_owned();
    let submit = json!({"run_id": run_id, "shard_id": shard_id, "records": []});

    let audit_before = h.audit_len(&cloud_id);
    let unknown = format!("mpg_at_v1_{}", "0".repeat(64));
    for modern in [true, false] {
        for tool in write_names() {
            // Unknown and empty bearers get the same refusal: the decision is
            // taken before the bearer is even resolved.
            for bearer in [cloud.access.as_str(), unknown.as_str(), ""] {
                let reply = h.cloud(
                    bearer,
                    modern,
                    "tools/call",
                    json!({"name": tool, "arguments": submit}),
                );
                assert_eq!(reply.status, 403, "{tool}: {:?}", reply.body);
                let body = reply.body.unwrap();
                assert_eq!(body["error"]["code"], -32001);
                assert_eq!(body["error"]["message"], "Write not permitted");
            }
        }
    }
    // No authority lookup happened: not a single audit row was written.
    assert_eq!(h.audit_len(&cloud_id), audit_before);
    // Nothing was staged, and the run itself is untouched.
    let snapshot = h.state.staged_run_snapshot(&cloud_id, &run_id).unwrap();
    assert!(snapshot.generation.is_none());
    assert!(snapshot.records.is_empty());
    assert!(h
        .state
        .load_curation_run(&cloud_id, &run_id)
        .unwrap()
        .is_some());
}

#[test]
fn tiers_never_accept_each_others_credentials() {
    let h = Harness::new();
    let curator = h.local_curator();
    let cloud = h.cloud_client(false);
    for modern in [true, false] {
        // T12: an mpc_v1_ credential is refused on the cloud tier...
        let local_on_cloud = h.cloud(curator.credential(), modern, "tools/list", json!({}));
        assert_eq!(local_on_cloud.status, 401);
        // ...and a gateway access token is refused on the local tier.
        let cloud_on_local = h.call(Tier::Local, &cloud.access, modern, "tools/list", json!({}));
        assert_eq!(cloud_on_local.status, 401);
        let unknown = h.cloud(
            &format!("mpg_at_v1_{}", "0".repeat(64)),
            modern,
            "tools/list",
            json!({}),
        );
        assert_eq!(unknown.status, 401);
    }
    // Revocation through the ordinary owner API (bypassing the gateway's own
    // purge) is effective at once, because dispatch re-checks live authority.
    h.owner().revoke(&cloud.registered.record.id).unwrap();
    assert_eq!(
        h.cloud(&cloud.access, true, "tools/list", json!({})).status,
        401
    );
}

#[test]
fn cloud_tier_reads_through_the_untrusted_data_envelope_and_never_enables_writes() {
    let h = Harness::new();
    let cloud = h.cloud_client(true);
    let cloud_id = cloud.registered.record.id.clone();
    for modern in [true, false] {
        let search = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
        );
        assert_eq!(search.status, 200, "{:?}", search.body);
        let result = search.body.unwrap()["result"].clone();
        // MP-SEC-11: structured content and text both carry the envelope.
        assert_eq!(
            result["structuredContent"]["_mp_boundary"]["content_origin"],
            "archived_capture"
        );
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("_mp_boundary"));
    }

    // A plan issued over the cloud tier is a read; it must not register the
    // run for writes, even for a client that holds a curation grant.
    let plan = h.cloud(
        &cloud.access,
        true,
        "tools/call",
        json!({"name":"curation_plan","arguments":{"topic":"alpha","include_covered":false}}),
    );
    assert_eq!(plan.status, 200, "{:?}", plan.body);
    let plan = plan.body.unwrap()["result"]["structuredContent"].clone();
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    assert!(h
        .state
        .load_curation_run(&cloud_id, &run_id)
        .unwrap()
        .is_none());
}
