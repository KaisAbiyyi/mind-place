# MP-R1-WP05A — Implementation brief: local read of all chats, agent-proposed topics and curation without grants

Status: **brief for a follow-up code task; ready to claim, not started.** It implements
[Amendment A](../security/mp-7mcp-01-amendment-local-curation-without-grant.md) (ACCEPTED by the owner 2026-12-10, revision 3: decisions
Y, Z and T). It is separate from the amendment on purpose: the amendment is the rule, this is how to build it. The owner accepted
Amendment A on 2026-12-10, including Q9 (schema v11 upgrade), Q10 and Q11; Q4–Q6 and Q8 stand as proposed. If the
owner later changes an answer, change this brief first.

Written by a planner-class model (Claude Opus 5.5), 2026-12-09, revised 2026-12-10 (twice).

**Why this task is needed at all (verified on `93b048b`).** No production code creates topics (`create_topic` is called
only from tests) or adds chats to them (`add_topic_membership` likewise); the v10 backfill creates project topics with
no memberships; and `build_curation_plan` takes candidates only from active source memberships. So curation cannot run
in the real app until agents can propose a topic and its chats (Part D).

## Card

| Field | Value |
| --- | --- |
| Task id | `MP-R1-WP05A` |
| Base | `integration/r1-curation` at its tip when claimed (`93b048b` or later); Draft PR into it, never Ready, no 100K, implementor never merges (work-packages §7) |
| Locks | Part A: `mcp-write-local`, `mcp-write-authority` (independent review required, `AGENTS.md` risk-tiered review). Part D: `topic-model`, `memory-state-schema` (schema v11). Part B: `ui-memory` (review screen) and the Connections UI owner of `src/ui2/connections/` |
| Gates | **C** (synthetic tests), **IR** (independent read-only review on the exact head), then the WP06 **L** run |
| Prerequisites | Amendment A ACCEPTED by the owner, including Q9 (done 2026-12-10); WP05, WP08 step 0 and WP03-F1 (consented upgrade screen) integrated (they are, at `93b048b`) |
| Unblocks | `MP-R1-WP06` `L` gate |
| Out of scope | Cloud tier behaviour (unchanged); a tier of its own for the hosted tunnel (F1);  MAIN-PLAN, MP-7MCP-02 note and parity-matrix edits (F3, F4) |

## Part A — engine

### A1. One eligibility decision

- **`crates/integration-core/src/clients.rs`**: add one helper used everywhere, for example
  `fn local_principal_eligible(tier_is_local: bool, client: &ClientRecord) -> bool`, true only when the tier is local
  and the client is neither a cloud registration (`is_cloud_client_id`) nor the hosted tunnel
  (`is_reserved_hosted_tunnel_name(&client.display_name)`). L2 (`read`, enabled) stays in the existing
  `authorize`/`authorize_client_read_scope` calls. The tier must be passed in explicitly from `mcp::dispatch`; never
  inferred from the credential.
- Pass the tier (or the eligibility bit) from `mcp.rs` into `execute_client_batch` and `execute_client_curation_write`.
  `execute_client_batch_hash` (cloud) never receives an eligible bit.

### A2. Read scope (decision Z)

- **`crates/integration-core/src/clients.rs`** (credentialed batch): replace the `granted: Vec<String>` with a scope
  enum, for example `ReadScope::AllVisible` / `ReadScope::Sources(Vec<String>)`, chosen **here** from A1.
  `state.authorize_client_read_scope` in state-core keeps returning the per-source list and is **not** changed to mean
  "all".
  - `AllVisible`: call the index with no source allow-list (`None`) while keeping `AuthorityVisibility`; skip
    `reject_out_of_scope_results`; keep `reject_redacted_sources` and the live `authorize` callback.
  - **Concealment (amendment §3.3):** for `AllVisible`, a redacted or forgotten id in a filter or fetch must produce
    the same result as an unknown id (not `AccessDenied`). Change the pre-check accordingly for `AllVisible` only; keep
    today's behaviour for `Sources`.
  - Never build a list of every source id.
- **`crates/integration-core/src/curation_gate.rs`**: `compute_scope_digest` gains a domain-separated `AllVisible`
  form (constant label plus client id); plan authentication rejects a digest of the other kind. Topic coverage and
  shard building use the same scope enum.
- Curated reads on the local tier use the same scope.

### A3. Curated staging (decision Y)

1. **`crates/integration-core/src/mcp.rs`**: the `tools/list` gate becomes A1 eligibility instead of
   `client_has_curation_grant`; keep `catalog_for` so `Tier::Cloud` never evaluates it; keep the cloud
   pre-authentication refusals; call `register_issued_plan` only for an eligible principal.
2. **`crates/integration-core/src/clients.rs`**: `grant_curation_topic` returns `InvalidValue` with no side effect;
   `revoke_curation_topic` and `curation_topics` stay.
3. **`crates/integration-core/src/curation_write.rs`**: replace `authorize_client_curation` with: read scope present,
   A1 eligible, policy revision unchanged. Keep run lookup under the caller's client id, plan MAC, `scope_digest`, and
   the `live()` closure at every step. Update the module comment.
4. **`crates/state-core/src/curation_runs.rs`**:
   - Replace `grant_active` in `fence_holds`, `register_curation_run` and `authorize_client_curation` with "client
     enabled, `read` active, policy revision as expected". The L3/L4 decision is passed in from integration-core; do
     not move the hosted-tunnel naming rule into state-core.
   - **Open-draft cap** (Q2, owner "oke": 8): in `register_curation_run`'s and `topic_propose`'s immediate
     transaction, count this client's generations with status `Staged`. `CurationGeneration` has no client field and
     `gen:v1:` ids are one-way, so record the owner of each staged generation. Since Part D bumps the schema anyway,
     record it as a nullable column `curation_generations.staged_by_client_id` added in v11 (`ALTER TABLE ... ADD
     COLUMN`, no rebuild), written in the **same transaction** that creates the generation
     (`create_staged_generation_in_tx`). Generations created before v11 have `NULL`: not counted, shown without an app
     name. At the cap, create nothing and return a limit error mapped to `413`. Never evict, reject or modify a
     generation.
   - Read-only state API exposing a staged generation's issuing client id (for Part B); never the credential hash.
   - Keep `MAX_RUNS_PER_CLIENT`, `MAX_RUN_STAGED_OPS`, `MAX_RUN_PLAN_BYTES`.
5. **`crates/integration-core/src/lib.rs`**: re-exports follow; no new error codes.

### A4. Tests (gate C)

Implement amendment §9: invariants **I1–I3**, new behaviour **R1–R5** and **T1–T13**, and the deliberate changes in
§9.3. I2 asserts state, not only replies (no new `settings` row from the tunnel). Every existing cloud-tier test stays
unchanged and green. No test is deleted to make the change pass.

## Part D — draft packages: agent-proposed topic and chats (decision T), schema v11

Locks `topic-model`, `memory-state-schema` (plus Part A's). Part A and Part D may land as two Draft PRs, A first; WP06
needs both.

### D1. Schema v11 (`crates/state-core`)

- New `schema_v11.sql` and `SCHEMA_VERSION = 11` in `src/lib.rs`, with the migration checksum recorded like v10.
- `topics`: add `lifecycle TEXT NOT NULL DEFAULT 'active' CHECK(lifecycle IN ('staged','active','discarded'))`,
  `proposed_by_generation_id TEXT REFERENCES curation_generations(id)` and `asserted_by` for staged topics (existing rows
  `active`, `asserted_by` as their origin allows; never `user` for agent-proposed rows). Replace `idx_topics_slug` with a
  unique index over `slug WHERE lifecycle='active'`. Check whether the circular reference with
  `curation_generations.topic_id` needs `DEFERRABLE INITIALLY DEFERRED`; it must not need a table rebuild of
  `curation_generations`.
- `topic_memberships`: **rebuild** (SQLite cannot widen a `CHECK`) with `status` also allowing `staged` and
  `discarded`, a nullable `staged_generation_id`, every existing column, constraint, trigger and index kept, rows copied
  1:1 inside the migration transaction, and a row-count plus content digest check before commit.
- `curation_generations`: nullable `staged_by_client_id` (A3).
- Every reader of `topics` and `topic_memberships` filters `lifecycle='active'` / `status='active'` **in SQL**:
  `topics.rs` list and fetch functions, `curation_coverage.rs` (`load_active_visible_topic_sources` and topic lookup),
  curated reads behind `topic_index`/`curated_topics`, the Constellation query, forget preview counts (staged rows are
  not counted, as staged generations are not today), Markdown export. Add one test per reader that a staged row is
  absent.
- The upgrade runs only through the consented path of MP-R1-WP03-F1 (`migrate_encrypted_with_backup`; plaintext legacy
  keeps its automatic backup). `open_encrypted` keeps refusing a v10 database with `MP_STATE_MIGRATION_REQUIRED`, so
  the existing upgrade screen appears. No change to that screen's copy is expected; if its copy names a version, check
  it in the Part B ledger.

### D2. State API (`crates/state-core/src/topics.rs`, `curation_runs.rs`)

- `stage_topic_package(client_id, existing_topic_id | new_topic, sources, model_id, ...)`: one immediate transaction
  that checks the cap, source existence and redaction (unknown and redacted give the same error), the slug among active
  topics and an active parent; creates the staged generation, the staged topic, staged memberships
  (`asserted_by='model'`, `epistemic_origin='inferred'`, `evidence_source_ref` = the source, `staged_generation_id`) and
  `staged_by_client_id`. At most 512 sources.
- Coverage for a package plan: active memberships plus that generation's staged memberships, never another package's.
- `remove_package_member(generation_id, source_id)` (owner only): marks that staged membership `discarded`.
- Publish (owner only, extends the existing `publish_generation` transaction): re-check redaction of every included
  chat and evidence, withhold records citing removed or forgotten chats (count them), refuse on an active-slug clash or
  inactive parent with nothing changed, then set the staged topic `active` and staged memberships `active` with the
  generation.
- Reject (owner only, extends the existing reject): staged topic and memberships become `discarded`.

### D3. MCP tool (`crates/integration-core`)

- `topic_propose` in `curation_write.rs` (`WriteToolName::TopicPropose`), flat schema, `readOnlyHint:false`,
  `destructiveHint:false`; listed and callable only for A1-eligible principals; refused on `Tier::Cloud` before any
  authority lookup because it is a write tool (the existing `WriteToolName::parse` check covers it once added). Returns
  a curation plan for the package and registers the run (same HMAC, `scope_digest` and run binding).
- `curation_plan` gains an optional `proposal` argument (the package's run id) for re-planning; without it, behaviour
  is unchanged.
- Owner-only Tauri commands for remove-member, publish and reject reuse the existing review commands where possible.

### D4. Tests

Amendment §9.2a **P1–P10**, plus the per-reader "staged row absent" tests of D1. P9 (upgrade v9 to v11 and v10 to v11,
membership-table rebuild with existing rows, plaintext legacy path, future version refused) is required before review.

## Part B — UI (required)

Both items follow the UI gap protocol in `AGENTS.md`: job sentence, an existing pattern, tokens only, EN and ID copy
together through i18n, design gap ledger with light/dark, EN/ID, wide/laptop/narrow screenshots. No hashes, ids or
protocol names in default views. The guide is not edited.

- **B1 Connections (amendment §3.5).** Local apps stop saying "Cannot read any chats yet" / "Can read {chats}" and stop
  offering **Choose chats**; they say in plain words that they can read all saved chats and that removing the app
  stops it. Remote apps keep their copy and **Choose chats**. Files: `src/ui2/connections/ai-access.ts`,
  `src/ui2/i18n/catalog-en.ts`, `src/ui2/i18n/catalog-id.ts` (keys `conn.allowed`, `conn.allowedNone`,
  `conn.chooseChats` or new keys), plus their UI tests.
- **B2 Package review (amendment §4.6, Y1 (d), Q5).** The WP07 review screen shows, for each draft package: which app
  made it and when ("Staged by Claude Code" and the Indonesian equivalent, display name only); the topic, marked new or
  existing; the list of chats used, each with a remove control; how many summaries the removals withhold; then publish
  or reject. A publish refused for a name clash shows a plain message.

**Part B is required.** If either item ends `BLOCKED-DESIGN`, WP05A is **not accepted** until the owner decides the
design or records in writing that they accept that item missing. The WP06 `L` run may be performed for evidence but
cannot be reported PASS while B1 or B2 is missing: without B1 the Connections page misstates what local apps can read,
and without B2 the owner cannot check the topic and remove a wrong chat, which decision T was accepted on.

## Part C — docs that follow the code (same PR, docs only)

- `docs/qualification/curation/WP06-REAL-RUN.md`: drop the "blocked until MP-R1-WP05A" note once Parts A, B and D are
  on the qualified head.
- `docs/implementation-plan/2026-11-27-mp-r1-wp03-topic-curated-store-design.md`: add a pointer to the v11 lifecycle.
- `docs/implementation-plan/2026-12-03-mp-r1-wp05-local-curated-write-design.md` §2 and §6.6: replace the pointer
  notes with the implemented rule.
- `scripts/mcp-conformance` C2 is **not** changed here (MP-PAR-02, F4).

## Required verification

Record in the PR; a check not run is `NOT_RUN`:

```text
cargo fmt --all -- --check
cargo test -p mind-place-state
cargo test -p mind-place-integration
npm run verify:repo
npm run typecheck
npm test
npm run build
```

Exact-head cheap CI green. Windows-native CI dispatch per work-packages §7 rule 7 if `src-tauri/` is touched.

## Done when

1. A local `read` key with no grants of any kind reads every non-redacted chat, including chats saved after it was
   issued, and stages one generation for an existing topic; nothing is published (R1, R2, T1).
1a. The same key proposes a new topic with chosen chats as one draft package; until the owner publishes, the topic and
   its chats are invisible to every reader; the owner can remove a chat (its summaries are withheld), publish or reject;
   a v9 or v10 vault upgrades to v11 through the existing upgrade screen with a backup and loses nothing (P1–P10).
2. The cloud tier stays default deny per chat, and neither it nor the hosted tunnel can stage or propose a package or
   see a staged one; the tunnel keeps per-source grants (I1, I2, T2, P2, P3).
3. Forgotten and redacted chats stay concealed, and lock, revoke, disable, rotation and withdrawn `read` deny exactly
   as before, including mid-request (I3, T3, T4).
4. A client at the open-draft cap cannot register a run or propose a package and gets `413`; no draft is ever evicted
   (T5, T6, P7).
5. Parts B1 and B2 landed with ledger evidence, or each missing item has the owner's written decision.
6. All amendment §9 tests pass, the full baseline is recorded with no hidden `NOT_RUN`, and the independent read-only
   review passes on the exact head; the reviewer merges into `integration/r1-curation` under the reviewer-merge rule.
