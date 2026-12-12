# MP-R1-WP03 — Design Note: Topic Model and Curated Node Store (CNF v1)

Status: design note for claimed work package `MP-R1-WP03`. Not an acceptance claim; requires independent read-only review (Sonnet 5.5 High) and owner merge decision.

- **Notion card:** `MP-R1-WP03 · Topic model and curated node store (CNF v1)`
- **Resource locks:** `topic-model`, `memory-state-schema`
- **Gate:** `C, IR`
- **Base SHA:** `acdd19e8cb7169f18d15b7d355028b24d65d82a2` (`main`)
- **Absorbs:** `MP-TOP-01` and the authoritative storage slice of `MP-CUR-01`
- **Out of scope (explicit):** MCP tools (`curation_plan`, `topic_index`, `curation_submit`, `node_patch`) and deterministic archive-span ingest gate (`MP-R1-WP04` / `MP-R1-WP05`).

## 1. Unified Topic & Project Model (Extending Existing Tables)

Existing `schema_v1.sql` already defines `topics`, `projects`, `project_topics`, and `scopes`. To avoid duplicate models while making **topic** the primary organizing scope:

1. **Extend `topics` (additive `ALTER TABLE` in `schema_v10.sql`):**
   - `slug TEXT` (unique non-null lowercase ASCII `[a-z0-9-]{1,64}` via partial unique index `idx_topics_slug`)
   - `parent_topic_id TEXT REFERENCES topics(id) ON DELETE RESTRICT` (acyclic hierarchy; cycle check enforced in Rust + self-parent check at SQLite layer)
   - `is_project INTEGER NOT NULL DEFAULT 0 CHECK(is_project IN (0,1))`
   - `work_status TEXT CHECK(work_status IS NULL OR work_status IN ('active','paused','completed','archived'))` (project = topic with work state)
   - `description TEXT`
   - `updated_at INTEGER NOT NULL DEFAULT 0` (backfilled from `created_at`)
   - Consistency checks/triggers enforcing `parent_topic_id != id` and `(is_project = 0 AND work_status IS NULL) OR (is_project = 1 AND work_status IS NOT NULL)`.
2. **Extend `projects` without breaking existing callers:**
   - Add `topic_id TEXT REFERENCES topics(id) ON DELETE RESTRICT` (unique index on non-null `topic_id`).
   - Forward migration v10 links every existing `projects` row to its unified `topics` row (`is_project = 1`, `work_status` mapped from `projects.status`) and populates `project_topics`, reusing `projects.id` in `topics` when not already taken (or deterministic `topic:project:<id>` if collided) and deriving a unique valid slug.
   - Existing `StateStore::create_project` / `get_project` remain backward-compatible and update the unified `topics` + `projects` + `project_topics` records atomically inside one `Immediate` transaction.
3. **Many-to-many topic membership with provenance (`topic_memberships`):**
   - Supports `member_kind` in `('source', 'curated_node', 'memory_claim', 'document')`.
   - Enforces typed FK columns (`source_ref -> source_identities(id)`, `curated_node_id -> curated_nodes(id)`, `memory_claim_id -> memory_claims(id)`, `document_uri -> documents(uri)`) all `ON DELETE RESTRICT` so `PRAGMA foreign_key_check` enforces referential integrity.
   - Provenance fields: `role` (`primary` | `member` | `related`), `asserted_by` (`user` | `model` | `import` | `deterministic`), `epistemic_origin` (`explicit` | `observed` | `inferred` | `summarized`), `evidence_source_ref -> source_identities(id)`, `evidence_locator`, `confidence` (`0.0..=1.0`), `status` (`active` | `superseded` | `retracted`), `superseded_by -> topic_memberships(id)`, `valid_from`, `valid_until`.
   - Non-user assertions require `evidence_source_ref IS NOT NULL`.
   - Partial unique index `(topic_id, member_kind, member_id) WHERE status='active'`.
   - Immutability triggers prevent deleting or altering provenance identity columns after creation; only lifecycle supersession/retraction transitions are allowed.

## 2. Curated Node Store & Staged Generations (CNF v1)

Implemented in `crates/state-core/src/curated.rs` + `schema_v10.sql`:

1. **CNF v1 invariants and closed sets:**
   - Canonical key: `<topic>/<kind>/<slug>` where `<topic>` and `<slug>` match `[a-z0-9-]{1,64}` and `<topic>` resolves to a row in `topics(slug)`.
   - `kind` closed set: `topic`, `entity`, `concept`, `decision`, `fact`, `question`, `task`, `event`, `artifact`.
   - `rel` closed set: `part_of`, `about`, `depends_on`, `supports`, `contradicts`, `supersedes`, `decided_in`, `mentions`, `related_to`.
   - `op` closed set: `upsert`, `patch`, `link`, `unlink`, `supersede`, `retire`.
   - `profile` closed set: `exact`, `detailed`, `brief`.
   - Bounds (CNF v1 §5 & §8): record <= 8 KiB serialized JSON, `title` <= 120 chars, `summary` <= 400 chars, `body` <= 4 KiB (`detailed`/`exact`), `attrs` flat string/number/bool JSON map with <= 16 keys, 1..=16 `evidence` refs (`src` -> `source_identities(id)`, `msg >= 0`, `span_start >= 0`, `span_end > span_start`, `sha` domain-prefixed `b3:<64 hex>` or `sha256:<64 hex>`, optional `quote` required in `exact` profile), informational `confidence` in `0.0..=1.0`, `base_rev >= 0`.
2. **Staged generations & immutable op log:**
   - `curation_generations`: tracks `id`, `topic_id -> topics(id)`, `run_id`, `profile`, `asserted_by`, `model_id`, `status` (`staged` | `published` | `rejected`; there is no `superseded` generation status, only nodes carry `superseded`), `base_generation_id`, `projection_sha256`, timestamps.
   - `curated_op_log`: immutable append-only log (`BEFORE UPDATE`/`DELETE` abort triggers) keyed by `(generation_id, shard_id, seq)` with `op`, `target_key`, `payload_json`, `record_sha256`, `base_rev`, `supersedes_key`, `asserted_by`, `model_id`, `recorded_at_ms`.
   - `curated_op_evidence_spans`: immutable append-only spans `(generation_id, shard_id, seq, ordinal, source_ref -> source_identities(id), msg_index, span_start, span_end, span_sha, quote)` protected by triggers and FKs.
3. **Accepted curated nodes, revisions, edges & evidence:**
   - `curated_nodes`: materialized current state per accepted node (`id`, `topic_id`, `canonical_key`, `kind`, `slug`, `current_rev`, `title`, `summary`, `body`, `attrs_json`, `status`, `supersedes_node_id`, `superseded_by_node_id`, `generation_id`, `asserted_by`, `model_id`, `confidence`, timestamps).
   - `curated_node_aliases`: `(topic_id, alias, node_id)` unique per topic.
   - `curated_node_revisions`: full per-revision snapshots (`(node_id, rev)` PK, `base_rev`, `generation_id`, `op`, `supersedes_node_id`, `superseded_by_node_id`, `asserted_by`, `model_id`, `confidence`, `recorded_at_ms`).
   - `curated_node_evidence_spans`: `(node_id, rev, ordinal)` PK with FK to `curated_node_revisions(node_id, rev)` and `source_identities(id)`.
   - `curated_edges`: `(id)` PK, `topic_id`, `from_node_id`, `rel`, `to_node_id` (`from_node_id <> to_node_id`), `status` (`active` | `unlinked`), `generation_id`, `asserted_by`, `model_id`, `confidence`, timestamps.
   - `curated_edge_evidence_spans`: `(edge_id, ordinal)` PK with FK to `curated_edges(id)` and `source_identities(id)`.
   - `supersedes` A -> B semantics: newer node B links `supersedes` A, A stays visible with `status = 'superseded'` and `superseded_by_node_id = B`, and both carry evidence.

## 3. Migration, Rebuild, Integrity & Read-Only Markdown Export

- **Forward migration (`SCHEMA_VERSION` 9 -> 10):**
  - Plaintext `StateStore::open` creates a verified `VACUUM INTO` backup in `state-backups/` before running `schema_v10.sql` in one `Immediate` transaction.
  - `StateStore::open_encrypted` retains fail-closed refusal of silent migration on existing encrypted vaults; an explicit `#[cfg(feature = "sqlcipher-preview")] StateStore::migrate_encrypted_with_backup` provides caller-consented encrypted online backup outside the vault root before applying pending migrations.
- **Deterministic rebuild:**
  - `StateStore::rebuild_curated_store` replays all `published` `curation_generations` and their `curated_op_log` + `curated_op_evidence_spans` inside one `Immediate` transaction (keeping `PRAGMA foreign_keys = ON`) to reconstruct `curated_nodes`, `curated_node_aliases`, `curated_node_revisions`, `curated_node_evidence_spans`, `curated_edges`, and `curated_edge_evidence_spans` deterministically, returning a canonical `CuratedStoreDigest`.
  - Raw evidence (`source_identities`, `documents`, `document_objects`, `memory_claims`, `archive-v1`) is never modified.
- **Read-only Markdown export:**
  - `StateStore::export_topic_markdown(topic_id_or_slug)` renders deterministic Markdown strictly from accepted (`published`) nodes and edges (`active`, `superseded`, `retired`), omitting all staged/rejected generations, with sorted nodes, edges, and evidence citations `(src, msg, span, sha)`.

## 4. MP-R1-WP03-F2 hardening decisions (issue #231, before MP-R1-WP04 / WP05)

Resource locks: `topic-model`, `memory-state-schema`. No schema change and no CNF v1 record change; stored op logs and published digests are untouched (schema stays v10).

### 4.1 Topic scope rule

A staged generation belongs to one topic and may only change nodes of that topic. Enforced by `CnfRecord::check_topic_scope` at `append_staged_ops` and again at `publish_generation` (so ops staged by an older build are re-checked); `apply_op` is deliberately unchanged so `rebuild_curated_store` stays a faithful replay.

- the written node (`key`, or `from` for `link`/`unlink`) must be in the topic (unchanged);
- `supersede.supersedes` and the `to` of `link supersedes` must be in the topic, because they change the *old* node (status and a new revision);
- a `link` with any other relation may point at another topic: it adds only an edge owned by the generation's topic and never mutates the `to` node. The Markdown export already renders edges where either end is in the topic.

### 4.2 Publish and read cost

Measured with `crates/state-core/tests/curated_perf.rs` (release, Windows dev box, 3 revisions per node, 100-op generation published on top; synthetic, not a device SLA). Baseline is `37fc5c6`-era code; the 50,000-node baseline was not run to completion (extrapolated linearly from 1k and 5k, about 0.7 ms per node).

| nodes | publish before | publish after | single-node read before | after | topic page (50) before | after |
|------:|---------------:|--------------:|------------------------:|------:|-----------------------:|------:|
| 1,000 | 723 ms | 79 ms | 99 ms | 4 ms | 151 ms | 5 ms |
| 5,000 | 3,371 ms | ~530 ms | 453 ms | 4 ms | 760 ms | 12 ms |
| 10,000 | n/a | 1,080 ms | n/a | 7 ms | n/a | 40 ms |
| 50,000 | ~34 s (extrapolated) | 3,701 ms | ~4.5 s (extrapolated) | 5 ms | ~3.8 s (extrapolated) | 103 ms |

Changes: publish loads the projection with a fixed number of table scans (no per-node/per-revision queries, rowid order instead of index order), applies ops, and writes only dirty nodes, appended revisions and dirty edges (`write_incremental`); the full rewrite remains `rebuild_curated_store`. The O(store) `foreign_key_check` runs in debug/test builds at publish (immediate FKs make it redundant) and always in rebuild and `verify_curated_integrity`. `replace_aliases` is O(node aliases) instead of a scan of every alias. Reads (`get_curated_node`, `list_topic_curated_nodes`, `curated_node_revisions`, `list_topic_curated_edges`) filter by key, topic or node in SQL and test redaction through one in-memory set of redacted sources.

Budget (asserted by the ignored sweep): publish `250 ms + 0.1 ms per stored node` (5.25 s at 50k), single-node/revision/edge-page reads 50 ms, one topic node page 150 ms at 50k. The remaining linear publish cost is loading and hashing the whole projection: every generation records `projection_sha256` of the full store and `rebuild` replays against it. The sweep is `#[ignore]`d, so CI does not enforce the budget. Publish holds the SQLite write lock for its whole duration and other writers wait at most the 5 s `busy_timeout`; the measured 3.7 s at 50k is below that, but the 5.25 s budget ceiling is not, so a concurrent writer near the top of the budget can see `Busy`. Making the cost sublinear needs a different digest construction (a new format, not allowed here); revisit if 50k nodes proves too slow on real devices.

### 4.3 Integrity check

`verify_curated_integrity` now compares the digest of the materialized tables with the `projection_sha256` of the latest published generation (same order as rebuild) and reports `projection_matches_published`, `published_generation_id`, `published_projection_sha256` and `topic_slug_mismatches`; `CuratedIntegrityReport::is_consistent()` combines them. It never repairs: `rebuild_curated_store` is the explicit repair. The open-time `validate_version` path is unchanged (still O(1) existence checks) to keep startup cheap.

### 4.4 Small items

- **Export escaping:** `export_topic_markdown` now escapes `\`, backticks, `[`, `]`, `<`, `>` and a leading `#` in model-written text (titles, aliases, attributes, summary and body lines), so no link, image, code span, raw HTML or heading can come from node text. Bare URLs may still auto-link in some renderers but never load by themselves.
- **v10 backfill shortcut removed:** no application code wrote `project_topics` before v10 (the table exists only in `schema_v1.sql`; `git grep` at `37fc5c6^` finds no writer), so the backfill no longer adopts an existing topic through such a row. Every legacy project gets its own topic row, as section 1 says.
- **`retire` keeps replacing `summary` with `reason`:** left as is and documented. Changing the materialization would make `rebuild_curated_store` disagree with stored `projection_sha256` for already published retire ops. A change needs a CNF/schema revision with a migration.
- **Topic slug immutability:** a trigger would need schema v11. Instead `publish_generation` refuses (`Corrupt`) while any node of the topic has a canonical-key prefix that is not the topic's slug, and `verify_curated_integrity` reports `topic_slug_mismatches`. No Rust API renames a slug.
- **Tests for the review notes (PR #232):** the publish-time scope re-check is covered by `publish_rechecks_topic_scope_for_ops_staged_by_an_older_build` (plants a cross-topic row in the op log); concealment of edges and nodes tied to a redacted source (own evidence, `from`/`to` node, any older revision) is covered by the `sqlcipher-preview` test `crates/state-core/tests/curated_redaction.rs`.
- **Generation status list** in section 2 corrected: `staged`, `published`, `rejected` only.

## 5. Schema v11 lifecycle pointer (MP-R1-WP05A Part D)

Schema v11 (`crates/state-core/src/schema_v11.sql`) extends `topics` (`lifecycle` IN `'staged'`, `'active'`, `'discarded'`, active-only unique slug index, `proposed_by_generation_id`, `asserted_by`) and `topic_memberships` (`status` adds `'staged'`, `'discarded'`, plus `staged_generation_id`), plus `curated_published_withheld_ops`, to support agent-proposed draft packages ([Amendment A](../security/mp-7mcp-01-amendment-local-curation-without-grant.md) decision T). Every ordinary reader of `topics`, `topic_memberships`, curated nodes/edges, and Constellation filters `lifecycle = 'active'` and excludes `staged` and `discarded` rows in SQL; only owner review (`staged_generation_reviews`, `review_staged_generation`) reads staged rows. Owner `publish_generation` atomically activates a staged topic and non-removed/non-redacted memberships (and records withheld ops for removed members or redacted sources so `rebuild_curated_store` replays identically); `reject_generation` marks the staged topic and memberships `'discarded'`.
