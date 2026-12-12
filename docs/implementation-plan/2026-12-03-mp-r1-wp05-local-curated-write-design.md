# MP-R1-WP05 — Design Note: Local Curated Write over MCP (`curation_submit`, `node_patch`)

Status: design note for claimed work package `MP-R1-WP05`. Not an acceptance claim; requires independent read-only review (Claude Sonnet 5.5, effort High) and the reviewer/owner integration decision. Draft PR only, base `integration/r1-curation`; never Ready, never merged by the implementor, no 100K run.

- **Notion card:** `MP-R1-WP05 · Local curated write over MCP`
- **Gate:** `C, L, IR` (cloud-complete here; the real-client `L` gate below is `NOT_RUN`)
- **Base SHA:** `e8e03bb` (`integration/r1-curation`, after `MP-R1-WP04`)
- **Done when (spec):** both clients submit a shard end to end, out-of-scope submits are denied in tests, and `IR` passes.
- **Out of scope (explicit):** hosted/remote write (`MP-R1-WP08`/`WP09`), the curation skill/prompts (`MP-R1-WP06`), publishing over MCP (owner-only, unchanged), any schema bump (`SCHEMA_VERSION` stays `10`), and any new UI.

## 1. What a client can and cannot do

Two new tools, advertised by `tools/list` only to a credential that holds an owner-issued curation grant. Every other credential sees the unchanged five read tools.

| Tool | Effect |
|---|---|
| `curation_submit` | Stages CNF v1 records for **one shard** of a run this client was issued by `curation_plan` (or the reserved `reconcile` shard). |
| `node_patch` | Stages one `patch` record (by `key` and `base_rev`) plus evidence; same gate and staging as `curation_submit`. |

They stage `asserted_by=model` ops into one **staged** generation. They can never publish, retire a generation, touch raw evidence, or reach a topic, run, shard or source the credential was not given. The owner publishes (`publish_generation`), unchanged.

## 2. Authority model

> **Superseded in part by [Amendment A](../security/mp-7mcp-01-amendment-local-curation-without-grant.md)
> (accepted 2026-12-10); [MP-R1-WP05A](2026-12-09-mp-r1-wp05a-local-curation-without-grant-brief.md) Parts A and D are
> implemented (Part B review UI remains pending).** The per-topic `curate_topic:<topic_id>` grant below no longer
> decides anything. Write authority is an **eligible local principal**: a request on the local listener, an enabled
> `mpc_v1_` client with live `read`, not a cloud registration and not the hosted-tunnel client. Such a client reads
> every non-redacted chat, stages generations for existing topics (`curation_submit`, `node_patch`), and can propose a
> topic and its chats as one staged draft package (`topic_propose` + optional `curation_plan(proposal)`). Schema v11
> adds `curation_generations.staged_by_client_id`, `topics.lifecycle` (`staged` / `active` / `discarded`),
> `topic_memberships.status` (`staged` / `discarded`) + `staged_generation_id`, and `curated_published_withheld_ops`.
> A client may have at most 8 staged drafts waiting (covering both single-topic runs and draft packages, counted via
> `staged_by_client_id`); drafts created before schema v11 carry `staged_by_client_id = NULL`, are not counted toward
> the cap, report no client attribution (`None`), and remain owner-reviewable. Staged topics and memberships are
> invisible to all ordinary SQL readers (`lifecycle = 'active'`). Only the owner can remove a member chat from a
> package (`remove_package_member`), publish (`publish_generation`), or reject (`reject_generation`). Old
> `curate_topic` rows are inert (listable and revocable; new ones are not created). Everything else in this section stays.

- **Per-topic grant** `curate_topic:<topic_id>`, stored as a namespaced `client_capabilities` row. The legacy `read`/`write`/`admin` bits confer **zero** MCP write authority (tested). A grant for one topic is not a grant for another.
- **Write never confers read.** A write call must also pass the client's `read` capability and its read grants (`authorize_client_read_scope`); the real grants are passed to the WP04 gate as `caller_scope`. Withdrawing `read` withdraws write.
- **Run binding.** `curation_plan` registers the issued plan under the *issuing client's id* (`settings` row `curation:run:v1:<client>:<run>`), only if that client holds a grant for the plan's topic (so ordinary read-only planning writes nothing). Another client's run id is indistinguishable from an unknown one (same 403 body, tested).
- **Plan re-authentication.** The stored plan is re-checked by HMAC (`plan_mac`), and bound to the caller's *current* read-grant set (`scope_digest`). Any grant change after planning denies the next submit; the client must plan again.
- **Shard binding.** `shard_id` must be a plan shard or `reconcile`. Every evidence span must resolve inside the shard window against the verified archive, with the verbatim quote and SHA-256 checked (WP04 gate, unchanged semantics). The scope check now runs before the redaction check, with a generic message, so a rejection cannot reveal that an ungranted source exists.
- **Live-authority fences.** Re-checked before each line, again before the write, and once more **inside the writer transaction** (client enabled, `policy_revision` unchanged, grant active, read capability active), then once more before the receipt is disclosed. A revoke, rotation, disable, grant change or lock that wins the race denies the write and discloses nothing.

## 3. Staging and convergence

The curated op log is append-only (immutable triggers), so cross-call convergence is expressed as **overlay + conflicts**, never as rewrites:

1. load the published snapshot and this run's already staged ops;
2. overlay staged ops on the snapshot (`overlay_staged_ops`) so a later submit converges against, and conflicts with, earlier submits;
3. verify and `reconcile_and_converge` (WP04) against the overlay;
4. append accepted ops in one transaction under an **optimistic digest** of the staged log; a concurrent submit that changed it gets `CurationBusy` (HTTP 409) and must resubmit.

One staged generation per `(client, run, epoch)`: `gen:v1:<32 hex>`. Run ids are content-derived, so an identical re-plan returns the same `run_id`; when the owner has already published or rejected the previous generation, re-registering the run bumps `epoch` and starts a fresh staged generation (found by the end-to-end test, fixed here). Until the client re-plans, a closed run returns `409 Run closed`.

Bounds: 64 grants/client, 16 runs/client (oldest forgotten; their staged generations stay for owner review), 512 KiB per stored plan, 5 000 staged ops/run, 64 KiB request envelope, 512 KiB response. Flat JSON schemas only (no `oneOf`/`anyOf`/`allOf`, type arrays, `format`, exclusive bounds); write tools are annotated `readOnlyHint:false`, `destructiveHint:false` so clients ask the owner before running them.

Error mapping (`mcp.rs`): `AccessDenied`/`Locked` 403 "Write not permitted"; bad arguments 400; closed or busy run 409; limit 413; everything else 500 "Internal error". Receipts go through the MP-SEC-11 untrusted-data envelope (`content_origin=memory_claim`).

## 4. Files

- `crates/state-core/src/curation_runs.rs` (new): grants, run registry, `staged_run_snapshot`, `stage_curation_run_ops`.
- `crates/state-core/src/curated.rs`: transaction-scoped `append_staged_ops_in_tx` / `create_staged_generation_in_tx` and `staged_op_records`; public behaviour unchanged.
- `crates/integration-core/src/curation_gate.rs`: extracted `authenticate_plan`, `plan_scope_matches`, `verify_submissions`; added `stage_curation_run_submission`.
- `crates/integration-core/src/curation_write.rs` (new): tool catalog, argument normalization, `register_issued_plan`, `execute_client_curation_write`.
- `crates/integration-core/src/{mcp,clients,lib}.rs`: tool listing/dispatch, owner grant API on `ClientAuthority`, two new error codes (`MP_INTEGRATION_RUN_CLOSED`, `MP_INTEGRATION_RUN_BUSY`).

## 5. Verification (this branch)

- `crates/state-core/tests/curation_runs.rs`: grants are per-topic and never imply read; runs belong to their client; one generation per run with optimistic-digest conflict; live-authority recheck inside the writer transaction; epoch bump after owner close; bounded registry.
- `crates/integration-core/tests/curation_write.rs`: flat schemas and listing gated on the grant (read-only catalog still 5 tools, legacy admin/write bits do not enable write); **two clients (modern 2026-07-28 and Claude Code's legacy 2025-06-18 profile) submit shards end to end** and nothing is published until the owner publishes; **out-of-scope submits denied** (no grant, other client's run, unknown run, bogus shard, cross-source evidence, malformed envelopes); authority changes after planning (revoke grant, change read grants, disable, revoke client, withdraw read, rotate, lock) deny the next submit; `node_patch` with evidence and stale `base_rev`.
- Results of the full baseline are recorded in the PR; any check not run is `NOT_RUN`.

## 6. Known limits and open items (stated, not hidden)

1. **The hosted tunnel shares the local listener.** It arrives on the local tier, so it is excluded by its reserved, immutable client name (only `issue_ephemeral_hosted_tunnel` can issue it), not by the transport. The cloud tier (`MP-R1-WP08`) is refused before any authority lookup.
2. **Audit.** `client_audit` has a closed event `CHECK`, so submits cannot be audited there without a schema bump. Submits are observable through the staged generation, the op log and the run registry counters (`submit_count`, `last_submit_ms`).
3. **No hourly rate limit.** Per-run caps and the request envelope bound a single run; a time-based limit needs a policy decision.
4. **Shard-limit edge.** A generation holds at most 64 shards (`MAX_SHARDS_PER_GENERATION`). A maximum-size plan (64 shards) that also uses the `reconcile` shard would need a 65th, and the append is refused with a limit error (`413`) instead of being truncated. Untested at that size.
5. **`model_id` is per generation** (the first submit's `model`); later calls with a different `model` are accepted but do not rewrite it.
6. **Owner grant surface.** Closed by Amendment A (decision Y): `curate_topic` grants are retired (`grant_curation_topic` returns `InvalidValue`; revoke and list remain for inert legacy rows). Eligible local `read` clients authorize directly for `curation_submit`, `node_patch`, and `topic_propose`. Owner review uses `publish_generation`, `reject_generation`, and `remove_package_member` (Part B UI for review and Connections copy is tracked separately).
7. **Real-client `L` gate: `NOT_RUN`.** No real Claude Code / second client was run. Only synthetic fixtures exercised `mcp::dispatch`.
