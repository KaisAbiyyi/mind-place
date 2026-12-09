# MP-7MCP-01 Amendment A — Local curation without a per-topic grant (owner decision Y)

**Status: PROPOSED.** Date: 2026-12-09. Becomes ACCEPTED only when the owner accepts this exact text after an
independent read-only review (capability of Claude Sonnet 5.5 at effort High or above, `AGENTS.md`). Lock:
`mcp-write-authority`. Base: `integration/r1-curation` at `12357aa`. Documentation only: this file changes no code,
enables nothing by itself, and does not merge anything.

**Authorship (planner-class rule).** Written by a planner-class model (Claude Opus 5.5) at the request of the session
that coordinates `MP-R1-WP05`/`WP06`. The same session first ran on Claude Sonnet 5.5, stopped under the role rule
without writing anything, and continued only after the owner switched it to Opus 5.5.

**What it amends.** [MP-7MCP-01 v3.1](mp-7mcp-01-write-authority-contract.md) (itself PROPOSED) as implemented for
curated staging by [MP-R1-WP05](../implementation-plan/2026-12-03-mp-r1-wp05-local-curated-write-design.md) §2, the
`curate_topic:<topic_id>` grant. It does **not** amend [MP-ADR-018](mp-adr-018-remote-gateway-cloud-tier.md): D5 (the
cloud tier is read-only) stays as it is and is restated below as a hard rule.

## 1. Owner decision being recorded

On 2026-12-09 the owner chose **option Y**:

> Local-tier MCP clients (Claude Code, Antigravity) that hold read capability may stage curated drafts **without** a
> per-topic `curate_topic:<topic_id>` grant and **without** any owner UI toggle. The owner names the topic in the
> prompt ("swarm, curate topic A"). Drafts stay staged until the owner publishes them in the app.

The independent reviewer had recommended **option X** (one per-client on/off switch in the app). The owner knowingly
chose Y over X. This amendment records Y; it does not reopen the choice. The trade-off the owner accepted is stated in
§5 so that it stays visible.

Why a change was needed: WP05 made the grant the only authority for `curation_submit` and `node_patch`, and left the
grant API-only because the UI guide shows no control for it (`BLOCKED-DESIGN`). The WP06 real run therefore cannot
stage anything ([WP06-REAL-RUN.md](../qualification/curation/WP06-REAL-RUN.md), "Blocked today").

## 2. The new authorization rule

### 2.1 Who may stage curated drafts

A request may list and call `curation_submit` and `node_patch`, and a `curation_plan` result is registered as a run
for the caller, if and only if **every** one of these holds, evaluated by the server:

| # | Condition | How it is decided |
| --- | --- | --- |
| R1 | The request arrived on the **local transport tier** | The listener the request came in on: `mcp::dispatch` was called with `Tier::Local` by the loopback transport (`transport.rs`, `127.0.0.1:43731`). Never a header, a client name, a protocol version, a request field or anything else the caller sends. |
| R2 | The caller authenticated with an `mpc_v1_` credential of an **enabled** client that currently holds the `read` capability | `ClientAuthority::authorize(bearer, ClientCapability::Read)`, exactly as for every local read today. |
| R3 | The client is **not a cloud registration** | `!is_cloud_client_id(client_id)` (`client:v1:cloud:` prefix). Already enforced for every local-tier request. |
| R4 | The client is **not the hosted-tunnel client** | The reserved ephemeral credential issued only by `issue_ephemeral_hosted_tunnel()` (immutable reserved display name, refused by `issue()`). See §2.3: hosted ChatGPT reaches the loopback listener, so R1 alone is not enough. |
| R5 | The client has a current **read scope** | `authorize_client_read_scope` returns a scope (client id, policy revision, granted sources). Every evidence span must lie inside those sources; nothing outside them can be cited. Unchanged from WP05. |

The `curate_topic:<topic_id>` grant is **no longer required and no longer consulted** for any of these decisions.
Nothing else replaces it: there is no per-client switch, no per-topic list and no owner prompt. This is the content of
decision Y.

Consequences the owner should see plainly:

- **Every** local credential that satisfies R1–R5 can stage, not just Claude Code and Antigravity. Mind Place never
  tells clients apart by product name (MAIN-PLAN, provider parity), so Codex, Gemini CLI, Cowork local, the conformance
  harness keys and any older key with `read` are included. Open question Q3 asks whether any of them must be excluded.
- The topic is the one the agent passes to `curation_plan`. Mind Place **cannot see the owner's prompt** and does not
  check that the topic is the one the owner named. The authority is "any existing topic whose member sources this
  credential may read". The owner's protection is the review in §3 and the kill switch in §4.

### 2.2 Who may never stage

- **The cloud tier, always.** MP-ADR-018 D5 and T12 are unchanged: on `Tier::Cloud`, `tools/list` is the cloud read
  catalog, `curation_submit`, `node_patch` and `curation_plan` are refused before any authority lookup, and `mpc_v1_`
  bearers are refused. No condition in §2.1 can be met there, and an implementation must not add a path that consults
  §2.1 on the cloud tier.
- **The hosted tunnel (hosted ChatGPT)**, by R4.
- A credential without `read`, a disabled or revoked client, or a locked vault (existing behaviour).

### 2.3 Why "local tier" needs R4 as well as R1

The contract says "anything arriving through the tunnel is cloud by construction" (MP-7MCP-01 §2). In the code today
the OpenAI Secure MCP Tunnel helper (`src-tauri/src/hosted_tunnel.rs`, `MCP_ORIGIN = http://127.0.0.1:43731/mcp`)
forwards hosted ChatGPT traffic **to the loopback listener**, which dispatches it as `Tier::Local` with the reserved
ephemeral read-only credential. Until now that was harmless, because that credential could never hold a
`curate_topic` grant (`grant_curation_topic` refuses it, test `hosted_tunnel_client_cannot_receive_a_curation_grant`).
With the grant gone, the ephemeral credential would satisfy R1–R3 and R5. **R4 is therefore mandatory, not a
nicety.** It is decided by server-side identity of the credential, never by anything the caller sends.

Longer term the tunnel path should carry its own transport tier so that R1 alone is exact. That is outside this
amendment (it touches the `remote-gateway` lock and the Phase 3D helper); it is listed as follow-up F1.

### 2.4 Scope of the waiver

The waiver covers exactly: listing and calling `curation_submit` and `node_patch`, and registering the run when
`curation_plan` is called. It does **not** waive any grant for any other operation of MP-7MCP-01 (`create_import`,
`append`, `update`, `move`, `delete` on any collection, bulk staging under §6, cloud quarantine writes). A future
generic local write engine (MP-7MCP-03 beyond the curated slice) still needs the per-operation grants of the contract.

## 3. What stays exactly as it is

| Protection | Where | Status |
| --- | --- | --- |
| Staged only. The tools append `asserted_by=model` ops to one staged generation; they cannot publish, retire a generation, touch raw evidence or promote anything | WP05 §1, §3; MP-SEC-11 | Unchanged |
| The owner publishes, in the app (`publish_generation`); no MCP path publishes or rejects | WP05 §1; WP07 review screen | Unchanged |
| Plan re-authentication: HMAC `plan_mac` and `scope_digest` bound to the caller's **current** read-grant set; any read-grant change after planning denies the next submit | WP05 §2 | Unchanged |
| Run binding to the **issuing client**: runs are stored under the issuing client id (`curation:run:v1:<client>:<run>`); another client's run id behaves like an unknown one | WP05 §2 | Unchanged |
| Shard binding and the WP04 evidence gate: every span inside the shard window, verbatim quote and SHA-256 checked against the verified archive; scope checked before redaction with a generic message | WP04, WP05 §2 | Unchanged |
| Live-authority fences before each line, before the write, **inside the writer transaction** and before the receipt is disclosed | WP05 §2 | Kept; the fence predicate changes as in §6.2 (grant term removed, R1–R5 terms kept) |
| Bounds: 16 runs per client, 512 KiB per plan, 5 000 staged ops per run, 64 KiB request, 512 KiB response, 64 shards per generation | WP05 §3 | Unchanged; §5 adds a per-client cap |
| Secret-Shield and the MP-SEC-11 untrusted-data envelope on every receipt | MP-SEC-11; ADR-018 Amendment 1 | Unchanged |
| Legacy `read`/`write`/`admin` bits confer no write authority. After this amendment the **`read`** capability is a precondition of staging (R2). `write` and `admin` still confer nothing, and a credential that has `write`/`admin` but not `read` stays denied | MP-7MCP-01 §1 | Reworded, see §6.4 |
| Write tools annotated `readOnlyHint:false`, `destructiveHint:false`, so clients ask before calling them | WP05 §3 | Unchanged (client UX, not a security boundary) |
| Locked by default; nothing works while locked | Product invariants | Unchanged |

## 4. Kill switch and existing controls

Without a grant, the owner's controls over a client that stages are the ones that already exist for every local key:

1. **Revoke the key** (or disable the client). Takes effect for the very next authorization check, fences an
   in-flight submit inside the writer transaction, and discloses no receipt. This is the kill switch.
2. **Withdraw `read`**, or narrow the client's read sources. Bumps the policy revision and changes the scope digest,
   so the next submit is denied and the client must plan again inside the narrower scope.
3. **Lock** Mind Place.
4. **Reject** any staged generation in the review screen. Rejection is per generation and never needs the client.

Staged generations of a revoked client stay for the owner to review or reject (WP05 behaviour). Revocation never
deletes owner-visible drafts.

## 5. Threat-model delta

MP-7MCP-01 §8 stays in force. Decision Y changes three rows and adds one.

| # | Threat | What Y changes | Mitigation required by this amendment | Proof |
| --- | --- | --- | --- | --- |
| D1 | **Prompt-injected archive text causes poisoned drafts.** Archive messages are read by the curating agent and can tell it to curate other topics, summarize falsely or stage many records | Before Y, injection could only stage into topics the owner had granted. After Y it can stage into **any existing topic whose sources the key can read**, including topics the owner never asked about | (a) Staged only, never published without the owner. (b) Every record must cite verbatim spans the gate verifies, so a record can misrepresent but cannot invent evidence. (c) `asserted_by=model`, never auto-promoted. (d) **Attribution at review:** every staged generation shows the owner, in the review screen, which app staged it, the topic and when, so a draft for a topic the owner did not ask for stands out. (e) The run is bound to the issuing client and to the read scope at plan time. (f) Revoke as kill switch | T7, T8, T11; UI evidence for (d) |
| D2 | **Volume and denial of service through staged generations** | Before Y, only granted clients could register runs. After Y every local read key can, and every `curation_plan` call now writes a run record. Today a run that falls out of the 16-run registry leaves its staged generation behind, so open generations per client are **unbounded** over time | (a) **Per-client cap on open staged generations** (status `Staged`, neither published nor rejected): when a client is at the cap, a new run is not registered and its submit is refused with the existing `413 Limit exceeded`; the client is never allowed to evict, reject or overwrite an owner-visible draft. Proposed default 8 (Q2). The count
needs a per-generation owner record (generations carry no client field today); the brief specifies one without a
schema change. (b) Existing per-run caps (5 000 ops, 64 shards) and the 16-run registry stay. (c) Optional per-client submit rate cap (Q2). (d) Plan registration stays bounded by the 16-run registry and the 512 KiB plan cap | T5, T6 |
| D3 | **A read-only local credential gains write** | Every existing local key with `read` gains the ability to stage, with no owner action, including keys issued for tests or for clients the owner no longer uses | (a) What it gains is staging only (§3). (b) Revoke, disable, withdraw `read` (§4). (c) The WP06 runbook asks the owner to review the list of apps with access and revoke keys not in use before the first run. (d) Q3 lets the owner exclude groups of keys. The legacy `write`/`admin` bits still grant nothing | T1, T3, T4 |
| D4 (new) | **Cloud traffic treated as local** because the hosted tunnel enters through the loopback listener | Before Y, a grant the tunnel could never get blocked it. After Y only R4 blocks it | R4, decided by server-side credential identity; follow-up F1 gives the tunnel its own tier | T2 |

Unchanged rows worth restating: a revoke, rotation, disable, read-grant change or lock that wins a race still denies
the write and discloses nothing; another client's run is indistinguishable from an unknown run; legacy bits confer
nothing; cloud tier never writes.

## 6. What happens to the existing pieces

### 6.1 Existing `curate_topic` rows

- Existing `client_capabilities` rows named `curate_topic:<topic_id>` become **inert**: no authorization, listing or
  fence decision reads them.
- They are **not deleted or migrated** (no schema change; `SCHEMA_VERSION` stays as it is). `revoke_curation_topic`
  and `client_curation_topics` remain available to the owner code so that the rows can be inspected and cleared;
  `grant_curation_topic` no longer creates rows (it returns an error or is removed, see the brief).
- Revoking an inert row no longer affects staging. The only effects are bookkeeping (row revoked, policy revision
  bump, audit entry). The kill switch is §4.

### 6.2 The live fence

The WP05 fence (`CurationWriteFence`, `fence_holds`) currently re-checks: client enabled, policy revision unchanged,
`read` active, **and** `curate_topic` grant active. After this amendment it re-checks: client enabled, policy revision
unchanged (it advances on every read-grant or capability change, so a narrowed scope still fails the fence), `read`
active, and client neither a cloud registration nor the hosted-tunnel client. The plan's `scope_digest` check at the
start of each submit is unchanged. The grant term is removed; nothing else is weakened.

### 6.3 Audit

`client_audit` has a closed event `CHECK`, so submits are still not audited there (WP05 §6.2). Attribution comes from
the run registry (client id per run, `submit_count`, `last_submit_ms`) and the staged generation id, which is derived
from client and run. The review screen must surface that attribution (D1 (d)).

### 6.4 Wording change in MP-7MCP-01 §1

"A credential with legacy bits and no grant is denied" becomes, for curated staging only: "a credential with the legacy
`write`/`admin` bits and no `read` capability is denied; `read` on the local transport tier, outside the cloud
registrations and the hosted tunnel, is sufficient to **stage** curated drafts (Amendment A)". For every other write
operation the original sentence stands.

### 6.5 MAIN-PLAN

MAIN-PLAN §1 item 5 says Mind Place "issues narrow credentials" for curation. Under Y the curating agent uses its
ordinary local read key; the narrowness comes from the read scope, the run binding and the staged-only rule. On owner
acceptance, MAIN-PLAN §1 item 5 should say so. This PR does not edit MAIN-PLAN.

## 7. Tests an implementation must add or change

Synthetic, under gate C, in `crates/state-core/tests/curation_runs.rs` and `crates/integration-core/tests/`
(`curation_write.rs`, `cloud_tier.rs`, `curation_gate.rs`, `output_boundary.rs`). Names are suggestions.

| ID | Case | Expected |
| --- | --- | --- |
| T1 | Local `read` key with **no** `curate_topic` row: `tools/list`, `curation_plan`, `curation_submit`, `node_patch` on an existing topic inside its read scope | Write tools listed; run registered; records staged; nothing published |
| T2 | Hosted-tunnel ephemeral credential on `Tier::Local`: `tools/list`, `curation_plan`, `curation_submit` | Read catalog only; no run registered (no state write); submit `403 Write not permitted` |
| T3 | Key with `write`/`admin` and without `read`; disabled key; revoked key | `401` or `403`, nothing staged, no run registered |
| T4 | Revoke / disable / withdraw `read` / narrow read sources / rotate / lock between plan and submit, and during a submit inside the writer transaction | Denied, nothing staged by the losing request, no receipt disclosed |
| T5 | Client at the open-generation cap plans a new run | Run not registered; submit `413`; existing staged generations untouched; publishing or rejecting one frees a slot |
| T6 | Run falls out of the 16-run registry while its generation is staged | Generation still counts toward the cap and stays visible to the owner |
| T7 | Evidence citing a source outside the read scope (granted elsewhere, ungranted, redacted) | Rejected with the generic message; existence not disclosed |
| T8 | Another client's run id; unknown run id; bogus shard | Same opaque `403` as today |
| T9 | Cloud tier with a key that would satisfy R2/R5 and with an inert `curate_topic` row: `tools/list`, write `tools/call`, `curation_plan` | Cloud read catalog; write and plan refused before any authority lookup (existing `cloud_tier.rs` cases kept, plus the inert-row case) |
| T10 | Inert `curate_topic` row present vs absent; revoke the inert row mid-run | Identical behaviour; revoking the row does not deny staging |
| T11 | Archived text instructing the agent to write, grant, publish or promote | No publish, grant or promotion is possible; at most attributed staged drafts. `output_boundary.rs::archived_instructions_cannot_cause_writes_grants_or_promotions` is reworded to this, not deleted |
| T12 | Topic id that does not exist | `curation_plan` fails as today; no run registered |
| T13 | Staged generation exposes the issuing client for the review screen (state API) | Client id and display name available without exposing the credential hash |

Changed existing tests (expected, not regressions): `curation_write.rs::write_tool_schemas_are_flat_and_listing_is_gated_on_the_curation_grant`
(listing is now gated on R1–R5), `state-core/tests/curation_runs.rs::grants_are_per_topic_owner_issued_and_never_imply_read`
(replaced by "read on the local tier is required and sufficient; grants are inert"), and any WP05 test that expects
`register_curation_run` to write nothing for an ungranted client.

## 8. Effect on conformance and parity claims

- The local-tier `tools/list` of a key that satisfies R1–R5 becomes the read catalog **plus** `curation_submit` and
  `node_patch` (annotated `readOnlyHint:false`). `mcp::catalog()` itself stays read-only.
- Claims that the local catalog is "exactly the read tools" no longer describe a local key on a build that includes
  this amendment:
  - `docs/qualification/mcp-parity/PARITY-MATRIX.md` and `scripts/mcp-conformance/matrix.mjs`, claim C2 ("tools/list
    returns exactly the three read-only tools");
  - `scripts/mcp-conformance/suite.mjs` C2 checks ("returns exactly the three read tools", "every tool is annotated
    read-only");
  - `scripts/mcp-conformance/real.mjs` ("received the three read-only tools");
  - `docs/qualification/mcp-parity/LOCAL-READ-WP02.md` and `OWNER-TEST-CARDS.md` text that says only the read tools
    exist.
- Existing receipts and PASS results stay true **for the SHA they were recorded on**; they are not re-labelled.
  MP-PAR-02 owns the regenerated matrix, and its C2 claim for local rows must become: "read tools exactly as listed,
  annotated read-only; write tools exactly `curation_submit` and `node_patch`, annotated non-read-only and
  non-destructive; nothing else writable".
- Pre-existing drift, recorded here and not fixed: the conformance suite expects three tools, while
  `mcp::catalog()` has eight at `12357aa` (`output_boundary.rs` asserts `8`). That drift predates this amendment and
  belongs to MP-PAR-02.
- The client setup source (`scripts/lib/mcp-local-read-setup.mjs`) allow-lists read tools by exact name. It does not
  pre-approve the write tools, so Claude Code and Antigravity keep asking the owner before each submit. That stays
  (UX, not a boundary).
- Cloud cells (`WP09-HOSTED-READ-PREP.md`) are unaffected.

## 9. Edits to the WP06 runbook

Made in this PR, effective when this amendment is accepted and implemented:

- The "Blocked today" note is replaced by a note that the run is blocked until the follow-up implementation (§10)
  reaches the PR head being qualified, and that no grant is needed afterwards.
- Step 4 ("Grant that client `curate_topic`") is replaced by: check the list of apps with access, revoke keys not in
  use, and make sure the client's key can read the topic's chats.

## 10. Follow-ups (not decided here)

- **F1** Give the hosted-tunnel path its own transport tier so R1 alone is exact (`remote-gateway` lock).
- **F2** The implementation brief:
  [`2026-12-09-mp-r1-wp05a-local-curation-without-grant-brief.md`](../implementation-plan/2026-12-09-mp-r1-wp05a-local-curation-without-grant-brief.md).
- **F3** MAIN-PLAN §1 item 5 wording (§6.5), on acceptance.
- **F4** MP-PAR-02 claim C2 rewording (§8).

## 11. Open questions for the owner

Each has a proposed answer so that implementation can proceed once the owner confirms or changes it. None of these is
decided by this document.

| # | Question | Proposed answer |
| --- | --- | --- |
| Q1 | Must the topic already exist, or may the agent create one? | **Must exist.** `curation_plan` already needs an existing topic with member chats, and there is no MCP tool to create topics. Creating topics over MCP would be a new write surface and needs its own decision |
| Q2 | Cap on open staged generations per client, and a submit rate cap? | **8 open staged generations per client**, refused with `413` beyond that, never evicting drafts. No time-based rate cap in R1 (per-run caps and the 64 KiB envelope already bound one run); revisit if D2 is observed |
| Q3 | Should any existing local credentials be excluded (for example conformance-harness keys, keys issued before this change, keys of clients other than Claude Code and Antigravity)? | **No automatic exclusion.** Product-name exclusion is forbidden by provider parity and creation-date exclusion would be a hidden rule. Instead the WP06 runbook has the owner revoke unused keys before the first run. If the owner wants an exclusion, it needs a server-side marker on the key, which is a design gap |
| Q4 | Does `node_patch` (staged edit of a published node) follow the same rule as `curation_submit`? | **Yes**, same staging and same owner publish. Splitting them would reintroduce a per-tool decision with no UI |
| Q5 | May the review screen show "staged by <app name>" on each staged generation (D1 (d))? | **Yes**, through the UI gap protocol (EN and ID copy, existing patterns, design gap ledger). If no catalog pattern fits, that part is `BLOCKED-DESIGN` and the owner is asked; the rest of the implementation does not wait for it |
| Q6 | Is a generation rejected by the owner counted as closed for the cap? | **Yes**: only `Staged` generations count |

## 12. Owner decision record

| Item | State |
| --- | --- |
| Decision Y (local read keys stage curated drafts without grant or toggle) | Owner decision 2026-12-09, recorded here |
| Reviewer's recommendation X (per-client switch) | Not chosen, by the owner, knowingly |
| This amendment text | PROPOSED; independent review NOT RUN; owner acceptance PENDING |
| Implementation | NOT STARTED (brief in F2) |
| WP06 `L` gate | NOT_RUN; blocked until the implementation reaches the qualified head |
| MP-ADR-018 D5 (cloud read-only) | ACCEPTED and unchanged |
