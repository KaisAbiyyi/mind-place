//! MCP 2026-07-28 stateless and 2025-11-25 handshake-era wire projection.
//! Only Phase 3B's credential-authorized read dispatcher may serve evidence.
use crate::{
    output_boundary, tool_catalog, write_tool_catalog, IntegrationCore, ToolBatch, ToolCall,
    ToolName, WriteToolName,
};
use mind_place_state::{ClientCapability, StateStore};
use serde_json::{json, Value};

pub const MODERN: &str = "2026-07-28";
pub const LEGACY: &str = "2025-11-25";
/// Claude Code and other handshake-era MCP clients may negotiate earlier
/// Streamable HTTP protocol revisions without changing the read authority.
pub const CLAUDE_LEGACY: &str = "2025-06-18";
pub const FIRST_HTTP_LEGACY: &str = "2025-03-26";

fn supported_legacy(version: &str) -> bool {
    matches!(version, LEGACY | CLAUDE_LEGACY | FIRST_HTTP_LEGACY)
}
pub const MCP_PORT: u16 = 43731;
pub const BODY_LIMIT: usize = 64 * 1024;

#[derive(Clone, Debug, PartialEq)]
pub struct McpReply {
    pub status: u16,
    pub body: Option<Value>,
}
impl McpReply {
    fn ok(id: Value, result: Value) -> Self {
        Self {
            status: 200,
            body: Some(json!({"jsonrpc":"2.0","id":id,"result":result})),
        }
    }
    fn error(status: u16, id: Value, code: i32, message: &'static str) -> Self {
        Self {
            status,
            body: Some(json!({
                "jsonrpc": "2.0", "id": id,
                "error": {"code":code,"message":message}
            })),
        }
    }
    fn no_content() -> Self {
        Self {
            status: 202,
            body: None,
        }
    }
}

fn name(name: ToolName) -> &'static str {
    match name {
        ToolName::MemorySearch => "memory_search",
        ToolName::MemoryFetch => "memory_fetch",
        ToolName::ContextBuild => "context_build",
        ToolName::CurationPlan => "curation_plan",
        ToolName::TopicIndex => "topic_index",
    }
}

pub fn catalog() -> Vec<Value> {
    tool_catalog()
        .into_iter()
        .map(|tool| {
            json!({
                "name": name(tool.name),
                "description": tool.description,
                "inputSchema": tool.input_schema,
                "annotations": {"readOnlyHint":true,"destructiveHint":false,"idempotentHint":true}
            })
        })
        .collect()
}

/// The curated write tools. Not annotated read-only, so clients can ask the
/// owner before running them. Listed only to credentials that hold a
/// curation grant (see `dispatch`).
pub fn write_catalog() -> Vec<Value> {
    write_tool_catalog()
        .into_iter()
        .map(|tool| {
            json!({
                "name": tool.name.as_str(),
                "description": tool.description,
                "inputSchema": tool.input_schema,
                "annotations": {
                    "readOnlyHint": false,
                    "destructiveHint": false,
                    "idempotentHint": false,
                    "openWorldHint": false
                }
            })
        })
        .collect()
}

fn catalog_for(include_write: bool) -> Vec<Value> {
    let mut tools = catalog();
    if include_write {
        tools.extend(write_catalog());
    }
    tools
}

fn write_error(id: Value, error: crate::IntegrationError) -> McpReply {
    use crate::IntegrationError as E;
    match error {
        E::AccessDenied | E::Locked => McpReply::error(403, id, -32001, "Write not permitted"),
        E::InvalidArguments => McpReply::error(400, id, -32602, "Invalid params"),
        E::CurationRunClosed => McpReply::error(409, id, -32011, "Run closed"),
        E::CurationBusy => McpReply::error(409, id, -32012, "Run busy, resubmit"),
        E::ResourceLimit => McpReply::error(413, id, -32013, "Limit exceeded"),
        _ => McpReply::error(500, id, -32603, "Internal error"),
    }
}

fn meta() -> Value {
    json!({"io.modelcontextprotocol/serverInfo":{"name":"mind-place","version":"0.2.5"}})
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.is_i64() || id.is_u64()
}

/// After strict HTTP Host/Origin/content-type/size and bearer extraction.
/// Every method authenticates before protocol discovery or tool enumeration.
/// Header mirrors for modern MCP must agree with the JSON request verbatim.
pub fn dispatch(
    core: &IntegrationCore<'_>,
    state: &StateStore,
    bearer: &str,
    message: Value,
    protocol: &str,
    method_header: Option<&str>,
    name_header: Option<&str>,
) -> McpReply {
    let id = message.get("id").cloned().unwrap_or(Value::Null);
    if !message.is_object()
        || message.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
        || message.get("method").and_then(Value::as_str).is_none()
        || message.is_array()
        || (!id.is_null() && !valid_id(&id))
    {
        return McpReply::error(400, Value::Null, -32600, "Invalid Request");
    }
    let method = message["method"].as_str().unwrap_or_default();
    let params = message.get("params").cloned().unwrap_or_else(|| json!({}));
    if !params.is_object() {
        return McpReply::error(400, id, -32602, "Invalid params");
    }
    if protocol != MODERN && !supported_legacy(protocol) {
        return McpReply::error(400, id, -32022, "Unsupported protocol version");
    }
    let modern = protocol == MODERN;
    // initialize is version negotiation, not an ordinary request. Handshake
    // clients commonly omit MCP-Protocol-Version on their first HTTP POST.
    // Select their supported revision, not the transport's safe default.
    let negotiated = if !modern && method == "initialize" {
        match params.get("protocolVersion").and_then(Value::as_str) {
            Some(version) if supported_legacy(version) => version,
            _ => LEGACY,
        }
    } else {
        protocol
    };
    if modern {
        let request_meta = params.get("_meta");
        if request_meta
            .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
            .and_then(Value::as_str)
            != Some(MODERN)
            || method_header != Some(method)
            || (method == "tools/call" && name_header != params.get("name").and_then(Value::as_str))
            || (method != "tools/call" && name_header.is_some())
        {
            return McpReply::error(400, id, -32020, "HeaderMismatch");
        }
        if request_meta
            .and_then(|m| m.get("io.modelcontextprotocol/clientCapabilities"))
            .is_none_or(|v| !v.is_object())
        {
            return McpReply::error(400, id, -32602, "Invalid params");
        }
    } else if params
        .get("_meta")
        .and_then(|m| m.get("io.modelcontextprotocol/protocolVersion"))
        .is_some()
    {
        return McpReply::error(400, id, -32602, "Invalid params");
    }

    // Authentication is mandatory even for initialize, discovery, ping and
    // tools/list. No client ever identifies itself via untrusted request params.
    let client_id = match crate::ClientAuthority::new(state, core.security)
        .authorize(bearer, ClientCapability::Read)
    {
        Ok(client_id) => client_id,
        Err(_) => return McpReply::error(401, id, -32001, "Unauthorized"),
    };

    if id.is_null() {
        return if !modern && method == "notifications/initialized" {
            McpReply::no_content()
        } else {
            McpReply::error(400, Value::Null, -32600, "Invalid Request")
        };
    }
    let result = match method {
        "initialize" if !modern => json!({
            "protocolVersion": negotiated,
            "capabilities":{"tools":{"listChanged":false}},
            "serverInfo":{"name":"mind-place","version":"0.2.5"}
        }),
        "server/discover" if modern => json!({
            "resultType":"complete",
            "supportedVersions":[MODERN],
            "capabilities":{"tools":{"listChanged":false}},
            "ttlMs":0,
            "cacheScope":"private",
            "_meta":meta()
        }),
        "ping" => {
            if modern {
                json!({"resultType":"complete","_meta":meta()})
            } else {
                json!({})
            }
        }
        "tools/list" => {
            if params.get("cursor").is_some() {
                return McpReply::error(400, id, -32602, "Invalid params");
            }
            // Write tools are advertised only to a credential that holds an
            // owner-issued curation grant; everyone else sees the read-only
            // catalog exactly as before.
            let include_write = state.client_has_curation_grant(&client_id).unwrap_or(false);
            if modern {
                json!({"resultType":"complete","tools":catalog_for(include_write),"ttlMs":0,"cacheScope":"private","_meta":meta()})
            } else {
                json!({"tools":catalog_for(include_write)})
            }
        }
        "tools/call" => {
            let tool_name = params.get("name").and_then(Value::as_str);
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            let (label, origin, payload) = if let Some(write_tool) =
                tool_name.and_then(WriteToolName::parse)
            {
                match core.execute_client_curation_write(state, bearer, write_tool, &arguments) {
                    Ok(receipt) => (
                        write_tool.as_str(),
                        output_boundary::ORIGIN_MEMORY_CLAIM,
                        receipt,
                    ),
                    Err(error) => return write_error(id, error),
                }
            } else {
                let tool = match tool_name {
                    Some("memory_search") => ToolName::MemorySearch,
                    Some("memory_fetch") => ToolName::MemoryFetch,
                    Some("context_build") => ToolName::ContextBuild,
                    Some("curation_plan") => ToolName::CurationPlan,
                    Some("topic_index") => ToolName::TopicIndex,
                    _ => return McpReply::error(404, id, -32602, "Unknown tool"),
                };
                let response = match core.execute_client_batch(
                    state,
                    bearer,
                    &ToolBatch {
                        calls: vec![ToolCall {
                            name: tool,
                            arguments,
                        }],
                    },
                ) {
                    Ok(reply) => reply,
                    Err(
                        crate::IntegrationError::AccessDenied | crate::IntegrationError::Locked,
                    ) => {
                        return McpReply::error(403, id, -32001, "Access revoked");
                    }
                    Err(
                        crate::IntegrationError::InvalidArguments
                        | crate::IntegrationError::Index(mind_place_index::IndexError::InvalidQuery),
                    ) => {
                        return McpReply::error(400, id, -32602, "Invalid params");
                    }
                    Err(_) => return McpReply::error(500, id, -32603, "Internal error"),
                };
                if tool == ToolName::CurationPlan {
                    // Issuing a plan to a credential that holds a curation
                    // grant for its topic is what lets that credential (and
                    // only it) submit records for the run.
                    crate::register_issued_plan(state, &client_id, &response.results[0].result);
                }
                let origin = match tool {
                    ToolName::TopicIndex => output_boundary::ORIGIN_MEMORY_CLAIM,
                    _ => output_boundary::ORIGIN_ARCHIVED_CAPTURE,
                };
                (name(tool), origin, response.results[0].result.clone())
            };
            // MP-SEC-11: the only place tool content leaves the server. Both the
            // text block and structuredContent carry the untrusted-data
            // envelope; a result that cannot be wrapped is never disclosed.
            let (content, text) = match output_boundary::wrap_untrusted(label, origin, &payload) {
                Ok(wrapped) => wrapped,
                Err(_) => return McpReply::error(500, id, -32603, "Internal error"),
            };
            if modern {
                json!({"resultType":"complete","content":[{"type":"text","text":text}],
                    "structuredContent":content,"_meta":meta()})
            } else {
                json!({"content":[{"type":"text","text":text}],"structuredContent":content})
            }
        }
        _ => return McpReply::error(404, id, -32601, "Method not found"),
    };
    // A read permit can be withdrawn while preparing a discovery/list result,
    // so recheck the live authority before disclosure.
    if crate::ClientAuthority::new(state, core.security)
        .authorize(bearer, ClientCapability::Read)
        .is_err()
    {
        return McpReply::error(403, id, -32001, "Access revoked");
    }
    McpReply::ok(id, result)
}
