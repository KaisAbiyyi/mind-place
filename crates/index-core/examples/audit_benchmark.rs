//! MP-R1-WP09.8 (Part C.6): the audit benchmark as a repeatable program.
//!
//! Synthetic chats only, in a temporary folder that is removed at the end. It
//! never opens the real Mind Place data folder and takes no path.
//!
//! ```text
//! cargo run --release -p mind-place-index --features sqlcipher-preview \
//!     --example audit_benchmark -- [chats] [messages per chat]
//! ```
//!
//! One JSON object on stdout; every time is in milliseconds. Exit code 1 when a
//! target of the brief is missed (targets apply to 500 chats, release build).
use mind_place_archive::Capture;
use mind_place_index::vault_archive::VaultCaptureStore;
use mind_place_security::{vault::CryptoVault, SecurityGate};
use std::time::Instant;

fn chat(number: usize, messages: usize, revision: usize) -> Capture {
    let id = format!("123e4567-e89b-12d3-a456-{number:012}");
    let messages: Vec<_> = (0..messages)
        .map(|index| {
            let role = if index % 2 == 0 { "user" } else { "assistant" };
            serde_json::json!({
                "id": format!("synthetic-{number}-{index}"),
                "role": role,
                "text": format!(
                    "Synthetic message {index} of chat {number}, revision {revision}. {}",
                    "plain filler words for a realistic paragraph ".repeat(20)
                ),
                "format": "markdown",
                "attachments": []
            })
        })
        .collect();
    serde_json::from_value(serde_json::json!({
        "schema_version": 1,
        "provider": "claude",
        "conversation_id": id,
        "source_url": format!("https://claude.ai/chat/{id}"),
        "title": format!("Synthetic chat {number}"),
        "captured_at": "2026-12-01T03:00:00Z",
        "capture_method": "manual-dom",
        "completeness": "partial",
        "warnings": [],
        "messages": messages,
    }))
    .expect("synthetic capture")
}

fn timed<T>(operation: impl FnOnce() -> T) -> (T, f64) {
    let started = Instant::now();
    let value = operation();
    (value, started.elapsed().as_secs_f64() * 1000.0)
}

fn main() {
    let mut arguments = std::env::args().skip(1);
    let mut number = |fallback: usize| {
        arguments
            .next()
            .map_or(fallback, |value| value.parse().expect("a whole number"))
    };
    let chats = number(500);
    let messages = number(20);

    let home = tempfile::tempdir().expect("temporary folder");
    let gate = SecurityGate::open(home.path().join("security.json")).unwrap();
    gate.initialize(b"synthetic-benchmark-secret").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let (vault, recovery, manifest) = CryptoVault::provision(&gate, lease).unwrap();
    let root = home.path().join("vault");
    manifest.persist_new(&root).unwrap();
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    let ok = || Ok(());

    let ((), fill) = timed(|| {
        for index in 0..chats {
            store.save(chat(index, messages, 0)).unwrap();
        }
    });
    let sync_all = || {
        let authority = store.open_state_store().unwrap();
        let index = store.open_index_store().unwrap();
        index.sync_vault_with_check(&store, &authority, ok).unwrap()
    };
    let (first, first_pass) = timed(sync_all);
    assert_eq!(first.sources as usize, chats);
    let (unchanged, unchanged_pass) = timed(sync_all);
    assert_eq!(unchanged.inserted_revisions, 0);

    // What the app does after each browser capture: save, then update search.
    let mut save = Vec::new();
    let mut save_search = Vec::new();
    for round in 1..=5 {
        let (saved, took) = timed(|| store.save(chat(round, messages, round)).unwrap());
        save.push(took);
        let (stats, took) = timed(|| {
            let authority = store.open_state_store().unwrap();
            let index = store.open_index_store().unwrap();
            index
                .sync_vault_chat_with_check(&store, &authority, &saved.id, ok)
                .unwrap()
        });
        assert_eq!(stats.inserted_revisions, 1);
        save_search.push(took);
    }
    let (list, chat_list) = timed(|| store.list("").unwrap());
    assert_eq!(list.len(), chats);
    let (_, open_chat) = timed(|| store.read(&list[0].id, None).unwrap());
    let (_, search) = timed(|| {
        let index = store.open_index_store().unwrap();
        index.search("synthetic", false, 20).unwrap()
    });

    // The first use after a new unlock, when every health scan runs once.
    gate.lock();
    gate.unlock(b"synthetic-benchmark-secret").unwrap();
    let lease = gate.require_unlocked().unwrap();
    let vault = CryptoVault::restore_with_recovery(&gate, lease, &manifest, &recovery).unwrap();
    let store = VaultCaptureStore::open(&root, vault, &gate, lease).unwrap();
    let (_, chat_list_after_unlock) = timed(|| store.list("").unwrap());
    let (_, unchanged_pass_after_unlock) = timed(|| {
        let authority = store.open_state_store().unwrap();
        let index = store.open_index_store().unwrap();
        index.sync_vault_with_check(&store, &authority, ok).unwrap()
    });

    let worst = |values: &[f64]| values.iter().copied().fold(0.0, f64::max);
    let targets = [
        ("one_chat_search_update", worst(&save_search), 500.0),
        ("unchanged_pass", unchanged_pass, 1000.0),
        ("chat_list", chat_list, 500.0),
    ];
    let missed: Vec<_> = targets
        .iter()
        .filter(|(_, took, limit)| took >= limit)
        .map(|(name, _, _)| *name)
        .collect();
    let round = |value: f64| (value * 10.0).round() / 10.0;
    println!(
        "{}",
        serde_json::to_string_pretty(&serde_json::json!({
            "chats": chats,
            "messages_per_chat": messages,
            "optimized": !cfg!(debug_assertions),
            "fill_ms": round(fill),
            "first_pass_ms": round(first_pass),
            "unchanged_pass_ms": round(unchanged_pass),
            "save_one_chat_ms_worst_of_5": round(worst(&save)),
            "one_chat_search_update_ms_worst_of_5": round(worst(&save_search)),
            "chat_list_ms": round(chat_list),
            "chat_list_after_unlock_ms": round(chat_list_after_unlock),
            "unchanged_pass_after_unlock_ms": round(unchanged_pass_after_unlock),
            "open_chat_ms": round(open_chat),
            "search_ms": round(search),
            "targets_missed": missed,
        }))
        .unwrap()
    );
    drop(store);
    if !missed.is_empty() && chats >= 500 && !cfg!(debug_assertions) {
        drop(home);
        std::process::exit(1);
    }
}
