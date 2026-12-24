use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    build_curation_plan, compute_plan_sha256, extract_char_span, ingest_curation_submissions, mcp,
    sha256_span_digest, tool_catalog, ClientAuthority, ConflictReason, CurationIngestRequest,
    CurationPlanRequest, CurationSubmission, IntegrationCore, IntegrationError, RejectionReason,
    ToolName,
};
use mind_place_security::SecurityGate;
use mind_place_state::SourceScope;
use mind_place_state::{
    AssertionSource, AttrValue, ClientCapability, CnfRecord, CuratedEdgeRel, CuratedNodeKind,
    CurationProfile, EvidenceSpan, GenerationStatus, NewTopic, NewTopicMembership, StateStore,
    TopicIndexRequest, TopicMemberKind, TopicMemberRole,
};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const CONV_1: &str = "11111111-1111-4111-8111-111111111111";
const CONV_2: &str = "22222222-2222-4222-8222-222222222222";
const CONV_3: &str = "33333333-3333-4333-8333-333333333333";

struct LegacyHarness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
}

impl LegacyHarness {
    fn new(convs: &[(&str, &str, Vec<&str>)]) -> (Self, Vec<String>) {
        let dir = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(dir.path().join("archive-v1")).unwrap();
        let state = StateStore::open(dir.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(dir.path().join("index.sqlite3")).unwrap();
        let security = SecurityGate::open(dir.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-wp4-passphrase").unwrap();
        let _lease = security.require_unlocked().unwrap();

        let mut source_ids = Vec::with_capacity(convs.len());
        for (conv_id, title, texts) in convs {
            let messages = texts
                .iter()
                .enumerate()
                .map(|(i, text)| Message {
                    id: format!("msg-{conv_id}-{i}"),
                    role: if i % 2 == 0 { "user" } else { "assistant" }.into(),
                    text: (*text).into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                })
                .collect();
            archive
                .save(Capture {
                    schema_version: 1,
                    provider: "chatgpt".into(),
                    conversation_id: (*conv_id).into(),
                    source_url: format!("https://chatgpt.com/c/{conv_id}"),
                    title: (*title).into(),
                    conversation_created_at: None,
                    conversation_updated_at: None,
                    captured_at: "2026-11-28T10:00:00Z".into(),
                    capture_method: "manual-dom".into(),
                    completeness: "partial".into(),
                    warnings: vec![],
                    messages,
                })
                .unwrap();
            source_ids.push(conversation_source_id("chatgpt", conv_id).unwrap());
        }
        index.sync(&archive, &state).unwrap();

        state
            .create_topic(&NewTopic {
                id: "topic:v1:alpha",
                slug: "alpha",
                name: "Alpha Architecture",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        for (idx, sid) in source_ids.iter().enumerate() {
            state
                .add_topic_membership(&NewTopicMembership {
                    id: &format!("tm:v1:{idx}"),
                    topic_id: "topic:v1:alpha",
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

        (
            Self {
                _dir: dir,
                archive,
                state,
                index,
                security,
            },
            source_ids,
        )
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }
}

fn span_for(
    src: &str,
    msg: usize,
    full_text: &str,
    needle: &str,
    include_quote: bool,
) -> EvidenceSpan {
    let byte_start = full_text.find(needle).expect("needle in message");
    let start_char = full_text[..byte_start].chars().count() as i64;
    let end_char = start_char + needle.chars().count() as i64;
    let extracted = extract_char_span(full_text, start_char, end_char).unwrap();
    assert_eq!(extracted, needle);
    EvidenceSpan {
        src: src.to_owned(),
        msg: msg as i64,
        span: [start_char, end_char],
        sha: sha256_span_digest(extracted),
        quote: include_quote.then(|| extracted.to_owned()),
    }
}

fn cnf_line(rec: &CnfRecord) -> String {
    serde_json::to_string(rec).unwrap()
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
        Value::Array(items) => {
            for item in items {
                collect_forbidden_schema_keys(item, found);
            }
        }
        _ => {}
    }
}

#[test]
fn plan_shards_and_enforces_scope_boundary_and_flat_schemas() {
    for tool in tool_catalog() {
        if matches!(tool.name, ToolName::CurationPlan | ToolName::TopicIndex) {
            let mut forbidden = Vec::new();
            collect_forbidden_schema_keys(&tool.input_schema, &mut forbidden);
            assert!(
                forbidden.is_empty(),
                "tool {:?} must keep flat schema, found {forbidden:?}",
                tool.name
            );
        }
    }

    let msg1 = "First message explores gateway rate limiting in detail.";
    let msg2 = "Second message covers token bucket semantics.";
    let msg3 = "Third ungranted conversation about secret keys.";
    let (h, sources) = LegacyHarness::new(&[
        (CONV_1, "Gateway Design", vec![msg1, msg2]),
        (CONV_2, "Secret Chat", vec![msg3]),
    ]);
    let s1 = &sources[0];
    let s2 = &sources[1];

    // A grant-scoped principal (the hosted tunnel), with a read grant for ONLY
    // source 1 (`s1`); source 2 (`s2`) stays ungranted.
    let issued = ClientAuthority::new(&h.state, &h.security)
        .issue_ephemeral_hosted_tunnel()
        .unwrap();
    ClientAuthority::new(&h.state, &h.security)
        .grant_read_sources(&issued.client.id, std::slice::from_ref(s1))
        .unwrap();

    let core = h.core();
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
        "io.modelcontextprotocol/clientCapabilities": {}
    });

    // Credentialed MCP call for `curation_plan` sees ONLY granted `s1`, split into 1-msg shards.
    let plan_reply = mcp::dispatch(
        &core,
        &h.state,
        mcp::Tier::Local,
        issued.credential(),
        json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "_meta": meta,
                "name": "curation_plan",
                "arguments": {
                    "topic": "alpha",
                    "max_msgs_per_shard": 1,
                    "include_covered": false
                }
            }
        }),
        mcp::MODERN,
        Some("tools/call"),
        Some("curation_plan"),
    );
    assert_eq!(plan_reply.status, 200);
    let body = plan_reply.body.unwrap();
    let structured = &body["result"]["structuredContent"];
    assert_eq!(structured["total_topic_sources"], 1);
    assert_eq!(structured["candidate_sources"], 1);
    assert_eq!(structured["shard_count"], 2);
    assert_eq!(structured["shards"][0]["slices"][0]["source_id"], *s1);
    assert!(structured["plan_mac"]
        .as_str()
        .is_some_and(|mac| mac.starts_with("hmac-sha256:")));
    assert!(
        !body.to_string().contains(s2),
        "must never leak ungranted source"
    );
    let boundary = &structured["_mp_boundary"];
    assert_eq!(boundary["schema"], "mp-sec-11/untrusted-envelope/v1");
    assert_eq!(boundary["content_origin"], "archived_capture");
    assert_eq!(boundary["provenance_complete"], true);
    assert_eq!(boundary["provenance"].as_array().unwrap().len(), 1);
    assert_eq!(boundary["provenance"][0]["source_id"], *s1);

    // Amendment A: a local app key with no grant at all plans over every chat
    // of the topic.
    let local = ClientAuthority::new(&h.state, &h.security)
        .issue("Local worker", &[ClientCapability::Read])
        .unwrap();
    let local_plan = mcp::dispatch(
        &core,
        &h.state,
        mcp::Tier::Local,
        local.credential(),
        json!({
            "jsonrpc": "2.0",
            "id": 13,
            "method": "tools/call",
            "params": {
                "_meta": meta,
                "name": "curation_plan",
                "arguments": {
                    "topic": "alpha",
                    "max_msgs_per_shard": 1,
                    "include_covered": false
                }
            }
        }),
        mcp::MODERN,
        Some("tools/call"),
        Some("curation_plan"),
    );
    assert_eq!(local_plan.status, 200);
    let local_body = local_plan.body.unwrap();
    assert_eq!(
        local_body["result"]["structuredContent"]["total_topic_sources"],
        2
    );
    assert_eq!(local_body["result"]["structuredContent"]["shard_count"], 3);
    assert!(local_body.to_string().contains(s2));

    // Unknown topic returns JSON-RPC invalid params (400).
    let missing_topic = mcp::dispatch(
        &core,
        &h.state,
        mcp::Tier::Local,
        issued.credential(),
        json!({
            "jsonrpc": "2.0",
            "id": 11,
            "method": "tools/call",
            "params": {
                "_meta": meta,
                "name": "topic_index",
                "arguments": {"topic": "does-not-exist"}
            }
        }),
        mcp::MODERN,
        Some("tools/call"),
        Some("topic_index"),
    );
    assert_eq!(missing_topic.status, 400);

    // Ingest 1 node from `s1` and 1 node from `s2`, then verify credentialed
    // `topic_index` returns ONLY `s1` node + `MP-SEC-11` provenance envelope.
    let full_plan = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 2,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        None,
    )
    .unwrap();
    let shard_s1 = full_plan
        .shards
        .iter()
        .find(|sh| sh.slices.iter().any(|sl| sl.source_id == *s1))
        .unwrap();
    let shard_s2 = full_plan
        .shards
        .iter()
        .find(|sh| sh.slices.iter().any(|sl| sl.source_id == *s2))
        .unwrap();
    ingest_curation_submissions(
        &core,
        &h.state,
        &CurationIngestRequest {
            plan: full_plan.clone(),
            generation_id: "gen:v1:mcp-scope".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: true,
            caller_scope: None,
            submissions: vec![
                CurationSubmission {
                    shard_id: shard_s1.shard_id.clone(),
                    lines: vec![cnf_line(&CnfRecord::Upsert {
                        key: "alpha/entity/public-gw".into(),
                        kind: CuratedNodeKind::Entity,
                        title: "Public Gateway".into(),
                        summary: "Rate limiter gateway".into(),
                        body: None,
                        attrs: BTreeMap::new(),
                        aliases: vec!["PubGW".into()],
                        evidence: vec![span_for(s1, 0, msg1, &msg1[..12], true)],
                        confidence: Some(0.95),
                        base_rev: 0,
                    })],
                },
                CurationSubmission {
                    shard_id: shard_s2.shard_id.clone(),
                    lines: vec![cnf_line(&CnfRecord::Upsert {
                        key: "alpha/entity/secret-key".into(),
                        kind: CuratedNodeKind::Entity,
                        title: "Secret Keys".into(),
                        summary: "Ungranted secret".into(),
                        body: None,
                        attrs: BTreeMap::new(),
                        aliases: vec![],
                        evidence: vec![span_for(s2, 0, msg3, &msg3[..12], true)],
                        confidence: Some(0.95),
                        base_rev: 0,
                    })],
                },
            ],
        },
    )
    .unwrap();

    let index_reply = mcp::dispatch(
        &core,
        &h.state,
        mcp::Tier::Local,
        issued.credential(),
        json!({
            "jsonrpc": "2.0",
            "id": 12,
            "method": "tools/call",
            "params": {
                "_meta": meta,
                "name": "topic_index",
                "arguments": {
                    "topic": "alpha",
                    "include_summaries": false
                }
            }
        }),
        mcp::MODERN,
        Some("tools/call"),
        Some("topic_index"),
    );
    assert_eq!(index_reply.status, 200);
    let idx_body = index_reply.body.unwrap();
    let idx_structured = &idx_body["result"]["structuredContent"];
    assert_eq!(idx_structured["coverage"]["total_sources"], 1);
    assert_eq!(idx_structured["coverage"]["covered_sources"], 1);
    assert_eq!(idx_structured["nodes"].as_array().unwrap().len(), 1);
    assert_eq!(
        idx_structured["nodes"][0]["canonical_key"],
        "alpha/entity/public-gw"
    );
    assert!(idx_structured["nodes"][0].get("summary").is_none());
    assert!(!idx_body.to_string().contains("Secret Keys"));
    assert!(!idx_body.to_string().contains(&msg1[..12]));
    let idx_boundary = &idx_structured["_mp_boundary"];
    assert_eq!(idx_boundary["content_origin"], "memory_claim");
    assert_eq!(idx_boundary["provenance_complete"], true);
    assert_eq!(idx_boundary["provenance"][0]["source_id"], *s1);
}

#[test]
fn rejects_uncited_tampered_out_of_range_and_cross_shard_records() {
    let msg_a = "Deploy Rust 🦀 engine with deterministic SHA-256 verification.";
    let msg_b = "Isolate unverified worker claims into quarantine.";
    let (h, sources) = LegacyHarness::new(&[
        (CONV_1, "Engine", vec![msg_a]),
        (CONV_2, "Quarantine", vec![msg_b]),
    ]);
    let s1 = &sources[0];
    let s2 = &sources[1];
    let core = h.core();

    let plan = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Exact),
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
    assert_eq!(plan.shards.len(), 2);
    let shard_a = &plan.shards[0];
    let shard_b = &plan.shards[1];
    assert_ne!(shard_a.slices[0].source_id, shard_b.slices[0].source_id);

    let (src_in_a, msg_in_a) = if shard_a.slices[0].source_id == *s1 {
        (s1.as_str(), msg_a)
    } else {
        (s2.as_str(), msg_b)
    };
    let src_in_b = shard_b.slices[0].source_id.as_str();
    let msg_in_b = if src_in_b == s2 { msg_b } else { msg_a };

    // Valid UTF-8 char-indexed citation around emoji in `msg_a`.
    let valid_rec = CnfRecord::Upsert {
        key: "alpha/fact/valid-proof".into(),
        kind: CuratedNodeKind::Fact,
        title: "Valid Proof".into(),
        summary: "Anchored cleanly".into(),
        body: Some("Full verbatim exact body".into()),
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(src_in_a, 0, msg_in_a, msg_in_a, true)],
        confidence: Some(1.0),
        base_rev: 0,
    };

    // 1. Uncited (empty evidence)
    let uncited = r#"{"op":"upsert","key":"alpha/fact/uncited","kind":"fact","title":"No Cite","summary":"Empty","evidence":[]}"#.to_owned();
    // 2. Tampered digest
    let mut bad_sha = span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], true);
    bad_sha.sha = sha256_span_digest("completely wrong bytes");
    let tampered_hash_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/bad-hash".into(),
        kind: CuratedNodeKind::Fact,
        title: "Bad Hash".into(),
        summary: "Tampered".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![bad_sha],
        confidence: None,
        base_rev: 0,
    });
    // 3. Unsupported non-sha256 digest (`b3:`)
    let mut b3_span = span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], true);
    b3_span.sha = format!("b3:{}", "a".repeat(64));
    let b3_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/b3-hash".into(),
        kind: CuratedNodeKind::Fact,
        title: "B3 Hash".into(),
        summary: "Unverified".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![b3_span],
        confidence: None,
        base_rev: 0,
    });
    // 4. Tampered quote (correct sha256 on excerpt, mismatched quote text)
    let mut bad_quote = span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], true);
    bad_quote.quote = Some("Altered".into());
    let tampered_quote_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/bad-quote".into(),
        kind: CuratedNodeKind::Fact,
        title: "Bad Quote".into(),
        summary: "Hallucinated".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![bad_quote],
        confidence: None,
        base_rev: 0,
    });
    // 5. Missing quote under `Exact` profile
    let missing_quote_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/no-quote".into(),
        kind: CuratedNodeKind::Fact,
        title: "No Quote".into(),
        summary: "Exact needs quote".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], false)],
        confidence: None,
        base_rev: 0,
    });
    // 6. Out-of-bounds span
    let mut oob_span = span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], true);
    oob_span.span = [0, 9999];
    let oob_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/oob".into(),
        kind: CuratedNodeKind::Fact,
        title: "OOB".into(),
        summary: "Past end".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![oob_span],
        confidence: None,
        base_rev: 0,
    });
    // 7. Cross-shard window violation (citing shard_b source from shard_a submission)
    let wrong_shard_rec = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/wrong-shard".into(),
        kind: CuratedNodeKind::Fact,
        title: "Wrong Shard".into(),
        summary: "Outside window".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(src_in_b, 0, msg_in_b, &msg_in_b[..7], true)],
        confidence: None,
        base_rev: 0,
    });
    // 8. Topic mismatch
    let wrong_topic_rec = cnf_line(&CnfRecord::Upsert {
        key: "other-topic/fact/mismatch".into(),
        kind: CuratedNodeKind::Fact,
        title: "Wrong Topic".into(),
        summary: "Outside alpha".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(src_in_a, 0, msg_in_a, &msg_in_a[..6], true)],
        confidence: None,
        base_rev: 0,
    });

    let receipt = ingest_curation_submissions(
        &core,
        &h.state,
        &CurationIngestRequest {
            plan: plan.clone(),
            generation_id: "gen:v1:reject-test".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: true,
            caller_scope: None,
            submissions: vec![CurationSubmission {
                shard_id: shard_a.shard_id.clone(),
                lines: vec![
                    uncited,
                    tampered_hash_rec,
                    b3_rec,
                    tampered_quote_rec,
                    missing_quote_rec,
                    oob_rec,
                    wrong_shard_rec,
                    wrong_topic_rec,
                    cnf_line(&valid_rec),
                ],
            }],
        },
    )
    .unwrap();

    assert_eq!(receipt.accepted_ops, 1);
    assert_eq!(receipt.raw_valid_records, 1);
    assert_eq!(receipt.rejected_items.len(), 8);
    let reasons: Vec<RejectionReason> = receipt.rejected_items.iter().map(|r| r.reason).collect();
    assert_eq!(
        reasons,
        vec![
            RejectionReason::InvalidCnfFormat,
            RejectionReason::EvidenceDigestMismatch,
            RejectionReason::UnsupportedDigestAlgorithm,
            RejectionReason::QuoteMismatch,
            RejectionReason::MissingQuoteForExactProfile,
            RejectionReason::SpanOutOfBounds,
            RejectionReason::OutsideShardWindow,
            RejectionReason::TopicMismatch,
        ]
    );
    assert_eq!(receipt.coverage.published_nodes, 1);
    assert_eq!(receipt.coverage.covered_sources, 1);
}

#[test]
fn parallel_shards_converge_by_key_and_alias_and_detect_base_rev_conflicts() {
    let msg1 = "Tokio executor coordinates tasks; token bucket smooths bursts.";
    let msg2 = "Leaky bucket alias refers to the same rate limiter; Tokio scheduler scales.";
    let msg3 = "Rate limiter decision settled cleanly.";
    let (h, sources) = LegacyHarness::new(&[
        (CONV_1, "Shard One", vec![msg1]),
        (CONV_2, "Shard Two", vec![msg2]),
        (CONV_3, "Shard Three", vec![msg3]),
    ]);
    let core = h.core();

    let plan = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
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
    assert_eq!(plan.shards.len(), 3);

    let msg_for_src = |src: &str| {
        if src == sources[0] {
            msg1
        } else if src == sources[1] {
            msg2
        } else {
            msg3
        }
    };

    // Map shards cleanly regardless of sorted source_id order.
    let s_shard_0 = &plan.shards[0];
    let s_shard_1 = &plan.shards[1];
    let s_shard_2 = &plan.shards[2];
    let src0 = &s_shard_0.slices[0].source_id;
    let src1 = &s_shard_1.slices[0].source_id;
    let src2 = &s_shard_2.slices[0].source_id;
    let m0 = msg_for_src(src0);
    let m1 = msg_for_src(src1);
    let m2 = msg_for_src(src2);

    // Parallel submissions:
    // - shard 0 & shard 1 emit SAME canonical key `alpha/entity/tokio`
    // - shard 0 emits `alpha/concept/token-bucket` with alias `"Leaky Bucket"`
    // - shard 1 emits DIFFERENT key `alpha/concept/leaky-bucket` with alias `"Token Bucket"`
    //   AND emits a Link from `"alpha/concept/leaky-bucket"` -> `"alpha/entity/tokio"`!
    // - shard 2 emits `alpha/decision/rate-limiter` + links from `"alpha/entity/tokio"` -> `"alpha/decision/rate-limiter"`
    let staged_receipt = ingest_curation_submissions(
        &core,
        &h.state,
        &CurationIngestRequest {
            plan: plan.clone(),
            generation_id: "gen:v1:parallel-1".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: false,
            caller_scope: None,
            submissions: vec![
                CurationSubmission {
                    shard_id: s_shard_0.shard_id.clone(),
                    lines: vec![
                        cnf_line(&CnfRecord::Upsert {
                            key: "alpha/entity/tokio".into(),
                            kind: CuratedNodeKind::Entity,
                            title: "Tokio".into(),
                            summary: "Async runtime".into(),
                            body: None,
                            attrs: BTreeMap::from([(
                                "lang".into(),
                                AttrValue::String("rust".into()),
                            )]),
                            aliases: vec!["tokio-rs".into()],
                            evidence: vec![span_for(src0, 0, m0, &m0[..m0.len().min(12)], false)],
                            confidence: Some(0.8),
                            base_rev: 0,
                        }),
                        cnf_line(&CnfRecord::Upsert {
                            key: "alpha/concept/token-bucket".into(),
                            kind: CuratedNodeKind::Concept,
                            title: "Token Bucket".into(),
                            summary: "Bursty shaping".into(),
                            body: None,
                            attrs: BTreeMap::new(),
                            aliases: vec!["Leaky Bucket".into()],
                            evidence: vec![span_for(src0, 0, m0, &m0[..m0.len().min(14)], false)],
                            confidence: Some(0.85),
                            base_rev: 0,
                        }),
                    ],
                },
                CurationSubmission {
                    shard_id: s_shard_1.shard_id.clone(),
                    lines: vec![
                        cnf_line(&CnfRecord::Upsert {
                            key: "alpha/entity/tokio".into(),
                            kind: CuratedNodeKind::Entity,
                            title: "Tokio Runtime".into(),
                            summary: "Multi-threaded work stealing".into(),
                            body: None,
                            attrs: BTreeMap::from([("pool".into(), AttrValue::Bool(true))]),
                            aliases: vec!["TokioExecutor".into()],
                            evidence: vec![span_for(src1, 0, m1, &m1[..m1.len().min(12)], false)],
                            confidence: Some(0.95),
                            base_rev: 0,
                        }),
                        cnf_line(&CnfRecord::Upsert {
                            key: "alpha/concept/leaky-bucket".into(),
                            kind: CuratedNodeKind::Concept,
                            title: "Leaky Bucket".into(),
                            summary: "Smooth output rate".into(),
                            body: None,
                            attrs: BTreeMap::new(),
                            aliases: vec!["Token Bucket".into()],
                            evidence: vec![span_for(src1, 0, m1, &m1[..m1.len().min(14)], false)],
                            confidence: Some(0.9),
                            base_rev: 0,
                        }),
                        cnf_line(&CnfRecord::Link {
                            from: "alpha/concept/leaky-bucket".into(),
                            rel: CuratedEdgeRel::DependsOn,
                            to: "alpha/entity/tokio".into(),
                            evidence: vec![span_for(src1, 0, m1, &m1[..m1.len().min(12)], false)],
                            confidence: Some(0.9),
                        }),
                    ],
                },
                CurationSubmission {
                    shard_id: s_shard_2.shard_id.clone(),
                    lines: vec![
                        cnf_line(&CnfRecord::Upsert {
                            key: "alpha/decision/rate-limiter".into(),
                            kind: CuratedNodeKind::Decision,
                            title: "Rate Limiter".into(),
                            summary: "Adopt converged limiter".into(),
                            body: None,
                            attrs: BTreeMap::new(),
                            aliases: vec![],
                            evidence: vec![span_for(src2, 0, m2, &m2[..m2.len().min(12)], false)],
                            confidence: Some(0.92),
                            base_rev: 0,
                        }),
                        cnf_line(&CnfRecord::Link {
                            from: "alpha/entity/tokio".into(),
                            rel: CuratedEdgeRel::Supports,
                            to: "alpha/decision/rate-limiter".into(),
                            evidence: vec![span_for(src2, 0, m2, &m2[..m2.len().min(12)], false)],
                            confidence: Some(0.9),
                        }),
                    ],
                },
            ],
        },
    )
    .unwrap();

    assert_eq!(staged_receipt.status, Some(GenerationStatus::Staged));
    assert_eq!(staged_receipt.raw_valid_records, 7);
    assert_eq!(staged_receipt.accepted_ops, 5); // 3 converged nodes + 2 links
    assert_eq!(staged_receipt.converged_merges.len(), 2);
    assert!(staged_receipt.rejected_items.is_empty());
    assert!(staged_receipt.pending_conflicts.is_empty());
    // Staged generation is invisible until published.
    assert_eq!(staged_receipt.coverage.covered_sources, 0);
    assert_eq!(staged_receipt.coverage.published_nodes, 0);

    // Explicit owner publish activates all converged nodes & edges.
    h.state
        .publish_generation(staged_receipt.generation_id.as_deref().unwrap())
        .unwrap();

    let index = h
        .state
        .topic_index(
            &TopicIndexRequest {
                topic: "alpha".into(),
                include_summaries: true,
                include_superseded: false,
                kind: None,
                offset: 0,
                limit: 50,
            },
            SourceScope::All,
        )
        .unwrap();
    assert_eq!(index.coverage.total_sources, 3);
    assert_eq!(index.coverage.covered_sources, 3);
    assert_eq!(index.coverage.uncovered_sources, 0);
    assert_eq!(index.coverage.published_nodes, 3);
    assert_eq!(index.coverage.active_edges, 2);
    assert!(index
        .nodes
        .iter()
        .any(|n| n.canonical_key == "alpha/entity/tokio" && n.source_ids.len() == 2));
    assert!(index
        .nodes
        .iter()
        .any(|n| n.canonical_key == "alpha/concept/token-bucket" && n.source_ids.len() == 2));

    // Subsequent run: include_covered: true, stale `base_rev: 0` conflicts while fresh `base_rev: 1` succeeds.
    let plan2 = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: Some(vec![src0.clone()]),
            include_covered: true,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 2,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        None,
    )
    .unwrap();
    let shard = &plan2.shards[0];

    let conflict_receipt = ingest_curation_submissions(
        &core,
        &h.state,
        &CurationIngestRequest {
            plan: plan2.clone(),
            generation_id: "gen:v1:conflict-check".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: staged_receipt.generation_id,
            publish: true,
            caller_scope: None,
            submissions: vec![CurationSubmission {
                shard_id: shard.shard_id.clone(),
                lines: vec![
                    // Stale base_rev: 0 on alias-matched node currently at rev 1
                    cnf_line(&CnfRecord::Upsert {
                        key: "alpha/concept/leaky-alias-new".into(),
                        kind: CuratedNodeKind::Concept,
                        title: "Token Bucket".into(),
                        summary: "Stale update".into(),
                        body: None,
                        attrs: BTreeMap::new(),
                        aliases: vec!["Leaky Bucket".into()],
                        evidence: vec![span_for(src0, 0, m0, &m0[..10], false)],
                        confidence: None,
                        base_rev: 0,
                    }),
                    // Fresh Patch with base_rev: 1 succeeds cleanly -> rev 2
                    cnf_line(&CnfRecord::Patch {
                        key: "alpha/entity/tokio".into(),
                        title: None,
                        summary: Some("Verified async runtime".into()),
                        body: None,
                        clear_body: false,
                        attrs: None,
                        aliases: None,
                        evidence: vec![span_for(src0, 0, m0, &m0[..10], false)],
                        confidence: Some(0.99),
                        base_rev: 1,
                    }),
                ],
            }],
        },
    )
    .unwrap();

    assert_eq!(conflict_receipt.accepted_ops, 1);
    assert_eq!(conflict_receipt.pending_conflicts.len(), 1);
    assert_eq!(
        conflict_receipt.pending_conflicts[0].reason,
        ConflictReason::AliasTargetRevisionMismatch
    );
    assert_eq!(conflict_receipt.pending_conflicts[0].live_rev, Some(1));
    assert_eq!(conflict_receipt.status, Some(GenerationStatus::Published));
    let updated_tokio = h
        .state
        .topic_index(
            &TopicIndexRequest {
                topic: "alpha".into(),
                include_summaries: true,
                include_superseded: false,
                kind: Some(CuratedNodeKind::Entity),
                offset: 0,
                limit: 10,
            },
            SourceScope::All,
        )
        .unwrap();
    assert_eq!(updated_tokio.nodes[0].rev, 2);
}

#[cfg(feature = "vault-mcp")]
#[test]
fn vault_redacted_source_is_excluded_from_plan_index_and_rejected_at_ingest() {
    use mind_place_index::vault_archive::VaultCaptureStore;
    use mind_place_security::vault::CryptoVault;

    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security.initialize(b"synthetic-wp4-vault-secret").unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();

    let msg_vis = "Public vault note on deterministic SHA-256 verification.";
    let msg_sec = "Sensitive vault entry that owner will redact mid-run.";
    for (cid, title, text) in [
        (CONV_1, "Public Vault", msg_vis),
        (CONV_2, "Secret Vault", msg_sec),
    ] {
        archive
            .save(
                serde_json::from_value::<Capture>(json!({
                    "schema_version": 1,
                    "provider": "chatgpt",
                    "conversation_id": cid,
                    "source_url": format!("https://chatgpt.com/c/{cid}"),
                    "title": title,
                    "captured_at": "2026-11-28T10:00:00Z",
                    "capture_method": "manual-dom",
                    "completeness": "partial",
                    "warnings": [],
                    "messages": [{
                        "id": format!("m-{cid}"),
                        "role": "user",
                        "text": text,
                        "format": "plain",
                        "attachments": []
                    }]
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

    state
        .create_topic(&NewTopic {
            id: "topic:v1:vault-wp4",
            slug: "vault-wp4",
            name: "Vault WP4",
            parent_topic_id: None,
            is_project: false,
            work_status: None,
            description: None,
        })
        .unwrap();
    for (idx, src) in [&s1, &s2].into_iter().enumerate() {
        state
            .add_topic_membership(&NewTopicMembership {
                id: &format!("tm:v1:v-{idx}"),
                topic_id: "topic:v1:vault-wp4",
                member_kind: TopicMemberKind::Source,
                member_id: src,
                role: TopicMemberRole::Member,
                asserted_by: AssertionSource::User,
                epistemic_origin: "explicit",
                evidence_source_ref: Some(src),
                evidence_locator: None,
                confidence: None,
            })
            .unwrap();
    }

    let core = IntegrationCore::new_vault(&archive, &index, &security);
    // Plan generated before redaction contains both shards.
    let stale_plan = build_curation_plan(
        &core,
        &state,
        &CurationPlanRequest {
            topic: "vault-wp4".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 1,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut mind_place_index::AuthorityVisibility(&state),
        None,
    )
    .unwrap();
    assert_eq!(stale_plan.shards.len(), 2);

    let reader = ClientAuthority::new(&state, &security)
        .issue("Vault Reader", &[ClientCapability::Read])
        .unwrap();
    ClientAuthority::new(&state, &security)
        .grant_read_sources(&reader.client.id, &[s1.clone(), s2.clone()])
        .unwrap();

    // Owner redacts `s2` before workers finish submitting!
    let admin = ClientAuthority::new(&state, &security)
        .issue("Vault Admin", &[ClientCapability::Admin])
        .unwrap();
    let admin_hash = {
        use sha2::{Digest, Sha256};
        format!("{:x}", Sha256::digest(admin.credential().as_bytes()))
    };
    state
        .redact_source(&admin_hash, &s2, "Redacted prior to curation ingest")
        .unwrap();

    let vis_shard = stale_plan
        .shards
        .iter()
        .find(|sh| sh.slices[0].source_id == s1)
        .unwrap();
    let sec_shard = stale_plan
        .shards
        .iter()
        .find(|sh| sh.slices[0].source_id == s2)
        .unwrap();

    let ingest_receipt = ingest_curation_submissions(
        &core,
        &state,
        &CurationIngestRequest {
            plan: stale_plan.clone(),
            generation_id: "gen:v1:vault-redact".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: true,
            caller_scope: None,
            submissions: vec![
                CurationSubmission {
                    shard_id: vis_shard.shard_id.clone(),
                    lines: vec![cnf_line(&CnfRecord::Upsert {
                        key: "vault-wp4/fact/public".into(),
                        kind: CuratedNodeKind::Fact,
                        title: "Public Vault Fact".into(),
                        summary: "Verified".into(),
                        body: None,
                        attrs: BTreeMap::new(),
                        aliases: vec![],
                        evidence: vec![span_for(&s1, 0, msg_vis, &msg_vis[..12], false)],
                        confidence: None,
                        base_rev: 0,
                    })],
                },
                CurationSubmission {
                    shard_id: sec_shard.shard_id.clone(),
                    lines: vec![cnf_line(&CnfRecord::Upsert {
                        key: "vault-wp4/fact/secret".into(),
                        kind: CuratedNodeKind::Fact,
                        title: "Secret Vault Fact".into(),
                        summary: "Must reject".into(),
                        body: None,
                        attrs: BTreeMap::new(),
                        aliases: vec![],
                        evidence: vec![span_for(&s2, 0, msg_sec, &msg_sec[..12], false)],
                        confidence: None,
                        base_rev: 0,
                    })],
                },
            ],
        },
    )
    .unwrap();

    assert_eq!(ingest_receipt.accepted_ops, 1);
    assert_eq!(ingest_receipt.rejected_items.len(), 1);
    assert_eq!(
        ingest_receipt.rejected_items[0].reason,
        RejectionReason::RedactedSource
    );
    assert_eq!(ingest_receipt.coverage.total_sources, 1);
    assert_eq!(ingest_receipt.coverage.covered_sources, 1);

    // Credentialed client previously granted BOTH s1 and s2 still never learns s2 exists
    // in `curation_plan` or `topic_index` (and stale index is automatically pruned cleanly).
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let plan_after = mcp::dispatch(
        &core,
        &state,
        mcp::Tier::Local,
        reader.credential(),
        json!({
            "jsonrpc": "2.0",
            "id": 99,
            "method": "tools/call",
            "params": {
                "_meta": meta,
                "name": "curation_plan",
                "arguments": {
                    "topic": "vault-wp4",
                    "include_covered": true
                }
            }
        }),
        mcp::MODERN,
        Some("tools/call"),
        Some("curation_plan"),
    );
    assert_eq!(plan_after.status, 200);
    let body = plan_after.body.unwrap();
    assert_eq!(
        body["result"]["structuredContent"]["total_topic_sources"],
        1
    );
    assert!(!body.to_string().contains(&s2));
}

#[test]
fn rejects_forged_plan_scope_mismatch_and_worker_auto_publish() {
    let msg1 = "Scoped client authorized conversation about deterministic indexing.";
    let msg2 = "Second ungranted conversation with confidential details.";
    let (h, sources) = LegacyHarness::new(&[
        (CONV_1, "Scoped Auth", vec![msg1]),
        (CONV_2, "Ungranted Auth", vec![msg2]),
    ]);
    let s1 = &sources[0];
    let s2 = &sources[1];
    let core = h.core();

    let scope_a = vec![s1.clone()];
    let scope_ab = vec![s1.clone(), s2.clone()];

    // Genuine plan issued to Client A (grant = [s1]).
    let plan_a = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 10,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        Some(&scope_a),
    )
    .unwrap();
    assert_eq!(plan_a.shards.len(), 1);
    assert!(plan_a.scope_digest.is_some());
    assert!(plan_a.plan_mac.starts_with("hmac-sha256:"));

    let shard_id = plan_a.shards[0].shard_id.clone();
    let valid_line_s1 = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/scoped-ok".into(),
        kind: CuratedNodeKind::Fact,
        title: "Scoped Fact".into(),
        summary: "Derived from granted s1".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(s1, 0, msg1, &msg1[..13], false)],
        confidence: Some(0.95),
        base_rev: 0,
    });
    let rogue_line_s2 = cnf_line(&CnfRecord::Upsert {
        key: "alpha/fact/forged-s2".into(),
        kind: CuratedNodeKind::Fact,
        title: "Forged S2 Fact".into(),
        summary: "Altered slice bypass attempt".into(),
        body: None,
        attrs: BTreeMap::new(),
        aliases: vec![],
        evidence: vec![span_for(s2, 0, msg2, &msg2[..12], false)],
        confidence: None,
        base_rev: 0,
    });

    // 1. Forged plan: attacker expands slice / adds s2 and recomputes BOTH `plan_sha256` and `run_id`,
    //    keeping `plan_mac` (or using a fake MAC). Must fail closed with AccessDenied.
    let plan_ab = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 10,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        Some(&scope_ab),
    )
    .unwrap();
    let mut forged = plan_a.clone();
    forged.shards = plan_ab.shards.clone();
    forged.plan_sha256 = compute_plan_sha256(
        &forged.topic_id,
        &forged.topic_slug,
        forged.profile,
        &forged.shards,
    );
    forged.run_id = format!("run:v1:{}", &forged.plan_sha256[..24]);
    let forged_err = ingest_curation_submissions(
        &core,
        &h.state,
        &CurationIngestRequest {
            plan: forged.clone(),
            generation_id: "gen:v1:forged-rehash".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: false,
            caller_scope: Some(scope_a.clone()),
            submissions: vec![CurationSubmission {
                shard_id: forged.shards[0].shard_id.clone(),
                lines: vec![rogue_line_s2.clone()],
            }],
        },
    )
    .unwrap_err();
    assert!(matches!(forged_err, IntegrationError::AccessDenied));

    let mut fake_mac = forged;
    fake_mac.plan_mac = format!("hmac-sha256:{}", "f".repeat(64));
    assert!(matches!(
        ingest_curation_submissions(
            &core,
            &h.state,
            &CurationIngestRequest {
                plan: fake_mac,
                generation_id: "gen:v1:forged-mac".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("claude-sonnet-4".into()),
                base_generation_id: None,
                publish: false,
                caller_scope: Some(scope_a.clone()),
                submissions: vec![CurationSubmission {
                    shard_id: shard_id.clone(),
                    lines: vec![valid_line_s1.clone()],
                }],
            },
        ),
        Err(IntegrationError::AccessDenied)
    ));

    // 2. Owner plan (unscoped) replayed by scoped Client A must fail closed.
    let owner_plan = build_curation_plan(
        &core,
        &h.state,
        &CurationPlanRequest {
            topic: "alpha".into(),
            source_ids: None,
            include_covered: false,
            profile: Some(CurationProfile::Brief),
            max_msgs_per_shard: 10,
            max_chars_per_shard: 32_000,
            max_shards: 64,
            proposal: None,
        },
        &mut || Ok(()),
        &mut |_: &str| Ok(true),
        None,
    )
    .unwrap();
    assert!(owner_plan.scope_digest.is_none());
    assert!(matches!(
        ingest_curation_submissions(
            &core,
            &h.state,
            &CurationIngestRequest {
                plan: owner_plan,
                generation_id: "gen:v1:owner-replay".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("claude-sonnet-4".into()),
                base_generation_id: None,
                publish: false,
                caller_scope: Some(scope_a.clone()),
                submissions: vec![CurationSubmission {
                    shard_id: shard_id.clone(),
                    lines: vec![valid_line_s1.clone()],
                }],
            },
        ),
        Err(IntegrationError::AccessDenied)
    ));

    // 3. Plan issued for Client B ([s1, s2]) replayed by Client A ([s1], e.g. after revoke) fails closed.
    assert!(matches!(
        ingest_curation_submissions(
            &core,
            &h.state,
            &CurationIngestRequest {
                plan: plan_ab.clone(),
                generation_id: "gen:v1:cross-client-replay".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("claude-sonnet-4".into()),
                base_generation_id: None,
                publish: false,
                caller_scope: Some(scope_a.clone()),
                submissions: vec![CurationSubmission {
                    shard_id: plan_ab.shards[0].shard_id.clone(),
                    lines: vec![valid_line_s1.clone()],
                }],
            },
        ),
        Err(IntegrationError::AccessDenied)
    ));

    // 4. Scoped client cannot trigger `publish: true` even with a genuine scoped plan.
    assert!(matches!(
        ingest_curation_submissions(
            &core,
            &h.state,
            &CurationIngestRequest {
                plan: plan_a.clone(),
                generation_id: "gen:v1:worker-publish-denied".into(),
                asserted_by: AssertionSource::Model,
                model_id: Some("claude-sonnet-4".into()),
                base_generation_id: None,
                publish: true,
                caller_scope: Some(scope_a.clone()),
                submissions: vec![CurationSubmission {
                    shard_id: shard_id.clone(),
                    lines: vec![valid_line_s1.clone()],
                }],
            },
        ),
        Err(IntegrationError::AccessDenied)
    ));

    // Zero generations created by any of the rejected attempts above.
    let pre_cov = h.state.topic_coverage("alpha").unwrap();
    assert_eq!(pre_cov.covered_sources, 0);
    assert_eq!(pre_cov.published_nodes, 0);

    // 5. Reopen StateStore from disk: HMAC key persists, valid scoped ingest stages cleanly
    //    (scoped client sees only granted source counts), then explicit owner publish commits.
    let reopened_state = StateStore::open(h.state.path()).unwrap();
    let staged = ingest_curation_submissions(
        &core,
        &reopened_state,
        &CurationIngestRequest {
            plan: plan_a,
            generation_id: "gen:v1:scoped-staged".into(),
            asserted_by: AssertionSource::Model,
            model_id: Some("claude-sonnet-4".into()),
            base_generation_id: None,
            publish: false,
            caller_scope: Some(scope_a),
            submissions: vec![CurationSubmission {
                shard_id,
                lines: vec![valid_line_s1],
            }],
        },
    )
    .unwrap();
    assert_eq!(staged.status, Some(GenerationStatus::Staged));
    assert_eq!(staged.accepted_ops, 1);
    assert_eq!(staged.coverage.total_sources, 1);
    assert_eq!(staged.coverage.covered_sources, 0);

    reopened_state
        .publish_generation(staged.generation_id.as_deref().unwrap())
        .unwrap();
    let post_cov = reopened_state.topic_coverage("alpha").unwrap();
    assert_eq!(post_cov.total_sources, 2);
    assert_eq!(post_cov.covered_sources, 1);
}

/// `tools/list` over MCP for `credential`, in both the modern and the legacy
/// handshake shapes. Returns the advertised tool names per shape.
fn listed_tools(h: &LegacyHarness, credential: &str) -> Vec<Vec<String>> {
    let core = h.core();
    [true, false]
        .into_iter()
        .map(|modern| {
            let reply = if modern {
                mcp::dispatch(
                    &core,
                    &h.state,
                    mcp::Tier::Local,
                    credential,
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
                    &h.state,
                    mcp::Tier::Local,
                    credential,
                    json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
                    mcp::CLAUDE_LEGACY,
                    None,
                    None,
                )
            };
            assert_eq!(reply.status, 200, "{:?}", reply.body);
            reply.body.unwrap()["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .map(|t| t["name"].as_str().unwrap().to_owned())
                .collect()
        })
        .collect()
}

/// MP-R1-WP08 step 0: the ephemeral hosted-tunnel credential can never be
/// given curation write authority, so the write catalog never opens for it.
/// Deterministic: no threads, sleeps or timing assumptions.
#[test]
fn hosted_tunnel_client_cannot_receive_a_curation_grant() {
    const TOPIC: &str = "topic:v1:alpha";
    let (h, sids) = LegacyHarness::new(&[(CONV_1, "Gateway", vec!["gateway rate limiting"])]);
    let owner = ClientAuthority::new(&h.state, &h.security);

    let tunnel = owner.issue_ephemeral_hosted_tunnel().unwrap();
    owner.grant_read_sources(&tunnel.client.id, &sids).unwrap();
    let revision_before = h.state.client_policy_revision(&tunnel.client.id).unwrap();

    // Rejected with the same error `issue()` uses for the reserved name, and
    // repeat attempts behave identically (no partial state from the first).
    for _ in 0..2 {
        assert!(matches!(
            owner.grant_curation_topic(&tunnel.client.id, TOPIC),
            Err(IntegrationError::Authority(
                mind_place_state::StateError::InvalidValue
            ))
        ));
    }
    // No grant row was stored and the client's policy did not move.
    assert!(owner.curation_topics(&tunnel.client.id).unwrap().is_empty());
    assert!(h
        .state
        .client_curation_topics(&tunnel.client.id)
        .unwrap()
        .is_empty());
    assert_eq!(
        h.state.client_policy_revision(&tunnel.client.id).unwrap(),
        revision_before
    );
    // The MCP catalog for the tunnel credential stays read-only.
    for tools in listed_tools(&h, tunnel.credential()) {
        assert_eq!(tools.len(), 8, "tunnel must see the read-only catalog");
        assert!(!tools.contains(&"curation_submit".to_owned()));
        assert!(!tools.contains(&"node_patch".to_owned()));
    }

    // An unknown client id fails closed rather than being granted.
    assert!(owner
        .grant_curation_topic(
            "client:v1:000000000000000000000000000000000000000000000000",
            TOPIC
        )
        .is_err());

    // An ordinary local key needs no grant (Amendment A): the owner API
    // creates no row for anyone, and the write tools are already listed.
    let worker = owner
        .issue("Worker Agent", &[ClientCapability::Read])
        .unwrap();
    assert!(matches!(
        owner.grant_curation_topic(&worker.client.id, TOPIC),
        Err(IntegrationError::Authority(
            mind_place_state::StateError::InvalidValue
        ))
    ));
    assert!(owner.curation_topics(&worker.client.id).unwrap().is_empty());
    for tools in listed_tools(&h, worker.credential()) {
        assert_eq!(tools.len(), 11);
        assert!(tools.contains(&"curation_submit".to_owned()));
        assert!(tools.contains(&"node_patch".to_owned()));
    }
}
