//! MP-R1-WP07 owner commands for the Constellation page and the review screen.
//!
//! Desktop only, never exposed over MCP. Reads run through the shared unlocked
//! authority path (epoch lease before and after, disclosure fence in vault
//! mode) and return bounded, evidence-summarised projections of the accepted
//! curated store; raw source ids and span hashes never cross this boundary.
//! Publishing or rejecting a staged generation is the owner's explicit review
//! decision. Those two writes run under `document_authority_gate`, the same
//! gate Lock takes, so exactly one outcome exists: Lock first (nothing is
//! written) or commit first (Lock waits). The outcome is decided inside the
//! gate, so there is no trailing lease check that could misreport a commit.
use crate::{
    begin_unlocked, disclosure_fence, open_owner_state, owner_vault, read_memory_authority,
    security_error, AppState,
};
use mind_place_state::{
    ConstellationGraph, ConstellationNodeDetail, ConstellationQuery, StagedGenerationReview,
    StagedGenerationSummary, StateStore, REVIEW_MAX_GENERATIONS,
};
use serde::Serialize;
use std::sync::atomic::Ordering;
use tauri::State;

const NOT_READY: &str = "MP_STATE_NOT_READY:authoritative state not ready";

/// What the renderer learns about a completed review decision.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
pub(crate) struct ReviewDecisionReceipt {
    pub items_applied: usize,
}

#[tauri::command]
pub(super) async fn read_constellation(
    state: State<'_, AppState>,
    topic: Option<String>,
    find: Option<String>,
) -> Result<ConstellationGraph, String> {
    read_memory_authority(&state, move |authority| {
        authority.constellation_graph(&ConstellationQuery {
            topic_slug: topic.as_deref(),
            find: find.as_deref(),
        })
    })
    .await
}

#[tauri::command]
pub(super) async fn read_constellation_node(
    state: State<'_, AppState>,
    key: String,
) -> Result<Option<ConstellationNodeDetail>, String> {
    read_memory_authority(&state, move |authority| authority.constellation_node(&key)).await
}

#[tauri::command]
pub(super) async fn list_staged_generations(
    state: State<'_, AppState>,
) -> Result<Vec<StagedGenerationSummary>, String> {
    read_memory_authority(&state, |authority| {
        authority.staged_generation_reviews(REVIEW_MAX_GENERATIONS)
    })
    .await
}

#[tauri::command]
pub(super) async fn review_staged_generation(
    state: State<'_, AppState>,
    generation_id: String,
) -> Result<StagedGenerationReview, String> {
    read_memory_authority(&state, move |authority| {
        authority.review_staged_generation(&generation_id)
    })
    .await
}

/// Persistent owner step, decided under the Lock gate (see module docs).
async fn owner_review_write<T: Send + 'static>(
    state: &AppState,
    operation: impl FnOnce(StateStore) -> mind_place_state::Result<T> + Send + 'static,
) -> Result<T, String> {
    let lease = begin_unlocked(state)?;
    let vault = owner_vault(state);
    let state_path = state.state_path.clone();
    let security = state.security.clone();
    let gate = state.document_authority_gate.clone();
    let ready = state.authority_ready.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _gate = gate.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if !ready.load(Ordering::Acquire) {
            return Err(NOT_READY.to_owned());
        }
        security.validate_lease(lease).map_err(security_error)?;
        let _privacy =
            disclosure_fence(&vault).map_err(|error| format!("{}:{}", error.code(), error))?;
        let authority = open_owner_state(&vault, &state_path)
            .map_err(|error| format!("{}:{}", error.code(), error))?;
        operation(authority).map_err(|error| format!("{}:{}", error.code(), error))
    })
    .await
    .map_err(|error| error.to_string())?
}

/// Owner decision: accept a reviewed staged generation into the accepted store.
#[tauri::command]
pub(super) async fn publish_staged_generation(
    state: State<'_, AppState>,
    generation_id: String,
) -> Result<ReviewDecisionReceipt, String> {
    owner_review_write(&state, move |authority| {
        let receipt = authority.publish_generation(&generation_id)?;
        Ok(ReviewDecisionReceipt {
            items_applied: receipt.ops_applied,
        })
    })
    .await
}

/// Owner decision: discard a staged generation. Raw evidence is untouched and
/// the rejected generation stays in the history of what agents proposed.
#[tauri::command]
pub(super) async fn reject_staged_generation(
    state: State<'_, AppState>,
    generation_id: String,
) -> Result<(), String> {
    owner_review_write(&state, move |authority| {
        authority.reject_generation(&generation_id).map(|_| ())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_exposes_only_a_count() {
        let json = serde_json::to_string(&ReviewDecisionReceipt { items_applied: 3 }).unwrap();
        assert_eq!(json, r#"{"items_applied":3}"#);
    }
}
