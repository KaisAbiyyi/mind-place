#![cfg(feature = "vault-mcp")]
//! MP-R1-WP09.5 Part E: synthetic from-scratch rehearsal of the owner's Gate L
//! chain on a fresh encrypted vault: live browser captures of ChatGPT, Claude
//! and Gemini (Claude and Gemini as `automatic-dom` revisions carrying a safe
//! inline PNG) -> the reader decrypts the image -> the post-capture incremental
//! index sync makes every provider searchable over MCP without a manual
//! rebuild -> a local agent proposes a topic from those chats, stages curated
//! notes with evidence, and the owner publishes them.
//! Synthetic data only; this is not evidence about a real browser or client.
use mind_place_archive::Capture;
use mind_place_index::{conversation_source_id, vault_archive::VaultCaptureStore, IndexStore};
use mind_place_integration::{
    extract_char_span, mcp, sha256_span_digest, ClientAuthority, IntegrationCore,
};
use mind_place_security::{vault::CryptoVault, SecurityGate};
use mind_place_state::{ClientCapability, CnfRecord, CuratedNodeKind, EvidenceSpan, StateStore};
use serde_json::{json, Value};
use std::collections::BTreeMap;

const PNG_1X1: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==";

struct Chat {
    provider: &'static str,
    conversation_id: &'static str,
    source_url: &'static str,
    method: &'static str,
    text: &'static str,
}

const CHATS: [Chat; 3] = [
    Chat {
        provider: "chatgpt",
        conversation_id: "11111111-1111-4111-8111-111111111111",
        source_url: "https://chatgpt.com/c/11111111-1111-4111-8111-111111111111",
        method: "manual-dom",
        text: "Harbourcrane rehearsal note about tidal berth windows.",
    },
    Chat {
        provider: "claude",
        conversation_id: "22222222-2222-4222-8222-222222222222",
        source_url: "https://claude.ai/chat/22222222-2222-4222-8222-222222222222",
        method: "automatic-dom",
        text: "Harbourcrane rehearsal note about pilot boarding ladders.",
    },
    Chat {
        provider: "gemini",
        conversation_id: "AbCd1234efGh5678",
        source_url: "https://gemini.google.com/app/AbCd1234efGh5678",
        method: "automatic-dom",
        text: "Harbourcrane rehearsal note about fog signal mirrors.",
    },
];

fn live_capture(chat: &Chat) -> Capture {
    let attachments = if chat.provider == "chatgpt" {
        json!([])
    } else {
        json!([{
            "id": "attachment-1",
            "name": "chart.png",
            "mime_type": "image/png",
            "data_url": format!("data:image/png;base64,{PNG_1X1}"),
        }])
    };
    serde_json::from_value(json!({
        "schema_version": 1,
        "provider": chat.provider,
        "conversation_id": chat.conversation_id,
        "source_url": chat.source_url,
        "title": format!("Synthetic {} rehearsal", chat.provider),
        "captured_at": "2026-12-15T03:00:00Z",
        "capture_method": chat.method,
        "completeness": "partial",
        "warnings": [],
        "messages": [{
            "id": format!("{}:user:fp-00000001", chat.provider),
            "role": "user",
            "text": chat.text,
            "format": "plain",
            "attachments": attachments
        }]
    }))
    .unwrap()
}

fn call(
    archive: &VaultCaptureStore,
    index: &IndexStore,
    state: &StateStore,
    security: &SecurityGate,
    credential: &str,
    tool: &str,
    arguments: Value,
) -> Value {
    let core = IntegrationCore::new_vault(archive, index, security);
    let reply = mcp::dispatch(
        &core,
        state,
        mcp::Tier::Local,
        credential,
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
    );
    assert_eq!(reply.status, 200, "{tool}: {:?}", reply.body);
    reply.body.unwrap()["result"]["structuredContent"].clone()
}

fn upsert(key: &str, title: &str, source: &str, text: &str) -> String {
    let needle = &text[..12];
    let end = needle.chars().count() as i64;
    let extracted = extract_char_span(text, 0, end).unwrap();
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
            span: [0, end],
            sha: sha256_span_digest(extracted),
            quote: Some(extracted.to_owned()),
        }],
        confidence: Some(0.9),
        base_rev: 0,
    })
    .unwrap()
}

#[test]
fn fresh_vault_capture_search_curate_publish_across_three_providers() {
    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security
        .initialize(b"synthetic-wp09-5-rehearsal-secret")
        .unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
    let state = archive.open_state_store().unwrap();
    let index = archive.open_index_store().unwrap();

    // 1. Live captures, each followed by the same incremental sync the desktop
    //    runs after a browser capture commits a new revision (no rebuild).
    let mut sources = Vec::new();
    for chat in &CHATS {
        let receipt = archive.save(live_capture(chat)).unwrap();
        assert!(!receipt.unchanged);
        index
            .sync_vault_with_check(&archive, &state, || {
                security
                    .validate_lease(lease)
                    .map_err(|_| mind_place_index::IndexError::Revoked)
            })
            .unwrap();
        // 2. The reader decrypts the captured image of Claude and Gemini.
        let loaded = archive.read(&receipt.id, None).unwrap();
        assert_eq!(loaded.capture.capture_method, chat.method);
        if let Some(attachment) = loaded.capture.messages[0].attachments.first() {
            assert!(attachment.data_url.is_none());
            let asset = archive
                .asset(&receipt.id, attachment.asset_path.as_deref().unwrap())
                .unwrap();
            assert_eq!(asset.data_url, format!("data:image/png;base64,{PNG_1X1}"));
        }
        sources.push(conversation_source_id(chat.provider, chat.conversation_id).unwrap());
    }

    // 3. A local agent key finds all three providers through MCP search.
    let agent = ClientAuthority::new(&state, &security)
        .issue("Rehearsal Agent", &[ClientCapability::Read])
        .unwrap();
    ClientAuthority::new(&state, &security)
        .grant_read_sources(&agent.client.id, &sources)
        .unwrap();
    let found = call(
        &archive,
        &index,
        &state,
        &security,
        agent.credential(),
        "memory_search",
        json!({"queries": ["harbourcrane"], "limit": 10}),
    )
    .to_string();
    for chat in &CHATS {
        assert!(
            found.contains(&format!("Synthetic {} rehearsal", chat.provider)),
            "{} missing from search: {found}",
            chat.provider
        );
    }

    // 4. Topic proposal from the captured chats, staged notes, owner publish.
    let proposed = call(
        &archive,
        &index,
        &state,
        &security,
        agent.credential(),
        "topic_propose",
        json!({
            "slug": "harbour-rehearsal",
            "name": "Harbour Rehearsal",
            "description": "Synthetic capture parity rehearsal",
            "source_ids": sources,
            "max_msgs_per_shard": 1
        }),
    );
    let run_id = proposed["run_id"].as_str().unwrap().to_owned();
    let shards = proposed["shards"].as_array().unwrap().clone();
    assert_eq!(shards.len(), 3);
    let mut generation = None;
    for (n, (chat, source)) in CHATS.iter().zip(&sources).enumerate() {
        let shard = shards
            .iter()
            .find(|s| {
                s["slices"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|slice| slice["source_id"] == source.as_str())
            })
            .unwrap()["shard_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let staged = call(
            &archive,
            &index,
            &state,
            &security,
            agent.credential(),
            "curation_submit",
            json!({
                "run_id": run_id,
                "shard_id": shard,
                "records": [upsert(
                    &format!("harbour-rehearsal/entity/{}", chat.provider),
                    &format!("Rehearsal {}", chat.provider),
                    source,
                    chat.text,
                )]
            }),
        );
        assert_eq!(staged["accepted_ops"], 1, "{staged}");
        assert_eq!(staged["staged_ops_total"], n as i64 + 1);
        generation = Some(staged["generation_id"].as_str().unwrap().to_owned());
    }
    let published = state.publish_generation(&generation.unwrap()).unwrap();
    assert_eq!(published.ops_applied, 3);
    assert_eq!(published.ops_withheld, 0);
    let topics = call(
        &archive,
        &index,
        &state,
        &security,
        agent.credential(),
        "curated_topics",
        json!({}),
    );
    let list = topics["topics"].as_array().unwrap();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["topic_slug"], "harbour-rehearsal");
    assert_eq!(list[0]["active_nodes"], 3);
}
