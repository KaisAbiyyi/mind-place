# MP-R1-WP04 — Design Note: Curation Plan, Faithfulness Ingest Gate, and Topic Coverage

Status: design note for claimed work package `MP-R1-WP04`. Not an acceptance claim; requires independent read-only review (Claude Sonnet 5.5, effort High) and reviewer/owner integration decision.

- **Notion card:** `MP-R1-WP04 · Curation plan and ingest gate`
- **Resource lock:** `curation-jobs`
- **Gate:** `C, IR`
- **Base SHA:** `a1d9cc1` (`integration/r1-curation`, carrying `#234` `MP-R1-WP07` and `#232` `MP-R1-WP03-F2`)
- **Owner decision recorded (2026-12-02):** Proceed on `MP-R1-WP04` without waiting for `MP-R1-WP03-F2` (`PR #232`); subsequently rebased cleanly onto `integration/r1-curation`.
- **Absorbs:** `MP-CUR-01` contract, `MP-CUR-02` deterministic faithfulness gate, and the per-topic coverage count part of `MP-CUR-03`.
- **Out of scope (explicit):** Local MCP write transport (`curation_submit`, `node_patch` -> `MP-R1-WP05`), curation agent skill/prompts (`MP-R1-WP06`), remote cloud gateway (`MP-R1-WP08` / `MP-R1-WP09`), and schema bump beyond v10 (`SCHEMA_VERSION` stays at `10`).

## 1. Per-Topic Coverage & Compact Topic Index (`crates/state-core/src/curation_coverage.rs`)

- **Per-topic coverage count (`StateStore::topic_coverage`, `StateStore::topic_coverage_scoped`, `StateStore::topic_source_members`):**
  - Resolves topic by ID or slug (`topics`) without leaking ungranted/redacted sources.
  - Excludes redacted sources via `source_is_redacted` (`settings` tombstones prefixed `privacy:source-redaction:v1:`) and honors `granted_sources: Option<&[String]>` (client read grants from `MP-7MCP-02`) before computing `TopicCoverageSummary` (`total_sources`, `covered_sources`, `uncovered_sources`, `published_nodes`, `active_edges`, `members: Vec<TopicSourceMember>`).
  - A source counts as covered only when cited in `curated_node_evidence_spans` of an accepted (`published`, non-retired) visible node or `curated_edge_evidence_spans` of an accepted active visible edge in that topic. Staged generations never count toward coverage.
- **Compact topic index (`StateStore::topic_index`):**
  - Returns `TopicIndexResponse` carrying `TopicCoverageCounts` plus compact `TopicIndexEntry` records (`node_id`, `canonical_key`, `kind`, `slug`, `title`, optional `summary` via `include_summaries`, `aliases`, `rev`, `status`, `asserted_by`, and `source_ids`), with optional `kind` / `include_superseded` filters and bounded pagination (`DEFAULT_TOPIC_INDEX_LIMIT = 100`, `MAX_TOPIC_INDEX_LIMIT = 500`). Never returns evidence quotes, offsets, or raw capture text.
  - Redacted nodes and nodes whose evidence cites sources outside `granted_sources` are stripped before counting, offset, or limit slicing so `topic_index` never acts as an existence oracle.
- **Plan MAC key (`StateStore::plan_mac_key`, `StateStore::read_plan_mac_key`):**
  - Persists an install-local 256-bit HMAC key under `settings` (`curation:plan-mac-key:v1`), lazily initialized on plan issuance and checked fail-closed during ingest.

## 2. Read-Only MCP Tools (`curation_plan`, `topic_index`)

- **Additive catalog change (`crates/integration-core/src/lib.rs`, `clients.rs`, `mcp.rs`, `output_boundary.rs`):**
  - Extends `ToolName` and `tool_catalog()` with `curation_plan` and `topic_index`, both marked `readOnlyHint: true`, `destructiveHint: false`.
  - Both use **flat JSON schemas** (`type: "object"`, `additionalProperties: false`, `required: ["topic"]`, scalar/flat-array properties only — zero `oneOf`/`anyOf`/`allOf`/`type` array/`exclusiveMinimum`/`format`).
- **`curation_plan` (`build_curation_plan`):**
  - Read-only deterministic planner reading topic scope + `index.sqlite3` `revisions` (`IndexStore::current_revisions_for_sources`) + verified archive snapshots (`IndexStore::read_verified_capture` / `read_verified_vault_capture` under `disclosure_fence` and unlock lease checks).
  - Restricts candidate topic sources strictly to non-redacted sources within the caller's read-grant allowlist (`scope`), optionally narrowed by `source_ids` and `include_covered = false`.
  - Partitions source conversations deterministically into bounded contiguous message windows `[start_msg, end_msg)` across `<= 64` shards (`shard-001`..`shard-N`), emitting `CurationPlan` with `run_id` (`run:v1:<24 hex>`), `plan_sha256`, `scope_digest`, and `plan_mac` (`hmac-sha256:<64 hex>`).
  - Both `curation_plan` and `topic_index` pass through `output_boundary::wrap_untrusted` (`_mp_boundary` envelope with extracted provenance: `archived_capture` for `curation_plan`, `memory_claim` for `topic_index`).

## 3. Transport-Independent Ingest Gate (`crates/integration-core/src/curation_gate.rs`)

- Processes shard submissions (`CurationIngestRequest { plan, generation_id, asserted_by, model_id, base_generation_id, publish, caller_scope, submissions }`) returning `CurationIngestReceipt` (`run_id`, `topic_id`, `topic_slug`, `generation_id`, `status`, `accepted_ops`, `raw_valid_records`, `converged_merges`, `rejected_items`, `pending_conflicts`, `published_receipt`, `coverage`):
  1. **Plan Authentication, Caller Scope Binding & Owner-Only Publish:**
     - `ingest_curation_submissions` verifies `plan.plan_mac` in constant time against the install-local `curation:plan-mac-key:v1` secret, rejecting any tampered or self-forged plan (`IntegrationError::AccessDenied`) even if `plan_sha256` and `run_id` were recomputed.
     - When `caller_scope` is `Some(granted)`, the plan's authenticated `scope_digest` MUST match the canonical digest of `granted` (preventing unscoped owner plans or another client's plan from being replayed), every `EvidenceSpan.src` must be within `granted` (`RejectionReason::OutsideCallerScope`), and `publish: true` is refused fail-closed (`IntegrationError::AccessDenied`). `publish` remains an explicit owner-only action (`WP05` must always pass `caller_scope: Some(&granted)` and `publish: false`).
  2. **Schema & Bounds:** Strict CNF v1 validation (`CnfRecord::from_json_line` <= 8 KiB, closed enums, `Brief` body exclusion, `Exact` quote presence, same-topic enforcement on all referenced keys including `supersedes` and `to`).
  3. **Scope & Archive Evidence Gate:** Every evidence span `{ src, msg, span: [start, end], sha, quote }` must target a non-redacted active topic source inside `caller_scope` and within the submitted shard's planned `(source_id, [start_msg, end_msg))` window (or run union for `"reconcile"`), must load from the verified archive `snapshot_id`, must extract Unicode char slice `[start..end)` of `message.text`, must verify `sha256:` digest (rejecting unverified/mismatched digests cleanly), and must byte-for-byte match `quote` when `profile == exact` (or whenever `quote` is supplied). Invalid records go to `rejected_items` without staging or poisoning valid neighbors.
  4. **Parallel Shard Key & Alias Convergence:** In deterministic `(shard_id == "reconcile", shard_id, seq)` order, identical canonical keys or same-kind/topic records matching unambiguous normalized aliases/titles/slugs merge onto one canonical key (`converged_merges`), combining deduplicated evidence spans (`<= 16`), aliases (`<= 32` / `MAX_CNF_RECORD_BYTES`), scalar attributes, and rewriting intra-batch `Link`/`Unlink`/`Supersede`/`Patch`/`Retire` references cleanly so parallel shards converge onto a single staged node.
  5. **Revision Conflict Handling & Staged Publish:** Operations whose `base_rev` mismatches the live published node revision (or target an inactive/superseded/retired node) are isolated into `pending_conflicts` instead of overwriting accepted state. Clean accepted ops enter a `staged` `curation_generations` row via `StateStore::create_staged_generation` + `append_staged_ops`, and explicit owner publish transitions via `StateStore::publish_generation`.
