#![cfg(feature = "vault-mcp")]
//! Synthetic-only MP-9B transport core regression: keyed authority and epoch.
use mind_place_archive::Capture;
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_integration::{mcp, ClientAuthority, IntegrationCore};
use mind_place_security::{vault::CryptoVault, SecurityGate};
use mind_place_state::ClientCapability;
use serde_json::json;

#[test]
fn vaulted_mcp_read_is_keyed_authorized_and_revoked_on_lock() {
    let temp = tempfile::tempdir().unwrap();
    let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
    security.initialize(b"synthetic-vault-mcp-secret").unwrap();
    let lease = security.require_unlocked().unwrap();
    let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
    let root = temp.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
    let capture: Capture = serde_json::from_value(json!({
        "schema_version": 1,
        "provider": "chatgpt",
        "conversation_id": "123e4567-e89b-12d3-a456-426614174000",
        "source_url": "https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000",
        "title": "Synthetic MCP",
        "captured_at": "2026-10-26T03:00:00Z",
        "capture_method": "manual-dom",
        "completeness": "partial",
        "warnings": [],
        "messages": [{
            "id": "synthetic-1",
            "role": "user",
            "text": "luminous vault example",
            "format": "plain",
            "attachments": []
        }]
    }))
    .unwrap();
    archive.save(capture).unwrap();
    let authority = archive.open_state_store().unwrap();
    let index = archive.open_index_store().unwrap();
    index
        .sync_vault_with_check(&archive, &authority, || Ok(()))
        .unwrap();
    let grant = ClientAuthority::new(&authority, &security)
        .issue_ephemeral_hosted_tunnel()
        .unwrap();
    // Default deny: a grant-scoped client (the hosted tunnel) reads only the
    // source the owner grants it.
    let luminous = index
        .retrieve(&mind_place_index::RetrievalRequest {
            queries: vec![mind_place_index::QueryTerm::Text("luminous".into())],
            limit: 5,
            ..Default::default()
        })
        .unwrap()
        .hits[0]
        .source_id
        .clone();
    ClientAuthority::new(&authority, &security)
        .grant_read_sources(&grant.client.id, &[luminous])
        .unwrap();
    let credential = grant.credential();
    let core = IntegrationCore::new_vault(&archive, &index, &security);
    let request = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/call",
        "params": {
            "name": "memory_search",
            "arguments": {"queries": ["luminous"], "limit": 10},
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": mcp::MODERN,
                "io.modelcontextprotocol/clientCapabilities": {}
            }
        }
    });
    let reply = mcp::dispatch(
        &core,
        &authority,
        mcp::Tier::Local,
        credential,
        request.clone(),
        mcp::MODERN,
        Some("tools/call"),
        Some("memory_search"),
    );
    assert_eq!(
        reply.status, 200,
        "vault search must authorize a live grant"
    );
    assert!(reply.body.unwrap().to_string().contains("Synthetic MCP"));
    assert!(!std::fs::read(root.join("state.sqlite3"))
        .unwrap()
        .starts_with(b"SQLite format 3\0"));
    let unauthorized = mcp::dispatch(
        &core,
        &authority,
        mcp::Tier::Local,
        "mpc_v1_invalid",
        request.clone(),
        mcp::MODERN,
        Some("tools/call"),
        Some("memory_search"),
    );
    assert_eq!(unauthorized.status, 401);
    ClientAuthority::new(&authority, &security)
        .revoke(&grant.client.id)
        .unwrap();
    let revoked = mcp::dispatch(
        &core,
        &authority,
        mcp::Tier::Local,
        credential,
        request.clone(),
        mcp::MODERN,
        Some("tools/call"),
        Some("memory_search"),
    );
    assert_eq!(revoked.status, 401);
    security.lock();
    let locked = mcp::dispatch(
        &core,
        &authority,
        mcp::Tier::Local,
        credential,
        request,
        mcp::MODERN,
        Some("tools/call"),
        Some("memory_search"),
    );
    assert_ne!(locked.status, 200);
    assert!(archive.open_state_store().is_err());
}

mod mp9c_privacy {
    use super::*;
    use mind_place_index::{QueryTerm, RetrievalRequest};
    use mind_place_integration::{
        sha256_span_digest, IntegrationError, ToolBatch, ToolCall, ToolName,
    };
    use mind_place_state::{
        AssertionSource, CnfRecord, CuratedNodeKind, EvidenceSpan, NewTopic, NewTopicMembership,
        TopicMemberKind, TopicMemberRole,
    };
    use sha2::Digest;
    use std::{sync::mpsc, thread, time::Duration};

    const SECRET_ID: &str = "123e4567-e89b-12d3-a456-426614174001";
    const KEPT_ID: &str = "123e4567-e89b-12d3-a456-426614174002";

    struct Rig {
        _temp: tempfile::TempDir,
        security: SecurityGate,
        archive: VaultCaptureStore,
        index: mind_place_index::IndexStore,
        /// A grant-scoped principal (the hosted tunnel) granted both chats.
        reader: String,
        /// An ordinary local app key with `read` and no grant (Amendment A).
        local: String,
        local_id: String,
        admin_hash: String,
        secret: String,
    }

    fn capture(id: &str, title: &str, text: &str) -> Capture {
        serde_json::from_value(json!({
            "schema_version": 1,
            "provider": "chatgpt",
            "conversation_id": id,
            "source_url": format!("https://chatgpt.com/c/{id}"),
            "title": title,
            "captured_at": "2026-10-26T03:00:00Z",
            "capture_method": "manual-dom",
            "completeness": "partial",
            "warnings": [],
            "messages": [{
                "id": "synthetic-1",
                "role": "user",
                "text": text,
                "format": "plain",
                "attachments": []
            }]
        }))
        .unwrap()
    }

    fn rig() -> Rig {
        let temp = tempfile::tempdir().unwrap();
        let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
        security.initialize(b"synthetic-vault-mcp-secret").unwrap();
        let lease = security.require_unlocked().unwrap();
        let (vault, _recovery, manifest) = CryptoVault::provision(&security, lease).unwrap();
        let root = temp.path().join("vault");
        manifest.persist_new(&root).unwrap();
        let archive = VaultCaptureStore::open(&root, vault, &security, lease).unwrap();
        archive
            .save(capture(
                SECRET_ID,
                "Forgotten title",
                "violet spacecraft secret",
            ))
            .unwrap();
        archive
            .save(capture(KEPT_ID, "Kept title", "violet spacecraft kept"))
            .unwrap();
        let authority = archive.open_state_store().unwrap();
        let index = archive.open_index_store().unwrap();
        index
            .sync_vault_with_check(&archive, &authority, || Ok(()))
            .unwrap();
        let owner = ClientAuthority::new(&authority, &security);
        let issued_reader = owner.issue_ephemeral_hosted_tunnel().unwrap();
        let reader = issued_reader.credential().to_owned();
        let issued_local = owner.issue("Local app", &[ClientCapability::Read]).unwrap();
        let local = issued_local.credential().to_owned();
        let admin = owner.issue("Owner", &[ClientCapability::Admin]).unwrap();
        let admin_hash = format!("{:x}", sha2::Sha256::digest(admin.credential().as_bytes()));
        let secret = index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text("secret".into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits[0]
            .source_id
            .clone();
        let kept = index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text("kept".into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits[0]
            .source_id
            .clone();
        // Both sources are granted while visible; a later redaction still wins.
        owner
            .grant_read_sources(&issued_reader.client.id, &[secret.clone(), kept])
            .unwrap();
        Rig {
            _temp: temp,
            security,
            archive,
            index,
            reader,
            local,
            local_id: issued_local.client.id.clone(),
            admin_hash,
            secret,
        }
    }

    fn search(query: &str) -> ToolBatch {
        ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemorySearch,
                arguments: json!({"queries": [query]}),
            }],
        }
    }

    /// Stale index after a committed redaction: filtered, not an oracle.
    #[test]
    fn committed_redaction_is_filtered_and_indistinguishable_from_a_miss() {
        let r = rig();
        let state = r.archive.open_state_store().unwrap();
        state
            .redact_source(&r.admin_hash, &r.secret, "Owner redaction")
            .unwrap();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        // Index deliberately NOT resynchronized.
        let after = core
            .execute_client_batch(
                &state,
                mcp::Tier::Local,
                &r.reader,
                &search("violet spacecraft"),
            )
            .unwrap();
        let hits = after.results[0].result["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["conversation_id"], KEPT_ID);
        assert_eq!(after.results[0].result["candidate_count"], 1);
        let encoded = serde_json::to_string(&after).unwrap();
        assert!(!encoded.contains(&r.secret) && !encoded.contains("Forgotten"));
        let probed = core
            .execute_client_batch(&state, mcp::Tier::Local, &r.reader, &search("secret"))
            .unwrap();
        let missed = core
            .execute_client_batch(
                &state,
                mcp::Tier::Local,
                &r.reader,
                &search("nonexistentterm"),
            )
            .unwrap();
        assert_eq!(probed.results[0].result, missed.results[0].result);
        let named = ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemorySearch,
                arguments: json!({"queries": ["violet"], "filters": {"source_ids": [r.secret]}}),
            }],
        };
        assert!(matches!(
            core.execute_client_batch(&state, mcp::Tier::Local, &r.reader, &named),
            Err(IntegrationError::AccessDenied)
        ));
    }

    /// Amendment A §3.3: for a local key that reads every chat, a forgotten
    /// chat behaves exactly like one that never existed.
    #[test]
    fn read_all_conceals_a_forgotten_chat_exactly_like_an_unknown_one() {
        let r = rig();
        let state = r.archive.open_state_store().unwrap();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let run = |batch: &ToolBatch| {
            core.execute_client_batch(&state, mcp::Tier::Local, &r.local, batch)
        };
        let named = |source: &str| ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemorySearch,
                arguments: json!({"queries": ["violet"], "filters": {"source_ids": [source]}}),
            }],
        };
        let unknown = format!("src:v1:{}", "0".repeat(64));
        let before = run(&search("secret")).unwrap();
        let hit = before.results[0].result["hits"][0].clone();
        assert_eq!(hit["source_id"], r.secret.as_str());
        let fetch = |source: &str| ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemoryFetch,
                arguments: json!({
                    "source_id": source, "archive_id": hit["archive_id"],
                    "snapshot_id": hit["snapshot_id"], "granularity": "revision"
                }),
            }],
        };
        assert!(run(&fetch(&r.secret)).is_ok());

        state
            .redact_source(&r.admin_hash, &r.secret, "Owner redaction")
            .unwrap();
        // Index deliberately NOT resynchronized.
        let forgotten = run(&fetch(&r.secret)).unwrap_err();
        let never = run(&fetch(&unknown)).unwrap_err();
        assert_eq!(forgotten.code(), never.code());
        assert_eq!(forgotten.to_string(), never.to_string());
        assert_eq!(
            run(&named(&r.secret)).unwrap().results[0].result,
            run(&named(&unknown)).unwrap().results[0].result
        );
        assert_eq!(
            run(&search("secret")).unwrap().results[0].result,
            run(&search("nonexistentterm")).unwrap().results[0].result
        );
        let after = run(&search("violet spacecraft")).unwrap();
        assert_eq!(after.results[0].result["candidate_count"], 1);
        let encoded = serde_json::to_string(&after).unwrap();
        assert!(!encoded.contains(&r.secret) && !encoded.contains("Forgotten"));

        r.security.lock();
        assert!(matches!(
            run(&search("violet spacecraft")),
            Err(IntegrationError::Locked)
        ));
    }

    /// T7: staging under read-all cannot be used to learn that a chat was
    /// forgotten: citing it is rejected like citing an id that never existed.
    #[test]
    fn evidence_citing_a_forgotten_chat_is_rejected_like_an_unknown_source() {
        let r = rig();
        let state = r.archive.open_state_store().unwrap();
        state
            .create_topic(&NewTopic {
                id: "topic:v1:vault",
                slug: "vault",
                name: "Vault",
                parent_topic_id: None,
                is_project: false,
                work_status: None,
                description: None,
            })
            .unwrap();
        let kept = r
            .index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text("kept".into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits[0]
            .source_id
            .clone();
        for (index, source) in [&kept, &r.secret].into_iter().enumerate() {
            state
                .add_topic_membership(&NewTopicMembership {
                    id: &format!("tm:v1:{index}"),
                    topic_id: "topic:v1:vault",
                    member_kind: TopicMemberKind::Source,
                    member_id: source,
                    role: TopicMemberRole::Member,
                    asserted_by: AssertionSource::User,
                    epistemic_origin: "explicit",
                    evidence_source_ref: Some(source),
                    evidence_locator: None,
                    confidence: None,
                })
                .unwrap();
        }
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let call = |tool: &str, arguments: serde_json::Value| {
            mcp::dispatch(
                &core,
                &state,
                mcp::Tier::Local,
                &r.local,
                json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
                       "params":{"name":tool,"arguments":arguments}}),
                mcp::CLAUDE_LEGACY,
                None,
                None,
            )
        };
        let plan = call(
            "curation_plan",
            json!({"topic":"vault","max_msgs_per_shard":1,"include_covered":false}),
        );
        assert_eq!(plan.status, 200, "{:?}", plan.body);
        let plan = plan.body.unwrap()["result"]["structuredContent"].clone();
        let shards = plan["shards"].as_array().unwrap();
        assert_eq!(shards.len(), 2);
        state
            .redact_source(&r.admin_hash, &r.secret, "Owner redaction")
            .unwrap();

        let unknown = format!("src:v1:{}", "0".repeat(64));
        let line = |source: &str| {
            serde_json::to_string(&CnfRecord::Upsert {
                key: "vault/entity/probe".into(),
                kind: CuratedNodeKind::Entity,
                title: "Probe".into(),
                summary: "Probe summary".into(),
                body: None,
                attrs: Default::default(),
                aliases: vec![],
                evidence: vec![EvidenceSpan {
                    src: source.into(),
                    msg: 0,
                    span: [0, 6],
                    sha: sha256_span_digest("violet"),
                    quote: Some("violet".into()),
                }],
                confidence: Some(0.9),
                base_rev: 0,
            })
            .unwrap()
        };
        for shard in shards {
            let submit = |source: &str| {
                let reply = call(
                    "curation_submit",
                    json!({"run_id": plan["run_id"], "shard_id": shard["shard_id"],
                           "records": [line(source)]}),
                );
                let mut content =
                    reply.body.clone().unwrap()["result"]["structuredContent"].clone();
                if let Some(content) = content.as_object_mut() {
                    content.remove("_mp_boundary");
                }
                // The only permitted difference is the id the caller itself
                // supplied, echoed back in the rejection detail.
                (reply.status, content.to_string().replace(source, "<cited>"))
            };
            let forgotten = submit(&r.secret);
            let never = submit(&unknown);
            assert_eq!(forgotten, never);
            assert!(!forgotten.1.contains("edact"));
        }
        assert!(state.staged_generation_reviews(10).unwrap().is_empty());
        assert!(state
            .client_curation_topics(&r.local_id)
            .unwrap()
            .is_empty());
    }

    /// MP-7MCP-02 review P2: whether an UNGRANTED source was redacted must not
    /// be observable; ungranted ids behave exactly like unknown ones.
    #[test]
    fn redaction_of_an_ungranted_source_is_not_an_oracle() {
        let r = rig();
        let state = r.archive.open_state_store().unwrap();
        let owner = ClientAuthority::new(&state, &r.security);
        let hit = |term: &str| {
            let hit = r
                .index
                .retrieve(&RetrievalRequest {
                    queries: vec![QueryTerm::Text(term.into())],
                    limit: 5,
                    ..Default::default()
                })
                .unwrap()
                .hits[0]
                .clone();
            hit
        };
        let (secret, kept) = (hit("secret"), hit("kept"));
        // Granted to KEPT only; SECRET is ungranted.
        let narrow = owner.issue_ephemeral_hosted_tunnel().unwrap();
        owner
            .grant_read_sources(&narrow.client.id, std::slice::from_ref(&kept.source_id))
            .unwrap();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let fetch_secret = || {
            core.execute_client_batch(
                &state,
                mcp::Tier::Local,
                narrow.credential(),
                &ToolBatch {
                    calls: vec![ToolCall {
                        name: ToolName::MemoryFetch,
                        arguments: json!({
                            "source_id": secret.source_id, "archive_id": secret.archive_id,
                            "snapshot_id": secret.snapshot_id, "granularity": "revision"
                        }),
                    }],
                },
            )
        };
        let before = fetch_secret().unwrap_err();
        state
            .redact_source(&r.admin_hash, &r.secret, "Owner redaction")
            .unwrap();
        let after = fetch_secret().unwrap_err();
        assert!(matches!(
            before,
            IntegrationError::Index(mind_place_index::IndexError::InvalidQuery)
        ));
        assert_eq!(before.code(), after.code());
        assert_eq!(before.to_string(), after.to_string());
        let named = ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemorySearch,
                arguments: json!({"queries": ["violet"], "filters": {"source_ids": [secret.source_id]}}),
            }],
        };
        assert!(!matches!(
            core.execute_client_batch(&state, mcp::Tier::Local, narrow.credential(), &named),
            Err(IntegrationError::AccessDenied)
        ));
        // A redacted source can never be granted afterwards.
        assert!(owner
            .grant_read_sources(&narrow.client.id, std::slice::from_ref(&secret.source_id))
            .is_err());
    }

    /// MP-9C review P1: a stale hidden row must not displace the visible hit at
    /// LIMIT nor shape ranking/counts. The credentialed read prunes the stale
    /// projection (fail closed first) and the client sees only visible rows.
    #[test]
    fn stale_hidden_row_cannot_displace_the_visible_hit_at_limit_one() {
        let r = rig();
        let state = r.archive.open_state_store().unwrap();
        state
            .redact_source(&r.admin_hash, &r.secret, "Owner redaction")
            .unwrap();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        // Whatever the raw ranking, the stale index still holds the secret.
        assert!(r
            .index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text("violet".into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits
            .iter()
            .any(|hit| hit.source_id == r.secret));
        let limited = ToolBatch {
            calls: vec![ToolCall {
                name: ToolName::MemorySearch,
                arguments: json!({"queries": ["violet"], "limit": 1}),
            }],
        };
        let response = core
            .execute_client_batch(&state, mcp::Tier::Local, &r.reader, &limited)
            .unwrap();
        let result = &response.results[0].result;
        let hits = result["hits"].as_array().unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0]["conversation_id"], KEPT_ID);
        assert_eq!(result["candidate_count"], 1);
        assert_eq!(result["truncated"], false);
        assert!(!serde_json::to_string(&response)
            .unwrap()
            .contains(&r.secret));
        // The projection was pruned, so the derived rows no longer hold it.
        assert!(r
            .index
            .retrieve(&RetrievalRequest {
                queries: vec![QueryTerm::Text("violet".into())],
                limit: 5,
                ..Default::default()
            })
            .unwrap()
            .hits
            .iter()
            .all(|hit| hit.source_id != r.secret));
    }

    /// Review P1, ordering A: a batch that already decided the secret source
    /// is visible holds the disclosure fence, so a concurrent redaction cannot
    /// commit until the response exists. Ordering B: afterwards nothing leaks.
    #[test]
    fn in_flight_batch_blocks_redaction_until_its_response_is_complete() {
        let r = rig();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let (decided_tx, decided_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let (redacted_tx, redacted_rx) = mpsc::channel();
        let (core_ref, archive) = (&core, &r.archive);
        thread::scope(|scope| {
            let reader = scope.spawn(move || {
                let state = archive.open_state_store().unwrap();
                let mut paused = false;
                core_ref.execute_batch_visible(
                    &search("violet spacecraft"),
                    || Ok(()),
                    &mut |source_id: &str| {
                        let visible = !state.source_is_redacted(source_id)?;
                        if !paused {
                            paused = true;
                            decided_tx.send(()).unwrap();
                            // Bounded: a regression fails the test instead of hanging it.
                            let _ = release_rx.recv_timeout(Duration::from_secs(20));
                        }
                        Ok(visible)
                    },
                )
            });
            decided_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            let (admin, secret) = (r.admin_hash.clone(), r.secret.clone());
            let redactor = scope.spawn(move || {
                let result = archive.open_state_store().unwrap().redact_source(
                    &admin,
                    &secret,
                    "Concurrent owner redaction",
                );
                redacted_tx.send(()).unwrap();
                result
            });
            assert!(
                redacted_rx
                    .recv_timeout(Duration::from_millis(300))
                    .is_err(),
                "redaction committed while a vetted MCP batch was in flight"
            );
            release_tx.send(()).unwrap();
            let response = reader.join().unwrap().unwrap();
            // Linearized BEFORE the redaction: the pre-redaction view.
            assert_eq!(
                response.results[0].result["hits"].as_array().unwrap().len(),
                2
            );
            redacted_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            redactor.join().unwrap().unwrap();
        });
        let state = r.archive.open_state_store().unwrap();
        let later = core
            .execute_client_batch(
                &state,
                mcp::Tier::Local,
                &r.reader,
                &search("violet spacecraft"),
            )
            .unwrap();
        assert_eq!(later.results[0].result["candidate_count"], 1);
        assert!(!serde_json::to_string(&later).unwrap().contains(&r.secret));
    }

    /// Lease revocation during an in-flight batch still fails closed.
    #[test]
    fn lock_during_an_in_flight_batch_discards_the_response() {
        let r = rig();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let (decided_tx, decided_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel::<()>();
        let core_ref = &core;
        thread::scope(|scope| {
            let reader = scope.spawn(move || {
                let mut paused = false;
                core_ref.execute_batch_visible(
                    &search("violet spacecraft"),
                    || Ok(()),
                    &mut |_: &str| {
                        if !paused {
                            paused = true;
                            decided_tx.send(()).unwrap();
                            // Bounded: a regression fails the test instead of hanging it.
                            let _ = release_rx.recv_timeout(Duration::from_secs(20));
                        }
                        Ok(true)
                    },
                )
            });
            decided_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            r.security.lock();
            release_tx.send(()).unwrap();
            assert!(reader.join().unwrap().is_err());
        });
    }

    /// MP-R1-WP01 §14 Concurrency: MCP (`IntegrationCore`) and UI (`list`) reads
    /// complete cleanly without deadlock while a vault import runs concurrently.
    #[test]
    fn mcp_and_ui_reads_complete_without_deadlock_during_vault_import() {
        use mind_place_archive::historical::{
            ImportMember, ImportPoint, ImportProgress, ManifestLimits, MemberKind,
            SourceImportRequest, SourceManifest,
        };
        use mind_place_index::vault_import::VaultImportRequest;

        let r = rig();
        let export_dir = r._temp.path().join("concurrent-export");
        std::fs::create_dir_all(&export_dir).unwrap();
        let records: Vec<serde_json::Value> = (0..12)
            .map(|i| {
                let id = format!("aaaaaaaa-aaaa-4aaa-8aaa-{i:012}");
                json!({
                    "id": id,
                    "title": format!("Concurrent {i}"),
                    "create_time": 1700000000.0 + i as f64,
                    "update_time": 1700000100.0 + i as f64,
                    "current_node": "n2",
                    "mapping": {
                        "n1": {"id":"n1","parent":null,"children":["n2"],"message":{
                            "id":"m1","author":{"role":"user"},"create_time":1700000001.0,
                            "content":{"content_type":"text","parts":["violet query"]}}},
                        "n2": {"id":"n2","parent":"n1","children":[],"message":{
                            "id":"m2","author":{"role":"assistant"},"create_time":1700000002.0,
                            "content":{"content_type":"text","parts":["violet reply"]}}}
                    }
                })
            })
            .collect();
        std::fs::write(
            export_dir.join("conversations.json"),
            serde_json::to_vec(&records).unwrap(),
        )
        .unwrap();

        let lease = r.security.require_unlocked().unwrap();
        let manifest = SourceManifest::measure(&export_dir, ManifestLimits::default()).unwrap();
        let members: Vec<ImportMember> = manifest
            .candidate_members("chatgpt")
            .into_iter()
            .map(|entry| ImportMember {
                path: entry.path.clone(),
                kind: MemberKind::for_member("chatgpt", &entry.path).unwrap(),
            })
            .collect();
        let cap = r
            .security
            .authorize_import_session(
                lease,
                b"synthetic-vault-mcp-secret",
                "chatgpt",
                &export_dir,
                *manifest.sha256(),
                Duration::from_secs(300),
            )
            .unwrap();

        struct AnnounceFirstItem(mpsc::Sender<()>);
        impl ImportProgress for AnnounceFirstItem {
            fn checkpoint(&self, point: ImportPoint) -> mind_place_archive::Result<()> {
                if point == (ImportPoint::AfterItem { seq: 0 }) {
                    let _ = self.0.send(());
                }
                Ok(())
            }
        }

        let (started_tx, started_rx) = mpsc::channel();
        let core = IntegrationCore::new_vault(&r.archive, &r.index, &r.security);
        let state = r.archive.open_state_store().unwrap();
        thread::scope(|scope| {
            let importer = scope.spawn(|| {
                let mut src = SourceImportRequest::new(&r.security, lease, &cap, &members);
                let hook = AnnounceFirstItem(started_tx);
                src.progress = &hook;
                let mut req = VaultImportRequest::new(src);
                req.disk_space_factor = 1;
                r.archive.import_authorized_source(&req).unwrap()
            });
            started_rx.recv_timeout(Duration::from_secs(30)).unwrap();
            for _ in 0..5 {
                assert!(r.archive.list("").is_ok());
                assert!(r
                    .archive
                    .read(&mind_place_archive::archive_id("chatgpt", KEPT_ID), None)
                    .is_ok());
                let mcp_res = core
                    .execute_client_batch(
                        &state,
                        mcp::Tier::Local,
                        &r.reader,
                        &search("violet spacecraft"),
                    )
                    .unwrap();
                assert_eq!(mcp_res.results[0].result["candidate_count"], 2);
            }
            let receipt = importer.join().unwrap();
            assert_eq!(receipt.projected, 12);
        });
    }
}
