//! MP-R1-WP09.6 Part E: an agent curates with MCP tools alone. Evidence is
//! given as a verbatim quote (`{src,msg,quote,occurrence?}`); Mind Place
//! computes the character span and digest, and rejects anything it cannot
//! pin to one place in the immutable message. Synthetic data only, through
//! `mcp::dispatch`; this is not evidence about a real client.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    mcp,
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, TokenRequest,
    },
    ClientAuthority, IntegrationCore, IssuedClient,
};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use serde_json::{json, Value};
use std::sync::Arc;
use zeroize::Zeroizing;

const CONV_1: &str = "11111111-1111-4111-8111-111111111111";
const CONV_2: &str = "22222222-2222-4222-8222-222222222222";
/// Character offsets differ from byte offsets here, and "Rust" occurs twice.
const MSG_1: &str = "Catatan café — we port the engine to Rust. Rust keeps the memory safe.";
const MSG_2: &str = "Key rotation happens every ninety days for the gateway.";
const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "synthetic-code-verifier-with-enough-length-0123456789";

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    oauth: OAuthCore,
    s1: String,
    s2: String,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp096-passphrase").unwrap();
        security.require_unlocked().unwrap();
        for (conv, title, text) in [
            (CONV_1, "Engine port", MSG_1),
            (CONV_2, "Gateway keys", MSG_2),
        ] {
            archive
                .save(Capture {
                    schema_version: 1,
                    provider: "chatgpt".into(),
                    conversation_id: conv.into(),
                    source_url: format!("https://chatgpt.com/c/{conv}"),
                    title: title.into(),
                    conversation_created_at: None,
                    conversation_updated_at: None,
                    captured_at: "2026-12-01T10:00:00Z".into(),
                    capture_method: "manual-dom".into(),
                    completeness: "partial".into(),
                    warnings: vec![],
                    messages: vec![Message {
                        id: format!("msg-{conv}-0"),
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
        index.sync(&archive, &state).unwrap();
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
            s1: conversation_source_id("chatgpt", CONV_1).unwrap(),
            s2: conversation_source_id("chatgpt", CONV_2).unwrap(),
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    fn local_agent(&self) -> IssuedClient {
        self.owner()
            .issue("Local CLI", &[ClientCapability::Read])
            .unwrap()
    }

    fn call(
        &self,
        tier: mcp::Tier<'_>,
        bearer: &str,
        tool: &str,
        arguments: Value,
    ) -> mcp::McpReply {
        let core = self.core();
        mcp::dispatch(
            &core,
            &self.state,
            tier,
            bearer,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name": tool, "arguments": arguments,
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }
            }}),
            mcp::MODERN,
            Some("tools/call"),
            Some(tool),
        )
    }

    fn local(&self, cred: &str, tool: &str, arguments: Value) -> Value {
        structured(&self.call(mcp::Tier::Local, cred, tool, arguments))
    }

    /// A registered cloud client granted `sources`, signed in through the real
    /// authorization-code flow.
    fn cloud_token(&self, sources: &[String]) -> Zeroizing<String> {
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
        self.owner()
            .grant_read_sources(&registered.record.id, sources)
            .unwrap();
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
        Zeroizing::new(tokens.access_token().to_owned())
    }
}

fn structured(reply: &mcp::McpReply) -> Value {
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    reply.body.as_ref().unwrap()["result"]["structuredContent"].clone()
}

fn shard_for<'a>(plan: &'a Value, source: &str) -> &'a Value {
    plan["shards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|shard| shard["slices"][0]["source_id"] == source)
        .unwrap()
}

fn upsert(key: &str, evidence: Value) -> String {
    json!({
        "op": "upsert", "key": key, "kind": "decision",
        "title": key, "summary": "Synthetic summary", "evidence": evidence
    })
    .to_string()
}

fn reasons(receipt: &Value) -> Vec<String> {
    receipt["rejected_items"]
        .as_array()
        .map(|items| {
            items
                .iter()
                .map(|item| item["reason"].as_str().unwrap().to_owned())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn an_agent_curates_with_verbatim_quotes_only_and_the_cloud_tier_reads_the_result() {
    let h = Harness::new();
    let agent = h.local_agent();
    let cred = agent.credential();

    // The write tools are offered to this local principal with both evidence forms.
    let catalog = mcp::write_catalog();
    let patch = catalog
        .iter()
        .find(|tool| tool["name"] == "node_patch")
        .unwrap();
    let item = &patch["inputSchema"]["properties"]["evidence"]["items"];
    assert_eq!(item["required"], json!(["src", "msg"]));
    assert!(item["properties"]["occurrence"].is_object());

    // 1. Find the chat.
    let found = h.local(cred, "memory_search", json!({"queries": ["engine"]}));
    let hit = found["hits"][0].clone();
    assert_eq!(hit["source_id"], json!(h.s1));

    // 2. Propose a topic; the reply says what to do next.
    let plan = h.local(
        cred,
        "topic_propose",
        json!({"slug": "engine", "name": "Engine", "source_ids": [h.s1, h.s2], "max_msgs_per_shard": 1}),
    );
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    assert!(plan["plan_sha256"].is_string() && plan["topic_slug"] == "engine");
    assert!(plan["next_step"]
        .as_str()
        .unwrap()
        .contains("curation_submit"));

    // 3. Read the shard's messages with memory_fetch, as the hint says.
    let shard = shard_for(&plan, &h.s1);
    let slice = &shard["slices"][0];
    let fetched = h.local(
        cred,
        "memory_fetch",
        json!({
            "source_id": slice["source_id"], "archive_id": slice["archive_id"],
            "snapshot_id": slice["snapshot_id"], "granularity": "revision",
            "cursor": {"message_index": slice["start_msg"], "byte_offset": 0}
        }),
    );
    let segment = &fetched["segments"][0];
    assert_eq!(segment["message_index"], 0);
    assert_eq!(segment["text"], MSG_1);

    // 4. Fail closed: nothing unpinnable is staged.
    let shard_id = shard["shard_id"].as_str().unwrap().to_owned();
    let bad = h.local(
        cred,
        "curation_submit",
        json!({"run_id": run_id, "shard_id": shard_id, "records": [
            upsert("engine/decision/paraphrase", json!([{"src": h.s1, "msg": 0, "quote": "we moved the engine to Rust"}])),
            upsert("engine/decision/ambiguous", json!([{"src": h.s1, "msg": 0, "quote": "Rust"}])),
            upsert("engine/decision/too-far", json!([{"src": h.s1, "msg": 0, "quote": "Rust", "occurrence": 3}])),
            upsert("engine/decision/blank", json!([{"src": h.s1, "msg": 0, "quote": "   "}])),
            upsert("engine/decision/other-shard", json!([{"src": h.s2, "msg": 0, "quote": "ninety days"}])),
            upsert("engine/decision/half", json!([{"src": h.s1, "msg": 0, "span": [0, 4], "quote": "Cata"}])),
        ]}),
    );
    assert_eq!(
        reasons(&bad),
        [
            "quote_not_found",
            "ambiguous_quote",
            "quote_occurrence_out_of_range",
            "empty_quote",
            "outside_shard_window",
            "invalid_cnf_format",
        ]
    );
    assert_eq!(bad["accepted_ops"], 0);

    // 5. A verbatim quote is accepted; `occurrence` picks a repeated one.
    let good = h.local(
        cred,
        "curation_submit",
        json!({"run_id": run_id, "shard_id": shard_id, "records": [
            upsert("engine/decision/port", json!([
                {"src": h.s1, "msg": 0, "quote": "we port the engine to Rust"},
                {"src": h.s1, "msg": 0, "quote": "Rust", "occurrence": 2}
            ])),
        ]}),
    );
    assert_eq!(good["accepted_ops"], 1, "{good}");
    let generation = good["generation_id"].as_str().unwrap().to_owned();

    // The staged evidence is the ordinary CNF v1 span over characters.
    h.state.publish_generation(&generation).unwrap();
    let node = h.local(
        cred,
        "curated_node",
        json!({"topic": "engine", "key": "engine/decision/port"}),
    );
    let text = node.to_string();
    let start = MSG_1[..MSG_1.find("we port").unwrap()].chars().count();
    assert!(
        text.contains(&format!("[{start},{}]", start + 26)),
        "{text}"
    );
    let second = MSG_1[..MSG_1.rfind("Rust").unwrap()].chars().count();
    assert!(
        text.contains(&format!("[{second},{}]", second + 4)),
        "{text}"
    );

    // 6. The cloud tier reads the curated note, only within its source grant.
    let args = json!({"topic": "engine", "key": "engine/decision/port"});
    let auth = h.oauth.authenticator(&h.security);
    let granted = h.cloud_token(std::slice::from_ref(&h.s1));
    let read = h.call(
        mcp::Tier::Cloud(&auth),
        &granted,
        "curated_node",
        args.clone(),
    );
    assert_eq!(read.status, 200, "{:?}", read.body);
    assert!(read
        .body
        .unwrap()
        .to_string()
        .contains("we port the engine to Rust"));
    let other = h.cloud_token(std::slice::from_ref(&h.s2));
    let denied = h.call(mcp::Tier::Cloud(&auth), &other, "curated_node", args);
    assert_ne!(denied.status, 200, "{:?}", denied.body);
    assert!(!denied
        .body
        .map(|b| b.to_string())
        .unwrap_or_default()
        .contains("we port"));
}

/// Forgetting needs the encrypted vault, so this runs with `vault-mcp`.
#[cfg(feature = "vault-mcp")]
#[test]
fn a_quote_from_a_forgotten_source_is_never_staged() {
    use mind_place_index::vault_archive::VaultCaptureStore;
    use mind_place_security::vault::CryptoVault;
    use sha2::Digest;

    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security.initialize(b"synthetic-wp096-vault").unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
    for (conv, text) in [(CONV_1, MSG_1), (CONV_2, MSG_2)] {
        archive
            .save(
                serde_json::from_value(json!({
                    "schema_version": 1, "provider": "chatgpt", "conversation_id": conv,
                    "source_url": format!("https://chatgpt.com/c/{conv}"), "title": "Synthetic",
                    "captured_at": "2026-12-05T10:00:00Z", "capture_method": "manual-dom",
                    "completeness": "partial", "warnings": [],
                    "messages": [{"id": "m-1", "role": "user", "text": text,
                        "format": "plain", "attachments": []}]
                }))
                .unwrap(),
            )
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
    let agent = authority
        .issue("Local CLI", &[ClientCapability::Read])
        .unwrap();
    let core = IntegrationCore::new_vault(&archive, &index, &security);
    let call = |tool: &str, arguments: Value| {
        mcp::dispatch(
            &core,
            &state,
            mcp::Tier::Local,
            agent.credential(),
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "name": tool, "arguments": arguments}}),
            mcp::CLAUDE_LEGACY,
            None,
            None,
        )
    };
    let plan = structured(&call(
        "topic_propose",
        json!({"slug": "engine", "name": "Engine", "source_ids": [s1, s2], "max_msgs_per_shard": 1}),
    ));
    let shard_id = shard_for(&plan, &s1)["shard_id"].clone();

    let admin = authority
        .issue("Owner", &[ClientCapability::Admin])
        .unwrap();
    let admin_hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
    state
        .redact_source(&admin_hash, &s1, "Synthetic forget")
        .unwrap();

    let reply = call(
        "curation_submit",
        json!({"run_id": plan["run_id"], "shard_id": shard_id, "records": [
            upsert("engine/decision/port", json!([{"src": s1, "msg": 0, "quote": "we port the engine to Rust"}])),
        ]}),
    );
    // The whole call may be refused, or the record rejected; never staged.
    if reply.status == 200 {
        let receipt = structured(&reply);
        assert_eq!(receipt["accepted_ops"], 0, "{receipt}");
        assert!(!reasons(&receipt).is_empty());
    }
    assert!(!reply
        .body
        .map(|body| body.to_string())
        .unwrap_or_default()
        .contains("we port"));
}
