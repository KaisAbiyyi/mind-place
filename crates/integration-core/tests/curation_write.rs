//! MP-R1-WP05: local curated write over MCP (`curation_submit`, `node_patch`).
//! Synthetic data only. This proves the server contract through
//! `mcp::dispatch`; it is not evidence about a real Claude client (the real
//! client L-gate is separate and NOT_RUN here).
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    extract_char_span, mcp, sha256_span_digest, write_tool_catalog, ClientAuthority,
    IntegrationCore, IssuedClient, WriteToolName,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, CnfRecord, CuratedNodeKind, EvidenceSpan, GenerationStatus,
    NewTopic, NewTopicMembership, StateStore, TopicMemberKind, TopicMemberRole,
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

    /// A read client scoped to `sources`, optionally with the owner's per-topic
    /// curation grant.
    fn client(&self, name: &str, sources: &[&String], curation: bool) -> IssuedClient {
        let issued = self.owner().issue(name, &[ClientCapability::Read]).unwrap();
        let grants: Vec<String> = sources.iter().map(|s| (*s).clone()).collect();
        self.owner()
            .grant_read_sources(&issued.client.id, &grants)
            .unwrap();
        if curation {
            assert!(self
                .owner()
                .grant_curation_topic(&issued.client.id, TOPIC)
                .unwrap());
        }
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
fn write_tool_schemas_are_flat_and_listing_is_gated_on_the_curation_grant() {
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
    let writer = h.client("Writer", &[&h.s1, &h.s2], true);
    let reader = h.client("Reader", &[&h.s1, &h.s2], false);
    // Legacy admin/write bits are not write authority over MCP.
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
        let writer_tools = h.list_tools(writer.credential(), modern);
        assert_eq!(writer_tools.len(), 10);
        assert!(writer_tools.contains(&"curation_submit".to_owned()));
        assert!(writer_tools.contains(&"node_patch".to_owned()));
        for credential in [reader.credential(), legacy.credential()] {
            let tools = h.list_tools(credential, modern);
            assert_eq!(tools.len(), 8, "read-only catalog must be unchanged");
            assert!(!tools.contains(&"curation_submit".to_owned()));
        }
    }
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
    let a = h.client("Worker A", &[&h.s1, &h.s2], true);
    let b = h.client("Worker B", &[&h.s1, &h.s2], true);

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
    let writer = h.client("Writer", &[&h.s1, &h.s2], true);
    let other = h.client("Other writer", &[&h.s1, &h.s2], true);
    let reader = h.client("Reader", &[&h.s1, &h.s2], false);
    let (run, shards) = h.plan(writer.credential(), true);
    let (shard, src) = shards[0].clone();
    let line = h.upsert_line("alpha/entity/scoped", "Scoped", &src);
    let args = |run_id: &str, shard_id: &str| json!({"run_id": run_id, "shard_id": shard_id, "records": [line.clone()]});

    // 1. A credential without the owner's curation grant, even with a valid
    //    run id and the read grants, cannot write (and never registered a run).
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
    // Using someone else's run id as a read-only client is the same denial.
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
        "curation grant revoked",
        Box::new(|h, c| {
            h.owner()
                .revoke_curation_topic(&c.client.id, TOPIC)
                .unwrap();
        }),
    ));
    cases.push((
        "read grants changed",
        Box::new(|h, c| {
            h.owner()
                .revoke_read_sources(&c.client.id, &[h.s2.clone()])
                .unwrap();
        }),
    ));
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
        let client = h.client(label, &[&h.s1, &h.s2], true);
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
    let client = h.client("rotated", &[&h.s1, &h.s2], true);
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
    // The rotated credential keeps the run and the grant (same client).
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
    let writer = h.client("Writer", &[&h.s1, &h.s2], true);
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
