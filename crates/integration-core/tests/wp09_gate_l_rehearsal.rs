//! MP-R1-WP09 Gate L rehearsal (synthetic data only). The owner's Gate L run
//! is reproduced end to end through the real `mcp::dispatch`, with the exact
//! chats A and B the owner runbook imports
//! (`test/fixtures/wp09-gate-l/conversations.json`, parsed by the real
//! ChatGPT export importer):
//!
//! 1. an eligible local client (no grant of any kind) finds the chats,
//!    proposes the new topic `wp09-test` with chats A and B (`topic_propose`)
//!    and stages two notes and a link from chat A, one note quoting the fake
//!    key and the private link, plus one note from chat B;
//! 2. the WP04 gate accepts every record, including the one that quotes the
//!    fake values verbatim;
//! 3. the owner publishes the package (the same `publish_generation` the
//!    review screen calls);
//! 4. a cloud client granted only chat A reads `curated_topics`,
//!    `topic_index`, `curated_node` and `curated_edges` with masking, sees
//!    nothing that comes from chat B, searches and fetches chat A masked and
//!    within the cloud bounds, is refused the local-only tools, loses
//!    everything on revoke and fails while locked.
use mind_place_archive::importers::chatgpt_export::ChatGptExportParser;
use mind_place_archive::importers::ReconciledItem;
use mind_place_archive::ArchiveStore;
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    extract_char_span,
    mcp::{self, Tier},
    oauth::{
        pkce_s256, AuthorizeRequest, ClientClass, ClientMode, ConsentOutcome, GatewayHost, Limits,
        ManualClock, OAuthCore, TokenRequest,
    },
    secret_shield, sha256_span_digest, ClientAuthority, IntegrationCore,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    ClientCapability, CnfRecord, CuratedEdgeRel, CuratedNodeKind, EvidenceSpan, StateStore,
};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use zeroize::Zeroizing;

const FIXTURE: &[u8] = include_bytes!("../../../test/fixtures/wp09-gate-l/conversations.json");
const CONV_A: &str = "0a9e0901-0000-4000-8000-00000000a001";
const CONV_B: &str = "0a9e0901-0000-4000-8000-00000000b001";
const FAKE_KEY: &str = "sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123";
const KEY_TAIL: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz0123";
const CLAUDE_CB: &str = "https://claude.ai/api/mcp/auth_callback";
const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
const PASSPHRASE: &[u8] = b"synthetic-wp09-gate-l";

const NOTE_LIMIT: &str = "wp09-test/fact/batas-rate-limit-gateway-staging";
const NOTE_PANEL: &str = "wp09-test/artifact/panel-gateway-staging";
const NOTE_COFFEE: &str = "wp09-test/fact/rasio-seduh-kopi-pagi";

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    oauth: OAuthCore,
    a: String,
    b: String,
    text: BTreeMap<(String, i64), String>,
}

impl Harness {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(PASSPHRASE).unwrap();
        let mut text = BTreeMap::new();
        let items = ChatGptExportParser::parse_conversations_json(FIXTURE).unwrap();
        assert_eq!(items.len(), 2);
        for item in items {
            let ReconciledItem::Conversation { mut capture, .. } = item else {
                panic!("the runbook chats must import as conversations");
            };
            // Same conversation and message text the import stores; saved
            // through the ordinary path because a historical import needs the
            // owner's import authorization (proved in src-tauri
            // `wp09_gate_l_synthetic_export_imports_into_the_vault_verbatim_and_searchable`).
            capture.capture_method = "manual-dom".into();
            capture.completeness = "partial".into();
            let src = conversation_source_id("chatgpt", &capture.conversation_id).unwrap();
            for (i, m) in capture.messages.iter().enumerate() {
                text.insert((src.clone(), i as i64), m.text.clone());
            }
            archive.save(capture).unwrap();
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
            a: conversation_source_id("chatgpt", CONV_A).unwrap(),
            b: conversation_source_id("chatgpt", CONV_B).unwrap(),
            text,
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    fn dispatch(
        &self,
        tier: Tier<'_>,
        bearer: &str,
        method: &str,
        mut params: Value,
    ) -> mcp::McpReply {
        params["_meta"] = json!({
            "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
            "io.modelcontextprotocol/clientCapabilities": {}
        });
        let name = params
            .get("name")
            .and_then(Value::as_str)
            .map(str::to_owned);
        mcp::dispatch(
            &self.core(),
            &self.state,
            tier,
            bearer,
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
            mcp::MODERN,
            Some(method),
            name.as_deref().filter(|_| method == "tools/call"),
        )
    }

    fn local(&self, bearer: &str, tool: &str, arguments: Value) -> mcp::McpReply {
        self.dispatch(
            Tier::Local,
            bearer,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        )
    }

    fn cloud(&self, bearer: &str, tool: &str, arguments: Value) -> mcp::McpReply {
        let auth = self.oauth.authenticator(&self.security);
        self.dispatch(
            Tier::Cloud(&auth),
            bearer,
            "tools/call",
            json!({"name": tool, "arguments": arguments}),
        )
    }

    fn cloud_tools(&self, bearer: &str) -> BTreeSet<String> {
        let auth = self.oauth.authenticator(&self.security);
        let reply = self.dispatch(Tier::Cloud(&auth), bearer, "tools/list", json!({}));
        names(&ok(&reply)["tools"])
    }

    /// Evidence citing `quote` verbatim in message `msg` of `src`, as the kit
    /// would resolve it.
    fn cite(&self, src: &str, msg: i64, quote: &str) -> EvidenceSpan {
        let text = &self.text[&(src.to_owned(), msg)];
        let at = text.find(quote).expect("quote in message");
        let start = text[..at].chars().count() as i64;
        let end = start + quote.chars().count() as i64;
        let excerpt = extract_char_span(text, start, end).unwrap();
        EvidenceSpan {
            src: src.to_owned(),
            msg,
            span: [start, end],
            sha: sha256_span_digest(excerpt),
            quote: Some(excerpt.to_owned()),
        }
    }

    /// Signs a cloud client in through the real authorization-code flow,
    /// granted `sources` (the Choose chats step).
    fn cloud_client(&self, sources: &[String]) -> (String, String) {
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
        (
            registered.record.id.clone(),
            tokens.access_token().to_owned(),
        )
    }
}

fn ok(reply: &mcp::McpReply) -> Value {
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    let body = reply.body.as_ref().unwrap();
    if body["result"]["structuredContent"].is_object() {
        body["result"]["structuredContent"].clone()
    } else {
        body["result"].clone()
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

fn shard_for(plan: &Value, source: &str) -> String {
    plan["shards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| {
            s["slices"]
                .as_array()
                .unwrap()
                .iter()
                .any(|sl| sl["source_id"] == source)
        })
        .map(|s| s["shard_id"].as_str().unwrap().to_owned())
        .expect("every proposed chat is in a shard")
}

fn upsert(
    key: &str,
    kind: CuratedNodeKind,
    title: &str,
    summary: &str,
    evidence: Vec<EvidenceSpan>,
) -> String {
    serde_json::to_string(&CnfRecord::Upsert {
        key: key.into(),
        kind,
        title: title.into(),
        summary: summary.into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence,
        confidence: Some(0.9),
        base_rev: 0,
    })
    .unwrap()
}

fn hits(content: &Value) -> Vec<Value> {
    content["hits"].as_array().unwrap().clone()
}

#[test]
fn wp09_gate_l_rehearsal_local_proposal_owner_publish_and_masked_cloud_read() {
    let h = Harness::new();

    // --- 1. Local curation: no grant, no owner toggle (Amendment A). ---------
    let local = h
        .owner()
        .issue("Claude Code", &[ClientCapability::Read])
        .unwrap();
    let cred = local.credential();
    let local_tools = names(&ok(&h.dispatch(Tier::Local, cred, "tools/list", json!({})))["tools"]);
    assert!(local_tools.contains("topic_propose"), "{local_tools:?}");
    for (query, src) in [("jeruk-biru-42", &h.a), ("apel-merah-77", &h.b)] {
        let found = ok(&h.local(cred, "memory_search", json!({"queries": [query]})));
        assert!(
            hits(&found).iter().any(|x| x["source_id"] == src.as_str()),
            "{query}"
        );
    }

    let plan = ok(&h.local(
        cred,
        "topic_propose",
        json!({"name": "WP09 test", "slug": "wp09-test", "source_ids": [h.a, h.b],
               "profile": "exact", "model": "synthetic-orchestrator"}),
    ));
    // The curation kit reads write results through the MP-SEC-11 envelope too.
    assert!(plan["_mp_boundary"].is_object(), "{plan}");
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    assert_eq!(plan["topic_slug"], "wp09-test");
    // Nothing is visible before the owner publishes.
    assert!(ok(&h.local(cred, "curated_topics", json!({})))["topics"]
        .as_array()
        .unwrap()
        .is_empty());

    let panel_quote = format!("Key palsu {FAKE_KEY} untuk panel http://192.168.1.20/admin");
    let records_a = vec![
        upsert(
            NOTE_LIMIT,
            CuratedNodeKind::Fact,
            "Batas rate limit gateway staging",
            "Gateway staging dibatasi 120 request per menit.",
            vec![h.cite(
                &h.a,
                0,
                "Batas rate limit gateway staging sekarang 120 request per menit",
            )],
        ),
        upsert(
            NOTE_PANEL,
            CuratedNodeKind::Artifact,
            "Panel gateway staging",
            &format!("Panel http://192.168.1.20/admin, key {FAKE_KEY}."),
            vec![h.cite(&h.a, 0, &panel_quote)],
        ),
        serde_json::to_string(&CnfRecord::Link {
            from: NOTE_PANEL.into(),
            rel: CuratedEdgeRel::About,
            to: NOTE_LIMIT.into(),
            evidence: vec![h.cite(&h.a, 0, "rate limiting gateway staging")],
            confidence: Some(0.8),
        })
        .unwrap(),
    ];
    let sub_a = ok(&h.local(
        cred,
        "curation_submit",
        json!({"run_id": run_id, "shard_id": shard_for(&plan, &h.a), "model": "synthetic-worker", "records": records_a}),
    ));
    // The gate accepts a note that quotes the fake key and the private link.
    assert_eq!(sub_a["rejected_items"], json!([]), "{sub_a}");
    assert_eq!(sub_a["pending_conflicts"], json!([]), "{sub_a}");
    assert_eq!(sub_a["accepted_ops"], 3, "{sub_a}");
    let sub_b = ok(&h.local(
        cred,
        "curation_submit",
        json!({"run_id": run_id, "shard_id": shard_for(&plan, &h.b), "records": [upsert(
            NOTE_COFFEE,
            CuratedNodeKind::Fact,
            "Rasio seduh kopi pagi",
            "Kopi pagi diseduh dengan rasio 1:15 (apel-merah-77).",
            vec![h.cite(&h.b, 0, "Kopi pagi diseduh dengan rasio 1:15")],
        )]}),
    ));
    assert_eq!(sub_b["rejected_items"], json!([]), "{sub_b}");
    let generation = sub_a["generation_id"].as_str().unwrap().to_owned();
    assert_eq!(sub_b["generation_id"], generation.as_str());

    // --- 2. Owner publishes the package in the app. --------------------------
    let receipt = h.state.publish_generation(&generation).unwrap();
    assert_eq!(receipt.ops_applied, 4);
    assert_eq!(receipt.ops_withheld, 0);

    // --- 3. Cloud client granted only chat A (Choose chats). -----------------
    let (cloud_id, access) = h.cloud_client(std::slice::from_ref(&h.a));
    let expected: BTreeSet<String> = [
        "curated_topics",
        "topic_index",
        "curated_node",
        "curated_edges",
        "memory_search",
        "memory_fetch",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    assert_eq!(h.cloud_tools(&access), expected);
    for tool in [
        "context_build",
        "curation_plan",
        "topic_propose",
        "curation_submit",
        "node_patch",
    ] {
        let refused = h.cloud(
            &access,
            tool,
            json!({"queries": ["jeruk-biru-42"], "topic": "wp09-test"}),
        );
        assert_eq!(refused.status, 403, "{tool}: {:?}", refused.body);
    }

    // Curated layer: topic, index, notes and edges, masked, nothing from B.
    let topics = ok(&h.cloud(&access, "curated_topics", json!({})));
    assert_eq!(topics["topics"].as_array().unwrap().len(), 1, "{topics}");
    assert_eq!(topics["topics"][0]["topic_slug"], "wp09-test");
    assert_eq!(topics["topics"][0]["active_nodes"], 2);
    assert_eq!(topics["topics"][0]["active_edges"], 1);
    let index = ok(&h.cloud(&access, "topic_index", json!({"topic": "wp09-test"})));
    let keys: BTreeSet<&str> = index["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["canonical_key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, BTreeSet::from([NOTE_LIMIT, NOTE_PANEL]));
    let panel = ok(&h.cloud(
        &access,
        "curated_node",
        json!({"topic": "wp09-test", "key": NOTE_PANEL}),
    ));
    let shown = panel.to_string();
    assert!(
        !shown.contains(KEY_TAIL) && !shown.contains("192.168.1.20"),
        "{shown}"
    );
    assert!(shown.contains(secret_shield::MASK_SECRET), "{shown}");
    assert!(shown.contains(secret_shield::MASK_PRIVATE_URL), "{shown}");
    assert!(
        panel["secret_shield"]["masked"].as_u64().unwrap() >= 4,
        "{panel}"
    );
    let limit = ok(&h.cloud(
        &access,
        "curated_node",
        json!({"topic": "wp09-test", "key": NOTE_LIMIT}),
    ));
    assert!(limit.to_string().contains("120 request per menit"));
    let coffee = h.cloud(
        &access,
        "curated_node",
        json!({"topic": "wp09-test", "key": NOTE_COFFEE}),
    );
    assert_eq!(coffee.status, 400, "{:?}", coffee.body);
    let coffee = coffee.body.unwrap().to_string();
    assert!(
        !coffee.contains("kopi") && !coffee.contains("apel-merah-77") && !coffee.contains(&h.b)
    );
    let edges = ok(&h.cloud(&access, "curated_edges", json!({"topic": "wp09-test"})));
    assert_eq!(edges["total_edges"], 1, "{edges}");
    assert_eq!(edges["edges"][0]["from_key"], NOTE_PANEL);

    // Raw layer: chat B is invisible; chat A is found with a masked snippet.
    for query in ["apel-merah-77", "kopi", "rasio"] {
        let none = ok(&h.cloud(&access, "memory_search", json!({"queries": [query]})));
        assert!(hits(&none).is_empty(), "{query}: {none}");
    }
    let found = ok(&h.cloud(
        &access,
        "memory_search",
        json!({"queries": ["jeruk-biru-42"]}),
    ));
    let hit = hits(&found)
        .into_iter()
        .find(|x| x["source_id"] == h.a.as_str())
        .expect("chat A is found");
    let snippet = hit["snippet"].as_str().unwrap();
    assert!(snippet.contains("jeruk-biru-42"), "{snippet}");
    assert!(snippet.contains(secret_shield::MASK_SECRET), "{snippet}");
    assert!(
        snippet.contains(secret_shield::MASK_PRIVATE_URL),
        "{snippet}"
    );
    for query in [KEY_TAIL, "admin", "sandipalsu9182", "router"] {
        let content = ok(&h.cloud(&access, "memory_search", json!({"queries": [query]})));
        let encoded = content.to_string();
        for leaked in [KEY_TAIL, "192.168", "sandipalsu", "/router", "/admin"] {
            assert!(
                !encoded.contains(leaked),
                "query {query} leaked {leaked}: {encoded}"
            );
        }
    }

    // Fetched message: masked whole, `.env` line and the link with a password.
    let fetch = |granularity: &str, budget: Option<Value>| {
        let mut arguments = json!({
            "source_id": hit["source_id"], "archive_id": hit["archive_id"],
            "snapshot_id": hit["snapshot_id"], "granularity": granularity
        });
        if granularity != "revision" {
            arguments["message_id"] = hit["message_id"].clone();
        }
        if let Some(budget) = budget {
            arguments["budget"] = budget;
        }
        h.cloud(&access, "memory_fetch", arguments)
    };
    let message = ok(&fetch("message", None));
    let joined: String = message["segments"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["text"].as_str().unwrap())
        .collect();
    assert!(joined.contains("DB_PASSWORD=[masked]"), "{joined}");
    assert!(
        joined.contains(&format!("Router: {}", secret_shield::MASK_PRIVATE_URL)),
        "{joined}"
    );
    assert!(
        joined.contains(&format!("panel {}", secret_shield::MASK_PRIVATE_URL)),
        "{joined}"
    );
    assert!(joined.contains(secret_shield::MASK_SECRET), "{joined}");
    for leaked in [KEY_TAIL, "192.168", "sandipalsu", "/router", "/admin"] {
        assert!(!joined.contains(leaked), "{leaked}: {joined}");
    }
    assert!(ok(&fetch("window", None))["segments"].as_array().is_some());
    assert_eq!(fetch("revision", None).status, 400);
    assert_eq!(
        fetch(
            "message",
            Some(
                json!({"max_bytes": 70000, "max_estimated_tokens": 65536, "max_latency_ms": 30000})
            )
        )
        .status,
        400
    );
    // Chat B by id behaves like an unknown chat.
    let b_fetch = h.cloud(
        &access,
        "memory_fetch",
        json!({"source_id": h.b, "archive_id": hit["archive_id"], "snapshot_id": hit["snapshot_id"],
               "granularity": "message", "message_id": hit["message_id"]}),
    );
    assert_eq!(b_fetch.status, 400, "{:?}", b_fetch.body);

    // --- 4. Revoke: the next call reads nothing. ------------------------------
    h.owner().revoke_all_read_sources(&cloud_id).unwrap();
    let after = ok(&h.cloud(
        &access,
        "memory_search",
        json!({"queries": ["jeruk-biru-42"]}),
    ));
    assert!(hits(&after).is_empty(), "{after}");
    let after_topics = ok(&h.cloud(&access, "curated_topics", json!({})));
    assert!(
        after_topics["topics"]
            .as_array()
            .unwrap()
            .iter()
            .all(|t| t["active_nodes"] == 0),
        "{after_topics}"
    );

    // --- 5. Lock: every call fails, local and cloud. --------------------------
    let (_, access2) = h.cloud_client(std::slice::from_ref(&h.a));
    assert!(!hits(&ok(&h.cloud(
        &access2,
        "memory_search",
        json!({"queries": ["jeruk-biru-42"]})
    )))
    .is_empty());
    h.security.lock();
    assert_ne!(
        h.cloud(
            &access2,
            "memory_search",
            json!({"queries": ["jeruk-biru-42"]})
        )
        .status,
        200
    );
    assert_ne!(h.local(cred, "curated_topics", json!({})).status, 200);
}
