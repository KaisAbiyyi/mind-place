# MP-R1-WP05A — Implementation brief: local curation without a per-topic grant

Status: **brief for a follow-up code task; not started.** It implements
[MP-7MCP-01 Amendment A](../security/mp-7mcp-01-amendment-local-curation-without-grant.md) (PROPOSED). The brief is
separate from the amendment on purpose: the amendment is the rule, this is how to build it. **Do not start coding until
the owner has accepted Amendment A** and answered, or let stand, its open questions Q1–Q6. If an answer differs from
the proposed one, change this brief first.

Written by a planner-class model (Claude Opus 5.5), 2026-12-09.

## Card

| Field | Value |
| --- | --- |
| Task id | `MP-R1-WP05A` (curated-write slice follow-up of `MP-R1-WP05`) |
| Base | `integration/r1-curation` at its tip when claimed (`12357aa` or later); Draft PR into it, never Ready, no 100K, implementor never merges (work-packages §7) |
| Locks | `mcp-write-local` (code), `mcp-write-authority` (contract semantics; independent review required, `AGENTS.md` risk-tiered review). Part B adds `ui-memory` |
| Gates | **C** (synthetic tests below), **IR** (independent read-only review on the exact head), then the WP06 **L** run qualifies it in practice |
| Prerequisites | Amendment A ACCEPTED by the owner; WP05 and WP08 step 0 integrated (they are, at `12357aa`) |
| Unblocks | `MP-R1-WP06` `L` gate (real topic run) |
| Out of scope | Cloud tier (stays read-only, MP-ADR-018 D5); a transport tier for the hosted tunnel (follow-up F1); topic creation over MCP; schema bump (`SCHEMA_VERSION` unchanged); MAIN-PLAN and parity-matrix edits (F3, F4) |

## Part A — engine (locks `mcp-write-local`, `mcp-write-authority`)

### Files and changes

1. **`crates/integration-core/src/mcp.rs`**
   - Replace the `tools/list` gate `state.client_has_curation_grant(&client_id)` with an eligibility check computed
     from the tier and the authenticated caller: `Tier::Local` **and** `Authenticated::Local` **and** the client is
     neither a cloud registration nor the hosted-tunnel client (R1–R4). Keep `catalog_for` so that `Tier::Cloud`
     never evaluates the closure.
   - Keep the cloud pre-authentication refusals for write tools and `curation_plan` exactly as they are.
   - Where `curation_plan` results are registered (`register_issued_plan`, around line 535), call it only for an
     eligible local curator; never for the hosted-tunnel client.

2. **`crates/integration-core/src/clients.rs`**
   - Add one helper, for example `is_local_curator_ineligible(client: &ClientRecord) -> bool`, that returns true for
     `is_cloud_client_id(&client.id)` or `is_reserved_hosted_tunnel_name(&client.display_name)`. Use it everywhere R3/R4
     are needed so the two tests cannot drift apart.
   - `grant_curation_topic`: stop creating rows. Prefer returning `InvalidValue` (no side effect) over deleting the
     method, so any caller fails closed and visibly; keep `revoke_curation_topic` and `curation_topics` for clean-up
     and inventory (amendment §6.1).

3. **`crates/integration-core/src/curation_write.rs`**
   - `execute_client_curation_write`: replace `state.authorize_client_curation(&hash, &plan.topic_id)` with an
     authorization that requires the read scope (already loaded as `scope`), the client record not ineligible
     (helper above), and an unchanged policy revision. Keep the run lookup under the caller's own client id, the plan
     MAC and `scope_digest` checks, the `live()` closure before each line, before the write, inside the writer and
     before disclosure.
   - Update the module comment: authority is the local transport tier plus `read` and read scope, not a grant.

4. **`crates/state-core/src/curation_runs.rs`**
   - `grant_active` is no longer the authority. Replace its use in `fence_holds`, `register_curation_run` and
     `authorize_client_curation` with a predicate "client enabled, `read` capability active, policy revision as
     expected". The caller passes the eligibility decision for R3/R4 (state-core does not know the hosted-tunnel
     name); alternatively state-core receives a boolean `eligible` computed by integration-core. Do not move the
     hosted-tunnel naming rule into state-core.
   - `register_curation_run`: add the **open-generation cap** (Q2, proposed 8): inside the same immediate
     transaction, count this client's generations with status `Staged` across **all** its runs, including runs that
     already fell out of the 16-run registry. `CurationGeneration` has no client field at `12357aa`, and the
     `gen:v1:` id is a one-way hash, so the count cannot come from the generation table or from registry rows alone.
     Without a schema change, record the owner of each staged generation in a namespaced `settings` row (for example
     `curation:gen-client:v1:<generation_id>` → client id), written in the **same transaction** that creates the
     staged generation (`create_staged_generation_in_tx`). This row is append-once and also serves attribution
     (Part B, T13). Generations created before this change have no such row: they are not counted toward any client's
     cap and are shown to the owner without an app name. At the cap, register nothing and return a limit error that
     maps to `413`. Never evict, reject or modify an existing generation.
   - Keep `MAX_RUNS_PER_CLIENT`, `MAX_RUN_STAGED_OPS`, `MAX_RUN_PLAN_BYTES` as they are.
   - `client_has_curation_grant` and `grant_client_curation_topic`: remove from the authority path; keep
     `revoke_client_curation_topic` and `client_curation_topics` (inert rows, §6.1).
   - Expose, for the review screen, the issuing client id of a staged generation through a read-only state API
     (amendment T13). Never expose the credential hash.

5. **`crates/integration-core/src/lib.rs`**: re-exports follow the renames; no new error codes are needed (`413`
   exists as `ResourceLimit`).

### Tests (gate C)

Implement amendment §7 T1–T13 in `crates/state-core/tests/curation_runs.rs` and
`crates/integration-core/tests/{curation_write,cloud_tier,curation_gate,output_boundary}.rs`, and update the three
existing tests listed there. Keep every existing cloud-tier test unchanged and green. T2 must assert state, not only
the reply: the hosted-tunnel ephemeral credential on `Tier::Local` leaves **no** new `settings` row when it calls
`curation_plan`.

### Required verification

Run and record in the PR (a check not run is `NOT_RUN`):

```text
cargo fmt --all -- --check
cargo test -p mind-place-state curation_runs
cargo test -p mind-place-integration
npm run verify:repo
npm run typecheck
npm test
npm run build
```

Exact-head cheap CI must be green. Windows-native CI dispatch is optional (no `src-tauri`/security-core change
expected); if Part A ends up touching `src-tauri/`, dispatch it per work-packages §7 rule 7.

## Part B — review attribution (lock `ui-memory`)

Amendment D1 (d) and Q5: the WP07 review screen shows, for each staged generation, which app staged it, in human words
("Staged by Claude Code" / Indonesian equivalent), using the client's display name only. Follow the UI gap protocol
in `AGENTS.md`: job sentence, existing pattern, tokens only, EN and ID copy through i18n, design gap ledger with light
and dark, EN and ID, wide/laptop/narrow screenshots. If no catalog pattern fits, mark Part B `BLOCKED-DESIGN` and ask
the owner; Part A does not wait for Part B, but the WP06 `L` run should not be called PASS for D1 until Part B lands or
the owner accepts it missing.

## Part C — docs that follow the code (same PR as Part A, docs only)

- `docs/qualification/curation/WP06-REAL-RUN.md`: drop the remaining "blocked until the implementation reaches the
  head" sentence once Part A is on the qualified head.
- `docs/implementation-plan/2026-12-03-mp-r1-wp05-local-curated-write-design.md` §2 and §6.6: replace the pointer
  note with a short statement of the implemented rule.
- `scripts/mcp-conformance` C2 wording is **not** changed here; that is MP-PAR-02 (amendment §8, F4).

## Done when

1. A local key with `read` and no `curate_topic` row lists the two write tools, plans, and stages one generation for
   an existing topic inside its read scope; nothing is published (T1).
2. The hosted-tunnel credential and every cloud-tier request still see the read catalog only and cannot register a
   run or stage (T2, T9).
3. Revoke, disable, withdraw `read`, narrow read sources, rotate and lock all win races exactly as before (T4).
4. A client at the open-generation cap cannot register a new run and gets `413`; no draft is ever evicted (T5, T6).
5. Every amendment §7 test passes, the three updated tests are reworded rather than deleted, and the full baseline is
   recorded with no hidden `NOT_RUN`.
6. Independent read-only review passes on the exact head; the reviewer merges into `integration/r1-curation` under the
   reviewer-merge rule. Part B either landed or is recorded as `BLOCKED-DESIGN` with the owner's answer.
