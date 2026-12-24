//! MP-R1-WP08 step 2a: the explicit tier on `mcp::dispatch` (MP-ADR-018 D5,
//! T12). Synthetic data only, deterministic, no timing. Since step 2b the
//! cloud tier is driven by real registrations and gateway access tokens from
//! the socketless OAuth core. Tool counts are never hard-coded: expectations
//! are derived from `mcp::catalog()`, `mcp::cloud_catalog()` and
//! `write_tool_catalog()`. Since MP-R1-WP09 the cloud tier lists and runs
//! only curated reads, and masks obvious secrets in what it returns.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    build_curation_plan,
    curation_gate::{stage_curation_run_submission, RunSubmission},
    extract_char_span, ingest_curation_submissions,
    mcp::{self, Tier},
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, RegisteredClient, TokenRequest,
    },
    register_issued_plan, secret_shield, sha256_span_digest, write_tool_catalog, ClientAuthority,
    CurationIngestRequest, CurationPlanRequest, CurationSubmission, IntegrationCore,
    IntegrationError, IssuedClient, ReadScope,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CuratedEdgeRel, CuratedNodeKind, CurationProfile,
    EvidenceSpan, NewTopic, NewTopicMembership, StateStore, TopicMemberKind, TopicMemberRole,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use zeroize::Zeroizing;

const CONV: &str = "33333333-3333-4333-8333-333333333333";
const TOPIC: &str = "topic:v1:alpha";
const CONV_HIDDEN: &str = "44444444-4444-4444-8444-444444444444";
/// Synthetic message. It carries a fake API key and a private link so the
/// Secret-Shield masking on the cloud tier can be observed end to end.
const MSG: &str = "Cloud tier message about gateway rate limiting and refresh rotation. \
Staging key sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123 lives at http://192.168.1.20/admin today.";
const FAKE_KEY: &str = "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123";
const HIDDEN_MSG: &str = "Ungranted conversation about the private vault layout.";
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

    /// A local app key that can read and stage curation (Amendment A), with a
    /// source grant row as an earlier build would have left it.
    fn local_curator(&self) -> IssuedClient {
        let issued = self
            .owner()
            .issue("Curator", &[ClientCapability::Read])
            .unwrap();
        self.owner()
            .grant_read_sources(&issued.client.id, std::slice::from_ref(&self.source))
            .unwrap();
        issued
    }

    /// A registered cloud client with a read grant and a live access token.
    /// With `slipped_curation_grant`, a curation grant is written straight
    /// into state (the owner API refuses it for cloud clients), to prove the
    /// tier, not the grant, decides.
    fn cloud_client(&self, slipped_curation_grant: bool) -> CloudClient {
        let client = cloud_client_for(
            &self.oauth,
            &self.state,
            &self.security,
            std::slice::from_ref(&self.source),
        );
        if slipped_curation_grant {
            let id = client.registered.record.id.clone();
            assert!(self.owner().grant_curation_topic(&id, TOPIC).is_err());
            assert!(self.state.grant_client_curation_topic(&id, TOPIC).unwrap());
            assert_eq!(
                self.state.client_curation_topics(&id).unwrap(),
                vec![TOPIC.to_owned()]
            );
        }
        client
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

/// Registers a cloud client, grants it `sources` and signs it in through the
/// real authorization-code flow. Works over a plaintext or a vault state.
fn cloud_client_for(
    oauth: &OAuthCore,
    state: &StateStore,
    security: &SecurityGate,
    sources: &[String],
) -> CloudClient {
    let registered = oauth
        .register_client(
            state,
            security,
            "Claude",
            ClientClass::Claude,
            ClientMode::Confidential,
        )
        .unwrap();
    if !sources.is_empty() {
        ClientAuthority::new(state, security)
            .grant_read_sources(&registered.record.id, sources)
            .unwrap();
    }
    let handle = oauth
        .authorize(
            state,
            security,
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
    oauth.approve(state, security, &handle.id).unwrap();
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
    let tokens = oauth
        .token(
            state,
            security,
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

fn cloud_names() -> BTreeSet<String> {
    names(&Value::Array(mcp::cloud_catalog()))
}

/// The read tools that exist only on the local tier (bulk packing and plans).
fn raw_read_names() -> BTreeSet<String> {
    read_names().difference(&cloud_names()).cloned().collect()
}

fn span(src: &str, text: &str, needle: &str) -> EvidenceSpan {
    let byte_start = text.find(needle).expect("needle in message");
    let start = text[..byte_start].chars().count() as i64;
    let end = start + needle.chars().count() as i64;
    let extracted = extract_char_span(text, start, end).unwrap();
    EvidenceSpan {
        src: src.to_owned(),
        msg: 0,
        span: [start, end],
        sha: sha256_span_digest(extracted),
        quote: Some(extracted.to_owned()),
    }
}

fn upsert(key: &str, title: &str, summary: &str, evidence: EvidenceSpan) -> String {
    serde_json::to_string(&CnfRecord::Upsert {
        key: key.into(),
        kind: CuratedNodeKind::Entity,
        title: title.into(),
        summary: summary.into(),
        body: Some(format!("Notes: {}", evidence.quote.clone().unwrap())),
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![evidence],
        confidence: Some(0.9),
        base_rev: 0,
    })
    .unwrap()
}

impl Harness {
    /// Adds a second, ungranted conversation to the topic and publishes three
    /// curated nodes and one edge: two nodes and the edge cite the granted
    /// source, one node cites only the ungranted one. Returns the ungranted
    /// source id.
    fn seed_curated(&self) -> String {
        self.archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: CONV_HIDDEN.into(),
                source_url: format!("https://chatgpt.com/c/{CONV_HIDDEN}"),
                title: "Hidden".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-05T10:05:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: format!("msg-{CONV_HIDDEN}-0"),
                    role: "user".into(),
                    text: HIDDEN_MSG.into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        let hidden = conversation_source_id("chatgpt", CONV_HIDDEN).unwrap();
        self.index.sync(&self.archive, &self.state).unwrap();
        self.state
            .add_topic_membership(&NewTopicMembership {
                id: "tm:v1:1",
                topic_id: TOPIC,
                member_kind: TopicMemberKind::Source,
                member_id: &hidden,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&hidden),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
        let _lease = self.security.require_unlocked().unwrap();
        let core = self.core();
        let plan = build_curation_plan(
            &core,
            &self.state,
            &CurationPlanRequest {
                topic: "alpha".into(),
                source_ids: None,
                include_covered: false,
                profile: Some(CurationProfile::Detailed),
                max_msgs_per_shard: 1,
                max_chars_per_shard: 32_000,
                max_shards: 64,
                proposal: None,
            },
            &mut || Ok(()),
            &mut |_: &str| Ok(true),
            None,
        )
        .unwrap();
        let shard_for = |src: &str| {
            plan.shards
                .iter()
                .find(|sh| sh.slices.iter().any(|sl| sl.source_id == src))
                .unwrap()
                .shard_id
                .clone()
        };
        let link = serde_json::to_string(&CnfRecord::Link {
            from: "alpha/entity/gateway".into(),
            rel: CuratedEdgeRel::DependsOn,
            to: "alpha/entity/staging".into(),
            evidence: vec![span(&self.source, MSG, "rate limiting")],
            confidence: Some(0.8),
        })
        .unwrap();
        let outcome = ingest_curation_submissions(
            &core,
            &self.state,
            &CurationIngestRequest {
                plan: plan.clone(),
                generation_id: "gen:v1:wp09-cloud".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic-model".into()),
                base_generation_id: None,
                publish: true,
                caller_scope: None,
                submissions: vec![
                    CurationSubmission {
                        shard_id: shard_for(&self.source),
                        lines: vec![
                            upsert(
                                "alpha/entity/gateway",
                                "Gateway",
                                "Rate limited gateway",
                                span(&self.source, MSG, "gateway rate limiting"),
                            ),
                            upsert(
                                "alpha/entity/staging",
                                "Staging",
                                "Staging host http://192.168.1.20/admin",
                                span(
                                    &self.source,
                                    MSG,
                                    "Staging key sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123",
                                ),
                            ),
                            link,
                        ],
                    },
                    CurationSubmission {
                        shard_id: shard_for(&hidden),
                        lines: vec![upsert(
                            "alpha/entity/vault-layout",
                            "Vault layout",
                            "Ungranted node",
                            span(&hidden, HIDDEN_MSG, "private vault layout"),
                        )],
                    },
                ],
            },
        )
        .unwrap();
        assert!(outcome.rejected_items.is_empty(), "{outcome:?}");
        assert!(outcome.published_receipt.is_some(), "{outcome:?}");
        hidden
    }
}

fn write_names() -> BTreeSet<String> {
    write_tool_catalog()
        .into_iter()
        .map(|t| t.name.as_str().to_owned())
        .collect()
}

#[test]
fn cloud_tier_lists_curated_reads_and_grant_scoped_raw_reads_even_with_a_curation_grant() {
    let h = Harness::new();
    let curator = h.local_curator();
    let cloud = h.cloud_client(true);
    assert!(!write_names().is_empty());
    assert!(read_names().is_disjoint(&write_names()));
    for modern in [true, false] {
        // Local tier: a local app key sees the write catalog.
        let local = h.tool_names(h.call(
            Tier::Local,
            curator.credential(),
            modern,
            "tools/list",
            json!({}),
        ));
        let expected_local: BTreeSet<_> = read_names().union(&write_names()).cloned().collect();
        assert_eq!(local, expected_local, "local tier must be unchanged");
        // Cloud tier: a client that holds a curation grant sees the curated
        // reads (layer 1) and the two grant-scoped raw reads (layer 3): no
        // writes, no bulk context packing, no curation plans.
        let listed = h.tool_names(h.cloud(&cloud.access, modern, "tools/list", json!({})));
        assert_eq!(listed, cloud_names());
        assert!(listed.is_disjoint(&write_names()));
        assert!(listed.is_disjoint(&raw_read_names()));
        let expected: BTreeSet<String> = [
            "topic_index",
            "curated_topics",
            "curated_node",
            "curated_edges",
            "memory_search",
            "memory_fetch",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(listed, expected);
        for local_only in ["context_build", "curation_plan"] {
            assert!(raw_read_names().contains(local_only), "{local_only}");
        }
        assert_eq!(raw_read_names().len(), 2);
    }
}

#[test]
fn cloud_tier_refuses_write_tools_before_any_authority_lookup_and_changes_nothing() {
    let h = Harness::new();
    let curator = h.local_curator();
    let cloud = h.cloud_client(true);
    let cloud_id = cloud.registered.record.id.clone();

    // A real plan, planted as a write run for the cloud client, so a write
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
    // The ordinary registration path refuses a cloud client outright...
    assert!(!register_issued_plan(
        &h.state,
        Tier::Local,
        &cloud_id,
        &plan_body
    ));
    // ...so the run is written straight into state.
    assert!(h
        .state
        .register_curation_run(
            &cloud_id,
            true,
            TOPIC,
            plan["run_id"].as_str().unwrap(),
            &plan_body.to_string()
        )
        .unwrap());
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
fn cloud_tier_refuses_local_only_read_tools_before_any_authority_lookup() {
    let h = Harness::new();
    let cloud = h.cloud_client(true);
    let cloud_id = cloud.registered.record.id.clone();
    let audit_before = h.audit_len(&cloud_id);
    let unknown = format!("mpg_at_v1_{}", "0".repeat(64));
    assert!(!raw_read_names().is_empty());
    for modern in [true, false] {
        for tool in raw_read_names() {
            for bearer in [cloud.access.as_str(), unknown.as_str(), ""] {
                let reply = h.cloud(
                    bearer,
                    modern,
                    "tools/call",
                    json!({"name": tool, "arguments": {"queries":["rate limiting"],
                        "topic":"alpha","include_covered":false}}),
                );
                assert_eq!(reply.status, 403, "{tool}: {:?}", reply.body);
                let body = reply.body.unwrap();
                assert_eq!(body["error"]["code"], -32001);
                assert_eq!(body["error"]["message"], "Tool not permitted");
                assert!(!body.to_string().contains("rate limiting"));
            }
        }
    }
    // Refused before authentication: no audit row, and a cloud plan never
    // registers a write run.
    assert_eq!(h.audit_len(&cloud_id), audit_before);
    // The local tier still runs every raw read.
    let curator = h.local_curator();
    let search = h.call(
        Tier::Local,
        curator.credential(),
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
    );
    assert_eq!(search.status, 200, "{:?}", search.body);
}

/// Layer 3: raw search and fetch on the cloud tier work only inside the
/// sources the owner granted that client. With no grant they read nothing,
/// an ungranted conversation behaves like an unknown one, every reply is
/// wrapped as untrusted archived text and passes Secret-Shield, and revoking
/// the grant closes the door on the very next call.
#[test]
fn cloud_tier_raw_reads_are_grant_scoped_masked_and_revocable() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let cloud = h.cloud_client(false);
    let cloud_id = cloud.registered.record.id.clone();
    let search = |query: &str, modern: bool| {
        h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"memory_search","arguments":{"queries":[query]}}),
        )
    };
    for modern in [true, false] {
        // Granted conversation: found, and wrapped as untrusted archived text.
        let found = search("rate limiting", modern);
        assert_eq!(found.status, 200, "{:?}", found.body);
        let content = found.body.unwrap()["result"]["structuredContent"].clone();
        assert_eq!(
            content["_mp_boundary"]["content_origin"],
            "archived_capture"
        );
        assert!(content["secret_shield"]["masked"].is_u64());
        let hits = content["hits"].as_array().unwrap();
        assert!(!hits.is_empty(), "{content}");
        assert!(hits.iter().all(|hit| hit["source_id"] == h.source.as_str()));
        let hit = hits[0].clone();

        // The full message: obvious secrets and private links are masked,
        // ordinary words are kept.
        let fetched = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"memory_fetch","arguments":{
                "source_id": hit["source_id"], "archive_id": hit["archive_id"],
                "snapshot_id": hit["snapshot_id"], "granularity": "message",
                "message_id": hit["message_id"], "budget": {"max_latency_ms": 30000}
            }}),
        );
        assert_eq!(fetched.status, 200, "{:?}", fetched.body);
        let text = fetched.body.unwrap().to_string();
        assert!(!text.contains(FAKE_KEY), "{text}");
        assert!(!text.contains("192.168.1.20"), "{text}");
        assert!(text.contains("rate limiting"), "{text}");
        assert!(text.contains(secret_shield::MASK_SECRET), "{text}");

        // An ungranted conversation is indistinguishable from an unknown one.
        let other = search("private vault layout", modern);
        assert_eq!(other.status, 200, "{:?}", other.body);
        let other_content = other.body.unwrap()["result"]["structuredContent"].clone();
        assert!(other_content["hits"].as_array().unwrap().is_empty());
        let denied = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"memory_fetch","arguments":{
                "source_id": hidden, "archive_id": hit["archive_id"],
                "snapshot_id": hit["snapshot_id"], "granularity": "message",
                "message_id": hit["message_id"]
            }}),
        );
        assert_eq!(denied.status, 400, "{:?}", denied.body);
        assert!(!denied.body.unwrap().to_string().contains("vault layout"));
    }

    // Revoke: the next read finds nothing, and a fetch is refused like an
    // unknown source.
    h.owner().revoke_all_read_sources(&cloud_id).unwrap();
    let after = search("rate limiting", true);
    assert_eq!(after.status, 200, "{:?}", after.body);
    let after_content = after.body.unwrap()["result"]["structuredContent"].clone();
    assert!(after_content["hits"].as_array().unwrap().is_empty());
}

#[test]
fn cloud_tier_raw_reads_cannot_split_a_secret_past_the_mask() {
    let h = Harness::new();
    h.seed_curated();
    let cloud = h.cloud_client(false);
    let call = |name: &str, arguments: serde_json::Value| {
        let reply = h.cloud(
            &cloud.access,
            true,
            "tools/call",
            json!({"name": name, "arguments": arguments}),
        );
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body.unwrap()["result"]["structuredContent"].clone()
    };
    let tail = &FAKE_KEY["sk-proj-".len()..];

    // A query that hits inside the secret or the private link would put
    // highlight marks in the middle of it in an index snippet. The cloud
    // snippet is cut from the masked whole message instead: it still gives
    // the reader context, and holds only markers where the secrets were.
    let mut hit = serde_json::Value::Null;
    for query in [tail, "proj", "192", "admin", "rate limiting"] {
        let content = call("memory_search", json!({"queries":[query]}));
        let hits = content["hits"].as_array().unwrap();
        assert!(!hits.is_empty(), "query {query} found nothing");
        let encoded = content.to_string();
        assert!(!encoded.contains(tail), "query {query} leaked the key");
        assert!(
            !encoded.contains(&tail[3..11]),
            "query {query} leaked a key piece"
        );
        assert!(
            !encoded.contains(".168.1.20"),
            "query {query} leaked the link"
        );
        assert!(
            !encoded.contains("/admin"),
            "query {query} leaked the link path"
        );
        let snippet = hits[0]["snippet"].as_str().unwrap();
        assert!(
            snippet.contains("rate limiting"),
            "query {query}: {snippet}"
        );
        assert!(snippet.contains(secret_shield::MASK_SECRET), "{snippet}");
        assert!(
            snippet.contains(secret_shield::MASK_PRIVATE_URL),
            "{snippet}"
        );
        assert!(!snippet.contains("snippet withheld"), "{snippet}");
        // The reply says text was changed: at least the key and the link.
        let reported = content["secret_shield"]["masked"].as_u64().unwrap();
        assert!(reported >= 2, "query {query}: {reported}");
        hit = hits[0].clone();
    }

    // Paging in tiny pieces reassembles the masked message, never the raw one.
    let mut cursor = serde_json::Value::Null;
    let mut joined = String::new();
    let mut masked = 0u64;
    loop {
        let mut arguments = json!({
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": "message",
            "message_id": hit["message_id"],
            "budget": {"max_bytes": 8, "max_latency_ms": 30000}
        });
        if !cursor.is_null() {
            arguments["cursor"] = cursor.clone();
        }
        let content = call("memory_fetch", arguments);
        masked = masked.max(content["secret_shield"]["masked"].as_u64().unwrap());
        for segment in content["segments"].as_array().unwrap() {
            joined.push_str(segment["text"].as_str().unwrap());
        }
        cursor = content["next_cursor"].clone();
        if cursor.is_null() {
            break;
        }
    }
    assert!(joined.contains("rate limiting"), "{joined}");
    assert!(joined.contains(secret_shield::MASK_SECRET), "{joined}");
    assert!(joined.contains(secret_shield::MASK_PRIVATE_URL), "{joined}");
    assert!(!joined.contains(tail), "{joined}");
    assert!(!joined.contains(".168.1.20"), "{joined}");
    assert!(masked >= 2, "{masked}");
}

#[test]
fn cloud_tier_reads_curated_memory_through_the_envelope_scoped_and_masked() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let cloud = h.cloud_client(true);
    let cloud_id = cloud.registered.record.id.clone();
    for modern in [true, false] {
        // Topics: counts reflect only what this client may see.
        let topics = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"curated_topics","arguments":{}}),
        );
        assert_eq!(topics.status, 200, "{:?}", topics.body);
        let result = topics.body.unwrap()["result"].clone();
        let content = &result["structuredContent"];
        assert_eq!(content["topics"][0]["topic_slug"], "alpha");
        assert_eq!(content["topics"][0]["active_nodes"], 2);
        assert_eq!(content["topics"][0]["active_edges"], 1);
        assert_eq!(content["_mp_boundary"]["content_origin"], "memory_claim");
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .starts_with("{\"_mp_boundary\""));

        // Node: summary, body and evidence quote are masked; provenance kept.
        let node = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"curated_node","arguments":{"topic":"alpha","key":"alpha/entity/staging"}}),
        );
        assert_eq!(node.status, 200, "{:?}", node.body);
        let body = node.body.unwrap();
        let text = body.to_string();
        assert!(!text.contains(FAKE_KEY), "{text}");
        assert!(!text.contains("192.168.1.20"), "{text}");
        assert!(text.contains(secret_shield::MASK_SECRET));
        assert!(text.contains(secret_shield::MASK_PRIVATE_URL));
        let content = &body["result"]["structuredContent"];
        assert!(content["secret_shield"]["masked"].as_u64().unwrap() >= 3);
        let view = &content["nodes"][0];
        assert_eq!(view["canonical_key"], "alpha/entity/staging");
        assert_eq!(view["source_ids"], json!([h.source]));
        assert!(view["evidence"][0]["excerpt"]
            .as_str()
            .unwrap()
            .starts_with("Staging key "));
        assert_eq!(view["links"][0]["other_key"], "alpha/entity/gateway");
        let boundary = &content["_mp_boundary"];
        assert_eq!(boundary["provenance_complete"], true);
        assert_eq!(boundary["provenance"][0]["source_id"], json!(h.source));
        assert_eq!(boundary["provenance"][0]["asserted_by"], "model");

        // Edges: one visible edge, with edge provenance in the envelope.
        let edges = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"curated_edges","arguments":{"topic":"alpha"}}),
        );
        assert_eq!(edges.status, 200, "{:?}", edges.body);
        let content = edges.body.unwrap()["result"]["structuredContent"].clone();
        assert_eq!(content["total_edges"], 1);
        assert_eq!(content["edges"][0]["from_key"], "alpha/entity/gateway");
        assert_eq!(content["edges"][0]["rel"], "depends_on");
        assert_eq!(content["edges"][0]["to_key"], "alpha/entity/staging");
        assert_eq!(content["_mp_boundary"]["provenance_complete"], true);
        assert_eq!(
            content["_mp_boundary"]["provenance"][0]["claim_id"],
            content["edges"][0]["edge_id"]
        );

        // A node that cites only an ungranted source does not exist for this
        // client, and nothing about it leaks.
        let denied = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"curated_node","arguments":{"topic":"alpha","key":"alpha/entity/vault-layout"}}),
        );
        assert_eq!(denied.status, 400, "{:?}", denied.body);
        let denied = denied.body.unwrap().to_string();
        assert!(!denied.contains("Vault layout"));
        assert!(!denied.contains(&hidden));
    }
    // Each curated read is audited like any other read.
    assert!(h.audit_len(&cloud_id) > 0);
    // The local tier is not masked: the owner's own agents see their text.
    let curator = h.local_curator();
    let local = h.call(
        Tier::Local,
        curator.credential(),
        true,
        "tools/call",
        json!({"name":"curated_node","arguments":{"topic":"alpha","key":"alpha/entity/staging"}}),
    );
    assert_eq!(local.status, 200, "{:?}", local.body);
    let local = local.body.unwrap();
    assert!(local.to_string().contains(FAKE_KEY));
    assert!(local["result"]["structuredContent"]
        .get("secret_shield")
        .is_none());
}

/// Amendment 1 follow-up #4: the cloud tier refuses whole-revision fetches
/// and byte budgets above 64 KiB, and says so in its listing.
#[test]
fn cloud_tier_fetch_is_bounded_tighter_than_local() {
    let h = Harness::new();
    let cloud = h.cloud_client(false);
    let hit_reply = h.cloud(
        &cloud.access,
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
    );
    assert_eq!(hit_reply.status, 200, "{:?}", hit_reply.body);
    let hit = hit_reply.body.unwrap()["result"]["structuredContent"]["hits"][0].clone();
    let fetch = |granularity: &str, max_bytes: Option<u64>| {
        let mut arguments = json!({
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": granularity
        });
        if granularity != "revision" {
            arguments["message_id"] = hit["message_id"].clone();
        }
        if let Some(max_bytes) = max_bytes {
            arguments["budget"] = json!({"max_bytes": max_bytes, "max_estimated_tokens": 65536, "max_latency_ms": 30000});
        }
        h.cloud(
            &cloud.access,
            true,
            "tools/call",
            json!({"name":"memory_fetch","arguments":arguments}),
        )
    };
    let cap = mind_place_integration::remote_read::CLOUD_MAX_FETCH_BYTES as u64;
    for (granularity, max_bytes, status) in [
        ("message", None, 200),
        ("window", None, 200),
        ("message", Some(cap), 200),
        ("message", Some(cap + 1), 400),
        ("revision", None, 400),
        ("revision", Some(1024), 400),
    ] {
        let reply = fetch(granularity, max_bytes);
        assert_eq!(
            reply.status, status,
            "{granularity} {max_bytes:?}: {:?}",
            reply.body
        );
        if status != 200 {
            assert!(!reply.body.unwrap().to_string().contains("rate limiting"));
        }
    }
    // The same requests are still open on the local tier.
    let local = h.local_curator();
    let local_reply = h.call(
        Tier::Local,
        local.credential(),
        true,
        "tools/call",
        json!({"name":"memory_fetch","arguments":{
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": "revision",
            "budget": {"max_bytes": cap + 1, "max_estimated_tokens": 65536, "max_latency_ms": 30000}
        }}),
    );
    assert_eq!(local_reply.status, 200, "{:?}", local_reply.body);

    // The listing states the bounds and sends a model to curated first.
    let listed = h.cloud(&cloud.access, true, "tools/list", json!({}));
    assert_eq!(listed.status, 200);
    let tools = listed.body.unwrap()["result"]["tools"].clone();
    let tool = |name: &str| {
        tools
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == name)
            .unwrap()
            .clone()
    };
    let fetch_tool = tool("memory_fetch");
    assert_eq!(
        fetch_tool["inputSchema"]["properties"]["granularity"]["enum"],
        json!(["message", "window"])
    );
    assert_eq!(
        fetch_tool["inputSchema"]["properties"]["budget"]["properties"]["max_bytes"]["maximum"],
        json!(cap)
    );
    let search_text = tool("memory_search")["description"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(search_text.contains("curated"), "{search_text}");
    assert!(tool("topic_index")["description"]
        .as_str()
        .unwrap()
        .contains("what is true now"));
    // The local listing is unchanged.
    let local_fetch = mcp::catalog()
        .into_iter()
        .find(|t| t["name"] == "memory_fetch")
        .unwrap();
    assert_eq!(
        local_fetch["inputSchema"]["properties"]["granularity"]["enum"],
        json!(["message", "window", "revision"])
    );
}

/// IR finding #3b: a grant revoked or rotated while a client pages through a
/// message closes the very next page, with no partial text.
#[test]
fn cloud_tier_grant_revoke_or_rotation_mid_paging_fails_the_next_page_closed() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let cloud = h.cloud_client(false);
    let id = cloud.registered.record.id.clone();
    let hit_reply = h.cloud(
        &cloud.access,
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
    );
    let hit = hit_reply.body.unwrap()["result"]["structuredContent"]["hits"][0].clone();
    let page = |cursor: &Value| {
        let mut arguments = json!({
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": "message",
            "message_id": hit["message_id"],
            "budget": {"max_bytes": 16, "max_latency_ms": 30000}
        });
        if !cursor.is_null() {
            arguments["cursor"] = cursor.clone();
        }
        h.cloud(
            &cloud.access,
            true,
            "tools/call",
            json!({"name":"memory_fetch","arguments":arguments}),
        )
    };
    let first_page = |label: &str| {
        let reply = page(&Value::Null);
        assert_eq!(reply.status, 200, "{label}: {:?}", reply.body);
        let content = reply.body.unwrap()["result"]["structuredContent"].clone();
        let cursor = content["next_cursor"].clone();
        assert!(
            !cursor.is_null(),
            "{label}: one page cannot hold the message"
        );
        cursor
    };
    let assert_closed = |label: &str, cursor: &Value| {
        let reply = page(cursor);
        assert_eq!(reply.status, 400, "{label}: {:?}", reply.body);
        let body = reply.body.unwrap().to_string();
        assert!(!body.contains("segments"), "{label}: {body}");
        assert!(!body.contains("rate"), "{label}: {body}");
        assert!(!body.contains("rotation"), "{label}: {body}");
    };

    // Revoke between page one and page two.
    let cursor = first_page("revoke");
    h.owner().revoke_all_read_sources(&id).unwrap();
    assert_closed("revoke", &cursor);

    // Grant again: paging works. Then rotate the grant to another chat.
    h.owner()
        .grant_read_sources(&id, std::slice::from_ref(&h.source))
        .unwrap();
    let cursor = first_page("regrant");
    let second = page(&cursor);
    assert_eq!(second.status, 200, "{:?}", second.body);
    h.owner().revoke_all_read_sources(&id).unwrap();
    h.owner()
        .grant_read_sources(&id, std::slice::from_ref(&hidden))
        .unwrap();
    assert_closed("rotate", &cursor);
}

/// IR finding #3a: a granted chat that the owner later redacts gives no
/// search hits on the cloud tier, even before the index is rebuilt, and a
/// fetch of it fails closed with no text.
#[cfg(feature = "vault-mcp")]
#[test]
fn cloud_tier_redacted_granted_source_has_no_hits_and_fetch_fails_closed() {
    use mind_place_index::vault_archive::VaultCaptureStore;
    use mind_place_index::{QueryTerm, RetrievalRequest};
    use mind_place_security::vault::CryptoVault;
    use sha2::Digest;

    const GONE: &str = "123e4567-e89b-12d3-a456-426614174011";
    const KEPT: &str = "123e4567-e89b-12d3-a456-426614174012";
    let capture = |id: &str, title: &str, text: &str| -> Capture {
        serde_json::from_value(json!({
            "schema_version": 1, "provider": "chatgpt", "conversation_id": id,
            "source_url": format!("https://chatgpt.com/c/{id}"), "title": title,
            "captured_at": "2026-12-05T10:00:00Z", "capture_method": "manual-dom",
            "completeness": "partial", "warnings": [],
            "messages": [{"id": "m-1", "role": "user", "text": text,
                "format": "plain", "attachments": []}]
        }))
        .unwrap()
    };
    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security
        .initialize(b"synthetic-cloud-vault-secret")
        .unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
    archive
        .save(capture(
            GONE,
            "Forgotten plan",
            "violet harbour plan to forget",
        ))
        .unwrap();
    archive
        .save(capture(KEPT, "Kept plan", "violet harbour plan to keep"))
        .unwrap();
    let state = archive.open_state_store().unwrap();
    let index = archive.open_index_store().unwrap();
    index
        .sync_vault_with_check(&archive, &state, || Ok(()))
        .unwrap();
    let source_of = |word: &str| {
        index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text(word.into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits[0]
            .clone()
    };
    let gone_hit = source_of("forget");
    let kept = source_of("keep").source_id;
    let oauth = OAuthCore::new(
        GatewayHost::parse("machine.example-tailnet.ts.net").unwrap(),
        Arc::new(ManualClock::default()),
        Limits::default(),
    );
    let cloud = cloud_client_for(
        &oauth,
        &state,
        &security,
        &[gone_hit.source_id.clone(), kept.clone()],
    );
    let core = IntegrationCore::new_vault(&archive, &index, &security);
    let auth = oauth.authenticator(&security);
    let call = |name: &str, arguments: Value| {
        mcp::dispatch(
            &core,
            &state,
            Tier::Cloud(&auth),
            &cloud.access,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name": name, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }}),
            mcp::MODERN,
            Some("tools/call"),
            Some(name),
        )
    };
    let fetch_gone = || {
        call(
            "memory_fetch",
            json!({
                "source_id": gone_hit.source_id, "archive_id": gone_hit.archive_id,
                "snapshot_id": gone_hit.snapshot_id, "granularity": "message",
                "message_id": gone_hit.message_id, "budget": {"max_latency_ms": 30000}
            }),
        )
    };
    let hits_for = |query: &str| {
        let reply = call("memory_search", json!({"queries": [query]}));
        assert_eq!(reply.status, 200, "{query}: {:?}", reply.body);
        let body = reply.body.unwrap();
        (
            body["result"]["structuredContent"]["hits"]
                .as_array()
                .unwrap()
                .clone(),
            body.to_string(),
        )
    };

    // Before the redaction both granted chats answer, with masked snippets.
    assert_eq!(hits_for("violet").0.len(), 2);
    let before = fetch_gone();
    assert_eq!(before.status, 200, "{:?}", before.body);
    assert!(before.body.unwrap().to_string().contains("forget"));

    let admin = ClientAuthority::new(&state, &security)
        .issue("Owner", &[ClientCapability::Admin])
        .unwrap();
    let admin_hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
    state
        .redact_source(&admin_hash, &gone_hit.source_id, "Owner redaction")
        .unwrap();
    // Index deliberately not rebuilt.
    let (hits, body) = hits_for("violet");
    assert_eq!(hits.len(), 1, "{body}");
    assert_eq!(hits[0]["source_id"], kept.as_str());
    assert!(
        !body.contains("Forgotten") && !body.contains("forget"),
        "{body}"
    );
    let (hits, body) = hits_for("forget");
    assert!(hits.is_empty(), "{body}");
    // The fetch fails closed with no text. It is refused as revoked access
    // (403), not as an unknown id (400): this client held the grant, so it
    // already knew the chat exists, and the shared client-read rule
    // (MP-7MCP-02) refuses a direct reference to a granted-then-redacted
    // source before any archive byte is read. Ungranted ids still look
    // unknown (see `cloud_tier_raw_reads_are_grant_scoped_masked_and_revocable`).
    let after = fetch_gone();
    assert_eq!(after.status, 403, "{:?}", after.body);
    let body = after.body.unwrap().to_string();
    assert!(
        !body.contains("forget") && !body.contains("segments"),
        "{body}"
    );
}

/// Amendment A, invariant 1: a local key that reads every chat changes nothing
/// for the cloud tier, which stays default deny per chat.
#[test]
fn a_local_read_all_key_leaves_the_cloud_tier_default_deny_per_chat() {
    let h = Harness::new();
    let other = "99999999-8888-4777-8666-555555555555";
    h.archive
        .save(Capture {
            schema_version: 1,
            provider: "chatgpt".into(),
            conversation_id: other.into(),
            source_url: format!("https://chatgpt.com/c/{other}"),
            title: "Local only".into(),
            conversation_created_at: None,
            conversation_updated_at: None,
            captured_at: "2026-12-05T10:00:00Z".into(),
            capture_method: "manual-dom".into(),
            completeness: "partial".into(),
            warnings: vec![],
            messages: vec![Message {
                id: format!("msg-{other}-0"),
                role: "user".into(),
                text: HIDDEN_MSG.into(),
                format: "plain".into(),
                authored_at: None,
                model: None,
                attachments: vec![],
            }],
        })
        .unwrap();
    h.index.sync(&h.archive, &h.state).unwrap();
    let local = h
        .owner()
        .issue("Local app", &[ClientCapability::Read])
        .unwrap();
    let found = h.call(
        Tier::Local,
        local.credential(),
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["private vault layout"]}}),
    );
    let hit = found.body.unwrap()["result"]["structuredContent"]["hits"][0].clone();
    let hidden = conversation_source_id("chatgpt", other).unwrap();
    assert_eq!(hit["source_id"], json!(hidden));

    let cloud = h.cloud_client(false);
    for modern in [true, false] {
        let search = h.cloud(
            &cloud.access,
            modern,
            "tools/call",
            json!({"name":"memory_search","arguments":{"queries":["private vault layout"]}}),
        );
        assert_eq!(search.status, 200, "{:?}", search.body);
        assert!(!search.body.unwrap().to_string().contains(&hidden));
        let fetch = |source: &str| {
            h.cloud(
                &cloud.access,
                modern,
                "tools/call",
                json!({"name":"memory_fetch","arguments":{
                    "source_id": source, "archive_id": hit["archive_id"],
                    "snapshot_id": hit["snapshot_id"], "granularity": "message",
                    "message_id": hit["message_id"]
                }}),
            )
        };
        let denied = fetch(&hidden);
        let unknown = fetch(&format!("src:v1:{}", "0".repeat(64)));
        assert_eq!(denied.status, 400, "{:?}", denied.body);
        assert_eq!((denied.status, denied.body), (unknown.status, unknown.body));
    }
}

// MP-R1-WP09.9 (MP-ADR-018 Amendment 2): a web app reads every chat after the
// owner's confirmation, except the one private list shared by all web apps.

/// The structured content of one successful cloud tool call.
fn content(h: &Harness, cloud: &CloudClient, name: &str, arguments: Value) -> Value {
    let reply = h.cloud(
        &cloud.access,
        true,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    );
    assert_eq!(reply.status, 200, "{name}: {:?}", reply.body);
    reply.body.unwrap()["result"]["structuredContent"].clone()
}

/// Status and body of one cloud tool call, for "exactly like unknown" checks.
fn raw_call(h: &Harness, cloud: &CloudClient, name: &str, arguments: Value) -> (u16, Value) {
    let reply = h.cloud(
        &cloud.access,
        true,
        "tools/call",
        json!({"name": name, "arguments": arguments}),
    );
    (reply.status, reply.body.unwrap_or(Value::Null))
}

fn hit_sources(found: &Value) -> BTreeSet<String> {
    found["hits"]
        .as_array()
        .unwrap()
        .iter()
        .map(|hit| hit["source_id"].as_str().unwrap().to_owned())
        .collect()
}

impl Harness {
    fn new_web_app(&self) -> CloudClient {
        cloud_client_for(&self.oauth, &self.state, &self.security, &[])
    }

    fn confirm(&self, cloud: &CloudClient, private: &[&String]) {
        let private: Vec<String> = private.iter().map(|s| (*s).clone()).collect();
        self.owner()
            .confirm_web_sharing(&cloud.registered.record.id, &private, &[])
            .unwrap();
    }

    fn save_chat(&self, conversation: &str, text: &str) -> String {
        self.archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: conversation.into(),
                source_url: format!("https://chatgpt.com/c/{conversation}"),
                title: "Saved later".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-05T10:10:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: format!("msg-{conversation}-0"),
                    role: "user".into(),
                    text: text.into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        self.index.sync(&self.archive, &self.state).unwrap();
        conversation_source_id("chatgpt", conversation).unwrap()
    }

    /// A second generation: one note that cites both chats, and a link between
    /// two notes of the first chat whose evidence is in the second.
    fn publish_mixed(&self, hidden: &str) {
        let _lease = self.security.require_unlocked().unwrap();
        let core = self.core();
        let plan = build_curation_plan(
            &core,
            &self.state,
            &CurationPlanRequest {
                topic: "alpha".into(),
                source_ids: None,
                include_covered: true,
                profile: Some(CurationProfile::Detailed),
                max_msgs_per_shard: 1,
                max_chars_per_shard: 32_000,
                max_shards: 64,
                proposal: None,
            },
            &mut || Ok(()),
            &mut |_: &str| Ok(true),
            None,
        )
        .unwrap();
        let mixed = serde_json::to_string(&CnfRecord::Upsert {
            key: "alpha/entity/mixed".into(),
            kind: CuratedNodeKind::Entity,
            title: "Mixed note".into(),
            summary: "Cites two chats".into(),
            body: Some("Cites two chats".into()),
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![
                span(&self.source, MSG, "refresh rotation"),
                span(hidden, HIDDEN_MSG, "vault layout"),
            ],
            confidence: Some(0.9),
            base_rev: 0,
        })
        .unwrap();
        let link = serde_json::to_string(&CnfRecord::Link {
            from: "alpha/entity/staging".into(),
            rel: CuratedEdgeRel::RelatedTo,
            to: "alpha/entity/gateway".into(),
            evidence: vec![span(hidden, HIDDEN_MSG, "private vault")],
            confidence: Some(0.8),
        })
        .unwrap();
        let outcome = ingest_curation_submissions(
            &core,
            &self.state,
            &CurationIngestRequest {
                plan,
                generation_id: "gen:v1:wp099-mixed".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("synthetic-model".into()),
                base_generation_id: Some("gen:v1:wp09-cloud".into()),
                publish: true,
                caller_scope: None,
                submissions: vec![CurationSubmission {
                    shard_id: "reconcile".into(),
                    lines: vec![mixed, link],
                }],
            },
        )
        .unwrap();
        assert!(outcome.rejected_items.is_empty(), "{outcome:?}");
        assert!(outcome.published_receipt.is_some(), "{outcome:?}");
    }
}

#[test]
fn web_app_reads_nothing_before_confirmation_and_every_chat_after_it() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let cloud = h.new_web_app();
    let search = json!({"queries": ["conversation", "rate limiting"]});
    let topics = json!({});
    let node = json!({"topic":"alpha","key":"alpha/entity/vault-layout"});

    let found = content(&h, &cloud, "memory_search", search.clone());
    assert!(found["hits"].as_array().unwrap().is_empty(), "{found}");
    let listed = content(&h, &cloud, "curated_topics", topics.clone());
    assert!(listed["topics"].as_array().unwrap().is_empty(), "{listed}");
    assert_eq!(raw_call(&h, &cloud, "curated_node", node.clone()).0, 400);

    h.confirm(&cloud, &[]);
    let found = content(&h, &cloud, "memory_search", search);
    assert_eq!(
        hit_sources(&found),
        BTreeSet::from([h.source.clone(), hidden.clone()])
    );
    let listed = content(&h, &cloud, "curated_topics", topics);
    assert_eq!(listed["topics"][0]["active_nodes"], 3);
    let view = content(&h, &cloud, "curated_node", node);
    assert_eq!(view["nodes"][0]["source_ids"], json!([hidden]));
}

#[test]
fn a_private_chat_looks_exactly_like_an_unknown_one() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[&hidden]);
    let unknown = format!("src:v1:{}", "0".repeat(64));

    // Search: a word only the private chat holds answers like a word no chat
    // holds; a shared word neither counts nor pages the private chat.
    let only_private = raw_call(
        &h,
        &cloud,
        "memory_search",
        json!({"queries":["ungranted"]}),
    );
    let nowhere = raw_call(&h, &cloud, "memory_search", json!({"queries":["zyzzyva"]}));
    assert_eq!(only_private, nowhere);
    // A shared word answers as in an archive that never held the private
    // chat: the whole reply is the same. It carries no score numbers, which
    // would follow bm25 statistics of the whole index, private chats included.
    let never = Harness::new();
    let never_cloud = never.new_web_app();
    never.confirm(&never_cloud, &[]);
    let search = |harness: &Harness, app: &CloudClient, limit: u32| {
        let found = content(
            harness,
            app,
            "memory_search",
            json!({"queries":["conversation", "rate limiting"], "limit": limit}),
        );
        let hits = found["hits"].as_array().unwrap();
        assert!(!hits.is_empty(), "{found}");
        for hit in hits {
            assert_eq!(hit["source_id"], h.source.as_str(), "{hit}");
            assert!(hit.get("score").is_none(), "{hit}");
            assert!(hit.get("score_contributions").is_none(), "{hit}");
        }
        found
    };
    for limit in [1, 10] {
        assert_eq!(
            search(&h, &cloud, limit),
            search(&never, &never_cloud, limit),
            "limit {limit}"
        );
    }
    let shared = search(&h, &cloud, 1);
    // The owner's own apps on this computer keep the numbers.
    let curator = h.local_curator();
    let local = h.call(
        Tier::Local,
        curator.credential(),
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
    );
    let local = local.body.unwrap();
    let hit = &local["result"]["structuredContent"]["hits"][0];
    assert!(hit["score"].is_number(), "{local}");
    assert!(hit["score_contributions"].is_array(), "{local}");
    let filtered = |source: &str| {
        raw_call(
            &h,
            &cloud,
            "memory_search",
            json!({"queries":["vault layout"], "filters":{"source_ids":[source]}}),
        )
    };
    assert_eq!(filtered(&hidden), filtered(&unknown));

    // Fetch: same status and body as an unknown id.
    let hit = shared["hits"][0].clone();
    let fetch = |source: &str| {
        raw_call(
            &h,
            &cloud,
            "memory_fetch",
            json!({"source_id": source, "archive_id": hit["archive_id"],
                "snapshot_id": hit["snapshot_id"], "granularity": "message",
                "message_id": hit["message_id"]}),
        )
    };
    assert_eq!(fetch(&hidden).0, 400);
    assert_eq!(fetch(&hidden), fetch(&unknown));

    // Curated: the private note is gone from counts, lists and reads.
    let listed = content(&h, &cloud, "curated_topics", json!({}));
    assert_eq!(listed["topics"][0]["active_nodes"], 2);
    let index = content(&h, &cloud, "topic_index", json!({"topic":"alpha"}));
    assert_eq!(index["coverage"]["total_sources"], 1, "{index}");
    assert_eq!(index["total_nodes"], 2, "{index}");
    assert!(!index.to_string().contains(&hidden));
    let node = |key: &str| {
        raw_call(
            &h,
            &cloud,
            "curated_node",
            json!({"topic":"alpha","key":key}),
        )
    };
    assert_eq!(
        node("alpha/entity/vault-layout"),
        node("alpha/entity/nothing-here")
    );
}

#[test]
fn notes_and_links_citing_any_private_chat_stay_hidden() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    h.publish_mixed(&hidden);
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[]);
    let key = |key: &str| json!({"topic":"alpha","key":key});
    content(&h, &cloud, "curated_node", key("alpha/entity/mixed"));
    let edges = content(&h, &cloud, "curated_edges", json!({"topic":"alpha"}));
    assert_eq!(edges["total_edges"], 2, "{edges}");

    h.owner()
        .set_private_sources(std::slice::from_ref(&hidden), &[])
        .unwrap();
    assert_eq!(
        raw_call(&h, &cloud, "curated_node", key("alpha/entity/mixed")),
        raw_call(&h, &cloud, "curated_node", key("alpha/entity/nothing-here"))
    );
    let edges = content(&h, &cloud, "curated_edges", json!({"topic":"alpha"}));
    assert_eq!(edges["total_edges"], 1, "{edges}");
    assert_eq!(edges["edges"][0]["rel"], "depends_on");
    let index = content(&h, &cloud, "topic_index", json!({"topic":"alpha"}));
    assert!(!index.to_string().contains(&hidden));
    assert!(!index.to_string().contains("Mixed note"));
    let node = content(&h, &cloud, "curated_node", key("alpha/entity/staging"));
    assert!(!node.to_string().contains("related_to"), "{node}");
}

#[test]
fn marking_a_chat_private_between_two_pages_fails_the_next_page() {
    let h = Harness::new();
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[]);
    let hit = content(
        &h,
        &cloud,
        "memory_search",
        json!({"queries":["rate limiting"]}),
    )["hits"][0]
        .clone();
    let page = |cursor: &Value| {
        let mut arguments = json!({
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": "message",
            "message_id": hit["message_id"],
            "budget": {"max_bytes": 16, "max_latency_ms": 30000}
        });
        if !cursor.is_null() {
            arguments["cursor"] = cursor.clone();
        }
        raw_call(&h, &cloud, "memory_fetch", arguments)
    };
    let first = page(&Value::Null);
    assert_eq!(first.0, 200, "{:?}", first.1);
    let cursor = first.1["result"]["structuredContent"]["next_cursor"].clone();
    assert!(!cursor.is_null());
    assert_eq!(page(&cursor).0, 200);
    h.owner()
        .set_private_sources(std::slice::from_ref(&h.source), &[])
        .unwrap();
    let after = page(&cursor);
    assert_eq!(after.0, 400, "{:?}", after.1);
    assert!(!after.1.to_string().contains("segments"));
}

#[test]
fn a_later_chat_is_readable_and_a_second_web_app_never_sees_a_private_one() {
    let h = Harness::new();
    let first = h.new_web_app();
    h.confirm(&first, &[&h.source]);
    let later = h.save_chat(
        "55555555-5555-4555-8555-555555555555",
        "Saved after the confirmation: harbour notes.",
    );
    let found = content(&h, &first, "memory_search", json!({"queries":["harbour"]}));
    assert_eq!(hit_sources(&found), BTreeSet::from([later.clone()]));

    let second = h.new_web_app();
    h.confirm(&second, &[]);
    let queries = json!({"queries":["harbour", "rate limiting"]});
    for app in [&first, &second] {
        let found = content(&h, app, "memory_search", queries.clone());
        assert_eq!(hit_sources(&found), BTreeSet::from([later.clone()]));
    }
}

#[test]
fn a_web_app_that_has_not_confirmed_keeps_its_per_chat_list_less_private_chats() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let existing = h.cloud_client(false);
    let confirmed = h.new_web_app();
    h.confirm(&confirmed, &[]);
    let queries = json!({"queries":["conversation", "rate limiting"]});
    // Another app's confirmation opens nothing for this one.
    let found = content(&h, &existing, "memory_search", queries.clone());
    assert_eq!(hit_sources(&found), BTreeSet::from([h.source.clone()]));
    h.owner()
        .set_private_sources(std::slice::from_ref(&h.source), &[])
        .unwrap();
    let found = content(&h, &existing, "memory_search", queries.clone());
    assert!(found["hits"].as_array().unwrap().is_empty(), "{found}");
    let found = content(&h, &confirmed, "memory_search", queries);
    assert_eq!(hit_sources(&found), BTreeSet::from([hidden]));
}

#[test]
fn lock_and_revoke_still_act_on_the_next_call_for_a_confirmed_web_app() {
    let h = Harness::new();
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[]);
    let queries = json!({"queries":["rate limiting"]});
    let other = h.new_web_app();
    h.confirm(&other, &[]);
    h.owner().revoke(&cloud.registered.record.id).unwrap();
    let (status, body) = raw_call(&h, &cloud, "memory_search", queries.clone());
    assert!(status == 401 || status == 403, "{status} {body}");
    assert!(!body.to_string().contains(&h.source));
    content(&h, &other, "memory_search", queries.clone());
    h.security.lock();
    let (status, body) = raw_call(&h, &other, "memory_search", queries);
    assert!(status == 401 || status == 403, "{status} {body}");
    assert!(!body.to_string().contains(&h.source));
}

#[test]
fn the_hosted_tunnel_given_the_same_rows_reads_only_its_granted_chats() {
    let h = Harness::new();
    let hidden = h.seed_curated();
    let tunnel = h.owner().issue_ephemeral_hosted_tunnel().unwrap();
    h.owner()
        .grant_read_sources(&tunnel.client.id, std::slice::from_ref(&h.source))
        .unwrap();
    // The sharing step belongs to web registrations only.
    assert!(h
        .owner()
        .confirm_web_sharing(&tunnel.client.id, &[], &[])
        .is_err());
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[&h.source]);
    let reply = h.call(
        Tier::Local,
        tunnel.credential(),
        true,
        "tools/call",
        json!({"name":"memory_search","arguments":{"queries":["conversation", "rate limiting"]}}),
    );
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    let found = reply.body.unwrap()["result"]["structuredContent"].clone();
    assert_eq!(hit_sources(&found), BTreeSet::from([h.source.clone()]));
    assert!(!found.to_string().contains(&hidden));
}

#[test]
fn a_confirmed_web_app_can_never_write_or_stage() {
    let h = Harness::new();
    let cloud = h.cloud_client(true);
    h.confirm(&cloud, &[]);
    let id = cloud.registered.record.id.clone();
    for name in write_names() {
        let (status, body) = raw_call(&h, &cloud, &name, json!({}));
        assert!(status >= 400, "{name}: {status} {body}");
    }
    // Its access token is nothing on the local tier, where writes live.
    for name in write_names() {
        let reply = h.call(
            Tier::Local,
            &cloud.access,
            true,
            "tools/call",
            json!({"name": name, "arguments": {}}),
        );
        assert!(reply.status >= 400, "{name}: {:?}", reply.body);
    }
    // The staging gate refuses the web scope itself, whoever calls it.
    let core = h.core();
    let plan = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: true,
            profile: Some(CurationProfile::Detailed),
            max_msgs_per_shard: 1,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        None,
    )
    .unwrap();
    let refused = stage_curation_run_submission(
        &core,
        &h.state,
        &RunSubmission {
            plan: &plan,
            shard_id: "reconcile",
            lines: &[],
            client_id: &id,
            policy_revision: h.state.client_policy_revision(&id).unwrap().unwrap(),
            scope: &ReadScope::AllExceptPrivate {
                private: BTreeSet::new(),
            },
            model_id: "synthetic-model",
        },
        &mut || Ok(()),
    );
    assert!(matches!(refused, Err(IntegrationError::AccessDenied)));
    for name in raw_read_names() {
        let (status, body) = raw_call(&h, &cloud, &name, json!({"topic":"alpha"}));
        assert!(status >= 400, "{name}: {status} {body}");
    }
    assert!(h.state.client_curation_topics(&id).unwrap() == vec![TOPIC.to_owned()]);
}

/// Forgotten chats stay unreadable under the default-open scope, and look
/// unknown: the app never had to be granted them.
#[cfg(feature = "vault-mcp")]
#[test]
fn a_forgotten_chat_is_unreadable_and_unknown_to_a_confirmed_web_app() {
    use mind_place_index::vault_archive::VaultCaptureStore;
    use mind_place_security::vault::CryptoVault;
    use sha2::Digest;

    const GONE: &str = "123e4567-e89b-12d3-a456-426614174021";
    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security
        .initialize(b"synthetic-cloud-vault-secret")
        .unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
    let capture: Capture = serde_json::from_value(json!({
        "schema_version": 1, "provider": "chatgpt", "conversation_id": GONE,
        "source_url": format!("https://chatgpt.com/c/{GONE}"), "title": "Forgotten plan",
        "captured_at": "2026-12-05T10:00:00Z", "capture_method": "manual-dom",
        "completeness": "partial", "warnings": [],
        "messages": [{"id": "m-1", "role": "user", "text": "violet harbour plan",
            "format": "plain", "attachments": []}]
    }))
    .unwrap();
    archive.save(capture).unwrap();
    let state = archive.open_state_store().unwrap();
    let index = archive.open_index_store().unwrap();
    index
        .sync_vault_with_check(&archive, &state, || Ok(()))
        .unwrap();
    let oauth = OAuthCore::new(
        GatewayHost::parse("machine.example-tailnet.ts.net").unwrap(),
        Arc::new(ManualClock::default()),
        Limits::default(),
    );
    let cloud = cloud_client_for(&oauth, &state, &security, &[]);
    ClientAuthority::new(&state, &security)
        .confirm_web_sharing(&cloud.registered.record.id, &[], &[])
        .unwrap();
    let core = IntegrationCore::new_vault(&archive, &index, &security);
    let auth = oauth.authenticator(&security);
    let call = |name: &str, arguments: Value| {
        let reply = mcp::dispatch(
            &core,
            &state,
            Tier::Cloud(&auth),
            &cloud.access,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name": name, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }}),
            mcp::MODERN,
            Some("tools/call"),
            Some(name),
        );
        (reply.status, reply.body.unwrap_or(Value::Null))
    };
    let found = call("memory_search", json!({"queries": ["violet"]}));
    let hit = found.1["result"]["structuredContent"]["hits"][0].clone();
    let source = hit["source_id"].as_str().unwrap().to_owned();
    let fetch = |source: &str| {
        call(
            "memory_fetch",
            json!({"source_id": source, "archive_id": hit["archive_id"],
                "snapshot_id": hit["snapshot_id"], "granularity": "message",
                "message_id": hit["message_id"], "budget": {"max_latency_ms": 30000}}),
        )
    };
    assert_eq!(fetch(&source).0, 200);
    let admin = ClientAuthority::new(&state, &security)
        .issue("Owner", &[ClientCapability::Admin])
        .unwrap();
    let admin_hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
    state
        .redact_source(&admin_hash, &source, "Owner redaction")
        .unwrap();
    // Index deliberately not rebuilt.
    let after = call("memory_search", json!({"queries": ["violet"]}));
    assert_eq!(after.0, 200, "{:?}", after.1);
    assert!(!after.1.to_string().contains(&source), "{:?}", after.1);
    let gone = fetch(&source);
    assert_eq!(gone.0, 400, "{:?}", gone.1);
    assert_eq!(gone, fetch(&format!("src:v1:{}", "0".repeat(64))));
}

/// Search timing with a growing private list (run by hand with `--ignored
/// --nocapture`; synthetic chats, no assertion on time).
#[test]
#[ignore = "timing, run by hand"]
fn private_list_search_timing() {
    let h = Harness::new();
    let ids: Vec<String> = (0..5_100)
        .map(|n| {
            let conversation = format!("{n:08}-0000-4000-8000-000000000000");
            h.archive
                .save(Capture {
                    schema_version: 1,
                    provider: "chatgpt".into(),
                    conversation_id: conversation.clone(),
                    source_url: format!("https://chatgpt.com/c/{conversation}"),
                    title: "Synthetic".into(),
                    conversation_created_at: None,
                    conversation_updated_at: None,
                    captured_at: "2026-12-05T10:10:00Z".into(),
                    capture_method: "manual-dom".into(),
                    completeness: "partial".into(),
                    warnings: vec![],
                    messages: vec![Message {
                        id: format!("msg-{n}"),
                        role: "user".into(),
                        text: format!("coffee grinder setting number {n}"),
                        format: "plain".into(),
                        authored_at: None,
                        model: None,
                        attachments: vec![],
                    }],
                })
                .unwrap();
            conversation_source_id("chatgpt", &conversation).unwrap()
        })
        .collect();
    h.index.sync(&h.archive, &h.state).unwrap();
    let cloud = h.new_web_app();
    h.confirm(&cloud, &[]);
    let mut marked = 0;
    for private in [0, 100, 5_000] {
        h.owner()
            .set_private_sources(&ids[marked..private], &[])
            .unwrap();
        marked = private;
        let mut times: Vec<_> = (0..7)
            .map(|_| {
                let start = std::time::Instant::now();
                let found = content(
                    &h,
                    &cloud,
                    "memory_search",
                    json!({"queries": ["coffee grinder"]}),
                );
                let taken = start.elapsed();
                assert!(!found["hits"].as_array().unwrap().is_empty(), "{found}");
                taken
            })
            .collect();
        times.sort();
        println!("private={private} median={:?} max={:?}", times[3], times[6]);
    }
}
