# MP-R1-WP05A — Implementation brief: local read of all chats and curation without a per-topic grant

Status: **brief for a follow-up code task; not started.** It implements
[Amendment A](../security/mp-7mcp-01-amendment-local-curation-without-grant.md) (PROPOSED, revision 2: decisions Y and
Z). It is separate from the amendment on purpose: the amendment is the rule, this is how to build it. **Do not start
coding until the owner has accepted Amendment A** and answered, or let stand, its open questions Q1–Q8. If an answer
differs from the proposed one, change this brief first.

Written by a planner-class model (Claude Opus 5.5), 2026-12-09, revised 2026-12-10.

## Card

| Field | Value |
| --- | --- |
| Task id | `MP-R1-WP05A` |
| Base | `integration/r1-curation` at its tip when claimed (`12357aa` or later); Draft PR into it, never Ready, no 100K, implementor never merges (work-packages §7) |
| Locks | Part A: `mcp-write-local`, `mcp-write-authority` (independent review required, `AGENTS.md` risk-tiered review). Part B: `ui-memory` (review screen) and the Connections UI owner of `src/ui2/connections/` |
| Gates | **C** (synthetic tests), **IR** (independent read-only review on the exact head), then the WP06 **L** run |
| Prerequisites | Amendment A ACCEPTED by the owner; WP05 and WP08 step 0 integrated (they are, at `12357aa`) |
| Unblocks | `MP-R1-WP06` `L` gate |
| Out of scope | Cloud tier behaviour (unchanged); a tier of its own for the hosted tunnel (F1); topic creation over MCP; schema bump (`SCHEMA_VERSION` unchanged); MAIN-PLAN, MP-7MCP-02 note and parity-matrix edits (F3, F4) |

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
   - **Open-draft cap** (Q2, proposed 8): in `register_curation_run`'s immediate transaction, count this client's
     generations with status `Staged`. `CurationGeneration` has no client field and `gen:v1:` ids are one-way, so record
     the owner of each staged generation in a namespaced `settings` row (for example
     `curation:gen-client:v1:<generation_id>` → client id), written in the **same transaction** that creates the
     generation (`create_staged_generation_in_tx`). Generations created before this change have no row: not counted,
     shown without an app name. At the cap, register nothing and return a limit error mapped to `413`. Never evict,
     reject or modify a generation.
   - Read-only state API exposing a staged generation's issuing client id (for Part B); never the credential hash.
   - Keep `MAX_RUNS_PER_CLIENT`, `MAX_RUN_STAGED_OPS`, `MAX_RUN_PLAN_BYTES`.
5. **`crates/integration-core/src/lib.rs`**: re-exports follow; no new error codes.

### A4. Tests (gate C)

Implement amendment §9: invariants **I1–I3**, new behaviour **R1–R5** and **T1–T13**, and the deliberate changes in
§9.3. I2 asserts state, not only replies (no new `settings` row from the tunnel). Every existing cloud-tier test stays
unchanged and green. No test is deleted to make the change pass.

## Part B — UI (required)

Both items follow the UI gap protocol in `AGENTS.md`: job sentence, an existing pattern, tokens only, EN and ID copy
together through i18n, design gap ledger with light/dark, EN/ID, wide/laptop/narrow screenshots. No hashes, ids or
protocol names in default views. The guide is not edited.

- **B1 Connections (amendment §3.5).** Local apps stop saying "Cannot read any chats yet" / "Can read {chats}" and stop
  offering **Choose chats**; they say in plain words that they can read all saved chats and that removing the app
  stops it. Remote apps keep their copy and **Choose chats**. Files: `src/ui2/connections/ai-access.ts`,
  `src/ui2/i18n/catalog-en.ts`, `src/ui2/i18n/catalog-id.ts` (keys `conn.allowed`, `conn.allowedNone`,
  `conn.chooseChats` or new keys), plus their UI tests.
- **B2 Review attribution (amendment Y1 (d), Q5).** The WP07 review screen shows, for each staged generation, which app
  staged it ("Staged by Claude Code" and the Indonesian equivalent), the topic and when, using the client display name
  only.

**Part B is required.** If either item ends `BLOCKED-DESIGN`, WP05A is **not accepted** until the owner decides the
design or records in writing that they accept that item missing; the WP06 `L` run may be performed for evidence but
cannot be reported PASS for the release while B1 is missing, because the Connections page would misstate what local
apps can read.

## Part C — docs that follow the code (same PR, docs only)

- `docs/qualification/curation/WP06-REAL-RUN.md`: drop the "blocked until MP-R1-WP05A" note once Parts A and B are on
  the qualified head.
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
2. The cloud tier stays default deny per chat and the hosted tunnel keeps per-source grants and cannot stage (I1, I2,
   T2).
3. Forgotten and redacted chats stay concealed, and lock, revoke, disable, rotation and withdrawn `read` deny exactly
   as before, including mid-request (I3, T3, T4).
4. A client at the open-draft cap cannot register a run and gets `413`; no draft is ever evicted (T5, T6).
5. Parts B1 and B2 landed with ledger evidence, or each missing item has the owner's written decision.
6. All amendment §9 tests pass, the full baseline is recorded with no hidden `NOT_RUN`, and the independent read-only
   review passes on the exact head; the reviewer merges into `integration/r1-curation` under the reviewer-merge rule.
