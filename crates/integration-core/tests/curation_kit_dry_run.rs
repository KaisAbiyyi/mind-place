//! MP-R1-WP06: synthetic dry run of the curation agent kit against the REAL
//! WP04 gate and WP05 write tools, through `mcp::dispatch`.
//!
//! The kit side (`test/curation-kit.test.mjs`) turns the drafted records of
//! `test/fixtures/curation-kit/dry-run.json` into CNF v1 lines (character
//! spans, SHA-256, canonical keys) and pins them in `expected-cnf.json`. This
//! test feeds exactly those lines to Mind Place: they must be accepted, the
//! cross-shard duplicate must come back as a conflict (WP05 keeps the first),
//! the owner publishes, and a one-node refresh stages a patch while a stale
//! patch is held as a conflict. Synthetic data only; this is not evidence about
//! a real Claude Code or Antigravity run (that `L` gate is separate).
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{mcp, ClientAuthority, IntegrationCore, IssuedClient};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, NewTopic, NewTopicMembership, StateStore, TopicMemberKind,
    TopicMemberRole,
};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn fixture(name: &str) -> Value {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../test/fixtures/curation-kit")
        .join(name);
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path:?}: {e}"));
    serde_json::from_str(&text).unwrap()
}

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    sources: Vec<String>,
    topic_id: String,
}

impl Harness {
    fn new(fx: &Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp6-passphrase").unwrap();
        let _lease = security.require_unlocked().unwrap();
        let mut sources = Vec::new();
        for conv in fx["conversations"].as_array().unwrap() {
            let provider = conv["provider"].as_str().unwrap();
            let id = conv["conversation_id"].as_str().unwrap();
            let messages = conv["messages"]
                .as_array()
                .unwrap()
                .iter()
                .enumerate()
                .map(|(i, m)| Message {
                    id: format!("msg-{id}-{i}"),
                    role: m["role"].as_str().unwrap().into(),
                    text: m["text"].as_str().unwrap().into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                })
                .collect();
            archive
                .save(Capture {
                    schema_version: 1,
                    provider: provider.into(),
                    conversation_id: id.into(),
                    source_url: match provider {
                        "chatgpt" => format!("https://chatgpt.com/c/{id}"),
                        "claude" => format!("https://claude.ai/chat/{id}"),
                        other => panic!("fixture provider {other} not supported here"),
                    },
                    title: conv["title"].as_str().unwrap().into(),
                    conversation_created_at: None,
                    conversation_updated_at: None,
                    captured_at: "2026-12-01T10:00:00Z".into(),
                    capture_method: "manual-dom".into(),
                    completeness: "partial".into(),
                    warnings: vec![],
                    messages,
                })
                .unwrap();
            sources.push(conversation_source_id(provider, id).unwrap());
        }
        index.sync(&archive, &state).unwrap();
        let topic = &fx["topic"];
        let topic_id = topic["id"].as_str().unwrap().to_owned();
        state
            .create_topic(&NewTopic {
                id: &topic_id,
                slug: topic["slug"].as_str().unwrap(),
                name: topic["name"].as_str().unwrap(),
                parent_topic_id: None,
                is_project: true,
                work_status: None,
                description: None,
            })
            .unwrap();
        for (i, sid) in sources.iter().enumerate() {
            state
                .add_topic_membership(&NewTopicMembership {
                    id: &format!("tm:v1:kit-{i}"),
                    topic_id: &topic_id,
                    member_kind: TopicMemberKind::Source,
                    member_id: sid,
                    role: TopicMemberRole::Member,
                    asserted_by: AssertionSource::User,
                    epistemic_origin: "explicit",
                    evidence_source_ref: Some(sid),
                    evidence_locator: None,
                    confidence: None,
                })
                .unwrap();
        }
        Self {
            _dir: dir,
            archive,
            state,
            index,
            security,
            sources,
            topic_id,
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    /// The kit's credential: read grants on the topic's chats plus the owner's
    /// per-topic curation grant (issued through the API; there is no UI yet).
    fn curator(&self) -> IssuedClient {
        let owner = ClientAuthority::new(&self.state, &self.security);
        let issued = owner
            .issue("Claude Code curation", &[ClientCapability::Read])
            .unwrap();
        owner
            .grant_read_sources(&issued.client.id, &self.sources)
            .unwrap();
        assert!(owner
            .grant_curation_topic(&issued.client.id, &self.topic_id)
            .unwrap());
        issued
    }

    /// The helper speaks the modern (2026-07-28) era.
    fn call(&self, cred: &str, tool: &str, arguments: Value) -> Value {
        let core = self.core();
        let reply = mcp::dispatch(
            &core,
            &self.state,
            mcp::Tier::Local,
            cred,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                "_meta":{
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                },
                "name":tool,"arguments":arguments}}),
            mcp::MODERN,
            Some("tools/call"),
            Some(tool),
        );
        assert_eq!(reply.status, 200, "{tool}: {:?}", reply.body);
        let structured = reply.body.unwrap()["result"]["structuredContent"].clone();
        assert_eq!(
            structured["_mp_boundary"]["trust"], "untrusted_data",
            "{tool} result must carry the MP-SEC-11 envelope"
        );
        structured
    }
}

fn lines(value: &Value) -> Vec<String> {
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap().to_owned())
        .collect()
}

#[test]
fn fixture_source_ids_and_plan_layout_match_the_real_planner() {
    let fx = fixture("dry-run.json");
    let h = Harness::new(&fx);
    let declared: Vec<&str> = fx["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["source_id"].as_str().unwrap())
        .collect();
    assert_eq!(
        declared,
        h.sources.iter().map(String::as_str).collect::<Vec<_>>(),
        "fixture source_id values must be the canonical ids"
    );
    let cred = h.curator();
    let plan = h.call(
        cred.credential(),
        "curation_plan",
        fx["plan_request"].clone(),
    );
    let layout: Vec<Value> = plan["shards"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| {
            json!({
                "shard_id": s["shard_id"],
                "slices": s["slices"].as_array().unwrap().iter().map(|x| json!({
                    "source_id": x["source_id"], "start_msg": x["start_msg"], "end_msg": x["end_msg"]
                })).collect::<Vec<_>>()
            })
        })
        .collect();
    assert_eq!(
        Value::Array(layout),
        fx["expected_shards"],
        "fixture expected_shards must match the real plan"
    );
}

#[test]
fn kit_records_pass_the_real_gate_end_to_end_and_refresh_one_node() {
    let fx = fixture("dry-run.json");
    let golden = fixture("expected-cnf.json");
    let h = Harness::new(&fx);
    let cred = h.curator();
    let model = fx["model"].as_str().unwrap();

    // 1. Plan: registers the run for this credential (it holds the grant).
    let plan = h.call(
        cred.credential(),
        "curation_plan",
        fx["plan_request"].clone(),
    );
    let run_id = plan["run_id"].as_str().unwrap().to_owned();

    // 2. Workers: one submit per shard, with the kit's pinned lines.
    let mut generation = None;
    let mut duplicates = Vec::new();
    for shard in plan["shards"].as_array().unwrap() {
        let shard_id = shard["shard_id"].as_str().unwrap();
        let src = shard["slices"][0]["source_id"].as_str().unwrap();
        let conv = h.sources.iter().position(|s| s == src).unwrap();
        let records = lines(&golden["shards"][conv.to_string()]);
        let receipt = h.call(
            cred.credential(),
            "curation_submit",
            json!({"run_id": run_id, "shard_id": shard_id, "records": records, "model": model}),
        );
        assert_eq!(
            receipt["rejected_items"],
            json!([]),
            "the gate must accept every line the kit produced ({shard_id})"
        );
        for c in receipt["pending_conflicts"].as_array().unwrap() {
            assert_eq!(c["op"], "upsert", "{c}");
            assert_eq!(c["reason"], "stale_base_revision", "{c}");
            duplicates.push(c["resolved_key"].as_str().unwrap().to_owned());
        }
        generation = receipt["generation_id"].as_str().map(str::to_owned);
        assert!(generation.is_some());
    }
    // The same entity drafted by two shards: the first is staged, the second
    // is held as a conflict (the kit reports it as a duplicate).
    assert_eq!(duplicates, vec!["orbit/entity/orbit".to_owned()]);

    // 3. Reconcile: a cross-shard link.
    let receipt = h.call(
        cred.credential(),
        "curation_submit",
        json!({"run_id": run_id, "shard_id": "reconcile", "records": lines(&golden["reconcile"]), "model": model}),
    );
    assert_eq!(receipt["rejected_items"], json!([]), "{receipt}");
    assert_eq!(receipt["pending_conflicts"], json!([]), "{receipt}");
    assert_eq!(
        receipt["generation_id"].as_str(),
        generation.as_deref(),
        "one staged generation per run"
    );

    // Nothing is visible until the owner publishes.
    let before = h.call(cred.credential(), "topic_index", json!({"topic": "orbit"}));
    assert_eq!(before["total_nodes"], 0);
    h.state
        .publish_generation(generation.as_deref().unwrap())
        .unwrap();
    let after = h.call(cred.credential(), "topic_index", json!({"topic": "orbit"}));
    let keys: BTreeSet<String> = after["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["canonical_key"].as_str().unwrap().to_owned())
        .collect();
    let expected: BTreeSet<String> = lines(&golden["expected_keys"]).into_iter().collect();
    assert_eq!(keys, expected);
    for node in after["nodes"].as_array().unwrap() {
        assert_eq!(node["rev"], 1);
        assert_eq!(node["asserted_by"], "model");
    }

    // 4. Refresh one node: plan over its own chat, covered sources included.
    let key = fx["refresh"]["key"].as_str().unwrap();
    let node = after["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["canonical_key"] == key)
        .unwrap()
        .clone();
    let refresh_plan = h.call(
        cred.credential(),
        "curation_plan",
        json!({"topic": "orbit", "profile": "exact", "include_covered": true, "source_ids": node["source_ids"]}),
    );
    assert_eq!(refresh_plan["shard_count"], 1);
    let refresh_run = refresh_plan["run_id"].as_str().unwrap();
    let refresh_shard = refresh_plan["shards"][0]["shard_id"].as_str().unwrap();
    let refresh_lines = lines(&golden["refresh"]);
    let patched = h.call(
        cred.credential(),
        "curation_submit",
        json!({"run_id": refresh_run, "shard_id": refresh_shard, "records": [refresh_lines[0]], "model": model}),
    );
    assert_eq!(patched["rejected_items"], json!([]), "{patched}");
    assert_eq!(patched["pending_conflicts"], json!([]), "{patched}");
    assert_eq!(patched["accepted_ops"], 1);
    // A second patch that still names rev 1 is stale now: held, not applied.
    let stale = h.call(
        cred.credential(),
        "curation_submit",
        json!({"run_id": refresh_run, "shard_id": refresh_shard, "records": [refresh_lines[1]], "model": model}),
    );
    assert_eq!(stale["accepted_ops"], 0, "{stale}");
    assert_eq!(
        stale["pending_conflicts"][0]["reason"],
        "stale_base_revision"
    );
    assert_eq!(stale["pending_conflicts"][0]["op"], "patch");
    // Still unpublished: the live node is unchanged until the owner publishes.
    let live = h.call(cred.credential(), "topic_index", json!({"topic": "orbit"}));
    let live_node = live["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|n| n["canonical_key"] == key)
        .unwrap();
    assert_eq!(live_node["rev"], 1);
}
