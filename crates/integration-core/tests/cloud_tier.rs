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
    build_curation_plan, extract_char_span, ingest_curation_submissions,
    mcp::{self, Tier},
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, RegisteredClient, TokenRequest,
    },
    register_issued_plan, secret_shield, sha256_span_digest, write_tool_catalog, ClientAuthority,
    CurationIngestRequest, CurationPlanRequest, CurationSubmission, IntegrationCore, IssuedClient,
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
                "message_id": hit["message_id"]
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

    // A query that hits inside the secret would put highlight marks in the
    // middle of it, so remote search returns no snippet at all.
    let mut hit = serde_json::Value::Null;
    for query in [tail, "proj", "192", "rate limiting"] {
        let content = call("memory_search", json!({"queries":[query]}));
        let hits = content["hits"].as_array().unwrap();
        assert!(!hits.is_empty(), "{query}");
        assert!(!content.to_string().contains(tail), "{content}");
        assert!(!content.to_string().contains(".168.1.20"), "{content}");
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
            "message_id": hit["message_id"], "budget": {"max_bytes": 8}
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
