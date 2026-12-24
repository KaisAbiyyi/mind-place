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
    begin_unlocked, disclosure_fence, gated_blocking, legacy_archive, open_owner_state,
    owner_vault, read_memory_authority, security_error, vaulted_blocking, AppState,
};
use mind_place_archive::ConversationSummary;
use mind_place_index::vault_archive::StagedPackageChat;
use mind_place_state::{
    ConstellationGraph, ConstellationNodeDetail, ConstellationQuery, CuratedMemoryList,
    CuratedMemoryQuery, PackageMemberRemovalReceipt, StagedGenerationReview,
    StagedGenerationSummary, StagedPackageConversation, StateStore, CONSTELLATION_MAX_KEY_BYTES,
    MEMORY_FIND_MAX_CHARS, REVIEW_MAX_GENERATIONS,
};
use serde::Serialize;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use tauri::State;

const NOT_READY: &str = "MP_STATE_NOT_READY:authoritative state not ready";
const INVALID_INPUT: &str = "MP_STATE_INVALID_VALUE:input is too long";
/// Renderer-supplied text is capped before it reaches a blocking worker or the parser.
const MAX_TOPIC_BYTES: usize = 64;
const MAX_FIND_BYTES: usize = 4 * 64; // 64 characters, up to four bytes each
const MAX_MEMORY_QUERY_BYTES: usize = 4 * MEMORY_FIND_MAX_CHARS;
const MAX_ID_BYTES: usize = 256;

fn capped(value: &str, max: usize) -> Result<(), String> {
    if value.len() > max {
        return Err(INVALID_INPUT.to_owned());
    }
    Ok(())
}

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
    capped(topic.as_deref().unwrap_or(""), MAX_TOPIC_BYTES)?;
    capped(find.as_deref().unwrap_or(""), MAX_FIND_BYTES)?;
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
    capped(&key, CONSTELLATION_MAX_KEY_BYTES)?;
    read_memory_authority(&state, move |authority| authority.constellation_node(&key)).await
}

#[tauri::command]
pub(super) async fn list_curated_memories(
    state: State<'_, AppState>,
    topic: Option<String>,
    query: Option<String>,
) -> Result<CuratedMemoryList, String> {
    capped(topic.as_deref().unwrap_or(""), MAX_TOPIC_BYTES)?;
    capped(query.as_deref().unwrap_or(""), MAX_MEMORY_QUERY_BYTES)?;
    read_memory_authority(&state, move |authority| {
        authority.curated_memory_list(&CuratedMemoryQuery {
            topic_slug: topic.as_deref(),
            query: query.as_deref(),
        })
    })
    .await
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
    capped(&generation_id, MAX_ID_BYTES)?;
    read_memory_authority(&state, move |authority| {
        authority.review_staged_generation(&generation_id)
    })
    .await
}

fn match_legacy_package_chats(
    wanted: &[StagedPackageConversation],
    conversations: &[ConversationSummary],
) -> Vec<StagedPackageChat> {
    let by_key: HashMap<(&str, &str), &ConversationSummary> = conversations
        .iter()
        .map(|summary| {
            (
                (summary.provider.as_str(), summary.conversation_id.as_str()),
                summary,
            )
        })
        .collect();
    let mut out = Vec::with_capacity(wanted.len());
    for entry in wanted {
        if mind_place_index::conversation_source_id(&entry.provider, &entry.conversation_id)
            .as_deref()
            != Some(entry.source_id.as_str())
        {
            continue;
        }
        let Some(summary) = by_key.get(&(entry.provider.as_str(), entry.conversation_id.as_str()))
        else {
            continue;
        };
        out.push(StagedPackageChat {
            source_id: entry.source_id.clone(),
            provider: summary.provider.clone(),
            title: summary.title.clone(),
            captured_at: summary.captured_at.clone(),
        });
    }
    out
}

/// MP-R1-WP05A Part B: human chat titles for the members of one staged draft
/// package. Desktop owner command only, never exposed over MCP. Takes only a
/// generation id (never arbitrary source ids) and returns catalogue metadata
/// only (no message text or excerpts).
#[tauri::command]
pub(super) async fn resolve_staged_package_chats(
    state: State<'_, AppState>,
    generation_id: String,
) -> Result<Vec<StagedPackageChat>, String> {
    capped(&generation_id, MAX_ID_BYTES)?;
    let vault_gen = generation_id.clone();
    if let Some(chats) =
        vaulted_blocking(&state, move |vault| vault.staged_package_chats(&vault_gen)).await?
    {
        return Ok(chats);
    }
    let wanted = read_memory_authority(&state, move |authority| {
        authority.staged_package_conversations(&generation_id)
    })
    .await?;
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let store = legacy_archive(&state)?;
    let conversations = gated_blocking(&state, move || store.list("")).await?;
    Ok(match_legacy_package_chats(&wanted, &conversations))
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

/// Owner decision: remove one staged chat from a draft package before
/// publishing. Any staged records citing that chat will be withheld.
#[tauri::command]
pub(super) async fn remove_package_member(
    state: State<'_, AppState>,
    generation_id: String,
    source_id: String,
) -> Result<PackageMemberRemovalReceipt, String> {
    capped(&generation_id, MAX_ID_BYTES)?;
    capped(&source_id, MAX_ID_BYTES)?;
    owner_review_write(&state, move |authority| {
        authority.remove_package_member(&generation_id, &source_id)
    })
    .await
}

/// Owner decision: accept a reviewed staged generation into the accepted store.
#[tauri::command]
pub(super) async fn publish_staged_generation(
    state: State<'_, AppState>,
    generation_id: String,
) -> Result<ReviewDecisionReceipt, String> {
    capped(&generation_id, MAX_ID_BYTES)?;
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
    capped(&generation_id, MAX_ID_BYTES)?;
    owner_review_write(&state, move |authority| {
        authority.reject_generation(&generation_id).map(|_| ())
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn renderer_text_is_capped_before_any_work() {
        assert!(capped(&"a".repeat(MAX_TOPIC_BYTES), MAX_TOPIC_BYTES).is_ok());
        assert_eq!(
            capped(&"a".repeat(MAX_TOPIC_BYTES + 1), MAX_TOPIC_BYTES),
            Err(INVALID_INPUT.to_owned())
        );
        assert!(capped(&"x".repeat(1_000_000), CONSTELLATION_MAX_KEY_BYTES).is_err());
    }

    #[test]
    fn receipt_exposes_only_a_count() {
        let json = serde_json::to_string(&ReviewDecisionReceipt { items_applied: 3 }).unwrap();
        assert_eq!(json, r#"{"items_applied":3}"#);
    }

    #[test]
    fn legacy_package_chat_matcher_checks_canonical_source_id() {
        let canonical = mind_place_index::conversation_source_id("chatgpt", "conv-1").unwrap();
        let wanted = vec![
            StagedPackageConversation {
                source_id: canonical.clone(),
                provider: "chatgpt".into(),
                source_namespace: "mind-place-chatgpt-archive-v1".into(),
                conversation_id: "conv-1".into(),
            },
            StagedPackageConversation {
                source_id: format!("src:v1:{}", "f".repeat(64)),
                provider: "chatgpt".into(),
                source_namespace: "foreign-namespace".into(),
                conversation_id: "conv-2".into(),
            },
        ];
        let summaries = vec![
            ConversationSummary {
                id: "archive-1".into(),
                provider: "chatgpt".into(),
                conversation_id: "conv-1".into(),
                title: "Quarterly tax notes".into(),
                source_url: "https://chatgpt.com/c/conv-1".into(),
                conversation_date: None,
                date_source: None,
                captured_at: "2026-12-10T09:00:00Z".into(),
                message_count: 4,
                snapshot_count: 1,
                completeness: "complete".into(),
                warnings: Vec::new(),
            },
            ConversationSummary {
                id: "archive-2".into(),
                provider: "chatgpt".into(),
                conversation_id: "conv-2".into(),
                title: "Foreign namespace chat".into(),
                source_url: "https://chatgpt.com/c/conv-2".into(),
                conversation_date: None,
                date_source: None,
                captured_at: "2026-12-10T09:05:00Z".into(),
                message_count: 2,
                snapshot_count: 1,
                completeness: "complete".into(),
                warnings: Vec::new(),
            },
        ];
        let matched = match_legacy_package_chats(&wanted, &summaries);
        assert_eq!(matched.len(), 1);
        assert_eq!(matched[0].source_id, canonical);
        assert_eq!(matched[0].title, "Quarterly tax notes");
        assert_eq!(matched[0].provider, "chatgpt");
    }
}
