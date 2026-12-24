# Release 1 and Release 2 — priority shift and work packages (owner decision 2026-11-27)

**Authority.** The owner moved the execution priority of Mind Place on 2026-11-27. This file sets
the order of work. For scope, gates and invariants of the tasks it absorbs, the main plan
(`docs/MAIN-PLAN.md`, owner-approved 2026-11-10, still on branch
`claude/project-plan-review-y4rrmf`) and `AGENTS.md` still apply. Live status stays in the Notion
database *Mind Place · Execution Tasks*. Nothing in this file accepts a task, passes a gate or
grants merge authority.

## 0. Naming used in this plan (owner wording)

- A **provider name alone** ("Claude", "Gemini") means the **remote** surface: the hosted app
  (claude.ai custom connector, Gemini app) reaching Mind Place through the remote gateway, cloud tier.
- A **local agent** is named by its client: **Claude Code**, **Antigravity**. These use the local tier
  (loopback/stdio MCP on the owner's machine).

## 1. The two targets

**Release 1 (R1) — "my archive becomes a curated brain, readable from anywhere"**

1. Import from ChatGPT, Gemini and Claude official exports.
2. Local read: Claude Code and Antigravity.
3. Remote read: Claude and Gemini (hosted apps through the remote gateway).
4. Curated data generation per topic by an agent swarm with local access: an orchestrator
   (Opus/Sonnet in Claude Code, Gemini Neon in Antigravity) starts cheap workers (Haiku) that search
   the archive for the requested topic and **write curated data over local MCP**. The curated data is
   the material for the Constellation (graph nodes), and every node can be updated. Format:
   [CURATED-NODE-FORMAT.md](../curation/CURATED-NODE-FORMAT.md).

**Release 2 (R2) — "write back from the chat, and run my projects here instead of Notion"**

1. Remote curated write from Claude and Gemini: one topic, or based on the active chat.
2. Task management better than Notion: GitHub-mirrored work items with automatic
   Last Done / Now / Up Next computed from the dependency graph, atomic claims, enforced locks and
   a one-click hand-off to an agent.

**Rule that shapes R1 (MP-ADR-018 Amendment 1, owner direction 2026-12-07):** the cloud tier reads in three layers. Remote Claude and Gemini read curated nodes, topics, links and their evidence excerpts first (layer 1), and may search and read raw chats (layer 3: since MP-ADR-018 Amendment 2, every chat except the private ones once the owner confirms the sharing step for that app), masked by Secret-Shield, bounded to message or window reads of at most 64 KiB, and wrapped as untrusted archived text. Bulk packing (`context_build`) and curation plans stay on the local tier (Claude Code, Antigravity). Auto-recall (layer 2) is a later package.

## 2. What moves

- **Pulled forward into R1:** topic model (MP-TOP-01); curation contract and gate (MP-CUR-01..04);
  local curated write (curated slice of MP-7MCP-03); remote gateway (MP-NET-01/02, needs MP-SEC-10);
  remote curated read for Claude and Gemini (read part of MP-NET-03 and the hosted read cells of
  MP-PAR-02); Constellation (MP-UI2-07, MP-UI2-BG-01); Claude export import (new); local read for
  Antigravity (MP-7MCP-06).
- **Pulled forward into R2:** remote curated write (Claude + Gemini slice of MP-7MCP-05/07);
  Workspace (MP-WS-00..03, previously v2.0).
- **Owner decision recorded:** Gemini hosted curated write is enabled in R2 (replaces the December
  2026 decision point for Gemini in MP-7MCP-07). ChatGPT hosted write stays deferred.
- **Not in R1/R2 scope:** Gemini CLI and Claude Desktop qualification, ChatGPT MCP read
  (MP-7MCP-04). They stay eligible and come after.
- **Moved after R2, unchanged in scope:** MP-9C2, MP-9C3, MP-9F, MP-10D, MP-SEC-15,
  MP-11B1, MP-11C, MP-REL-01, MP-CI-QUAL-01, MP-JOB-01, MP-11D, MP-7MCP-04 and the rest of the
  v1.0 list. They keep their Release label and are ordered after the work packages.
- **Moved back into R1 (owner decision 2026-12-22, O1):** MP-SEC-13, as Unit 2 of the
  [MP-R1-WP09.8 brief](2026-12-22-mp-r1-wp09-8-pre-release-audit-hardening-brief.md) (Part G).
  It must be integrated before MP-R1-WP10 freezes.
- **Not relaxed:** locked-by-default startup, approved-root filesystem boundary, immutable raw
  evidence, sanitized transcripts, grant-scoped, masked, read-only cloud tier, OAuth on any public URL, independent
  review on the security-critical locks in MAIN-PLAN §2, owner-controlled merge.

## 3. Model roles (all projects, owner decision 2026-11-27)

| Role | Allowed models | Why |
| --- | --- | --- |
| **Planner / architect** (writes plans, work packages, ADRs, DAG changes) | Opus-class only: Claude Opus 5.5 ($4 input / $20 output per MTok) or a higher tier (Claude Fable); Gemini 4 Neon; ChatGPT Astra | Planning errors are the most expensive; only top-tier models plan |
| **Independent reviewer** | Sonnet-class: Claude Sonnet 5.5 at effort High ($2 / $10 per MTok), or another model of the same price and capability | Read-only review needs strong judgement, not the top tier |
| **Implementor** | Any capable model the owner assigns | Unchanged |
| **Curation worker** | Cheap models: Claude Haiku 5.5 ($0.10 / $0.50 per MTok), Gemini Flash-class | Bulk reading under a strict deterministic gate |

Prices are Anthropic first-party API rates as cached on 2026-11-03; they change, so the rule is
"Opus price tier" and "Sonnet price tier", not a fixed number. A plan written by a lower tier is a
draft until a planner-class model adopts it.

## 4. Work packages

Each package is sized for **one Claude Code or Antigravity implementation session** ("one go"):
one branch, one PR, tests included. Packages marked **IR** need an independent read-only review
(MAIN-PLAN §2) before acceptance. `C` cloud, `L` local Windows, `O` owner.

### Release 1

| ID | Package | Absorbs | Prerequisites | Lock | Gate |
| --- | --- | --- | --- | --- | --- |
| `MP-R1-WP01` | **Import trio.** Add the Claude.ai official export importer (`conversations.json`, projects, attachment metadata) beside the existing ChatGPT and Gemini Takeout importers, through the same raw-first publication (MP-IMPORT-RAW-01) and in-app flow (MP-IMPORT-APP-01); sanitized fixtures for all three; one local runbook for real exports on a disposable archive | new Claude importer, MP-IMPORT-L1 | — | `capture-import` | C + L |
| `MP-R1-WP02` | **Local read: Claude Code and Antigravity.** Merge MP-7MCP-06; one setup source that generates read-only configs for both clients (no wildcard, no auto-approve, no per-tool `eager`); run the local-read parity cells for both on one SHA with Antigravity auto-update paused or recorded | MP-7MCP-06 close-out, local read cells of MP-PAR-02 | MP-7MCP-06 merged | `mcp-parity-contract` (read) | C + L |
| `MP-R1-WP03` | **Topic model and curated node store.** Topic as primary scope (hierarchy, many-to-many membership with provenance); state tables for curated nodes, edges, revisions, evidence spans and staged generations per CNF v1; migration and rebuild tests; Markdown export view | MP-TOP-01, store part of MP-CUR-01 | — | `topic-model`, `memory-state-schema` | C, IR |
| `MP-R1-WP04` | **Curation plan and ingest gate.** Read-only MCP tools `curation_plan` (run id, deterministic shards, compact topic index) and `topic_index`; transport-independent ingest core: schema, evidence span/hash gate, verbatim match in `exact`, key and alias merge, `base_rev` conflicts, staged generation, owner publish; per-topic coverage count | MP-CUR-01 contract, MP-CUR-02, coverage part of MP-CUR-03 | MP-R1-WP03 | `curation-jobs` | C, IR |
| `MP-R1-WP05` | **Local curated write over MCP.** `curation_submit` (batch of CNF v1 records for one shard of a planned run) and `node_patch` tools on the local tier only, routed through the WP04 gate; per-run, per-shard write scope bound to the plan; quarantine and owner publish unchanged; per-client conformance for Claude Code and Antigravity | curated-write slice of MP-7MCP-03 | MP-R1-WP04 (MP-7MCP-01, MP-SEC-11 Done) | `mcp-write-local` | C + L, IR |
| `MP-R1-WP06` | **Curation agent kit.** Orchestrator skill and worker prompts for Claude Code (Opus/Sonnet → Haiku subagents) and Antigravity (Neon → Flash); the prompt "generate curated data untuk topik X" runs end to end over local MCP; node refresh flow; sampled audit and per-generation quality score; synthetic dry run in CI, real run on one owner topic | MP-CUR-04 | MP-R1-WP02, MP-R1-WP05 | `curation-agent-kit` | C + L |
| `MP-R1-WP07` | **Constellation.** Graph projection from accepted curated nodes (reuse MP-6 generations); bounded graph query (G1); Constellation page in the UI2 shell with node aside (evidence, revisions, superseded links) and "refresh this node"; review-by-exception screen for staged generations; EN/ID copy and design gap ledger | MP-UI2-07, MP-UI2-BG-01, review screen part of MP-UX-06 | MP-R1-WP03 | `ui-memory`, `graph-query` | C |
| `MP-R1-WP08` | **Remote gateway.** ADR amending the Phase 3D no-public-endpoint rule; separate listener for the cloud tier only; OAuth 2.1 + PKCE (S256), discovery at the domain root, owner-pre-registered clients, rate limits, active only while unlocked with consent; Tailscale Funnel adapter; Streamable HTTP without SSE | MP-NET-01, MP-NET-02 | MP-SEC-10 | `remote-gateway` | C + L, IR |
| `MP-R1-WP09` | **Remote read: Claude and Gemini.** Cloud-tier reads in two layers (MP-ADR-018 Amendment 1): curated topics, nodes, edges and evidence excerpts, plus owner-granted raw `memory_search` / `memory_fetch` with masked snippets and cloud fetch bounds; Secret-Shield masking of obvious secrets on every reply; a plain-words notice on Choose chats for remote apps; setup guides for the claude.ai custom connector and the Gemini app; real qualification of read, revoke and lock on both; Parity Matrix hosted-read cells | read part of MP-NET-03, hosted read cells of MP-PAR-02, hosted Gemini part of MP-7MCP-06 | MP-R1-WP04, MP-R1-WP08 | `hosted-account` | C + L + O |
| `MP-R1-WP09.5` | **Browser capture parity: Claude and Gemini.** Bounded manual history scrolling (3 min / 2,000 steps / Stop & save / Cancel, non-positional fallback IDs), per-provider opt-in automatic loaded-DOM saving (zero scroll, independent optional host permissions for `claude.ai` and `gemini.google.com`, legacy ChatGPT-only migration), safe attachment capture (URL refs, safe inline raster ≤ 8/16 MiB, honest `unavailable_reason`, zero remote fetch) with encrypted-vault asset extraction (`asset_path`), native `automatic-dom` admission, immediate post-capture search-index sync so freshly captured chats are directly curatable, and from-scratch real-data Gate L (capture → curate → remote read). Requires owner acceptance of [MP-ADR-019](../security/mp-adr-019-capture-parity-claude-gemini.md). Brief: [2026-12-15-mp-r1-wp09-5-capture-parity-brief.md](2026-12-15-mp-r1-wp09-5-capture-parity-brief.md) | MP-PAR-03 | MP-7B, MP-7C, MP-7E, MP-7L1/U1, MP-7L2/U2 (Done); MP-ADR-019 accepted before merge | `capture-parity`, `capture-claude`, `capture-gemini`, `extension-manifest` | C + L + O, IR |
| `MP-R1-WP10` | **R1 candidate** (the single Ready PR of the WP04..WP09.5 stack and its one 100K run, see §7). Freeze one SHA, package, run one batched local runbook (import trio, browser capture parity for ChatGPT/Claude/Gemini, Claude Code and Antigravity read and curated write, remote Claude and Gemini read, curation on one topic, Constellation on WebView2/DPI), owner acceptance | — | WP01–WP09.5 | `release` | C + L + O |

### Release 2

| ID | Package | Absorbs | Prerequisites | Lock | Gate |
| --- | --- | --- | --- | --- | --- |
| `MP-R2-WP01` | **Remote curated write: Claude and Gemini.** `curate_topic` (one topic) and `curate_active_chat` (the client sends the active-chat excerpt; Mind Place stores it as a new raw capture revision first, and curated records must cite it); same CNF v1 payload and WP04 gate; per-client quarantine; owner publish; ChatGPT grants stay off | Claude + Gemini slice of MP-7MCP-05 and MP-7MCP-07 | MP-R1-WP05, MP-R1-WP09 | `mcp-write-cloud` | C, IR |
| `MP-R2-WP02` | **Remote write qualification.** claude.ai connector and Gemini app: curate one topic, curate the active chat, revoke and lock tests; Parity Matrix hosted-write cells | write part of MP-NET-03, hosted write cells of MP-PAR-02 | MP-R2-WP01 | `hosted-account` | L + O |
| `MP-R2-WP03` | **Workspace board.** Workspace ADR; read mirror of GitHub issues, PRs and plan files; Last Done / Now / Up Next computed from the dependency graph (no manual Focus Lane); task ↔ topic ↔ curated node links; always behind authentication | MP-WS-00, MP-WS-01 | MP-R1-WP03 | `workspace` | C |
| `MP-R2-WP04` | **Claims, locks and hand-off.** Atomic claims with lease and fencing token; engine-enforced resource locks; status-dependent "hand to agent" action that generates a brief for Claude Code or Antigravity (task text passed as data, allowlisted runner templates) | MP-WS-02, MP-WS-03 | MP-R2-WP03 | `workspace` | C + L, IR |
| `MP-R2-WP05` | **R2 candidate** (the single Ready PR of the R2-WP01..WP04 stack and its one 100K run, see §7). Freeze, package, batched local runbook, owner acceptance | — | WP01–WP04 | `release` | C + L + O |

## 5. Prompt shape for one work package

```text
Ambil <WP-ID> di Mind Place.
Baca AGENTS.md, docs/implementation-plan/2026-11-27-release-1-2-work-packages.md (baris <WP-ID>),
dokumen yang diserap paket ini, dan docs/curation/CURATED-NODE-FORMAT.md bila relevan.
Claim di Notion (Status=Claimed, Claim Owner, lock), buat branch dan draft PR lebih dulu.
Kerjakan seluruh scope paket dalam satu PR, termasuk tes dan migrasi.
Jalankan baseline verifikasi AGENTS.md. Laporkan PASS/FAIL/NOT_RUN apa adanya.
Paket bertanda IR: minta review independen read-only (Sonnet-class) sebelum acceptance.
Jangan merge: kamu implementor. Reviewer yang ditunjuk owner yang merge setelah review lolos.
```

## 6. Board projection at adoption (2026-11-27)

- **Now:** MP-R1-WP01, MP-R1-WP03 (Ready); MP-SEC-10 (Ready, prerequisite of MP-R1-WP08);
  in-flight MP-7MCP-06 (#216) and MP-UI2-06 (#215); the other eligible tasks already in Now,
  ordered after the work packages.
- **Up Next:** MP-R1-WP02 (after MP-7MCP-06), MP-R1-WP04 and MP-R1-WP07 (after MP-R1-WP03),
  MP-R1-WP08 (after MP-SEC-10), MP-R2-WP03 (after MP-R1-WP03).
- Everything else waits on a predecessor outside Now and has no lane.

## 7. One 100K qualification per release, from MP-R1-WP04 on (owner decision 2026-11-28)

**Status: ADOPTED 2026-11-28** by a planner-class session (Claude Opus 5.5) at the owner's request.
Drafted by Claude Sonnet 5.5; the adoption review added steps 7–9.

**Scope (owner choice 2026-11-28): R1 once, R2 once.** `MP-R1-WP04` through `MP-R1-WP10` share one
100K run. `MP-R2-WP01` through `MP-R2-WP05` share a second one. R1 can be released without waiting for R2.
`MP-R1-WP01`..`WP03` are outside this rule and follow the normal gate. The steps below are written
for R1; R2 uses the same steps with its own branch (see "R2" below).

**Why.** The 100K document-scale job takes about 4.7 hours (historical 16 959 s). The effective-input
fingerprint (`scripts/mp10c_ci_gate.py`, `excluded()`) covers every tracked path except `docs/`,
`ci.yml`, other workflows and templates. So every code-changing PR that is Ready for Review starts its
own full 100K run, and a proof is reusable only inside the same PR. A Draft PR skips the 100K job
(`Draft development / qualification PENDING`) while still running the cheap checks.

**Rule (no CI change needed).** WP04..WP10 land on `main` through **one** PR that becomes Ready once.

1. After MP-R1-WP03 is merged, create one integration branch from `main`, for example
   `integration/r1-curation`. It is a task branch, not `main`.
2. Each package WP04..WP09 works on its own branch and opens a **Draft** PR whose base is the
   integration branch. The gate records the base ref, so a non-`main` base is accepted; drafts run
   fast feedback, Rust compile, SQLCipher, CodeQL and supply-chain checks, and skip the 100K.
3. A package is accepted at the cloud-gate level when its exact-head cheap checks are green and, for
   packages marked IR (WP04, WP05, WP08, WP09), the independent read-only review passes. It then enters
   the integration branch by a normal `git merge --no-ff` of the reviewed SHA (the same integration
   method used for #129 into #127), performed by the assigned reviewer under the reviewer-merge rule
   in `AGENTS.md`; the implementor never merges. Drafts are never marked Ready.
   Packages that share a lock or files are merged one at a time.
4. **MP-R1-WP10** is the only PR from the integration branch to `main`. It is marked Ready exactly
   once, after the whole stack is frozen, cheap-green and reviewed, and after the batched local
   runbook is prepared. That one transition runs native Windows Product and one 100K run on the final
   head. The assigned reviewer reviews that head and merges once under the reviewer-merge rule; the owner keeps acceptance of the local runbook and can veto.
5. **Freeze before Ready.** After the PR is Ready, any change to a fingerprinted path (code, scripts,
   tests, lockfiles, the scale workflow) invalidates the proof and costs another run. Fixes found
   late go in before the transition, or the owner accepts the extra run.
6. Do not dispatch `manual` or `final` qualification before native CI has passed on the exact head
   (see `mp-ci-100k-01-qualification-gate.md`, operator sequence).
7. **Native Windows feedback per package.** Drafts skip Windows Product. A package that touches
   Windows-native behaviour (`src-tauri/`, `crates/security-core`, storage or file-system code) may
   dispatch the native CI workflow (`ci.yml`, with `pr_number`, `head_sha`, `base_sha`) on its own head
   before it enters the integration branch. This is cheap relative to the 100K and catches native
   failures early. Never dispatch the 100K for a package.
8. **Status in Notion.** A package merged into the integration branch stays `Review` with the note
   "integrated into <branch> at <SHA>". It becomes `Done` only when its release candidate PR is merged
   to `main`. Independent review verdicts are recorded per package at the time they are given.
9. **Keep the branch current.** Merge `main` into the integration branch whenever `main` moves and
   always once right before the freeze, so the single Ready run tests what will actually land.

**R2.** After MP-R1-WP10 is merged, create `integration/r2-remote-workspace` from `main`.
`MP-R2-WP01`..`WP04` use Draft PRs into it, with the same acceptance and merge rules as above.
`MP-R2-WP05` (R2 candidate) is the only Ready PR to `main` and carries the second 100K run. R2-WP03
and R2-WP04 (Workspace) have no code dependency on R2-WP01/WP02, so they can be developed in
parallel on the same branch when their locks differ.

**Consequences.** Nothing from R1-WP04..WP09 reaches `main` until R1-WP10, and nothing from
R2-WP01..WP04 until R2-WP05, so partial value is not usable from `main` in between and a late defect
holds the whole stack. R1-WP01..WP03 touch production code, so under the normal gate each triggers
its own 100K when Ready (three runs in addition to the two stack runs, five at most).

**Alternative, not the default.** Move the 100K from per-PR to nightly plus on-demand final
qualification. That is `MP-CI-QUAL-01` (Ready, currently after the work packages in order). It changes
required-check semantics, so it needs independent review and an owner decision.

**Prompt addition for R1-WP04..WP09 agents** (R2-WP01..WP04: use `integration/r2-remote-workspace`).

```text
Basis branch: integration/r1-curation (bukan main). Buka PR Draft dengan base itu dan biarkan Draft.
Jangan tandai Ready dan jangan dispatch qualification 100K. Implementor tidak merge; reviewer yang
ditunjuk yang merge SHA yang direview ke integration branch.
```
