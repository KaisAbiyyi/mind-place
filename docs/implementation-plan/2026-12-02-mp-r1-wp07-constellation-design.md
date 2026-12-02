# MP-R1-WP07 — Design note: Constellation from curated nodes

Status: design note for claimed work package `MP-R1-WP07`. Not an acceptance claim.

- **Notion card:** `MP-R1-WP07 · Constellation from curated nodes`
- **Resource locks:** `ui-memory`, `graph-query` (also covers the absorbed locks of `MP-UI2-07` `src/ui2/constellation` and `MP-UI2-BG-01` `read_memory_constellation`)
- **Gate:** `C`
- **Base SHA:** `f390e7a29ece70528fc455a4ef6f28d1248bb43b` (`main`)
- **Absorbs:** `MP-UI2-07` (Constellation page), `MP-UI2-BG-01` (bounded graph query G1) and the review screen of `MP-UX-06`
- **Out of scope (explicit):** curation tools and the ingest gate (`MP-R1-WP04`/`WP05`), the agent kit that runs a real "refresh" (`WP06`), the Settings name picker for the page (`MP-UI2-10`), "Chats behind this" (`MP-UI2-BG-02` / G2), per-topic coverage bar (WP04 owns the coverage count).

## 1. Decisions

1. **Source of the graph is the accepted curated store, not the raw archive.** `MP-UI2-BG-01` was written when no curated layer existed (it proposed classifying memory claims). `MP-R1-WP03` delivered `curated_nodes` / `curated_edges`, so G1 becomes a bounded projection of those tables. `read_archive_hive` is untouched and no longer feeds this page (placement matrix `DEV-02`).
2. **No replay, no whole-store load.** The read path is plain indexed SQL with `LIMIT`s (`crates/state-core/src/curated_graph.rs`). A node update changes one row set and the next read sees it; nothing rebuilds. The existing `load_published_projection_from_db` readers load every node, revision and edge per call and stay out of this hot path.
3. **Bounds:** 120 nodes, 240 edges, 200 topics, 64-character find text, 50 revisions and 50 related items per node, 3 quotes of 240 characters per node, 50 review exceptions and a 5-item sample per generation. Truncation is reported, never silent.
4. **Redaction first.** A node whose evidence ever touched a redacted source (any revision) is excluded before it is counted, ranked, truncated or described. Edges are hidden when their own evidence is redacted or either end is hidden. Topic counts and the "store is empty" flag use the same filter.
5. **Evidence is summarised.** The aside gets "N saved chats, M passages" and at most three verbatim quotes (only where the generation profile stored them). Source ids, span hashes and message indexes never leave the backend.
6. **Review by exception is advisory and deterministic.** For a staged generation the backend streams the op log and reports counts, items that need a decision (stale `base_rev`, replace/remove/unlink, confidence below 0.5) and a 5-item sample ranked by `sha256(generation:shard:seq)`. Publishing still enforces revision checks; the screen disables Publish while any item conflicts.
7. **Owner decision commands** (`publish_staged_generation`, `reject_staged_generation`) run under `document_authority_gate`, the same gate as Lock, with the lease checked inside the gate; the outcome is decided in the gate. They are desktop commands only, never MCP tools.
8. **"Refresh this node" is honest.** The curation plan and ingest gate arrive with WP04 and WP05 and the agent kit with WP06, so Mind Place cannot run a refresh itself yet. The button copies a plain-language request, including the node's reference, for the owner's AI app. WP06 replaces the copied text with a one-shard plan.

## 2. Design gap ledger (guide is silent; protocol steps 1-8 of `UI-PRINCIPLES.md`)

| capability | person's job | class | destination | pattern used | owner review |
| --- | --- | --- | --- | --- | --- |
| Find a topic (placement matrix row 12) | Narrow a busy map to one topic by typing its name. | Search | Constellation | One text field above the map plus topic chips (chip group) | n |
| Node aside (row 6/13 partly) | Read what a node says, where it came from and what replaced it. | Detail | Constellation | Info-style aside: summary, related list rows, "Based on N saved chats", collapsed Technical details | n |
| Superseded link | See that an older decision was replaced and open the new one. | Detail | Constellation aside | Tag "Replaced" plus two list rows (replaces / replaced by) | n |
| Refresh this node | Ask my AI app to re-check a node against newer chats. | Configure/Connect | Constellation aside | Secondary button that copies a request (clipboard toast); disabled with reason when clipboard is unavailable | **y** (replaced by a real action in WP06) |
| Accessible list alternative | Use the map without a pointer or a screen. | Browse | Constellation | Card list of the same nodes, switchable with a segmented control (Map / List) | n |
| Waiting for review | Know that an AI proposed changes and decide quickly. | Status, Warning | Constellation | One banner with an action at the top of the page | n |
| Review screen (MP-UX-06) | Approve or discard an AI's proposal by looking only at what needs a decision. | Detail, Danger | Constellation (in-page view with Back) | Summary stat row, list cards for "Needs your decision" and "A few picked at random", Publish (primary) and inline two-step Discard | **y** (in-page view because the shell has no child route renderer; revisit with the shell owner) |

## 3. Copy and i18n

English and Indonesian ship together in `src/ui2/i18n`. Node text is AI-written derived text; per-language versions are not stored by CNF v1, so the node text is shown as written and the page says so under Technical details ("Written by an AI app"). No identifiers, hashes, revisions or model names appear in default views.

## 4. Verification plan

State-core integration tests (`crates/state-core/tests/curated_graph.rs`), page and review tests with a fake native bridge, i18n parity, UI rules lint, typecheck, build, plus light/dark, EN/ID, three-width screenshots from a fixture harness. Real-app walkthrough on WebView2 is `NOT_RUN` here and belongs to the WP10 batched runbook.
