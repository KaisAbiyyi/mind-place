//! MP-R1-WP05A Part D (Amendment A §9.2a P1–P8, P10): end-to-end `mcp::dispatch`
//! tests for agent-proposed draft packages (`topic_propose`, `curation_plan(proposal)`,
//! `curation_submit`), tier/principal boundaries, open-draft cap, slug conflict,
//! owner member removal/forget withhold, and existing/project topic targets.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    extract_char_span, mcp,
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, TokenRequest,
    },
    sha256_span_digest, ClientAuthority, IntegrationCore, IssuedClient,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CuratedNodeKind, EvidenceSpan, NewTopic,
    NewTopicMembership, StateError, StateStore, TopicMemberKind, TopicMemberRole,
    MAX_OPEN_DRAFTS_PER_CLIENT,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use zeroize::Zeroizing;

const CONV_1: &str = "11111111-1111-4111-8111-111111111111";
const CONV_2: &str = "22222222-2222-4222-8222-222222222222";
const CONV_3: &str = "33333333-3333-4333-8333-333333333333";
const EXISTING_TOPIC: &str = "topic:v1:existing";
const MSG_1: &str = "Harbour pilots coordinate morning tide logistics carefully.";
const MSG_2: &str = "Lighthouse optics require calibrated mirrors for fog signals.";
const MSG_3: &str = "Container berths schedule cranes across tidal windows.";

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    s1: String,
    s2: String,
    s3: String,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-part-d-secret").unwrap();
        let _lease = security.require_unlocked().unwrap();
        let mut sources = Vec::new();
        for (conv, text) in [(CONV_1, MSG_1), (CONV_2, MSG_2), (CONV_3, MSG_3)] {
            archive
                .save(Capture {
                    schema_version: 1,
                    provider: "chatgpt".into(),
                    conversation_id: conv.into(),
                    source_url: format!("https://chatgpt.com/c/{conv}"),
                    title: format!("Chat {conv}"),
                    conversation_created_at: None,
                    conversation_updated_at: None,
                    captured_at: "2026-12-01T10:00:00Z".into(),
                    capture_method: "manual-dom".into(),
                    completeness: "partial".into(),
                    warnings: vec![],
                    messages: vec![Message {
                        id: format!("m-{conv}"),
                        role: "user".into(),
                        text: text.into(),
                        format: "plain".into(),
                        authored_at: None,
                        model: None,
                        attachments: vec![],
                    }],
                })
                .unwrap();
            sources.push(conversation_source_id("chatgpt", conv).unwrap());
        }
        index.sync(&archive, &state).unwrap();
        state
            .create_topic(&NewTopic {
                id: EXISTING_TOPIC,
                slug: "existing",
                name: "Existing Topic",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        state
            .add_topic_membership(&NewTopicMembership {
                id: "tm:v1:init",
                topic_id: EXISTING_TOPIC,
                member_kind: TopicMemberKind::Source,
                member_id: &sources[0],
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(&sources[0]),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
        Self {
            _dir: dir,
            archive,
            state,
            index,
            security,
            s1: sources[0].clone(),
            s2: sources[1].clone(),
            s3: sources[2].clone(),
        }
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn local(&self, name: &str) -> IssuedClient {
        self.owner().issue(name, &[ClientCapability::Read]).unwrap()
    }

    fn text_for(&self, source: &str) -> &'static str {
        if source == self.s1 {
            MSG_1
        } else if source == self.s2 {
            MSG_2
        } else {
            MSG_3
        }
    }

    fn upsert_line(&self, key: &str, title: &str, source: &str) -> String {
        let text = self.text_for(source);
        let needle = &text[..12];
        let byte_start = text.find(needle).unwrap();
        let start = text[..byte_start].chars().count() as i64;
        let end = start + needle.chars().count() as i64;
        let extracted = extract_char_span(text, start, end).unwrap();
        serde_json::to_string(&CnfRecord::Upsert {
            key: key.into(),
            kind: CuratedNodeKind::Entity,
            title: title.into(),
            summary: format!("{title} summary"),
            body: None,
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![EvidenceSpan {
                src: source.to_owned(),
                msg: 0,
                span: [start, end],
                sha: sha256_span_digest(extracted),
                quote: Some(extracted.to_owned()),
            }],
            confidence: Some(0.9),
            base_rev: 0,
        })
        .unwrap()
    }

    fn call(&self, tier: mcp::Tier<'_>, cred: &str, tool: &str, arguments: Value) -> mcp::McpReply {
        let core = self.core();
        mcp::dispatch(
            &core,
            &self.state,
            tier,
            cred,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "_meta":{
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "name": tool,
                "arguments": arguments
            }}),
            mcp::MODERN,
            Some("tools/call"),
            Some(tool),
        )
    }

    fn list_tools(&self, tier: mcp::Tier<'_>, cred: &str) -> Vec<String> {
        let core = self.core();
        let reply = mcp::dispatch(
            &core,
            &self.state,
            tier,
            cred,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{
                "_meta":{
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }}),
            mcp::MODERN,
            Some("tools/list"),
            None,
        );
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        reply.body.unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }
}

fn structured(reply: &mcp::McpReply) -> Value {
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    reply.body.as_ref().unwrap()["result"]["structuredContent"].clone()
}

fn shard_for_source(plan: &Value, source_id: &str) -> String {
    plan["shards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| {
            s["slices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|slice| slice["source_id"] == source_id)
        })
        .map(|s| s["shard_id"].as_str().unwrap().to_owned())
        .expect("source slice must appear in a shard")
}

/// P1 + P4: local read client proposes a new topic + chats via `topic_propose`,
/// submits shards, replans with `curation_plan(proposal)`, and owner publish makes it live.
#[test]
fn p1_p4_topic_propose_submit_replan_and_owner_publish_end_to_end() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let cred = local.credential();

    let write_cat = mcp::write_catalog();
    let propose_meta = write_cat
        .iter()
        .find(|t| t["name"] == "topic_propose")
        .unwrap();
    assert_eq!(propose_meta["annotations"]["readOnlyHint"], false);
    assert_eq!(propose_meta["annotations"]["destructiveHint"], false);

    let proposed = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "slug": "harbour",
            "name": "Harbour Ops",
            "description": "Port coordination topic",
            "source_ids": [h.s1, h.s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let topic_id = proposed["topic_id"].as_str().unwrap().to_owned();
    let run_id = proposed["run_id"].as_str().unwrap().to_owned();
    assert_eq!(proposed["shards"].as_array().unwrap().len(), 2);

    // Before publish, MCP curated readers cannot see the staged topic or nodes.
    let before_topics = structured(&h.call(mcp::Tier::Local, cred, "curated_topics", json!({})));
    assert!(before_topics["topics"].as_array().unwrap().is_empty());
    let before_index = h.call(
        mcp::Tier::Local,
        cred,
        "topic_index",
        json!({"topic": "harbour"}),
    );
    assert_eq!(before_index.status, 400);

    // Submit ops into the proposed package's shards.
    let sub1 = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": run_id,
            "shard_id": shard_for_source(&proposed, &h.s1),
            "model": "worker-1",
            "records": [h.upsert_line("harbour/entity/pilots", "Harbour Pilots", &h.s1)]
        }),
    ));
    let gen_id = sub1["generation_id"].as_str().unwrap().to_owned();

    // Replan with `proposal` under the same staged package generation.
    let replanned = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_plan",
        json!({"topic": topic_id, "proposal": run_id, "max_msgs_per_shard": 1}),
    ));
    let replan_run_id = replanned["run_id"].as_str().unwrap().to_owned();
    assert_eq!(replanned["shards"].as_array().unwrap().len(), 2);

    let sub2 = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": replan_run_id,
            "shard_id": shard_for_source(&replanned, &h.s2),
            "records": [h.upsert_line("harbour/entity/lighthouse", "Lighthouse Optics", &h.s2)]
        }),
    ));
    assert_eq!(sub2["generation_id"], gen_id);
    assert_eq!(sub2["staged_ops_total"], 2);

    // Still hidden until owner publishes.
    assert!(h.state.get_topic(&topic_id).unwrap().is_none());

    let receipt = h.state.publish_generation(&gen_id).unwrap();
    assert_eq!(receipt.ops_applied, 2);
    assert_eq!(receipt.ops_withheld, 0);

    let after_topics = structured(&h.call(mcp::Tier::Local, cred, "curated_topics", json!({})));
    let list = after_topics["topics"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["topic_slug"], "harbour");
    assert_eq!(list[0]["active_nodes"], 2);
}

/// P2 + P3: hosted tunnel and cloud tier do not see `topic_propose` in tools/list,
/// are denied (403) before staging any state when calling `topic_propose`, and never
/// observe staged topics via read tools.
#[test]
fn p2_p3_hosted_tunnel_and_cloud_tier_cannot_propose_or_see_staged_packages() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let tunnel = h.owner().issue_ephemeral_hosted_tunnel().unwrap();

    let oauth = OAuthCore::new(
        GatewayHost::parse("machine.example-tailnet.ts.net").unwrap(),
        Arc::new(ManualClock::default()),
        Limits::default(),
    );
    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
    let registered = oauth
        .register_client(
            &h.state,
            &h.security,
            "Claude",
            ClientClass::Claude,
            ClientMode::Confidential,
        )
        .unwrap();
    h.owner()
        .grant_read_sources(&registered.record.id, std::slice::from_ref(&h.s1))
        .unwrap();
    let handle = oauth
        .authorize(
            &h.state,
            &h.security,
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
    oauth.approve(&h.state, &h.security, &handle.id).unwrap();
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
            &h.state,
            &h.security,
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
    let auth = oauth.authenticator(&h.security);

    // Local agent proposes a draft package.
    let proposed = structured(&h.call(
        mcp::Tier::Local,
        local.credential(),
        "topic_propose",
        json!({"slug": "staged-pkg", "name": "Staged Pkg", "source_ids": [h.s1]}),
    ));
    let staged_topic_id = proposed["topic_id"].as_str().unwrap().to_owned();

    // Tunnel & Cloud do not list `topic_propose`, and calls to it fail 403 without adding reviews.
    let tunnel_tools = h.list_tools(mcp::Tier::Local, tunnel.credential());
    assert!(!tunnel_tools.contains(&"topic_propose".to_owned()));
    let cloud_tools = h.list_tools(mcp::Tier::Cloud(&auth), tokens.access_token());
    assert!(!cloud_tools.contains(&"topic_propose".to_owned()));

    let reviews_before = h.state.staged_generation_reviews(16).unwrap().len();
    for (tier, cred) in [
        (mcp::Tier::Local, tunnel.credential()),
        (mcp::Tier::Cloud(&auth), tokens.access_token()),
    ] {
        let refused = h.call(
            tier,
            cred,
            "topic_propose",
            json!({"slug": "blocked-pkg", "name": "Blocked", "source_ids": [h.s1]}),
        );
        assert_eq!(refused.status, 403);
        let idx = h.call(tier, cred, "topic_index", json!({"topic": staged_topic_id}));
        assert_eq!(idx.status, 400);
        let topics = structured(&h.call(tier, cred, "curated_topics", json!({})));
        assert!(topics["topics"].as_array().unwrap().is_empty());
    }
    assert_eq!(
        h.state.staged_generation_reviews(16).unwrap().len(),
        reviews_before
    );
}

/// P5 + P6: owner member removal withholds removed-source ops; active slug conflict blocks publish.
#[test]
fn p5_p6_member_removal_withholds_and_slug_conflict_blocks_publish() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let cred = local.credential();

    let proposed = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "slug": "maritime",
            "name": "Maritime",
            "source_ids": [h.s1, h.s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let run_id = proposed["run_id"].as_str().unwrap().to_owned();
    let topic_id = proposed["topic_id"].as_str().unwrap().to_owned();
    let sub1 = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": run_id,
            "shard_id": shard_for_source(&proposed, &h.s1),
            "records": [h.upsert_line("maritime/entity/keep", "Keep Node", &h.s1)]
        }),
    ));
    structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": run_id,
            "shard_id": shard_for_source(&proposed, &h.s2),
            "records": [h.upsert_line("maritime/entity/drop", "Drop Node", &h.s2)]
        }),
    ));
    let gen_id = sub1["generation_id"].as_str().unwrap().to_owned();

    // P5: owner removes s2 before publish.
    let removed = h.state.remove_package_member(&gen_id, &h.s2).unwrap();
    assert_eq!(removed.withheld_ops, 1);

    // P6: another active topic grabs the "maritime" slug before publish.
    h.state
        .create_topic(&NewTopic {
            id: "topic:v1:slug-grab",
            slug: "maritime",
            name: "Grabbed Maritime",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    assert!(matches!(
        h.state.publish_generation(&gen_id),
        Err(StateError::TopicSlugConflict)
    ));

    // Also test P5 publish cleanly when slug is uncontested.
    let proposed2 = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "slug": "maritime-clean",
            "name": "Maritime Clean",
            "source_ids": [h.s1, h.s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let run2 = proposed2["run_id"].as_str().unwrap().to_owned();
    let sub2 = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": run2,
            "shard_id": shard_for_source(&proposed2, &h.s1),
            "records": [h.upsert_line("maritime-clean/entity/keep", "Keep Clean", &h.s1)]
        }),
    ));
    structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": run2,
            "shard_id": shard_for_source(&proposed2, &h.s2),
            "records": [h.upsert_line("maritime-clean/entity/drop", "Drop Clean", &h.s2)]
        }),
    ));
    let gen2 = sub2["generation_id"].as_str().unwrap().to_owned();
    h.state.remove_package_member(&gen2, &h.s2).unwrap();
    let receipt = h.state.publish_generation(&gen2).unwrap();
    assert_eq!(receipt.ops_withheld, 1);
    assert_eq!(receipt.ops_applied, 1);
    assert!(h
        .state
        .get_curated_node("maritime-clean/entity/keep")
        .unwrap()
        .is_some());
    assert!(h
        .state
        .get_curated_node("maritime-clean/entity/drop")
        .unwrap()
        .is_none());
    assert!(h.state.get_topic(&topic_id).unwrap().is_none());
}

/// P7 + P8 + P10: cap of 8 rejects 9th proposal with 413 until reject frees a slot;
/// unknown sources fail 400; existing topic & project targets deduce no duplicates.
#[test]
fn p7_p8_p10_cap_reject_unknown_source_and_existing_project_targets() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let cred = local.credential();

    // P8 unknown source returns 400.
    let unknown = h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"slug": "bad-src", "name": "Bad", "source_ids": ["source:v1:does-not-exist"]}),
    );
    assert_eq!(unknown.status, 400);

    // P10 existing topic + project target.
    let existing = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"topic_id": EXISTING_TOPIC, "source_ids": [h.s1, h.s2]}),
    ));
    let existing_run = existing["run_id"].as_str().unwrap().to_owned();
    let existing_gen = h
        .state
        .staged_run_snapshot(&local.client.id, &existing_run)
        .unwrap()
        .generation
        .unwrap()
        .id;

    h.state
        .create_project("proj:v1:port", "Port Project")
        .unwrap();
    let proj = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"topic_id": "proj:v1:port", "source_ids": [h.s3]}),
    ));
    let proj_run = proj["run_id"].as_str().unwrap().to_owned();
    let proj_gen = h
        .state
        .staged_run_snapshot(&local.client.id, &proj_run)
        .unwrap()
        .generation
        .unwrap()
        .id;

    // Fill the remaining 6 slots to hit MAX_OPEN_DRAFTS_PER_CLIENT = 8.
    let mut overflow_gens = vec![existing_gen.clone(), proj_gen.clone()];
    for i in 2..MAX_OPEN_DRAFTS_PER_CLIENT {
        let reply = structured(&h.call(
            mcp::Tier::Local,
            cred,
            "topic_propose",
            json!({
                "slug": format!("slot-{i}"),
                "name": format!("Slot {i}"),
                "source_ids": [h.s1]
            }),
        ));
        let r = reply["run_id"].as_str().unwrap();
        overflow_gens.push(
            h.state
                .staged_run_snapshot(&local.client.id, r)
                .unwrap()
                .generation
                .unwrap()
                .id,
        );
    }

    // P7: 9th draft package gets 413 without creating any staged generation.
    let cap_refused = h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"slug": "slot-9", "name": "Slot 9", "source_ids": [h.s1]}),
    );
    assert_eq!(cap_refused.status, 413);

    // P8 reject frees one slot and discards its staged topic.
    h.state.reject_generation(&overflow_gens[2]).unwrap();
    assert!(h.state.get_topic_by_slug("slot-2").unwrap().is_none());

    let after_reject = h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"slug": "slot-2", "name": "Slot Two Retry", "source_ids": [h.s1]}),
    );
    assert_eq!(after_reject.status, 200);

    // P10 publish existing & project packages without duplicate memberships.
    h.state.publish_generation(&existing_gen).unwrap();
    h.state.publish_generation(&proj_gen).unwrap();
    assert_eq!(
        h.state
            .list_topic_memberships(EXISTING_TOPIC, true, 50)
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        h.state
            .list_topic_memberships("proj:v1:port", false, 50)
            .unwrap()
            .len(),
        1
    );
}

/// P8 (vault-mcp): a redacted source in `topic_propose` answers 400 identically to an
/// unknown source, and redacting a source after staging withholds it at publish.
#[cfg(feature = "vault-mcp")]
#[test]
fn p8_vault_redacted_source_is_opaque_at_propose_and_withheld_at_publish() {
    use mind_place_index::vault_archive::VaultCaptureStore;
    use mind_place_security::vault::CryptoVault;
    use sha2::Digest;

    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security
        .initialize(b"synthetic-p8-vault-pkg-secret")
        .unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let vault_root = temp.path().join("vault");
    manifest.persist_new(&vault_root).unwrap();
    let archive = VaultCaptureStore::open(&vault_root, vault, &security, lease).unwrap();

    for (conv, text) in [(CONV_1, MSG_1), (CONV_2, MSG_2)] {
        archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: conv.into(),
                source_url: format!("https://chatgpt.com/c/{conv}"),
                title: format!("Chat {conv}"),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-12-01T10:00:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: format!("m-{conv}"),
                    role: "user".into(),
                    text: text.into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
    }
    let state = archive.open_state_store().unwrap();
    let index = archive.open_index_store().unwrap();
    index
        .sync_vault_with_check(&archive, &state, || Ok(()))
        .unwrap();
    let s1 = conversation_source_id("chatgpt", CONV_1).unwrap();
    let s2 = conversation_source_id("chatgpt", CONV_2).unwrap();

    let authority = ClientAuthority::new(&state, &security);
    let local = authority
        .issue("Local Writer", &[ClientCapability::Read])
        .unwrap();
    let admin = authority
        .issue("Owner Admin", &[ClientCapability::Admin])
        .unwrap();
    let admin_hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
    let core = IntegrationCore::new_vault(&archive, &index, &security);

    let call = |tool: &str, args: Value| {
        mcp::dispatch(
            &core,
            &state,
            mcp::Tier::Local,
            local.credential(),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "_meta":{
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "name": tool,
                "arguments": args
            }}),
            mcp::MODERN,
            Some("tools/call"),
            Some(tool),
        )
    };

    // Propose with both chats, submit one op per shard.
    let proposed = structured(&call(
        "topic_propose",
        json!({
            "slug": "vault-harbour",
            "name": "Vault Harbour",
            "source_ids": [s1, s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let run_id = proposed["run_id"].as_str().unwrap().to_owned();
    let mk_upsert = |key: &str, title: &str, src: &str, txt: &str| {
        let needle = &txt[..12];
        let end = needle.chars().count() as i64;
        serde_json::to_string(&CnfRecord::Upsert {
            key: key.into(),
            kind: CuratedNodeKind::Entity,
            title: title.into(),
            summary: format!("{title} summary"),
            body: None,
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![EvidenceSpan {
                src: src.to_owned(),
                msg: 0,
                span: [0, end],
                sha: sha256_span_digest(needle),
                quote: Some(needle.to_owned()),
            }],
            confidence: Some(0.9),
            base_rev: 0,
        })
        .unwrap()
    };
    let sub1 = structured(&call(
        "curation_submit",
        json!({
            "run_id": run_id,
            "shard_id": shard_for_source(&proposed, &s1),
            "records": [mk_upsert("vault-harbour/entity/one", "One", &s1, MSG_1)]
        }),
    ));
    structured(&call(
        "curation_submit",
        json!({
            "run_id": run_id,
            "shard_id": shard_for_source(&proposed, &s2),
            "records": [mk_upsert("vault-harbour/entity/two", "Two", &s2, MSG_2)]
        }),
    ));
    let gen_id = sub1["generation_id"].as_str().unwrap().to_owned();

    // Redact s2 before publish -> proposing s2 anew looks identical to an unknown source,
    // and publishing the already-staged package withholds s2 cleanly.
    state
        .redact_source(&admin_hash, &s2, "Owner redaction")
        .unwrap();
    let redacted_propose = call(
        "topic_propose",
        json!({"slug": "vault-secret", "name": "Vault Secret", "source_ids": [s2]}),
    );
    let unknown_propose = call(
        "topic_propose",
        json!({"slug": "vault-unknown", "name": "Vault Unknown", "source_ids": ["source:v1:missing"]}),
    );
    assert_eq!(redacted_propose.status, 400);
    assert_eq!(unknown_propose.status, 400);
    assert_eq!(
        redacted_propose.body.unwrap()["error"],
        unknown_propose.body.unwrap()["error"]
    );

    let receipt = state.publish_generation(&gen_id).unwrap();
    assert_eq!(receipt.ops_withheld, 1);
    assert_eq!(receipt.ops_applied, 1);
    assert!(state
        .get_curated_node("vault-harbour/entity/one")
        .unwrap()
        .is_some());
    assert!(state
        .get_curated_node("vault-harbour/entity/two")
        .unwrap()
        .is_none());
}

/// Review finding 1 (MCP layer):
/// `topic_propose` on an existing topic where every source is already active returns
/// 400 pointing to `curation_plan`, leaves zero invisible drafts in `staged_generation_reviews`,
/// and never fills the cap; duplicate open `topic_propose` on the same run returns 409
/// without overwriting the first draft.
#[test]
fn review_finding_1_noop_and_duplicate_topic_propose_never_hide_cap_slots() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let cred = local.credential();

    // h.s1 is already an active member of EXISTING_TOPIC. Repeating 9 times must always refuse
    // without touching state or consuming cap slots.
    for _ in 0..=MAX_OPEN_DRAFTS_PER_CLIENT {
        let noop = h.call(
            mcp::Tier::Local,
            cred,
            "topic_propose",
            json!({"topic_id": EXISTING_TOPIC, "source_ids": [h.s1]}),
        );
        assert_eq!(noop.status, 400, "{:?}", noop.body);
        let msg = noop.body.unwrap()["error"]["message"]
            .as_str()
            .unwrap()
            .to_owned();
        assert!(msg.contains("curation_plan"), "unexpected error: {msg}");
    }
    assert!(h.state.staged_generation_reviews(16).unwrap().is_empty());

    // A brand-new topic proposal still succeeds because the cap is untouched (0/8).
    let fresh = h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({"slug": "fresh-after-noop", "name": "Fresh After Noop", "source_ids": [h.s1]}),
    );
    assert_eq!(fresh.status, 200, "{:?}", fresh.body);

    // Proposing a new chat (h.s2) for EXISTING_TOPIC succeeds once, and repeating while open
    // returns 409 without overwriting the first staged run.
    let first = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "topic_id": EXISTING_TOPIC,
            "source_ids": [h.s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let first_run = first["run_id"].as_str().unwrap().to_owned();
    let duplicate = h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "topic_id": EXISTING_TOPIC,
            "source_ids": [h.s2],
            "max_msgs_per_shard": 1
        }),
    );
    assert_eq!(duplicate.status, 409, "{:?}", duplicate.body);

    // Original open run remains intact, submittable, and visible to the owner.
    let sub = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": first_run,
            "shard_id": shard_for_source(&first, &h.s2),
            "records": [h.upsert_line("existing/entity/s2", "S2 Entity", &h.s2)]
        }),
    ));
    assert_eq!(sub["accepted_ops"], 1);
    assert_eq!(h.state.staged_generation_reviews(16).unwrap().len(), 2);
}

/// Review finding 2 (MCP layer):
/// `curation_submit` and `node_patch` against a published or rejected draft-package run
/// must return 409 "Run closed" (matching ordinary runs), not 400 "Invalid params".
#[test]
fn review_finding_2_closed_package_runs_return_409_run_closed() {
    let h = Harness::new();
    let local = h.local("Local Agent");
    let cred = local.credential();

    let text = h.text_for(&h.s1);
    let needle = &text[..12];
    let patch_ev = json!([{
        "src": h.s1,
        "msg": 0,
        "span": [0, needle.chars().count()],
        "sha": sha256_span_digest(needle),
        "quote": needle
    }]);

    // Case A: published new-topic package run -> 409 Run closed.
    let pkg_pub = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "slug": "closed-pub",
            "name": "Closed Published",
            "source_ids": [h.s1],
            "max_msgs_per_shard": 1
        }),
    ));
    let pub_run = pkg_pub["run_id"].as_str().unwrap().to_owned();
    let pub_shard = shard_for_source(&pkg_pub, &h.s1);
    let pub_sub = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "curation_submit",
        json!({
            "run_id": pub_run,
            "shard_id": pub_shard,
            "records": [h.upsert_line("closed-pub/entity/one", "One", &h.s1)]
        }),
    ));
    let pub_gen = pub_sub["generation_id"].as_str().unwrap().to_owned();
    h.state.publish_generation(&pub_gen).unwrap();

    for (tool, args) in [
        (
            "curation_submit",
            json!({
                "run_id": pub_run,
                "shard_id": pub_shard,
                "records": [h.upsert_line("closed-pub/entity/two", "Two", &h.s1)]
            }),
        ),
        (
            "node_patch",
            json!({
                "run_id": pub_run,
                "shard_id": pub_shard,
                "key": "closed-pub/entity/one",
                "base_rev": 1,
                "summary": "Late edit",
                "evidence": patch_ev
            }),
        ),
    ] {
        let closed = h.call(mcp::Tier::Local, cred, tool, args);
        assert_eq!(closed.status, 409, "{tool} published: {:?}", closed.body);
        assert_eq!(closed.body.as_ref().unwrap()["error"]["code"], -32011);
        assert_eq!(
            closed.body.as_ref().unwrap()["error"]["message"],
            "Run closed"
        );
    }

    // Case B: rejected new-topic package run -> 409 Run closed.
    let pkg_rej = structured(&h.call(
        mcp::Tier::Local,
        cred,
        "topic_propose",
        json!({
            "slug": "closed-rej",
            "name": "Closed Rejected",
            "source_ids": [h.s2],
            "max_msgs_per_shard": 1
        }),
    ));
    let rej_run = pkg_rej["run_id"].as_str().unwrap().to_owned();
    let rej_shard = shard_for_source(&pkg_rej, &h.s2);
    let rej_gen = h
        .state
        .load_curation_run(&local.client.id, &rej_run)
        .unwrap()
        .unwrap()
        .generation_id;
    h.state.reject_generation(&rej_gen).unwrap();

    for (tool, args) in [
        (
            "curation_submit",
            json!({
                "run_id": rej_run,
                "shard_id": rej_shard,
                "records": [h.upsert_line("closed-rej/entity/one", "One", &h.s2)]
            }),
        ),
        (
            "node_patch",
            json!({
                "run_id": rej_run,
                "shard_id": rej_shard,
                "key": "closed-rej/entity/one",
                "base_rev": 1,
                "summary": "Late edit",
                "evidence": patch_ev
            }),
        ),
    ] {
        let closed = h.call(mcp::Tier::Local, cred, tool, args);
        assert_eq!(closed.status, 409, "{tool} rejected: {:?}", closed.body);
        assert_eq!(closed.body.as_ref().unwrap()["error"]["code"], -32011);
        assert_eq!(
            closed.body.as_ref().unwrap()["error"]["message"],
            "Run closed"
        );
    }
}
