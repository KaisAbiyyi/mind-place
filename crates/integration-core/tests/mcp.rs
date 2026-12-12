use mind_place_archive::{ArchiveStore, Capture, Message};
use mind_place_index::IndexStore;
use mind_place_integration::{
    mcp::{self, dispatch, LEGACY, MODERN},
    transport::LocalMcpServer,
    ClientAuthority, IntegrationCore,
};
use mind_place_security::SecurityGate;
use mind_place_state::{ClientCapability, StateStore};
use serde_json::{json, Value};
use std::io::{Read, Write};

const ID: &str = "11111111-2222-4333-8444-555555555555";
struct Fixture {
    temp: tempfile::TempDir,
    archive: ArchiveStore,
    index: IndexStore,
    state: StateStore,
    security: SecurityGate,
    token: String,
    source: String,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let archive = ArchiveStore::open(temp.path().join("archive-v1")).unwrap();
        let state = StateStore::open(temp.path().join("state.sqlite3")).unwrap();
        let index = IndexStore::open(temp.path().join("index.sqlite3")).unwrap();
        archive
            .save(Capture {
                schema_version: 1,
                provider: "chatgpt".into(),
                conversation_id: ID.into(),
                source_url: format!("https://chatgpt.com/c/{ID}"),
                title: "Transport".into(),
                conversation_created_at: None,
                conversation_updated_at: None,
                captured_at: "2026-10-18T11:00:00Z".into(),
                capture_method: "manual-dom".into(),
                completeness: "partial".into(),
                warnings: vec![],
                messages: vec![Message {
                    id: "m1".into(),
                    role: "user".into(),
                    text: "amber eclipse knowledge".into(),
                    format: "plain".into(),
                    authored_at: None,
                    model: None,
                    attachments: vec![],
                }],
            })
            .unwrap();
        index.sync(&archive, &state).unwrap();
        let security = SecurityGate::open(temp.path().join("security.json")).unwrap();
        security.initialize(b"test-password-456").unwrap();
        let issued = ClientAuthority::new(&state, &security)
            .issue("Claude Code", &[ClientCapability::Read])
            .unwrap();
        // Default deny: grant the single fixture source via the trusted path.
        let probe = IntegrationCore::new(&archive, &index, &security)
            .execute_batch(
                &mind_place_integration::ToolBatch {
                    calls: vec![mind_place_integration::ToolCall {
                        name: mind_place_integration::ToolName::MemorySearch,
                        arguments: json!({"queries": ["amber eclipse"]}),
                    }],
                },
                || Ok(()),
            )
            .unwrap();
        let source = probe.results[0].result["hits"][0]["source_id"]
            .as_str()
            .unwrap()
            .to_owned();
        ClientAuthority::new(&state, &security)
            .grant_read_sources(&issued.client.id, std::slice::from_ref(&source))
            .unwrap();
        let token = issued.credential().to_string();
        Self {
            temp,
            archive,
            index,
            state,
            security,
            token,
            source,
        }
    }
    fn core(&self) -> IntegrationCore<'_> {
        IntegrationCore::new(&self.archive, &self.index, &self.security)
    }
    fn call(&self, method: &str, params: Value, name: Option<&str>) -> mcp::McpReply {
        dispatch(
            &self.core(),
            &self.state,
            mcp::Tier::Local,
            &self.token,
            json!({"jsonrpc":"2.0","id":1,"method":method,"params":params}),
            MODERN,
            Some(method),
            name,
        )
    }
}
fn meta() -> Value {
    json!({"io.modelcontextprotocol/protocolVersion":MODERN,"io.modelcontextprotocol/clientCapabilities":{}})
}

#[test]
fn modern_wire_has_discovery_tools_and_verified_evidence() {
    let f = Fixture::new();
    let discover = f.call("server/discover", json!({"_meta":meta()}), None);
    assert_eq!(discover.status, 200);
    assert_eq!(
        discover.body.as_ref().unwrap()["result"]["supportedVersions"][0],
        MODERN
    );
    let list = f.call("tools/list", json!({"_meta":meta()}), None);
    assert_eq!(
        list.body.as_ref().unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .len(),
        // Amendment A: a local app key also sees the three staging tools.
        11
    );
    let hit = f.call(
        "tools/call",
        json!({"_meta":meta(),"name":"memory_search","arguments":{"queries":["amber eclipse"]}}),
        Some("memory_search"),
    );
    assert_eq!(hit.status, 200);
    assert_eq!(
        hit.body.as_ref().unwrap()["result"]["structuredContent"]["hits"][0]["message_id"],
        "m1"
    );
    assert_eq!(
        hit.body.as_ref().unwrap()["result"]["resultType"],
        "complete"
    );
}
#[test]
fn legacy_handshake_and_modern_header_guards() {
    let f = Fixture::new();
    let hello = dispatch(
        &f.core(),
        &f.state,
        mcp::Tier::Local,
        &f.token,
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":LEGACY,"capabilities":{},"clientInfo":{"name":"codex","version":"1"}}}),
        LEGACY,
        None,
        None,
    );
    assert_eq!(
        hello.body.as_ref().unwrap()["result"]["protocolVersion"],
        LEGACY
    );
    let mismatched = dispatch(
        &f.core(),
        &f.state,
        mcp::Tier::Local,
        &f.token,
        json!({"jsonrpc":"2.0","id":1,"method":"tools/call",
  "params":{"_meta":meta(),"name":"memory_search","arguments":{"queries":["amber"]}}}),
        MODERN,
        Some("tools/call"),
        Some("memory_fetch"),
    );
    assert_eq!(mismatched.body.as_ref().unwrap()["error"]["code"], -32020);
    let forbidden = dispatch(
        &f.core(),
        &f.state,
        mcp::Tier::Local,
        "no-token",
        json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta()}}),
        MODERN,
        Some("server/discover"),
        None,
    );
    assert_eq!(forbidden.status, 401);
    f.security.lock();
    assert_ne!(
        f.call("tools/list", json!({"_meta":meta()}), None).status,
        200
    );
}
#[test]
fn claude_handshake_versions_keep_authenticated_read_and_cursor_contract() {
    let f = Fixture::new();
    // Simulate Claude's initial POST without MCP-Protocol-Version. The
    // client's requested handshake version must be negotiated and echoed.
    for version in [mcp::FIRST_HTTP_LEGACY, mcp::CLAUDE_LEGACY, LEGACY] {
        let hello = dispatch(
            &f.core(),
            &f.state,
            mcp::Tier::Local,
            &f.token,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{
                "protocolVersion":version,"capabilities":{},
                "clientInfo":{"name":"claude-code","version":"synthetic"}
            }}),
            mcp::FIRST_HTTP_LEGACY,
            None,
            None,
        );
        assert_eq!(hello.status, 200, "{version}");
        assert_eq!(hello.body.unwrap()["result"]["protocolVersion"], version);
        let listed = dispatch(
            &f.core(),
            &f.state,
            mcp::Tier::Local,
            &f.token,
            json!({"jsonrpc":"2.0","id":2,"method":"tools/list","params":{}}),
            version,
            None,
            None,
        );
        assert_eq!(listed.status, 200, "{version}");
        let tools = listed.body.unwrap()["result"]["tools"]
            .as_array()
            .unwrap()
            .clone();
        // Eight reads plus the three staging tools a local app key sees.
        assert_eq!(tools.len(), 11);
        assert_eq!(
            tools
                .iter()
                .filter(|tool| tool["annotations"]["readOnlyHint"] == true)
                .count(),
            8
        );

        let search = dispatch(
            &f.core(),
            &f.state,
            mcp::Tier::Local,
            &f.token,
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{
                "name":"memory_search","arguments":{"queries":["amber eclipse"]}
            }}),
            version,
            None,
            None,
        );
        assert_eq!(search.status, 200, "{version}");
        let body = search.body.unwrap();
        let hit = &body["result"]["structuredContent"]["hits"][0];
        assert_eq!(hit["message_id"], "m1");
        let source_id = hit["source_id"].clone();
        let archive_id = hit["archive_id"].clone();
        let snapshot_id = hit["snapshot_id"].clone();
        let mut cursor = Value::Null;
        let mut assembled = String::new();
        let mut saw_continuation = false;
        for _ in 0..16 {
            let fetch = dispatch(
                &f.core(),
                &f.state,
                mcp::Tier::Local,
                &f.token,
                json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{
                    "name":"memory_fetch","arguments":{
                        "source_id":source_id,"archive_id":archive_id,
                        "snapshot_id":snapshot_id,"granularity":"revision",
                        "budget":{"max_bytes":8,"max_estimated_tokens":2,"max_latency_ms":2000},
                        "cursor":cursor
                    }
                }}),
                version,
                None,
                None,
            );
            assert_eq!(fetch.status, 200, "{version}");
            let result = fetch.body.unwrap()["result"]["structuredContent"].clone();
            for segment in result["segments"].as_array().unwrap() {
                assembled.push_str(segment["text"].as_str().unwrap());
            }
            if result["truncated"] == false {
                assert!(result["next_cursor"].is_null());
                break;
            }
            saw_continuation = true;
            cursor = result["next_cursor"].clone();
            assert!(!cursor.is_null(), "truncated result needs next_cursor");
        }
        assert!(saw_continuation, "{version}");
        assert_eq!(assembled, "amber eclipse knowledge", "{version}");

        let context = dispatch(
            &f.core(),
            &f.state,
            mcp::Tier::Local,
            &f.token,
            json!({"jsonrpc":"2.0","id":5,"method":"tools/call","params":{
                "name":"context_build","arguments":{"queries":["amber eclipse"]}
            }}),
            version,
            None,
            None,
        );
        assert_eq!(context.status, 200, "{version}");
        assert!(context.body.unwrap().to_string().contains("m1"));

        let initialized = dispatch(
            &f.core(),
            &f.state,
            mcp::Tier::Local,
            &f.token,
            json!({"jsonrpc":"2.0","method":"notifications/initialized","params":{}}),
            version,
            None,
            None,
        );
        assert_eq!(initialized.status, 202);
        assert!(initialized.body.is_none());
    }

    let unsupported = dispatch(
        &f.core(),
        &f.state,
        mcp::Tier::Local,
        &f.token,
        json!({"jsonrpc":"2.0","id":9,"method":"tools/list","params":{}}),
        "2025-01-01",
        None,
        None,
    );
    assert_eq!(unsupported.status, 400);
    assert_eq!(unsupported.body.unwrap()["error"]["code"], -32022);

    let unauthenticated = dispatch(
        &f.core(),
        &f.state,
        mcp::Tier::Local,
        "not-a-token",
        json!({"jsonrpc":"2.0","id":10,"method":"initialize",
            "params":{"protocolVersion":mcp::CLAUDE_LEGACY,"capabilities":{}}}),
        mcp::FIRST_HTTP_LEGACY,
        None,
        None,
    );
    assert_eq!(unauthenticated.status, 401);
}

fn tcp_request_result(payload: String) -> std::io::Result<String> {
    let mut connection = std::net::TcpStream::connect(("127.0.0.1", mcp::MCP_PORT))?;
    connection.set_read_timeout(Some(std::time::Duration::from_secs(8)))?;
    connection.write_all(payload.as_bytes())?;
    let mut bytes = Vec::new();
    connection.read_to_end(&mut bytes)?;
    String::from_utf8(bytes).map_err(std::io::Error::other)
}
fn tcp_request(payload: String) -> String {
    tcp_request_result(payload).unwrap()
}
fn raw(token: &str, host: &str, origin: &str) -> String {
    let data = json!({"jsonrpc":"2.0","id":1,"method":"server/discover","params":{"_meta":meta()}})
        .to_string();
    format!("POST /mcp HTTP/1.1\r\nHost: {host}\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {token}\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: server/discover\r\n{origin}Content-Length: {}\r\nConnection: close\r\n\r\n{data}",data.len())
}

fn simulated_forwarded_rpc(token: &str, method: &str, params: Value, extras: &str) -> String {
    let name_header = if method == "tools/call" {
        format!(
            "Mcp-Name: {}\r\n",
            params
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or_default()
        )
    } else {
        String::new()
    };
    let body = json!({"jsonrpc":"2.0","id":11,"method":method,"params":params}).to_string();
    format!(
        "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:43731\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {token}\r\nMCP-Protocol-Version: 2026-07-28\r\nMcp-Method: {method}\r\n{name_header}{extras}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
}
async fn simulated_forward(
    token: String,
    method: &'static str,
    params: Value,
    extras: &'static str,
) -> String {
    tokio::task::spawn_blocking(move || {
        tcp_request(simulated_forwarded_rpc(&token, method, params, extras))
    })
    .await
    .unwrap()
}
fn response_json(response: &str) -> Value {
    serde_json::from_str(response.split_once("\r\n\r\n").unwrap().1).unwrap()
}

#[tokio::test]
async fn real_http_deny_rebinding_origin_and_locked_epoch() {
    let f = Fixture::new();
    let server = LocalMcpServer::start(
        f.archive.clone(),
        f.security.clone(),
        f.state.path().to_owned(),
        f.temp.path().join("index.sqlite3"),
    )
    .await
    .unwrap();
    let token = f.token.clone();
    let response =
        tokio::task::spawn_blocking(move || tcp_request(raw(&token, "127.0.0.1:43731", "")))
            .await
            .unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    assert!(response.contains("supportedVersions"));
    // Real clients issue parallel tool calls. They must queue, never fail with 503.
    let parallel: Vec<_> = (0..6)
        .map(|_| {
            let token = f.token.clone();
            tokio::task::spawn_blocking(move || tcp_request(raw(&token, "127.0.0.1:43731", "")))
        })
        .collect();
    for reply in parallel {
        let reply = reply.await.unwrap();
        assert!(
            reply.starts_with("HTTP/1.1 200"),
            "parallel request refused: {reply}"
        );
    }
    // Actual TCP contract for a handshake-era client: the first HTTP POST
    // does not require a version header or modern Mcp-Method mirrors.
    for requested in [mcp::FIRST_HTTP_LEGACY, mcp::CLAUDE_LEGACY, LEGACY] {
        let body = json!({"jsonrpc":"2.0","id":41,"method":"initialize","params":{
            "protocolVersion":requested,"capabilities":{},
            "clientInfo":{"name":"claude-code","version":"synthetic"}
        }})
        .to_string();
        let request = format!(
            "POST /mcp HTTP/1.1\r\nHost: 127.0.0.1:43731\r\nContent-Type: application/json\r\nAccept: application/json, text/event-stream\r\nAuthorization: Bearer {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            f.token, body.len(), body
        );
        let reply = tokio::task::spawn_blocking(move || tcp_request(request))
            .await
            .unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "{requested}: {reply}");
        assert_eq!(
            response_json(&reply)["result"]["protocolVersion"],
            requested
        );
    }
    let token = f.token.clone();
    let denied = tokio::task::spawn_blocking(move || tcp_request(raw(&token, "evil.example", "")))
        .await
        .unwrap();
    assert!(denied.starts_with("HTTP/1.1 403"));
    let token = f.token.clone();
    let denied = tokio::task::spawn_blocking(move || {
        tcp_request(raw(
            &token,
            "127.0.0.1:43731",
            "Origin: http://localhost:3000\r\n",
        ))
    })
    .await
    .unwrap();
    assert!(denied.starts_with("HTTP/1.1 403"));

    // 3E: simulate remote tunnel requests at the sole local origin, without
    // pretending that an external OpenAI account/network has been exercised.
    // The real hosted-tunnel issuance path: the same listener as local apps,
    // so only its identity keeps it default deny and read-only.
    let hosted = ClientAuthority::new(&f.state, &f.security)
        .issue_ephemeral_hosted_tunnel()
        .unwrap();
    ClientAuthority::new(&f.state, &f.security)
        .grant_read_sources(&hosted.client.id, std::slice::from_ref(&f.source))
        .unwrap();
    let hosted_id = hosted.client.id.clone();
    let hosted_token = hosted.credential().to_string();
    let discovery = simulated_forward(
        hosted_token.clone(),
        "server/discover",
        json!({"_meta":meta()}),
        "",
    )
    .await;
    assert!(discovery.starts_with("HTTP/1.1 200"), "{discovery}");
    let list = simulated_forward(
        hosted_token.clone(),
        "tools/list",
        json!({"_meta":meta()}),
        "",
    )
    .await;
    let tools = response_json(&list)["result"]["tools"]
        .as_array()
        .unwrap()
        .clone();
    let names: Vec<&str> = tools
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "memory_search",
            "memory_fetch",
            "context_build",
            "curation_plan",
            "topic_index",
            "curated_topics",
            "curated_node",
            "curated_edges"
        ]
    );
    assert!(tools
        .iter()
        .all(|tool| tool["annotations"]["readOnlyHint"] == true));
    let search = simulated_forward(
        hosted_token.clone(),
        "tools/call",
        json!({"_meta":meta(),"name":"memory_search","arguments":{"queries":["amber eclipse"]}}),
        "",
    )
    .await;
    assert!(search.starts_with("HTTP/1.1 200"), "{search}");
    let search_json = response_json(&search);
    let hit = &search_json["result"]["structuredContent"]["hits"][0];
    assert_eq!(hit["message_id"], "m1");
    let fetch = simulated_forward(
        hosted_token.clone(),
        "tools/call",
        json!({"_meta":meta(),"name":"memory_fetch","arguments":{
            "source_id":hit["source_id"],
            "archive_id":hit["archive_id"],
            "snapshot_id":hit["snapshot_id"],
            "granularity":"message",
            "message_id":"m1"
        }}),
        "",
    )
    .await;
    assert!(fetch.starts_with("HTTP/1.1 200"), "{fetch}");
    assert!(fetch.contains("amber eclipse knowledge"));
    let context = simulated_forward(
        hosted_token.clone(),
        "tools/call",
        json!({"_meta":meta(),"name":"context_build","arguments":{"queries":["amber eclipse"]}}),
        "",
    )
    .await;
    assert!(context.starts_with("HTTP/1.1 200"), "{context}");
    assert!(context.contains("m1"));

    // Hosted clients never get owner/admin Tauri commands, even by guessing
    // the method or tool name; invalid metadata cannot widen the catalog.
    for name in [
        "revoke_local_mcp_client",
        "start_hosted_tunnel",
        "set_client_capability",
    ] {
        let denied = simulated_forward(
            hosted_token.clone(),
            "tools/call",
            json!({"_meta":meta(),"name":name,"arguments":{"client_id":hosted_id}}),
            "",
        )
        .await;
        assert!(denied.starts_with("HTTP/1.1 404"), "{denied}");
        assert!(!denied.contains("amber eclipse"));
    }
    let denied = simulated_forward(
        hosted_token.clone(),
        "resources/list",
        json!({"_meta":meta()}),
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 404"), "{denied}");

    // These are the dangerous forwarding and credential confusion cases:
    // a tunneled request must still face the origin's strict HTTP checks.
    for header in [
        "Origin: https://chatgpt.com\r\n",
        "Forwarded: for=198.51.100.7;host=evil.example\r\n",
        "X-Forwarded-Host: evil.example\r\n",
        "X-Forwarded-For: 198.51.100.7\r\n",
        "X-Forwarded-Proto: https\r\n",
        "X-Real-IP: 198.51.100.7\r\n",
    ] {
        let denied = simulated_forward(
            hosted_token.clone(),
            "tools/list",
            json!({"_meta":meta()}),
            header,
        )
        .await;
        assert!(denied.starts_with("HTTP/1.1 403"), "{denied}");
    }
    // Positive weighted values remain valid over the actual HTTP endpoint.
    let weighted =
        simulated_forwarded_rpc(&hosted_token, "tools/list", json!({"_meta":meta()}), "").replace(
            "Accept: application/json, text/event-stream\r\n",
            "Accept: application/json; charset=utf-8; q=0.8, text/event-stream; q=0.2\r\n",
        );
    let weighted_response = tokio::task::spawn_blocking(move || tcp_request(weighted))
        .await
        .unwrap();
    assert!(
        weighted_response.starts_with("HTTP/1.1 200"),
        "{weighted_response}"
    );

    // Malformed, zero-quality, substring and wildcard values fail closed.
    // Replacing rather than adding avoids the duplicate-header rejection path.
    for bad_accept in [
        "application/json-evil, text/event-stream",
        "application/json, text/event-stream-evil",
        "application/jsonian, text/event-stream-ish",
        "application/json;q=0, text/event-stream",
        "application/json, text/event-stream;q=0",
        "application/json;q=0, text/event-stream;q=0",
        "application/json;q=1.001, text/event-stream",
        "application/json;q=0.5;q=0.6, text/event-stream",
        "application/json; charset, text/event-stream",
        "application/json; charset=\"unterminated, text/event-stream",
        "application/*, text/*",
    ] {
        let valid =
            simulated_forwarded_rpc(&hosted_token, "tools/list", json!({"_meta":meta()}), "");
        let spoofed = valid.replace(
            "Accept: application/json, text/event-stream\r\n",
            &format!("Accept: {bad_accept}\r\n"),
        );
        let response = tokio::task::spawn_blocking(move || tcp_request(spoofed))
            .await
            .unwrap();
        assert!(response.starts_with("HTTP/1.1 406"), "{response}");
        assert!(!response.contains("amber eclipse knowledge"));
    }
    let duplicated = format!("Authorization: Bearer {}\r\n", f.token);
    let denied = simulated_forwarded_rpc(
        &hosted_token,
        "tools/list",
        json!({"_meta":meta()}),
        &duplicated,
    );
    let denied = tokio::task::spawn_blocking(move || tcp_request(denied))
        .await
        .unwrap();
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    let denied = simulated_forward(
        hosted_token.clone(),
        "tools/list",
        json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2025-11-25","io.modelcontextprotocol/clientCapabilities":{}}}),
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 400"), "{denied}");

    // A credential with admin but no read capability cannot enumerate tools
    // or elevate itself by supplying a claimed role in its JSON params.
    let admin = ClientAuthority::new(&f.state, &f.security)
        .issue("Isolated admin", &[ClientCapability::Admin])
        .unwrap();
    let denied = simulated_forward(
        admin.credential().to_string(),
        "tools/list",
        json!({"_meta":meta(),"capabilities":["read","admin"]}),
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    assert!(!denied.contains("memory_search"));

    ClientAuthority::new(&f.state, &f.security)
        .set_capability(&hosted_id, ClientCapability::Read, false)
        .unwrap();
    let denied = simulated_forward(
        hosted_token.clone(),
        "tools/list",
        json!({"_meta":meta()}),
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    ClientAuthority::new(&f.state, &f.security)
        .set_capability(&hosted_id, ClientCapability::Read, true)
        .unwrap();
    let rotated = ClientAuthority::new(&f.state, &f.security)
        .rotate(&hosted_id)
        .unwrap();
    let denied = simulated_forward(hosted_token, "tools/list", json!({"_meta":meta()}), "").await;
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    ClientAuthority::new(&f.state, &f.security)
        .revoke(&hosted_id)
        .unwrap();
    let denied = simulated_forward(
        rotated.credential().to_string(),
        "tools/list",
        json!({"_meta":meta()}),
        "",
    )
    .await;
    assert!(denied.starts_with("HTTP/1.1 401"), "{denied}");
    assert!(!denied.contains("memory_search"));

    // Concurrent TCP requests from two distinct credentials with disjoint grants.
    let id2 = "22222222-3333-4444-8555-666666666666";
    f.archive
        .save(Capture {
            schema_version: 1,
            provider: "chatgpt".into(),
            conversation_id: id2.into(),
            source_url: format!("https://chatgpt.com/c/{id2}"),
            title: "Disjoint".into(),
            conversation_created_at: None,
            conversation_updated_at: None,
            captured_at: "2026-10-18T12:00:00Z".into(),
            capture_method: "manual-dom".into(),
            completeness: "partial".into(),
            warnings: vec![],
            messages: vec![Message {
                id: "m2".into(),
                role: "user".into(),
                text: "cobalt horizon signal".into(),
                format: "plain".into(),
                authored_at: None,
                model: None,
                attachments: vec![],
            }],
        })
        .unwrap();
    f.index.sync(&f.archive, &f.state).unwrap();
    let probe2 = f
        .core()
        .execute_batch(
            &mind_place_integration::ToolBatch {
                calls: vec![mind_place_integration::ToolCall {
                    name: mind_place_integration::ToolName::MemorySearch,
                    arguments: json!({"queries": ["cobalt horizon"]}),
                }],
            },
            || Ok(()),
        )
        .unwrap();
    let source2 = probe2.results[0].result["hits"][0]["source_id"]
        .as_str()
        .unwrap()
        .to_owned();
    // Disjoint scopes exist only for grant-scoped principals (a local app key
    // reads every chat), so both sides here are hosted-tunnel credentials.
    let scoped = |source: &String| {
        let owner = ClientAuthority::new(&f.state, &f.security);
        let issued = owner.issue_ephemeral_hosted_tunnel().unwrap();
        owner
            .grant_read_sources(&issued.client.id, std::slice::from_ref(source))
            .unwrap();
        issued.credential().to_string()
    };
    let token_a = scoped(&f.source);
    let token_b = scoped(&source2);
    let mut disjoint_tasks = Vec::new();
    for i in 0..8 {
        let (tok, q) = if i % 2 == 0 {
            (
                token_a.clone(),
                if i % 4 == 0 {
                    "amber eclipse"
                } else {
                    "cobalt horizon"
                },
            )
        } else {
            (
                token_b.clone(),
                if i % 4 == 1 {
                    "cobalt horizon"
                } else {
                    "amber eclipse"
                },
            )
        };
        disjoint_tasks.push((
            i,
            tokio::spawn(simulated_forward(
                tok,
                "tools/call",
                json!({"_meta":meta(),"name":"memory_search","arguments":{"queries":[q]}}),
                "",
            )),
        ));
    }
    for (i, task) in disjoint_tasks {
        let reply = task.await.unwrap();
        assert!(reply.starts_with("HTTP/1.1 200"), "task {i}: {reply}");
        let hits = response_json(&reply)["result"]["structuredContent"]["hits"]
            .as_array()
            .unwrap()
            .clone();
        if i % 4 == 0 {
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0]["source_id"], f.source);
            assert!(!reply.contains("cobalt horizon"));
        } else if i % 4 == 1 {
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0]["source_id"], source2);
            assert!(!reply.contains("amber eclipse"));
        } else {
            assert!(hits.is_empty(), "cross-client query leaked hits: {reply}");
        }
    }
    // Connection-cap burst (> MAX_CONNECTIONS = 8) must remain bounded and recover cleanly.
    let burst: Vec<_> = (0..12)
        .map(|_| {
            let tok = f.token.clone();
            tokio::task::spawn_blocking(move || {
                tcp_request_result(raw(&tok, "127.0.0.1:43731", ""))
            })
        })
        .collect();
    for res in burst {
        if let Ok(reply) = res.await.unwrap() {
            assert!(reply.starts_with("HTTP/1.1 200") || reply.starts_with("HTTP/1.1 503"));
        }
    }
    let after_burst =
        simulated_forward(f.token.clone(), "tools/list", json!({"_meta":meta()}), "").await;
    assert!(after_burst.starts_with("HTTP/1.1 200"), "{after_burst}");

    f.security.lock();
    let token = f.token.clone();
    let denied =
        tokio::task::spawn_blocking(move || tcp_request_result(raw(&token, "127.0.0.1:43731", "")))
            .await
            .unwrap();
    // A lock can close its listener before an HTTP response is written.
    // Windows reports TCP ConnectionReset for that refusal; neither form
    // may ever contain private MCP discovery or source material.
    match denied {
        Ok(response) => assert!(!response.contains("supportedVersions")),
        Err(error) => assert!(matches!(
            error.kind(),
            std::io::ErrorKind::ConnectionReset
                | std::io::ErrorKind::ConnectionAborted
                | std::io::ErrorKind::BrokenPipe
                | std::io::ErrorKind::UnexpectedEof
        )),
    }
    server.stop();
}
