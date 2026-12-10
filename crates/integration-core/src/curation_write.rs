//! MP-R1-WP05: local-tier curated write tools (`curation_submit`,
//! `node_patch`).
//!
//! These are the only MCP tools that change state, and what they change is
//! narrow: they stage `asserted_by=model` records into the one staged
//! generation of a run this very client was issued by `curation_plan`. They
//! can never publish (owner-only), never touch raw evidence, and never reach
//! a topic, run, shard or source the credential was not given:
//!
//! - authority is the live `read` capability of an eligible local principal
//!   (accepted Amendment A to MP-7MCP-01): no per-topic grant, and never the
//!   legacy `write`/`admin` bits;
//! - the run is looked up under the caller's own client id, so another
//!   client's run id is indistinguishable from an unknown one;
//! - the plan is re-authenticated (HMAC) and bound to the caller's read
//!   scope, the shard must be one the plan lists (or the reserved `reconcile`
//!   shard), and every evidence span must resolve inside the shard window
//!   against the verified archive (WP04 gate);
//! - live authority is re-checked before each line and again inside the
//!   writer transaction, so a revoke, rotation, disable, `read` withdrawal or
//!   lock during the request wins.
//!
//! Eligibility is decided from the transport the request arrived on and the
//! stored client, never from anything the request body says. The hosted tunnel
//! helper dials the same loopback endpoint as local apps and so arrives on the
//! local tier; it is excluded by its reserved client name. The remote gateway
//! (MP-R1-WP08) is the cloud tier and is refused before any authority lookup.
use crate::curation_gate::{self, CurationPlan, RunSubmission};
use crate::{mcp, IntegrationCore, IntegrationError, ReadScope, Result, MAX_RESPONSE_BYTES};
use mind_place_state::{
    ClientCapability, CnfRecord, EvidenceSpan, GenerationStatus, StateStore, MAX_CNF_RECORD_BYTES,
    MAX_RECORDS_PER_APPEND,
};
use serde::Deserialize;
use serde_json::{json, Value};

pub const MAX_SUBMIT_RECORDS: usize = MAX_RECORDS_PER_APPEND;
pub const MAX_MODEL_CHARS: usize = 128;
const DEFAULT_MODEL: &str = "unspecified";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteToolName {
    CurationSubmit,
    NodePatch,
}

impl WriteToolName {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::CurationSubmit => "curation_submit",
            Self::NodePatch => "node_patch",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "curation_submit" => Some(Self::CurationSubmit),
            "node_patch" => Some(Self::NodePatch),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct WriteToolDefinition {
    pub name: WriteToolName,
    pub description: &'static str,
    pub input_schema: Value,
}

/// Machine-readable discovery contract of the write tools. Schemas stay flat
/// (no `oneOf`/`anyOf`/`allOf`, type arrays, `format` or exclusive bounds) so
/// strict function-calling clients accept them. Advertised only to eligible
/// local principals; serde/backend validation is authoritative.
pub fn write_tool_catalog() -> Vec<WriteToolDefinition> {
    vec![
        WriteToolDefinition {
            name: WriteToolName::CurationSubmit,
            description: "Stage curated-node records (CNF v1, one JSON object per entry) for ONE shard of a run returned by curation_plan. Records are evidence-checked against the archive and staged for owner review; nothing is published. Use shard_id \"reconcile\" for cross-shard merges and links. Returns accepted counts, rejected records with reasons, and base_rev conflicts.",
            input_schema: json!({
                "type": "object",
                "required": ["run_id", "shard_id", "records"],
                "additionalProperties": false,
                "properties": {
                    "run_id": {"type": "string"},
                    "shard_id": {"type": "string"},
                    "records": {
                        "type": "array",
                        "items": {"type": "string", "maxLength": MAX_CNF_RECORD_BYTES},
                        "minItems": 1,
                        "maxItems": MAX_SUBMIT_RECORDS
                    },
                    "model": {"type": "string", "maxLength": MAX_MODEL_CHARS}
                }
            }),
        },
        WriteToolDefinition {
            name: WriteToolName::NodePatch,
            description: "Stage a field patch of ONE existing curated node (by key and base_rev) within a shard of an issued run, with the evidence that supports the change. Same checks and staging as curation_submit; nothing is published.",
            input_schema: json!({
                "type": "object",
                "required": ["run_id", "shard_id", "key", "base_rev", "evidence"],
                "additionalProperties": false,
                "properties": {
                    "run_id": {"type": "string"},
                    "shard_id": {"type": "string"},
                    "key": {"type": "string"},
                    "base_rev": {"type": "integer", "minimum": 0},
                    "title": {"type": "string"},
                    "summary": {"type": "string"},
                    "body": {"type": "string"},
                    "clear_body": {"type": "boolean"},
                    "aliases": {"type": "array", "items": {"type": "string"}, "maxItems": 32},
                    "evidence": {
                        "type": "array",
                        "minItems": 1,
                        "maxItems": 16,
                        "items": {
                            "type": "object",
                            "required": ["src", "msg", "span", "sha"],
                            "additionalProperties": false,
                            "properties": {
                                "src": {"type": "string"},
                                "msg": {"type": "integer", "minimum": 0},
                                "span": {
                                    "type": "array",
                                    "items": {"type": "integer", "minimum": 0},
                                    "minItems": 2,
                                    "maxItems": 2
                                },
                                "sha": {"type": "string"},
                                "quote": {"type": "string"}
                            }
                        }
                    },
                    "confidence": {"type": "number", "minimum": 0, "maximum": 1},
                    "model": {"type": "string", "maxLength": MAX_MODEL_CHARS}
                }
            }),
        },
    ]
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SubmitArgs {
    run_id: String,
    shard_id: String,
    records: Vec<Value>,
    #[serde(default)]
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PatchArgs {
    run_id: String,
    shard_id: String,
    key: String,
    base_rev: i64,
    #[serde(default)]
    title: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    clear_body: bool,
    #[serde(default)]
    aliases: Option<Vec<String>>,
    evidence: Vec<EvidenceSpan>,
    #[serde(default)]
    confidence: Option<f64>,
    #[serde(default)]
    model: Option<String>,
}

struct Normalized {
    run_id: String,
    shard_id: String,
    lines: Vec<String>,
    model: String,
}

fn normalize_model(model: Option<String>) -> Result<String> {
    let model = model.unwrap_or_else(|| DEFAULT_MODEL.to_owned());
    let model = model.trim();
    if model.is_empty()
        || model.chars().count() > MAX_MODEL_CHARS
        || model.chars().any(char::is_control)
    {
        return Err(IntegrationError::InvalidArguments);
    }
    Ok(model.to_owned())
}

fn normalize(tool: WriteToolName, arguments: &Value) -> Result<Normalized> {
    if !arguments.is_object() {
        return Err(IntegrationError::InvalidArguments);
    }
    match tool {
        WriteToolName::CurationSubmit => {
            let args: SubmitArgs = serde_json::from_value(arguments.clone())
                .map_err(|_| IntegrationError::InvalidArguments)?;
            if args.records.is_empty() || args.records.len() > MAX_SUBMIT_RECORDS {
                return Err(IntegrationError::InvalidArguments);
            }
            let mut lines = Vec::with_capacity(args.records.len());
            for record in args.records {
                lines.push(match record {
                    Value::String(line) => line,
                    // A client that sends the record as an object is served
                    // as well; the gate parses the same canonical line.
                    Value::Object(_) => serde_json::to_string(&record)
                        .map_err(|_| IntegrationError::InvalidArguments)?,
                    _ => return Err(IntegrationError::InvalidArguments),
                });
            }
            Ok(Normalized {
                run_id: args.run_id,
                shard_id: args.shard_id,
                lines,
                model: normalize_model(args.model)?,
            })
        }
        WriteToolName::NodePatch => {
            let args: PatchArgs = serde_json::from_value(arguments.clone())
                .map_err(|_| IntegrationError::InvalidArguments)?;
            let record = CnfRecord::Patch {
                key: args.key,
                title: args.title,
                summary: args.summary,
                body: args.body,
                clear_body: args.clear_body,
                attrs: None,
                aliases: args.aliases,
                evidence: args.evidence,
                confidence: args.confidence,
                base_rev: args.base_rev,
            };
            let line =
                serde_json::to_string(&record).map_err(|_| IntegrationError::InvalidArguments)?;
            Ok(Normalized {
                run_id: args.run_id,
                shard_id: args.shard_id,
                lines: vec![line],
                model: normalize_model(args.model)?,
            })
        }
    }
}

/// Remembers a plan that `curation_plan` just issued to `client_id`, so only
/// that client can stage records for its run. Best effort and silent: a caller
/// that is not an eligible local principal, or that has no room for another
/// draft, causes no state write, and a failed registration only means the
/// credential cannot submit for that run. Returns whether the run was
/// registered.
pub fn register_issued_plan(
    state: &StateStore,
    tier: mcp::Tier<'_>,
    client_id: &str,
    plan: &Value,
) -> bool {
    let Ok(plan) = serde_json::from_value::<CurationPlan>(plan.clone()) else {
        return false;
    };
    let Ok(json) = serde_json::to_string(&plan) else {
        return false;
    };
    let eligible = crate::clients::is_eligible_local_principal(
        state,
        matches!(tier, mcp::Tier::Local),
        client_id,
    )
    .unwrap_or(false);
    state
        .register_curation_run(client_id, eligible, &plan.topic_id, &plan.run_id, &json)
        .unwrap_or(false)
}

impl IntegrationCore<'_> {
    /// Executes one credentialed curated-write call. Returns the receipt
    /// object (the caller wraps it in the untrusted-data envelope).
    pub fn execute_client_curation_write(
        &self,
        state: &StateStore,
        tier: mcp::Tier<'_>,
        credential: &str,
        tool: WriteToolName,
        arguments: &Value,
    ) -> Result<Value> {
        let _privacy = self.disclosure_fence()?;
        let lease = self.security.require_unlocked()?;
        let hash = crate::clients::credential_hash(credential)?;
        let call = normalize(tool, arguments)?;

        // The credential and its policy revision in one consistent snapshot.
        // Anything unknown, ineligible or issued to a different client is the
        // same opaque denial.
        let local_listener = matches!(tier, mcp::Tier::Local);
        let scope = state
            .authorize_client_read_scope(&hash)?
            .ok_or(IntegrationError::AccessDenied)?;
        let eligible =
            crate::clients::is_eligible_local_principal(state, local_listener, &scope.client_id)?;
        let auth = state
            .authorize_client_curation(&hash, eligible)?
            .ok_or(IntegrationError::AccessDenied)?;
        if auth.client_id != scope.client_id || auth.policy_revision != scope.policy_revision {
            return Err(IntegrationError::AccessDenied);
        }
        // A caller at the open-draft cap is told so (413) when this call could
        // only have started another draft. Unknown and foreign run ids get the
        // same answer, so it says nothing about whose run an id is.
        let run = state.load_curation_run(&auth.client_id, &call.run_id)?;
        let has_draft = match &run {
            Some(run) => state
                .get_generation(&run.generation_id)?
                .is_some_and(|g| g.status == GenerationStatus::Staged),
            None => false,
        };
        if !has_draft && state.curation_draft_cap_reached(&auth.client_id)? {
            return Err(IntegrationError::ResourceLimit);
        }
        let run = run.ok_or(IntegrationError::AccessDenied)?;
        let plan: CurationPlan = serde_json::from_str(&run.plan_json)
            .map_err(|_| IntegrationError::Authority(mind_place_state::StateError::Corrupt))?;
        if plan.run_id != call.run_id || plan.topic_id != run.topic_id {
            return Err(IntegrationError::Authority(
                mind_place_state::StateError::Corrupt,
            ));
        }
        let read = ReadScope::AllVisible {
            client_id: auth.client_id.clone(),
        };

        let fence = mind_place_state::CurationWriteFence {
            client_id: &auth.client_id,
            policy_revision: auth.policy_revision,
            topic_id: &plan.topic_id,
            local_principal: true,
        };
        let live = || -> Result<()> {
            self.security.validate_lease(lease)?;
            if state
                .authorize_client_hash(&hash, ClientCapability::Read)?
                .as_deref()
                == Some(auth.client_id.as_str())
                && state.curation_write_fence_holds(&fence)?
            {
                Ok(())
            } else {
                Err(IntegrationError::AccessDenied)
            }
        };
        live()?;
        let receipt = curation_gate::stage_curation_run_submission(
            self,
            state,
            &RunSubmission {
                plan: &plan,
                shard_id: &call.shard_id,
                lines: &call.lines,
                client_id: &auth.client_id,
                policy_revision: auth.policy_revision,
                scope: &read,
                model_id: &call.model,
            },
            &mut || live(),
        )?;
        // Never disclose a receipt for a request that lost its authority.
        live()?;
        let value = serde_json::to_value(&receipt).map_err(|_| IntegrationError::Serialization)?;
        if serde_json::to_vec(&value)
            .map_err(|_| IntegrationError::Serialization)?
            .len()
            > MAX_RESPONSE_BYTES
        {
            return Err(IntegrationError::ResourceLimit);
        }
        Ok(value)
    }
}
