//! MP-R1-WP08 step 2a: the explicit tier on `mcp::dispatch` (MP-ADR-018 D5,
//! T12). Synthetic data only, deterministic, no timing. The cloud tier here is
//! driven by a test authenticator; the real gateway token store arrives in a
//! later step. Tool counts are never hard-coded: expectations are derived from
//! `mcp::catalog()` and `write_tool_catalog()`.
use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::{conversation_source_id, IndexStore};
use mind_place_integration::{
    mcp::{self, CloudAuthenticator, CloudPrincipal, Tier},
    write_tool_catalog, ClientAuthority, IntegrationCore, IssuedClient,
};
use mind_place_security::SecurityGate;
use mind_place_state::{
    AssertionSource, ClientCapability, NewTopic, NewTopicMembership, StateStore, TopicMemberKind,
    TopicMemberRole,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

const CONV: &str = "33333333-3333-4333-8333-333333333333";
const TOPIC: &str = "topic:v1:alpha";
const MSG: &str = "Cloud tier message about gateway rate limiting and refresh rotation.";

/// Maps `cloud:<mpc credential>` to the backing client's credential hash, the
/// way the gateway token store maps an access token to its client. It would
/// also happily map a raw `mpc_v1_` bearer, so the dispatch-level refusal of
/// local credentials on the cloud tier is what the tests observe.
struct TestAuthenticator;
impl CloudAuthenticator for TestAuthenticator {
    fn resolve(&self, bearer: &str) -> Option<CloudPrincipal> {
        let credential = bearer.strip_prefix("cloud:").unwrap_or(bearer);
        Some(CloudPrincipal::new(format!(
            "{:x}",
            Sha256::digest(credential.as_bytes())
        )))
    }
}

struct Harness {
    _dir: tempfile::TempDir,
    archive: ArchiveStore,
    state: StateStore,
    index: IndexStore,
    security: SecurityGate,
    source: String,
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
        Self {
            _dir: dir,
            archive,
            state,
            index,
            security,
            source,
        }
    }

    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }

    fn owner(&self) -> ClientAuthority<'_> {
        ClientAuthority::new(&self.state, &self.security)
    }

    /// A read client granted the one source and the owner's per-topic
    /// curation grant: the strongest grant set a client can hold.
    fn curator(&self) -> IssuedClient {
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

    fn tool_names(&self, tier: Tier<'_>, bearer: &str, modern: bool) -> BTreeSet<String> {
        let reply = self.call(tier, bearer, modern, "tools/list", json!({}));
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

fn write_names() -> BTreeSet<String> {
    write_tool_catalog()
        .into_iter()
        .map(|t| t.name.as_str().to_owned())
        .collect()
}

fn cloud_bearer(client: &IssuedClient) -> String {
    format!("cloud:{}", client.credential())
}

#[test]
fn cloud_tier_lists_only_the_read_catalog_even_with_a_curation_grant() {
    let h = Harness::new();
    let curator = h.curator();
    let auth = TestAuthenticator;
    assert!(!write_names().is_empty());
    assert!(read_names().is_disjoint(&write_names()));
    for modern in [true, false] {
        // Local tier: unchanged, the grant opens the write catalog.
        let local = h.tool_names(Tier::Local, curator.credential(), modern);
        let expected_local: BTreeSet<_> = read_names().union(&write_names()).cloned().collect();
        assert_eq!(local, expected_local, "local tier must be unchanged");
        // Cloud tier: same client, same grant, read catalog only.
        let cloud = h.tool_names(Tier::Cloud(&auth), &cloud_bearer(&curator), modern);
        assert_eq!(cloud, read_names());
        assert!(cloud.is_disjoint(&write_names()));
    }
}

#[test]
fn cloud_tier_refuses_write_tools_before_any_authority_lookup_and_changes_nothing() {
    let h = Harness::new();
    let curator = h.curator();
    let auth = TestAuthenticator;

    // A real run, planned on the local tier, so a write would otherwise land.
    let plan = h.call(
        Tier::Local,
        curator.credential(),
        true,
        "tools/call",
        json!({"name":"curation_plan","arguments":{"topic":"alpha","include_covered":false}}),
    );
    assert_eq!(plan.status, 200, "{:?}", plan.body);
    let plan = plan.body.unwrap()["result"]["structuredContent"].clone();
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    let shard_id = plan["shards"][0]["shard_id"].as_str().unwrap().to_owned();
    let submit = json!({"run_id": run_id, "shard_id": shard_id, "records": []});

    let audit_before = h.audit_len(&curator.client.id);
    for modern in [true, false] {
        for tool in write_names() {
            for bearer in [
                cloud_bearer(&curator),
                // Unknown and malformed bearers get the same refusal: the
                // decision is taken before the bearer is even resolved.
                "cloud:not-a-credential".to_owned(),
                String::new(),
            ] {
                let reply = h.call(
                    Tier::Cloud(&auth),
                    &bearer,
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
    assert_eq!(h.audit_len(&curator.client.id), audit_before);
    // Nothing was staged: the run still has no generation and no records.
    let snapshot = h
        .state
        .staged_run_snapshot(&curator.client.id, &run_id)
        .unwrap();
    assert!(snapshot.generation.is_none());
    assert!(snapshot.records.is_empty());
    // The local tier for the same client is unaffected: the run is still
    // registered for writes there.
    assert!(h
        .state
        .load_curation_run(&curator.client.id, &run_id)
        .unwrap()
        .is_some());
}

#[test]
fn cloud_tier_refuses_local_credentials_and_unknown_or_revoked_principals() {
    let h = Harness::new();
    let curator = h.curator();
    let auth = TestAuthenticator;
    for modern in [true, false] {
        // The test authenticator WOULD resolve a raw mpc_v1_ credential; the
        // tier refuses it first (T12).
        let local_bearer = h.call(
            Tier::Cloud(&auth),
            curator.credential(),
            modern,
            "tools/list",
            json!({}),
        );
        assert_eq!(local_bearer.status, 401);
        let unknown = h.call(
            Tier::Cloud(&auth),
            "cloud:unknown",
            modern,
            "tools/list",
            json!({}),
        );
        assert_eq!(unknown.status, 401);
    }
    h.owner().revoke(&curator.client.id).unwrap();
    let revoked = h.call(
        Tier::Cloud(&auth),
        &cloud_bearer(&curator),
        true,
        "tools/list",
        json!({}),
    );
    assert_eq!(revoked.status, 401);
}

#[test]
fn cloud_tier_reads_through_the_untrusted_data_envelope_and_never_enables_writes() {
    let h = Harness::new();
    let curator = h.curator();
    let auth = TestAuthenticator;
    for modern in [true, false] {
        let search = h.call(
            Tier::Cloud(&auth),
            &cloud_bearer(&curator),
            modern,
            "tools/call",
            json!({"name":"memory_search","arguments":{"queries":["rate limiting"]}}),
        );
        assert_eq!(search.status, 200, "{:?}", search.body);
        let result = search.body.unwrap()["result"].clone();
        // MP-SEC-11: structured content and text both carry the envelope.
        assert_eq!(
            result["structuredContent"]["_mp_boundary"]["content_origin"],
            "archived_capture"
        );
        assert!(result["content"][0]["text"]
            .as_str()
            .unwrap()
            .contains("_mp_boundary"));
    }

    // A plan issued over the cloud tier is a read; it must not register the
    // run for writes, so the cloud tier can never open a write run.
    let plan = h.call(
        Tier::Cloud(&auth),
        &cloud_bearer(&curator),
        true,
        "tools/call",
        json!({"name":"curation_plan","arguments":{"topic":"alpha","include_covered":false}}),
    );
    assert_eq!(plan.status, 200, "{:?}", plan.body);
    let plan = plan.body.unwrap()["result"]["structuredContent"].clone();
    let run_id = plan["run_id"].as_str().unwrap().to_owned();
    assert!(h
        .state
        .load_curation_run(&curator.client.id, &run_id)
        .unwrap()
        .is_none());
}
