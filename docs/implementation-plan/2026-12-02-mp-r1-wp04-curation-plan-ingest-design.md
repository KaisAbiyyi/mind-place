# MP-R1-WP04 — Design Note: Curation Plan, Faithfulness Ingest Gate, and Topic Coverage

Status: design note for claimed work package `MP-R1-WP04`. Not an acceptance claim; requires independent read-only review (Claude Sonnet 5.5, effort High) and reviewer/owner integration decision.

- **Notion card:** `MP-R1-WP04 · Curation plan and ingest gate`
- **Resource lock:** `curation-jobs`
- **Gate:** `C, IR`
- **Base SHA:** `f390e7a29ece70528fc455a4ef6f28d1248bb43b` (`main`; `integration/r1-curation` not yet created on `origin`, so PR remains `Draft` against `main` until retargeted)
- **Owner decision recorded (2026-12-02):** Proceed on `MP-R1-WP04` without waiting for `MP-R1-WP03-F2` (`PR #232`).
- **Absorbs:** `MP-CUR-01` contract, `MP-CUR-02` deterministic faithfulness gate, and the per-topic coverage count part of `MP-CUR-03`.
- **Out of scope (explicit):** Local MCP write transport (`curation_submit`, `node_patch` -> `MP-R1-WP05`), curation agent skill/prompts (`MP-R1-WP06`), remote cloud gateway (`MP-R1-WP08` / `MP-R1-WP09`), and schema bump beyond v10 (`SCHEMA_VERSION` stays at `10` to stay additive alongside `PR #230`/`PR #232`/`PR #234`).

## 1. Per-Topic Coverage & Compact Topic Index (`crates/state-core/src/curation_coverage.rs`)

- **Per-topic coverage count (`StateStore::topic_coverage`):**
  - Resolves topic by ID or slug (`topics`) without leaking ungranted/redacted sources.
  - Excludes redacted sources (`source_redactions`) and honors caller `scope: Option<&[String]>` (client read grants from `MP-7MCP-02`) before counting `total_sources`, `covered_sources`, `uncovered_sources`, bounded sorted `uncovered_source_ids`, `coverage_ratio`, latest `published_generation_id`, `new_sources_since_last_generation`, and accepted node/edge counts.
  - A source is counted as covered only when cited in `curated_node_evidence_spans` or `curated_edge_evidence_spans` of an accepted (`published`), non-redacted node/edge in that topic.
- **Compact topic index (`StateStore::topic_index`):**
  - Returns compact CNF v1 node metadata (`key`, `kind`, `title`, `rev`, `status`, `aliases`), optional kind/status filters, bounded pagination (`limit <= 200`), and `TopicCoverageSummary`.
  - Redacted nodes and nodes whose current evidence cites sources outside `scope` are stripped before counting, offset, or truncation so `topic_index` never leaks ungranted/redacted existence.

## 2. Read-Only MCP Tools (`curation_plan`, `topic_index`)

- **Additive catalog change (`crates/integration-core/src/lib.rs`, `mcp.rs`, `output_boundary.rs`):**
  - Extends `ToolName` and `tool_catalog()` with `curation_plan` and `topic_index`, both marked `readOnlyHint: true`, `destructiveHint: false`, `idempotentHint: true`.
  - Both use **flat JSON schemas** (`type: "object"`, `additionalProperties: false`, `required: ["topic"]`, scalar/flat-array properties only — no `oneOf`/`anyOf`/`allOf`/union-type arrays).
- **`curation_plan`:**
  - Read-only deterministic planner reading topic scope + `index.sqlite3` `revisions` + verified archive snapshots (`CaptureArchiveReader::read_capture` + `verify_snapshot`, under `disclosure_fence` and lease checks).
  - Restricts candidate topic sources strictly to non-redacted sources within the caller's read-grant allowlist (`scope`), optionally narrowed by `source_ids` and `include_covered = false`.
  - Partitions source conversations deterministically into bounded contiguous message windows `[start_msg, end_msg)` across `<= 64` shards (`shard-01`..`shard-N`, plus `"reconcile"` spanning the union of planned slices), emitting a deterministic `run_id` (`crun:v1:<sha256>`), `plan_sha256`, `coverage`, and `topic_index`.
  - Both `curation_plan` and `topic_index` pass through `output_boundary::wrap_untrusted` (`_mp_boundary` envelope with extracted provenance).

## 3. Transport-Independent Ingest Gate (`crates/integration-core/src/curation_gate.rs`)

- Processes shard submissions (`CurationSubmission` carrying `shard_id`, `asserted_by`, optional `model_id`, and JSONL lines or `Vec<CnfRecord>`) against a `CurationPlan`, returning a detailed `CurationIngestReceipt` with `staged_generation`, `ops_staged`, `rejected_items`, `pending_conflicts`, and `merged_keys` before an explicit owner publish (`publish_generation`) commits them atomically:
  1. **Schema & Bounds:** Strict CNF v1 validation (`CnfRecord::from_json_line` <= 8 KiB, closed enums, `Brief` body exclusion, `Exact` quote presence, same-topic enforcement).
  2. **Scope & Archive Evidence Gate:** Every evidence span `{ src, msg, span: [start, end], sha, quote }` must target a source not in `source_redactions`, must fall within the submitted shard's planned `(source_id, [start_msg, end_msg))` window (or run union for `"reconcile"`), must load from the verified archive `snapshot_id`, must extract the Unicode char slice `[start..end)` of `message.text`, must verify `sha256:` digest (rejecting unverified/mismatched digests cleanly), and must byte-for-byte match `quote` when `profile == exact` (or whenever `quote` is supplied in `detailed`/`brief`). Uncited, poisoned, out-of-scope, or mismatched records are recorded in `rejected_items` and never staged.
  3. **Parallel Shard Key & Alias Convergence:** In deterministic `(shard_id, seq)` order across shards in one run, identical keys or same-kind/topic records sharing normalized aliases (or matching an existing published node's alias in DB) deterministically merge onto one canonical key (`merged_keys`), unifying deduplicated evidence spans (`<= 16`), normalized aliases (`<= 16`), scalar fields, and rewriting intra-batch `Link`/`Unlink`/`Supersede` references cleanly so parallel shards converge on a single staged node without spurious revision errors.
  4. **Revision Conflict Handling & Staged Publish:** Operations whose `base_rev` mismatches the live published node revision (or stale `base_rev < current_rev` merges against an already-published node) are isolated into `pending_conflicts` instead of overwriting accepted state or poisoning valid items. Clean accepted ops enter a `staged` `curation_generations` row via `StateStore::create_staged_generation` + `append_staged_ops`, and explicit owner publish transitions via `StateStore::publish_generation` into accepted `curated_nodes`/`curated_edges`/`curated_node_revisions`.
