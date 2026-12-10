//! MP-R1-WP05 / WP05A: local curated write over MCP (`curation_submit`,
//! `node_patch`) by an eligible local principal with no per-topic grant.
//! Synthetic data only. This proves the server contract through
//! `mcp::dispatch`; it is not evidence about a real Claude client (the real
//! client L-gate is separate and NOT_RUN here).
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    extract_char_span, mcp, register_issued_plan, sha256_span_digest, write_tool_catalog,
    ClientAuthority, IntegrationCore, IssuedClient, WriteToolName,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CuratedNodeKind, CurationProfile,
    CurationRunStage, CurationWriteFence, EvidenceSpan, GenerationStatus, NewTopic,
    NewTopicMembership, StateStore, TopicMemberKind, TopicMemberRole, MAX_OPEN_DRAFTS_PER_CLIENT,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const CONV_1: &str = "11111111-1111-4111-8111-111111111111";
const CONV_2: &str = "22222222-2222-4222-8222-222222222222";
const TOPIC: &str = "topic:v1:alpha";
const MSG_1: &str = "First message explores gateway rate limiting in detail.";
const MSG_2: &str = "Second conversation is about private key rotation schedules.";

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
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
        security.initialize(b"synthetic-wp5-passphrase").unwrap();
        let _lease = security.require_unlocked().unwrap();
        let mut sources = Vec::new();
        for (conv, text) in [(CONV_1, MSG_1), (CONV_2, MSG_2)] {
            archive
                .save(Capture {
                    schema_version: 1,
                    provider: "chatgpt".into(),
                    conversation_id: conv.into(),
                    source_url: format!("https://chatgpt.com/c/{conv}"),
                    title: format!("Conversation {conv}"),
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
            sources.push(conversation_source_id("chatgpt", conv).unwrap());
        }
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
        for (idx, sid) in sources.iter().enumerate() {
            state
                .add_topic_membership(&NewTopicMembership {
                    id: &format!("tm:v1:{idx}"),
                    topic_id: TOPIC,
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
            s1: sources[0].clone(),
            s2: sources[1].clone(),
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    /// An ordinary local app key with `read` and nothing else: no source
    /// grant and no curation row.
    fn client(&self, name: &str) -> IssuedClient {
        self.owner().issue(name, &[ClientCapability::Read]).unwrap()
    }

    /// The hosted tunnel's credential, granted both sources. It arrives on the
    /// same listener and is never eligible.
    fn tunnel(&self) -> IssuedClient {
        let issued = self.owner().issue_ephemeral_hosted_tunnel().unwrap();
        self.owner()
            .grant_read_sources(&issued.client.id, &[self.s1.clone(), self.s2.clone()])
            .unwrap();
        issued
    }

    fn text_for(&self, source: &str) -> &'static str {
        if source == self.s1 {
            MSG_1
        } else {
            MSG_2
        }
    }

    fn rpc(&self, cred: &str, modern: bool, tool: &str, arguments: Value) -> mcp::McpReply {
        let core = self.core();
        if modern {
            mcp::dispatch(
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
            )
        } else {
            // Claude Code negotiates an earlier handshake-era revision.
            mcp::dispatch(
                &core,
                &self.state,
                mcp::Tier::Local,
                cred,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{
                    "name":tool,"arguments":arguments}}),
                mcp::CLAUDE_LEGACY,
                None,
                None,
            )
        }
    }

    fn list_tools(&self, cred: &str, modern: bool) -> Vec<String> {
        let core = self.core();
        let reply = if modern {
            mcp::dispatch(
                &core,
                &self.state,
                mcp::Tier::Local,
                cred,
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{
                "_meta":{
                    "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                    "io.modelcontextprotocol/clientCapabilities": {}
                }}}),
                mcp::MODERN,
                Some("tools/list"),
                None,
            )
        } else {
            mcp::dispatch(
                &core,
                &self.state,
                mcp::Tier::Local,
                cred,
                json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
                mcp::CLAUDE_LEGACY,
                None,
                None,
            )
        };
        assert_eq!(reply.status, 200);
        reply.body.unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Asks for a plan with one message per shard and returns `(run_id, shards)`.
    fn plan(&self, cred: &str, modern: bool) -> (String, Vec<(String, String)>) {
        let reply = self.rpc(
            cred,
            modern,
            "curation_plan",
            json!({"topic":"alpha","max_msgs_per_shard":1,"include_covered":false}),
        );
        assert_eq!(reply.status, 200, "{:?}", reply.body);
        let plan = reply.body.unwrap()["result"]["structuredContent"].clone();
        let shards = plan["shards"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| {
                (
                    s["shard_id"].as_str().unwrap().to_owned(),
                    s["slices"][0]["source_id"].as_str().unwrap().to_owned(),
                )
            })
            .collect();
        (plan["run_id"].as_str().unwrap().to_owned(), shards)
    }

    fn upsert_line(&self, key: &str, title: &str, source: &str) -> String {
        let text = self.text_for(source);
        let needle = &text[..12];
        let evidence = span(source, text, needle);
        serde_json::to_string(&CnfRecord::Upsert {
            key: key.into(),
            kind: CuratedNodeKind::Entity,
            title: title.into(),
            summary: format!("{title} summary"),
            body: None,
            attrs: BTreeMap::new(),
            aliases: vec![],
            evidence: vec![evidence],
            confidence: Some(0.9),
            base_rev: 0,
        })
        .unwrap()
    }
}

fn span(src: &str, text: &str, needle: &str) -> EvidenceSpan {
    let byte_start = text.find(needle).unwrap();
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

fn receipt(reply: &mcp::McpReply) -> Value {
    assert_eq!(reply.status, 200, "{:?}", reply.body);
    reply.body.as_ref().unwrap()["result"]["structuredContent"].clone()
}

fn collect_forbidden_schema_keys(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (k, v) in map {
                if matches!(
                    k.as_str(),
                    "oneOf"
                        | "anyOf"
                        | "allOf"
                        | "exclusiveMinimum"
                        | "exclusiveMaximum"
                        | "format"
                ) {
                    found.push(k.clone());
                }
                if k == "type" && v.is_array() {
                    found.push("type-array".into());
                }
                collect_forbidden_schema_keys(v, found);
            }
        }
        Value::Array(items) => items
            .iter()
            .for_each(|i| collect_forbidden_schema_keys(i, found)),
        _ => {}
    }
}

#[test]
fn write_tool_schemas_are_flat_and_listing_is_gated_on_local_eligibility() {
    for tool in write_tool_catalog() {
        let mut forbidden = Vec::new();
        collect_forbidden_schema_keys(&tool.input_schema, &mut forbidden);
        assert!(
            forbidden.is_empty(),
            "{:?} must keep a flat schema, found {forbidden:?}",
            tool.name
        );
        assert_eq!(tool.input_schema["additionalProperties"], json!(false));
    }

    let h = Harness::new();
    let writer = h.client("Writer");
    let tunnel = h.tunnel();
    // The legacy admin/write bits neither add nor remove anything.
    let legacy = h
        .owner()
        .issue(
            "Legacy",
            &[
                ClientCapability::Read,
                ClientCapability::Write,
                ClientCapability::Admin,
            ],
        )
        .unwrap();

    for modern in [true, false] {
        for credential in [writer.credential(), legacy.credential()] {
            let tools = h.list_tools(credential, modern);
            assert_eq!(tools.len(), 11);
            assert!(tools.contains(&"topic_propose".to_owned()));
            assert!(tools.contains(&"curation_submit".to_owned()));
            assert!(tools.contains(&"node_patch".to_owned()));
        }
        let tools = h.list_tools(tunnel.credential(), modern);
        assert_eq!(tools.len(), 8, "read-only catalog must be unchanged");
        assert!(!tools.contains(&"topic_propose".to_owned()));
        assert!(!tools.contains(&"curation_submit".to_owned()));
    }
    assert_eq!(
        WriteToolName::parse("topic_propose"),
        Some(WriteToolName::TopicPropose)
    );
    assert_eq!(
        WriteToolName::parse("curation_submit"),
        Some(WriteToolName::CurationSubmit)
    );
    assert_eq!(WriteToolName::parse("memory_search"), None);
}

#[test]
fn two_clients_submit_shards_end_to_end_and_nothing_is_published() {
    let h = Harness::new();
    // One client on the modern protocol, one on the handshake-era revision
    // Claude Code negotiates. Same grants, independent runs and generations.
    let a = h.client("Worker A");
    let b = h.client("Worker B");

    let (run_a, shards_a) = h.plan(a.credential(), true);
    let (run_b, shards_b) = h.plan(b.credential(), false);
    assert_eq!(shards_a.len(), 2);
    assert_eq!(shards_b.len(), 2);

    // Client A stages shard 0, then (a second call) shard 1.
    let (shard_a0, src_a0) = &shards_a[0];
    let first = receipt(&h.rpc(
        a.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": run_a,
            "shard_id": shard_a0,
            "model": "worker-a",
            "records": [h.upsert_line("alpha/entity/node-a0", "Node A0", src_a0)]
        }),
    ));
    assert_eq!(first["accepted_ops"], 1);
    assert_eq!(first["staged_ops_total"], 1);
    assert_eq!(first["status"], "staged");
    assert!(first["published_receipt"].is_null());
    let generation = first["generation_id"].as_str().unwrap().to_owned();
    assert_eq!(first["_mp_boundary"]["content_origin"], "memory_claim");

    let (shard_a1, src_a1) = &shards_a[1];
    let second = receipt(&h.rpc(
        a.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": run_a,
            "shard_id": shard_a1,
            "records": [h.upsert_line("alpha/entity/node-a1", "Node A1", src_a1)]
        }),
    ));
    assert_eq!(second["accepted_ops"], 1);
    assert_eq!(second["staged_ops_total"], 2);
    // One staged generation per run: the second call appended to it.
    assert_eq!(second["generation_id"], generation);

    // Client B (legacy protocol) stages into its own, distinct generation.
    let (shard_b0, src_b0) = &shards_b[0];
    let b_receipt = receipt(&h.rpc(
        b.credential(),
        false,
        "curation_submit",
        json!({
            "run_id": run_b,
            "shard_id": shard_b0,
            "records": [h.upsert_line("alpha/entity/node-b0", "Node B0", src_b0)]
        }),
    ));
    assert_eq!(b_receipt["accepted_ops"], 1);
    assert_ne!(b_receipt["generation_id"], json!(generation));

    // Nothing is visible as published: the curated store is untouched and the
    // generations are only staged.
    for id in [
        generation.as_str(),
        b_receipt["generation_id"].as_str().unwrap(),
    ] {
        let record = h.state.get_generation(id).unwrap().unwrap();
        assert_eq!(record.status, GenerationStatus::Staged);
    }
    assert!(h
        .state
        .get_curated_node("alpha/entity/node-a0")
        .unwrap()
        .is_none());
    let index = receipt(&h.rpc(
        a.credential(),
        true,
        "topic_index",
        json!({"topic":"alpha"}),
    ));
    assert_eq!(index["nodes"].as_array().unwrap().len(), 0);

    // Only the owner publishes; a published run is closed to further writes.
    h.state.publish_generation(&generation).unwrap();
    assert!(h
        .state
        .get_curated_node("alpha/entity/node-a0")
        .unwrap()
        .is_some());
    // The curated reads show it to a local key that holds no grant at all.
    let published = receipt(&h.rpc(
        b.credential(),
        true,
        "topic_index",
        json!({"topic":"alpha"}),
    ));
    assert_eq!(published["nodes"].as_array().unwrap().len(), 2);
    let closed = h.rpc(
        a.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": run_a,
            "shard_id": shard_a0,
            "records": [h.upsert_line("alpha/entity/node-late", "Late", src_a0)]
        }),
    );
    assert_eq!(closed.status, 409);

    // Re-planning after the owner's publish starts a fresh staged generation
    // (run ids are content-derived, so the same plan comes back).
    let replanned = receipt(&h.rpc(
        a.credential(),
        true,
        "curation_plan",
        json!({"topic":"alpha","max_msgs_per_shard":1,"include_covered":true}),
    ));
    assert_eq!(replanned["run_id"], json!(run_a));
    let again = receipt(&h.rpc(
        a.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": run_a,
            "shard_id": shard_a0,
            "records": [h.upsert_line("alpha/entity/node-next", "Node Next", src_a0)]
        }),
    ));
    assert_eq!(again["accepted_ops"], 1);
    assert_eq!(again["staged_ops_total"], 1);
    assert_ne!(again["generation_id"], json!(generation));
}

#[test]
fn out_of_scope_submits_are_denied() {
    let h = Harness::new();
    let writer = h.client("Writer");
    let other = h.client("Other writer");
    let reader = h.tunnel();
    let (run, shards) = h.plan(writer.credential(), true);
    let (shard, src) = shards[0].clone();
    let line = h.upsert_line("alpha/entity/scoped", "Scoped", &src);
    let args = |run_id: &str, shard_id: &str| json!({"run_id": run_id, "shard_id": shard_id, "records": [line.clone()]});

    // 1. A principal that is not eligible (the hosted tunnel), even with a
    //    valid run id and the read grants, cannot write (and never registered
    //    a run).
    let (reader_run, _) = h.plan(reader.credential(), true);
    assert!(h
        .state
        .load_curation_run(&reader.client.id, &reader_run)
        .unwrap()
        .is_none());
    let denied = h.rpc(
        reader.credential(),
        true,
        "curation_submit",
        args(&reader_run, &shard),
    );
    assert_eq!(denied.status, 403);
    // Using someone else's run id from the tunnel is the same denial.
    assert_eq!(
        h.rpc(
            reader.credential(),
            true,
            "curation_submit",
            args(&run, &shard)
        )
        .status,
        403
    );

    // 2. Another client's run id is indistinguishable from an unknown one.
    let foreign = h.rpc(
        other.credential(),
        true,
        "curation_submit",
        args(&run, &shard),
    );
    assert_eq!(foreign.status, 403);
    let unknown = h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        args("run:v1:does-not-exist", &shard),
    );
    assert_eq!(unknown.status, 403);
    assert_eq!(foreign.body, unknown.body);

    // 3. A shard that the plan does not list is invalid, not silently created.
    assert_eq!(
        h.rpc(
            writer.credential(),
            true,
            "curation_submit",
            args(&run, "shard:v1:bogus")
        )
        .status,
        400
    );

    // 4. A record citing a source the shard (and the credential) does not
    //    cover is rejected as an item; nothing is staged and no content leaks.
    let other_src = shards[1].1.clone();
    let cross = h.upsert_line("alpha/entity/cross", "Cross", &other_src);
    let rejected = receipt(&h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        json!({"run_id": run, "shard_id": shard, "records": [cross]}),
    ));
    assert_eq!(rejected["accepted_ops"], 0);
    assert_eq!(rejected["rejected_items"].as_array().unwrap().len(), 1);
    assert!(rejected["generation_id"].is_null());
    assert!(h
        .state
        .staged_run_snapshot(&writer.client.id, &run)
        .unwrap()
        .records
        .is_empty());

    // 5. Malformed envelopes are 400s: unknown fields, empty or non-string
    //    records, an empty model.
    for bad in [
        json!({"run_id": run, "shard_id": shard, "records": [line.clone()], "publish": true}),
        json!({"run_id": run, "shard_id": shard, "records": []}),
        json!({"run_id": run, "shard_id": shard, "records": [42]}),
        json!({"run_id": run, "shard_id": shard, "records": [line.clone()], "model": " "}),
        json!({"run_id": run, "records": [line.clone()]}),
    ] {
        assert_eq!(
            h.rpc(writer.credential(), true, "curation_submit", bad)
                .status,
            400
        );
    }

    // 6. The write tool is not callable through the read tools' path, and an
    //    unknown tool stays a 404-style protocol error.
    assert_eq!(
        h.rpc(writer.credential(), true, "curation_publish", json!({}))
            .status,
        404
    );

    // The valid submit still works afterwards (the denials staged nothing).
    let ok = receipt(&h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        args(&run, &shard),
    ));
    assert_eq!(ok["accepted_ops"], 1);
}

#[test]
fn authority_changes_after_planning_deny_the_next_submit() {
    let h = Harness::new();
    let mut cases: Vec<(&str, Box<dyn Fn(&Harness, &IssuedClient)>)> = Vec::new();
    cases.push((
        "client disabled",
        Box::new(|h, c| h.owner().set_enabled(&c.client.id, false).unwrap()),
    ));
    cases.push((
        "client revoked",
        Box::new(|h, c| h.owner().revoke(&c.client.id).unwrap()),
    ));
    cases.push((
        "read capability withdrawn",
        Box::new(|h, c| {
            h.owner()
                .set_capability(&c.client.id, ClientCapability::Read, false)
                .unwrap();
        }),
    ));
    for (label, mutate) in cases {
        let client = h.client(label);
        let (run, shards) = h.plan(client.credential(), true);
        let (shard, src) = shards[0].clone();
        let line = h.upsert_line("alpha/entity/live-check", "Live", &src);
        mutate(&h, &client);
        let reply = h.rpc(
            client.credential(),
            true,
            "curation_submit",
            json!({"run_id": run, "shard_id": shard, "records": [line]}),
        );
        assert!(
            matches!(reply.status, 401 | 403),
            "{label}: expected denial, got {}",
            reply.status
        );
        assert!(h
            .state
            .staged_run_snapshot(&client.client.id, &run)
            .unwrap()
            .records
            .is_empty());
    }

    // Rotation invalidates the old credential at once.
    let client = h.client("rotated");
    let (run, shards) = h.plan(client.credential(), true);
    let (shard, src) = shards[0].clone();
    let line = h.upsert_line("alpha/entity/rotated", "Rotated", &src);
    let fresh = h.owner().rotate(&client.client.id).unwrap();
    let stale = h.rpc(
        client.credential(),
        true,
        "curation_submit",
        json!({"run_id": run, "shard_id": shard, "records": [line.clone()]}),
    );
    assert_eq!(stale.status, 401);
    // The rotated credential keeps the run (same client).
    let ok = receipt(&h.rpc(
        fresh.credential(),
        true,
        "curation_submit",
        json!({"run_id": run, "shard_id": shard, "records": [line]}),
    ));
    assert_eq!(ok["accepted_ops"], 1);

    // Locking the app denies writes fail-closed.
    let (run, shards) = h.plan(fresh.credential(), true);
    let (shard, src) = shards[1].clone();
    let line = h.upsert_line("alpha/entity/locked", "Locked", &src);
    h.security.lock();
    let locked = h.rpc(
        fresh.credential(),
        true,
        "curation_submit",
        json!({"run_id": run, "shard_id": shard, "records": [line]}),
    );
    assert!(
        matches!(locked.status, 401 | 403 | 500),
        "{}",
        locked.status
    );
    assert_ne!(locked.status, 200);
}

#[test]
fn node_patch_stages_a_patch_with_evidence_and_detects_stale_base_rev() {
    let h = Harness::new();
    let writer = h.client("Writer");
    let (run, shards) = h.plan(writer.credential(), true);
    let (shard, src) = shards[0].clone();
    let first = receipt(&h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": run,
            "shard_id": shard,
            "records": [h.upsert_line("alpha/entity/patched", "Patched", &src)]
        }),
    ));
    assert_eq!(first["accepted_ops"], 1);
    h.state
        .publish_generation(first["generation_id"].as_str().unwrap())
        .unwrap();

    // A new plan over covered sources gives a fresh run; patch the published
    // node (revision 1) with new evidence from the shard.
    let reply = h.rpc(
        writer.credential(),
        true,
        "curation_plan",
        json!({"topic":"alpha","max_msgs_per_shard":1,"include_covered":true}),
    );
    let plan = receipt(&reply);
    let run2 = plan["run_id"].as_str().unwrap().to_owned();
    let patch_shard = plan["shards"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["slices"][0]["source_id"] == json!(src))
        .unwrap()["shard_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let evidence =
        serde_json::to_value(span(&src, h.text_for(&src), &h.text_for(&src)[13..30])).unwrap();
    let patched = receipt(&h.rpc(
        writer.credential(),
        true,
        "node_patch",
        json!({
            "run_id": run2,
            "shard_id": patch_shard,
            "key": "alpha/entity/patched",
            "base_rev": 1,
            "summary": "Patched summary",
            "evidence": [evidence.clone()],
            "model": "worker-a"
        }),
    ));
    assert_eq!(patched["accepted_ops"], 1, "{patched}");
    assert_eq!(patched["status"], "staged");

    // A stale base_rev is not accepted; the caller learns why.
    let stale = receipt(&h.rpc(
        writer.credential(),
        true,
        "node_patch",
        json!({
            "run_id": run2,
            "shard_id": patch_shard,
            "key": "alpha/entity/patched",
            "base_rev": 0,
            "title": "Stale title",
            "evidence": [evidence]
        }),
    ));
    assert_eq!(stale["accepted_ops"], 0);
    assert!(
        !stale["rejected_items"].as_array().unwrap().is_empty()
            || !stale["pending_conflicts"].as_array().unwrap().is_empty()
    );

    // Evidence outside the shard window (the other conversation) is rejected.
    let other_src = h.s2.clone();
    let outside = serde_json::to_value(span(
        &other_src,
        h.text_for(&other_src),
        &h.text_for(&other_src)[..10],
    ))
    .unwrap();
    let rejected = receipt(&h.rpc(
        writer.credential(),
        true,
        "node_patch",
        json!({
            "run_id": run2,
            "shard_id": patch_shard,
            "key": "alpha/entity/patched",
            "base_rev": 1,
            "title": "Outside",
            "evidence": [outside]
        }),
    ));
    assert_eq!(rejected["accepted_ops"], 0);
}

/// T10: `curate_topic` rows left by earlier builds, and source grant rows, are
/// inert for a local key. Adding or revoking them between planning and submit
/// changes nothing.
#[test]
fn rows_added_or_revoked_mid_run_change_nothing_for_a_local_key() {
    let h = Harness::new();
    let mut accepted = Vec::new();
    for (index, label) in ["no rows", "rows revoked mid-run"].into_iter().enumerate() {
        let client = h.client(label);
        let id = client.client.id.clone();
        if index == 1 {
            assert!(h.state.grant_client_curation_topic(&id, TOPIC).unwrap());
            h.owner()
                .grant_read_sources(&id, std::slice::from_ref(&h.s1))
                .unwrap();
        }
        let (run, shards) = h.plan(client.credential(), true);
        let (shard, src) = shards[1].clone();
        if index == 1 {
            assert!(h.owner().revoke_curation_topic(&id, TOPIC).unwrap());
            h.owner().revoke_all_read_sources(&id).unwrap();
        }
        let line = h.upsert_line("alpha/entity/inert", "Inert", &src);
        let reply = receipt(&h.rpc(
            client.credential(),
            true,
            "curation_submit",
            json!({"run_id": run, "shard_id": shard, "records": [line]}),
        ));
        accepted.push((
            reply["accepted_ops"].clone(),
            reply["staged_ops_total"].clone(),
            reply["status"].clone(),
        ));
        assert_eq!(h.list_tools(client.credential(), true).len(), 11);
    }
    assert_eq!(accepted[0], accepted[1]);
    assert_eq!(accepted[0].0, json!(1));
}

/// R4: a plan is bound to the kind of read scope it was issued under.
#[test]
fn a_plan_issued_under_grant_rows_is_denied_to_a_read_all_caller() {
    let h = Harness::new();
    let writer = h.client("Writer");
    // The writer's own plan first, so the install-local plan key exists and the
    // tunnel's plan below carries a genuine MAC.
    let _ = h.plan(writer.credential(), true);
    let tunnel = h.tunnel();
    let reply = h.rpc(
        tunnel.credential(),
        true,
        "curation_plan",
        json!({"topic":"alpha","max_msgs_per_shard":2,"include_covered":false}),
    );
    let mut plan = receipt(&reply);
    plan.as_object_mut().unwrap().remove("_mp_boundary");
    // Planted under the writer's id, as if the scope had changed under it.
    assert!(register_issued_plan(
        &h.state,
        mcp::Tier::Local,
        &writer.client.id,
        &plan
    ));
    let shard = plan["shards"][0]["shard_id"].as_str().unwrap();
    let source = plan["shards"][0]["slices"][0]["source_id"]
        .as_str()
        .unwrap();
    let denied = h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": plan["run_id"],
            "shard_id": shard,
            "records": [h.upsert_line("alpha/entity/swapped", "Swapped", source)]
        }),
    );
    assert_eq!(denied.status, 403, "{:?}", denied.body);
}

/// T12: a nonexistent topic fails as before and registers nothing.
#[test]
fn planning_a_nonexistent_topic_fails_and_registers_no_run() {
    let h = Harness::new();
    let writer = h.client("Writer");
    let reply = h.rpc(
        writer.credential(),
        true,
        "curation_plan",
        json!({"topic":"topic:v1:missing"}),
    );
    assert_ne!(reply.status, 200);
    assert!(h.state.read_plan_mac_key().unwrap().is_none());
    assert!(h
        .state
        .client_curation_topics(&writer.client.id)
        .unwrap()
        .is_empty());
}

/// T3: without live `read` there is nothing to list, plan or stage.
#[test]
fn a_key_without_read_reads_and_stages_nothing() {
    let h = Harness::new();
    let writer = h.client("Writer");
    let (run, shards) = h.plan(writer.credential(), true);
    let (shard, src) = shards[0].clone();
    let line = h.upsert_line("alpha/entity/none", "None", &src);
    for capability in [ClientCapability::Write, ClientCapability::Admin] {
        let key = h.owner().issue("No read", &[capability]).unwrap();
        for (tool, arguments) in [
            ("memory_search", json!({"queries": ["gateway"]})),
            ("curation_plan", json!({"topic":"alpha"})),
            (
                "curation_submit",
                json!({"run_id": run, "shard_id": shard, "records": [line.clone()]}),
            ),
        ] {
            assert_eq!(h.rpc(key.credential(), true, tool, arguments).status, 401);
        }
    }
    assert!(h
        .state
        .staged_run_snapshot(&writer.client.id, &run)
        .unwrap()
        .generation
        .is_none());
}

/// T5 and T13 over MCP: at the open-draft cap a new run is not registered and
/// submit answers 413; the owner deciding one draft frees a slot; each draft
/// names the client that staged it.
#[test]
fn the_open_draft_cap_answers_413_until_the_owner_decides_a_draft() {
    let h = Harness::new();
    let writer = h.client("Busy worker");
    let id = writer.client.id.clone();
    // Seven drafts staged through state, the eighth over MCP below.
    let mut drafts = Vec::new();
    for index in 0..MAX_OPEN_DRAFTS_PER_CLIENT - 1 {
        let run = format!("run:v1:filler{index}");
        assert!(h
            .state
            .register_curation_run(&id, true, TOPIC, &run, "{}")
            .unwrap());
        let policy_revision = h.state.client_policy_revision(&id).unwrap().unwrap();
        let digest = h.state.staged_run_snapshot(&id, &run).unwrap().digest;
        let record =
            CnfRecord::from_json_line(&h.upsert_line("alpha/entity/filler", "Filler", &h.s1))
                .unwrap();
        let staged = h
            .state
            .stage_curation_run_ops(&CurationRunStage {
                fence: CurationWriteFence {
                    client_id: &id,
                    policy_revision,
                    topic_id: TOPIC,
                    local_principal: true,
                },
                run_id: &run,
                profile: CurationProfile::Brief,
                model_id: "worker",
                expected_prior_digest: &digest,
                ops_by_shard: &[("shard:1".to_owned(), vec![record])],
            })
            .unwrap();
        drafts.push(staged.generation_id);
    }
    let (run, shards) = h.plan(writer.credential(), true);
    let (shard, src) = shards[0].clone();
    let line = h.upsert_line("alpha/entity/eighth", "Eighth", &src);
    let submit = json!({"run_id": run, "shard_id": shard, "records": [line]});
    let eighth = receipt(&h.rpc(writer.credential(), true, "curation_submit", submit.clone()));
    let eighth = eighth["generation_id"].as_str().unwrap().to_owned();
    let issuer = h
        .state
        .curation_generation_staged_by(&eighth)
        .unwrap()
        .unwrap();
    assert_eq!(
        (issuer.id.as_str(), issuer.display_name.as_str()),
        (id.as_str(), "Busy worker")
    );

    // A different plan is still readable, but its run is not registered.
    let other = receipt(&h.rpc(
        writer.credential(),
        true,
        "curation_plan",
        json!({"topic":"alpha","max_msgs_per_shard":2,"include_covered":false}),
    ));
    let other_run = other["run_id"].as_str().unwrap().to_owned();
    assert_ne!(other_run, run);
    assert!(h
        .state
        .load_curation_run(&id, &other_run)
        .unwrap()
        .is_none());
    let refused = h.rpc(
        writer.credential(),
        true,
        "curation_submit",
        json!({
            "run_id": other_run,
            "shard_id": other["shards"][0]["shard_id"],
            "records": [h.upsert_line("alpha/entity/ninth", "Ninth", &h.s1)]
        }),
    );
    assert_eq!(refused.status, 413, "{:?}", refused.body);
    // The open draft still takes records; nothing was evicted or published.
    assert_eq!(
        h.rpc(writer.credential(), true, "curation_submit", submit)
            .status,
        200
    );
    for draft in drafts.iter().chain([&eighth]) {
        assert_eq!(
            h.state.get_generation(draft).unwrap().unwrap().status,
            GenerationStatus::Staged
        );
    }

    h.state.reject_generation(&drafts[0]).unwrap();
    let (again, _) = h.plan(writer.credential(), true);
    assert_eq!(again, run);
    let _ = h.rpc(
        writer.credential(),
        true,
        "curation_plan",
        json!({"topic":"alpha","max_msgs_per_shard":2,"include_covered":false}),
    );
    assert!(h
        .state
        .load_curation_run(&id, &other_run)
        .unwrap()
        .is_some());
    // Publishing frees a slot as well.
    assert_eq!(
        h.rpc(
            writer.credential(),
            true,
            "curation_submit",
            json!({
                "run_id": other_run,
                "shard_id": other["shards"][0]["shard_id"],
                "records": [h.upsert_line("alpha/entity/ninth", "Ninth", &h.s1)]
            }),
        )
        .status,
        200
    );
    assert!(h.state.curation_draft_cap_reached(&id).unwrap());
    h.state.publish_generation(&eighth).unwrap();
    assert!(!h.state.curation_draft_cap_reached(&id).unwrap());
}

/// Amendment A, invariant 2: the hosted tunnel arrives on the local listener
/// and still reads only what the owner granted it, sees the read catalog only,
/// and planning leaves no state behind.
#[test]
fn the_hosted_tunnel_stays_default_deny_and_planning_writes_no_state() {
    let h = Harness::new();
    let local = h.client("Local worker");
    let owner = h.owner();
    let tunnel = owner.issue_ephemeral_hosted_tunnel().unwrap();
    let cred = tunnel.credential();
    // Evidence ids a local key can see (searching writes no settings row).
    let found = receipt(&h.rpc(
        local.credential(),
        true,
        "memory_search",
        json!({"queries": ["rotation schedules"]}),
    ));
    let hit = found["hits"][0].clone();
    assert_eq!(hit["source_id"], json!(h.s2));
    let fetch = |source: &str| {
        let reply = h.rpc(
            cred,
            true,
            "memory_fetch",
            json!({"source_id": source, "archive_id": hit["archive_id"],
                   "snapshot_id": hit["snapshot_id"], "granularity": "revision"}),
        );
        (reply.status, reply.body)
    };
    let unknown = fetch(&format!("src:v1:{}", "0".repeat(64)));
    assert_eq!(unknown.0, 400);
    let nothing = |label: &str| {
        for (tool, arguments) in [
            ("memory_search", json!({"queries": ["rotation schedules"]})),
            ("context_build", json!({"queries": ["rotation schedules"]})),
            ("topic_index", json!({"topic": "alpha"})),
            ("curation_plan", json!({"topic": "alpha"})),
        ] {
            let reply = h.rpc(cred, true, tool, arguments);
            let body = serde_json::to_string(&reply.body).unwrap();
            assert!(
                !body.contains(&h.s2) && !body.contains("key rotation"),
                "{label}/{tool}: {body}"
            );
        }
    };

    // No grants: nothing at all.
    nothing("no grants");
    assert_eq!(fetch(&h.s1), unknown);
    assert_eq!(fetch(&h.s2), unknown);
    assert_eq!(h.list_tools(cred, true).len(), 8);

    // Granted one chat: the other behaves like an unknown one.
    owner
        .grant_read_sources(&tunnel.client.id, std::slice::from_ref(&h.s1))
        .unwrap();
    nothing("granted s1");
    assert_eq!(fetch(&h.s2), unknown);

    // Planning registered no run and created no plan key.
    let plan = receipt(&h.rpc(cred, true, "curation_plan", json!({"topic": "alpha"})));
    assert_eq!(plan["total_topic_sources"], 1);
    assert!(h
        .state
        .load_curation_run(&tunnel.client.id, plan["run_id"].as_str().unwrap())
        .unwrap()
        .is_none());
    assert!(h.state.read_plan_mac_key().unwrap().is_none());
    for modern in [true, false] {
        assert_eq!(h.list_tools(cred, modern).len(), 8);
        let refused = h.rpc(
            cred,
            modern,
            "curation_submit",
            json!({"run_id": plan["run_id"], "shard_id": plan["shards"][0]["shard_id"],
                   "records": [h.upsert_line("alpha/entity/tunnel", "Tunnel", &h.s1)]}),
        );
        assert_eq!(refused.status, 403, "{:?}", refused.body);
        let patch = h.rpc(
            cred,
            modern,
            "node_patch",
            json!({"run_id": plan["run_id"], "shard_id": plan["shards"][0]["shard_id"],
                   "key": "alpha/entity/tunnel", "base_rev": 0, "title": "Tunnel",
                   "evidence": [span(&h.s1, h.text_for(&h.s1), &h.text_for(&h.s1)[..10])]}),
        );
        assert_eq!(patch.status, 403, "{:?}", patch.body);
    }
    assert!(h.state.staged_generation_reviews(10).unwrap().is_empty());
}
