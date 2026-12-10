# Amendment A — Local clients read every chat, propose topics and curate without grants (owner decisions Y, Z and T)

**Status: ACCEPTED** by the owner on 2026-12-10 (revision 3 at `7005c37`, answer "Ya, terima"). Date: 2026-12-09, revised 2026-12-10 (revision 2 adds decision Z, local read of all chats;
revision 3 adds decision T, agent-proposed topics and chat lists, and records the owner's answers to Q1, Q2, Q3, Q7 and
the MP-ADR-006 change). Acceptance and review record: §14. Locks: `mcp-write-authority`, the
read-authority contracts listed in §1.3, and for §4.1–§4.8 `topic-model` and `memory-state-schema`. Base:
`integration/r1-curation` at `93b048b` (code facts re-checked there). Documentation only: this file changes no code,
enables nothing by itself, and does not merge anything.

**Authorship (planner-class rule).** Written by a planner-class model (Claude Opus 5.5) at the request of the session
that coordinates `MP-R1-WP05`/`WP06`. The same session first ran on Claude Sonnet 5.5, stopped under the role rule
without writing anything, and continued only after the owner switched it to Opus 5.5. Revisions 2 and 3 are by the
same planner-class model.

## 1. Owner decisions being recorded

### 1.1 Decision Y (2026-12-09): curate without a per-topic grant

> Local-tier MCP clients (Claude Code, Antigravity) that hold read capability may stage curated drafts **without** a
> per-topic `curate_topic:<topic_id>` grant and **without** any owner UI toggle. The owner names the topic in the
> prompt ("swarm, curate topic A"). Drafts stay staged until the owner publishes them in the app.

The independent reviewer had recommended **option X** (one per-client on/off switch in the app). The owner knowingly
chose Y.

### 1.2 Decision Z (2026-12-10): local clients read every chat

Asked (in Indonesian) whether to keep choosing which chats Claude Code may read (possibly with a select-all button) or
to let local clients read all chats automatically, which the coordinating session did not recommend, the owner
answered exactly: **"Otomatis semua"** (automatically all). The reviewer had recommended against it; the owner chose it
knowingly. Consequence intended by the owner: "curate topic A" needs no allow step in the app.

### 1.2a Decision T (2026-12-10): the agent creates the topic and picks its chats

The coordinating session gave the owner three options (in Indonesian): (1) the agent creates the topic and picks its
chats, both staged with the draft until the owner publishes; (2) the owner does both in the app; (3) ship without agent
curation. The owner answered exactly: **"1, oke"**. What the owner was told option 1 means: "curate topic tax" gives
**one draft package** holding the topic, the list of chats used and the summaries; the owner checks it, can remove a
wrongly included chat, then publishes; nothing is official before that. This **reverses the proposed answer to Q1**
("topic must exist").

Why it was needed, verified by this planner on `93b048b`:

- `StateStore::create_topic` has **no production caller**; its only non-test-file use is inside a `#[test]` in
  `crates/index-core/src/vault_archive.rs`.
- `StateStore::add_topic_membership` has **no caller outside tests**.
- The v10 backfill (`crates/state-core/src/topics.rs`) creates one topic per legacy project and **no memberships**.
- `build_curation_plan` takes its candidate chats only from topic coverage, which reads
  `topic_memberships WHERE member_kind='source' AND status='active'` (`load_active_visible_topic_sources` in
  `crates/state-core/src/curation_coverage.rs`).

So in the real app no topic has member chats, `curation_plan` finds nothing to curate, and curation cannot run at all.
Decision Y alone does not change that; decision T does.

The same message recorded the owner's "oke" to four proposals of revision 2: **Q2** (at most 8 unprocessed drafts per
app), **Q3** (no automatic exclusion of old or test keys; the owner removes unused apps first), **Q7** (no per-app
restriction to chosen chats; revoke is the control) and the **MP-ADR-006 read-rule change for local apps** (§1.3). Q4,
Q5, Q6 and Q8 were **not** put to the owner and stay proposals.

None of these decisions is reopened here. The trade-offs the owner accepted are stated in §6 so that they stay visible.

### 1.3 What this amends, and what it does not

| Contract | Today | After this amendment |
| --- | --- | --- |
| [MP-ADR-006](https://app.notion.com/p/40ac4a6aaf7381aa93cdc99957ae9fee) (ACCEPTED 2026-10-31): read-only MCP for **explicit per-client approved collections** | Every client reads only what the owner approved | For **eligible local principals** (§2), the approved set is every source in the vault, present and future. Unchanged for everyone else. This amends an accepted ADR; the owner accepted that change on 2026-12-10 with this amendment |
| MP-7MCP-02 per-source read grants ([acceptance note](../implementation-plan/mp-7mcp-02-claude-full-read-acceptance.md), gate 2; `crates/state-core/src/client_read_grants.rs`) | Default deny per source; `read` capability **and** individual source grants | Eligible local principals: `read` capability is sufficient; per-source grants are not consulted. Cloud and hosted tunnel: unchanged default deny |
| [MP-7MCP-01 v3.1](mp-7mcp-01-write-authority-contract.md) §5 "reads use independent read grants" and the WP05 `curate_topic` grant ([WP05 design](../implementation-plan/2026-12-03-mp-r1-wp05-local-curated-write-design.md) §2) | Grants required for reads and for curated staging | Eligible local principals need neither for reads or curated staging. Every other write operation keeps its grants |
| [Phase 3B](../implementation-plan/phase-3b-client-authorization.md) (`read`/`write`/`admin` independent capabilities, live re-check, rotation, revoke) | — | **Unchanged.** `read` stays mandatory; `write`/`admin` still confer nothing over MCP |
| [MP-ADR-018](mp-adr-018-remote-gateway-cloud-tier.md) D5, T12 and [Amendment 1](mp-adr-018-amendment-1-cloud-three-layers.md) (cloud tier read-only, grant-scoped raw reads, Secret-Shield) | — | **Unchanged.** The cloud tier stays default deny per chat and never writes |
| MP-9C redaction/forget authority | — | **Unchanged**, with one sharpened requirement for the read-all scope (§3.3); forgotten chats are refused in packages and re-checked at publish (§4.2, §4.5) |
| [MP-R1-WP03 topic model](../implementation-plan/2026-11-27-mp-r1-wp03-topic-curated-store-design.md) and schema v10 | Topics and memberships are created only by trusted code; every topic row is visible; memberships are `active`/`superseded`/`retracted` | Agents may **propose** a topic and its chats as staged rows inside a draft package; only the owner's publish makes them active. Requires schema v11 (§4.7) |

## 2. Who is an eligible local principal

One predicate decides both the read rule (§3) and the staging rule (§4). A request comes from an **eligible local
principal** if and only if every one of these holds, evaluated by the server on every request:

| # | Condition | How it is decided |
| --- | --- | --- |
| L1 | The request arrived on the **local transport tier** | The listener the request came in on: `mcp::dispatch` was called with `Tier::Local` by the loopback transport (`transport.rs`, `127.0.0.1:43731`). Never a header, client name, protocol version, request field or anything else the caller sends |
| L2 | The caller authenticated with an `mpc_v1_` credential of an **enabled** client that currently holds the `read` capability | `ClientAuthority::authorize(bearer, ClientCapability::Read)`, re-checked live as today |
| L3 | The client is **not a cloud registration** | `!is_cloud_client_id(client_id)` (`client:v1:cloud:`), already enforced on the local tier |
| L4 | The client is **not the hosted-tunnel client** | The reserved ephemeral credential issued only by `issue_ephemeral_hosted_tunnel()` (immutable reserved display name that `issue()` refuses). See §2.1 |

Not an eligible local principal: every cloud-tier request, the hosted tunnel, a key without `read`, a disabled or
revoked client, and anything while the vault is locked.

Consequences the owner should see plainly:

- **Every** local key that satisfies L1–L4 qualifies, not only Claude Code and Antigravity. Mind Place never tells
  clients apart by product name (MAIN-PLAN, provider parity), so Codex, Gemini CLI, Cowork local, the conformance
  harness keys and any older key with `read` are included (Q3).
- **The hosted tunnel is the dangerous case.** Getting L4 wrong would give hosted ChatGPT the whole archive.

### 2.1 Why L1 alone is not enough: the hosted tunnel enters as `Tier::Local`

The contract says "anything arriving through the tunnel is cloud by construction" (MP-7MCP-01 §2). In the code at
`12357aa` (unchanged at `93b048b`) the OpenAI Secure MCP Tunnel helper (`src-tauri/src/hosted_tunnel.rs`, `MCP_ORIGIN =
http://127.0.0.1:43731/mcp`) forwards hosted ChatGPT traffic **to the loopback listener**, which dispatches it as
`Tier::Local` with the reserved ephemeral read-only credential. Today that credential reads only the sources granted to
it and can never hold a curation grant. With decisions Y and Z, it would satisfy L1–L3; only L4 keeps it on per-source
grants and away from staging. **L4 is mandatory for reads and writes alike**, is decided by server-side identity of the
credential, and is covered by invariant tests I2 and T2. A tier of its own for the tunnel path is follow-up F1.

## 3. Read rule (decision Z)

### 3.1 The rule

For an eligible local principal, the read scope of every read tool on the local tier (`memory_search`, `memory_fetch`,
`context_build`, `curation_plan` and the curated reads `topic_index`, `curated_topics`, `curated_node`,
`curated_edges`) is **every source in the vault that is not redacted or forgotten**, including sources captured or
imported **after** the key was issued. No per-source grant, no owner prompt and no switch is involved.

For everyone else (cloud tier, hosted tunnel), the read scope is exactly today's: the client's per-source grants,
default deny.

### 3.2 How the scope is represented

- The scope becomes a tagged value, `ReadScope::AllVisible { client_id }` or `ReadScope::Sources(sources)`. It is
  chosen in `integration-core` from the tier and the L1–L4 decision; **`authorize_client_read_scope` in state-core is not
  changed to return "all"**, because the cloud tier (`execute_client_batch_hash`) and the local tier
  (`execute_client_batch`) share it, and a change there would open the cloud tier. The policy revision is not part of
  the scope value; the live fences (§8.2) carry it beside the scope.
- `AllVisible` is never materialized as a list of every source id (the per-client grant cap is 10 000 and the list
  would fail closed or grow without bound). Search and context run without a source allow-list, with redaction
  visibility still applied.
- The plan `scope_digest` for `AllVisible` is a domain-separated constant plus the client id, so a plan issued under
  one scope kind never authenticates under the other. For `Sources` it is a hash of the granted source ids, so a change
  to that set changes the digest. Neither digest contains the policy revision: a policy-revision change does not by
  itself invalidate an issued plan, and neither do new chats arriving (its shards are fixed).
- What protects an issued plan instead: every submit authorizes the caller again (current credential, client enabled,
  `read` active, eligible local principal), so after a revoke, disable, `read` withdrawal or rotation the old credential
  cannot submit. Within a submit, the policy revision read at its start is checked again before each line and inside the
  writer transaction (§8.2), so a change that lands before the write stages nothing. What is staged is a draft that
  only the owner can publish. The plan stays with the client, not the credential: after a rotation, a re-enable or a
  restored `read`, the same client can submit it.

### 3.3 Concealment of forgotten and redacted sources (sharpened, not weakened)

Today only **granted** ids are tested for redaction, and a granted-but-redacted id in a filter gives `AccessDenied`
(`clients.rs`, credentialed batch). Under `AllVisible` every id would count as granted, so that behaviour would tell a
local agent that a forgotten source exists. **Required:** for `AllVisible`, a redacted or forgotten source id in a
filter or fetch behaves exactly like an unknown id (same result and status), stale index hits for it are dropped, and
the post-result recheck still rejects any result naming it. For `Sources` scopes the current behaviour is kept.

### 3.4 What existing per-source grants mean

- For an eligible local principal, its per-source read grant rows are **inert**: no read decision consults them. They
  are **not deleted** (no schema change), so the owner code can still list and clear them, and they would apply again
  if the owner later reverses decision Z.
- Granting or revoking a source for a local app still bumps its policy revision (existing behaviour). That fences
  in-flight requests but no longer narrows what the app can read.
- Cloud registrations and the hosted tunnel keep using their grants exactly as today.

### 3.5 What the Connections page says (UI gap)

The Connections page shows each local AI app with "Cannot read any chats yet" / "Can read {chats}" and a **Choose
chats** button (`conn.allowedNone`, `conn.allowed`, `conn.chooseChats` in `src/ui2/i18n/catalog-{en,id}.ts`;
`src/ui2/connections/ai-access.ts`; dialog `choose-chats-dialog.ts`). After decision Z this is **untrue for local apps**.
Required change, through the UI gap protocol in `AGENTS.md` (job sentence, existing pattern, tokens only, EN and ID
copy together, design gap ledger with light/dark, EN/ID, wide/laptop/narrow screenshots):

- local apps say, in human words, that they can read all saved chats, and that removing the app is how to stop it;
- the Choose chats control is not offered for local apps;
- remote apps (Claude web, Gemini app, hosted ChatGPT) keep "Choose chats" and their current copy unchanged.

If no catalog pattern fits, that part is `BLOCKED-DESIGN` and the owner is asked. Until it lands, the page misstates
what local apps can read, so it is a release blocker for any build that contains the read change (§9, done criteria).

## 4. Staging rule (decision Y)

An eligible local principal may list and call `topic_propose` (§4.2), `curation_submit` and `node_patch`, and its
`curation_plan` results are registered as runs, for an existing topic or for a topic it proposes (decision T). Every
chat it puts in a draft and every cited evidence span must lie inside its read scope, which after decision Z is every
non-redacted source. The `curate_topic:<topic_id>` grant is no longer required or consulted; nothing replaces it.

Mind Place **cannot see the owner's prompt** and does not check that the topic is the one the owner named. The
authority is "any existing topic, or a new one, as a staged draft". The owner's protection is the review in §4.6 and
§5 and the kill switch in §7.

The waiver covers exactly these four actions. It does not waive any grant for other MP-7MCP-01 operations
(`create_import`, `append`, `update`, `move`, `delete`, bulk staging under §6 of the contract, cloud quarantine writes).

### 4.1 One draft package (decision T)

A **draft package** is one staged generation together with, when the agent proposed them:

- a **staged topic** (a new topic: name, slug, optional description and optional parent), or a reference to an existing
  topic;
- **staged memberships**: the chats the agent picked for the topic;
- the staged curated records (`curation_submit`, `node_patch`) built from those chats.

The package is created, bounded, reviewed, published and rejected **as one unit**. It belongs to the client that
created it (run binding and per-generation owner record, §6 Y2) and counts once toward that client's cap of 8 open
drafts (Q2, owner "oke").

### 4.2 How an agent finds chats and proposes the package

1. The agent finds candidate chats with the existing read tools (`memory_search`, `memory_fetch`, `context_build`),
   which after decision Z see every non-redacted chat.
2. It calls one new write tool, **`topic_propose`**, with either an existing topic id or a new topic (name, slug,
   optional description, optional existing parent topic), the list of chat (source) ids it picked (bounded, proposed at
   most 512), and an optional model name. A flat JSON schema like the other write tools, annotated
   `readOnlyHint:false`, `destructiveHint:false`.
3. In one immediate transaction the server checks eligibility (§2), the open-draft cap, that every chat id is a known,
   non-redacted source (an unknown or redacted id is refused with the same generic message, so existence is not
   disclosed), that a new slug is well formed and not taken by an **active** topic, and that a named parent is an active
   topic. It then creates the staged generation, the staged topic (if new), the staged memberships and the
   per-generation owner record, and returns a **curation plan** for that package (the same shape `curation_plan`
   returns, registered as a run for the caller).
4. The agent then runs workers and calls `curation_submit` and `node_patch` against that run exactly as in WP05.

`curation_plan` also gains an optional `proposal` argument (the run id `topic_propose` returned), so an agent can re-plan
the same package. For an existing topic **without** a proposal it behaves as today (active memberships only). Topic and
chat list of a package are **immutable** once created: to change them the agent proposes a new package and the owner
rejects the old one. This keeps the plan digest bound to one chat list.

Candidates of a package plan are the topic's **active** memberships plus **this package's** staged memberships, never
another package's.

### 4.3 Visibility before publish

Staged topics and staged memberships are **invisible to every reader** until the owner publishes: local and cloud MCP
reads (`topic_index`, `curated_topics`, `curated_node`, `curated_edges`, search filters), the Constellation and every
topic list in the app, other clients' plans and packages, and topic coverage. The only exceptions are the issuing
client's own plan for that package and the owner's review screen. A staged topic's slug does not block other
proposals; a slug collision is settled at publish (§4.5).

### 4.4 Provenance

Staged topics and memberships are **derived assertions** (product invariants): `asserted_by=model`, membership
`epistemic_origin='inferred'`, `evidence_source_ref` = the chat itself, the generation's `model_id`, and the issuing
client through the per-generation owner record. A staged topic records the generation that proposed it. Nothing the
agent proposes is ever stored as `asserted_by=user`, and publish does not rewrite provenance: the owner's act is
recorded as the publish, not as authorship.

### 4.5 Publish, reject and removing a chat

- **Remove a chat (owner, review screen).** The owner can remove any staged membership from a package. A removed chat
  is not published, and every staged record whose evidence cites that chat (even partly) is **withheld** from publish;
  the review screen shows how many were withheld (Q10).
- **Publish (owner only, in the app).** One transaction makes the staged topic active (if new), turns the remaining
  staged memberships into active memberships, and publishes the generation as today. It re-checks, inside the
  transaction, that no included chat or evidence was forgotten or redacted since staging (such items are withheld, as
  today for records), that the slug is still free among active topics, and that a named parent is still active. A slug
  collision refuses the publish with a plain message and changes nothing (Q11).
- **Reject (owner only).** Discards the whole package: the generation is rejected as today, and its staged topic and
  memberships become discarded rows that no reader ever sees. History is kept; nothing is hard-deleted.
- **Forget/redact after publish** behaves as today (MP-9C conceals memberships, nodes and edges that cite the chat).

### 4.6 What the owner sees at review (UI gap)

The review screen (WP07) shows for each package, in human words: which app made it and when (§6 Y1 (d)); the topic,
marked **new** or **existing**; the list of chats used, each with a remove control; how many summaries would be withheld
by the removals; then publish or reject. It is built through the UI gap protocol in `AGENTS.md` (existing patterns,
tokens only, EN and ID copy together, design gap ledger). If no catalog pattern fits, that part is `BLOCKED-DESIGN`
and the owner is asked; the implementation is not accepted without it (§6, attribution and package review are
required).

### 4.7 Schema change: v10 to v11

The current schema cannot hold a staged topic or a staged membership:

- `curation_generations.topic_id` references `topics(id)`, so a package for a new topic needs a `topics` row, and every
  `topics` row is visible to every reader today (the table has no lifecycle column);
- `topic_memberships.status` is `CHECK(status IN ('active','superseded','retracted'))`, and SQLite cannot widen a
  `CHECK` without rebuilding the table;
- `idx_topics_slug` is unique over all topics, so a staged slug would block the owner and other packages.

A **schema bump to v11 is therefore required**. Minimum content (the brief has the detail):

- `topics`: a lifecycle (`staged`, `active`, `discarded`; existing rows `active`), the proposing generation and
  `asserted_by` for staged topics; slug uniqueness only among `active` topics;
- `topic_memberships`: rebuilt with `status` also allowing `staged` and `discarded`, and the staging generation id;
- every reader filters to `active` in SQL, so a missed application-level filter cannot leak a staged row.

A design without a bump was considered and **rejected**: keeping staged topics as ordinary `topics` rows hidden by a list
kept in `settings` would need every topic read path in Rust and the UI to remember the filter, and one miss would show
model-authored, unreviewed topic names to every reader, including the cloud tier.

What the bump means for the owner:

- **Upgrade screen.** Opening a v10 (or v9) vault with a v11 app shows the existing consented upgrade
  ([MP-R1-WP03-F1](../implementation-plan/2026-12-01-mp-r1-wp03-f1-migration-and-forget-impact-design.md)): re-enter
  the unlock secret, choose a backup destination outside the vault, then upgrade. A v9 vault goes to v11 in one
  upgrade. Vaults already at v10 (for example the owner's test vaults on integration builds) see the screen once more.
  If v11 lands before the R1 candidate, release users meet one upgrade, not two.
- **Backup.** The upgrade writes an encrypted copy of the state database only, as today. A vault backup taken before the
  upgrade restores into a v11 app and asks for the upgrade again; a v11 backup restored into an older app is refused as
  a future version, as today.
- **Upgrade safety tests** (v9 to v11, v10 to v11, rebuild of the membership table with existing rows, plaintext legacy
  path) are required; see the brief.

### 4.8 Who can never do any of this

The cloud tier and the hosted tunnel: `topic_propose` is a write tool, so it is refused on `Tier::Cloud` before any
authority lookup (MP-ADR-018 D5, T12), and the hosted tunnel fails L4. Neither can see staged topics or memberships
(§4.3). A key without `read`, a disabled or revoked client, or a locked vault can do none of it.

## 5. What stays exactly as it is

| Protection | Where | Status |
| --- | --- | --- |
| Staged only: `asserted_by=model` ops into one staged generation; no publish, retire, raw change or promotion | WP05 §1, §3; MP-SEC-11 | Unchanged |
| The owner publishes, in the app; no MCP path publishes or rejects | WP05; WP07 review screen | Unchanged |
| Plan HMAC `plan_mac` and `scope_digest`; any scope change after planning denies the next submit | WP05 §2 | Unchanged; §3.2 defines the digest for `AllVisible` |
| Run binding to the issuing client; another client's run behaves like an unknown run | WP05 §2 | Unchanged |
| WP04 evidence gate: span inside the shard window, verbatim quote and SHA-256 checked against the verified archive | WP04, WP05 §2 | Unchanged |
| Live-authority fences before each step, inside the writer transaction and before any disclosure, for reads and writes | WP05 §2; `clients.rs` | Kept; the curated fence drops the grant term and keeps the rest (§8.2) |
| Bounds: 16 runs per client, 512 KiB per plan, 5 000 staged ops per run, 64 KiB request, 512 KiB response, 64 shards per generation; read paging and fetch bounds | WP05 §3; read tools | Unchanged; §6 adds a per-client draft cap |
| Secret-Shield on the cloud tier; MP-SEC-11 untrusted-data envelope on every reply | ADR-018 A1; MP-SEC-11 | Unchanged |
| Locked by default; nothing works while locked; revoke, disable, rotation and withdrawn `read` take effect on the next check and fence in-flight work | Product invariants; Phase 3B | Unchanged |
| Cloud tier default deny per chat, read-only, write and plan refused before authority lookup | ADR-018 D5, T12, A1 | Unchanged |
| Legacy `write`/`admin` bits confer nothing; a key with them and no `read` reads and stages nothing | MP-7MCP-01 §1 | Unchanged |

## 6. Threat-model delta

MP-7MCP-01 §8 stays in force.

| # | Threat | What changes | Mitigation | Proof |
| --- | --- | --- | --- | --- |
| Z1 | **Any enabled local key with `read` reads the whole archive**, including old keys, test and conformance keys, and keys of clients the owner no longer uses; and every chat saved later | Before Z, a key read only chosen chats, and a fresh key read nothing. After Z, every such key reads everything, present and future | (a) Revoke the key: the kill switch (§7). (b) The WP06 runbook and the Connections copy tell the owner to remove apps they do not use. (c) No automatic exclusion (Q3, owner "oke"): the owner removes unused apps first. (d) Locked by default; loopback only | I3, T3 |
| Z2 | **What a local agent reads leaves the machine through that agent's model provider** (Claude Code to Anthropic, Antigravity to Google, and so on) | Before Z, at most the chosen chats could be sent. After Z, any chat the agent decides to read can be sent, including because archive text told it to (prompt injection) | Owner decision accepted with this consequence. Archive text stays in the MP-SEC-11 untrusted-data envelope. Clients ask before each tool call unless the owner pre-approves read tools in the client. No technical control in Mind Place limits what an eligible agent reads | Recorded, not testable in Mind Place |
| Z3 | **Hosted ChatGPT gets read-all** because the tunnel enters the loopback listener as `Tier::Local` | New risk created by Z | L4 for reads and writes; scope chosen in integration-core, never in the shared state-core function | I2, T2 |
| Z4 | **Forgotten or redacted sources become detectable** when every id counts as granted | New risk created by Z | §3.3: under `AllVisible`, redacted ids behave like unknown ids | I3 |
| Z5 | **Malware on the owner's machine that steals a local key** | Blast radius grows from chosen chats to the whole archive | Unchanged controls (key only in an environment variable, never in files or argv; revoke; lock). Recorded so the owner sees the larger blast radius | — |
| Y1 | **Prompt-injected archive text causes poisoned drafts** | Drafts can now target any existing topic, or a topic the agent proposes (see T-a) | (a) Staged only, owner publishes. (b) Every record cites verbatim spans the gate verifies, so it can misrepresent but not invent evidence. (c) `asserted_by=model`. (d) **Attribution at review (required):** the review screen shows which app staged each draft, the topic and when. (e) Run bound to the issuing client. (f) Revoke | T7, T8, T11, T13 and Part B evidence |
| Y2 | **Volume and denial of service through staged drafts** | Every local key can register runs; runs that drop out of the 16-run registry already leave staged generations behind, so open drafts per client are unbounded today | Per-client cap on open staged generations (status `Staged`): at the cap a new run is not registered and submit gets `413`; drafts are never evicted, rejected or changed by a client. Cap 8 (Q2, owner "oke"). Needs a per-generation owner record, because generations carry no client field; the brief specifies it | T5, T6 |
| Y3 | **A read-only local key gains the ability to stage** | Same keys as Z1 | Staging only (§5); revoke (§7); runbook; no automatic exclusion (Q3, owner "oke") | T1, T3 |
| T-a | **Injected or careless topic and chat choice**: the agent creates a misleading topic, or puts unrelated or private chats into a topic | New with decision T | Package is staged and invisible (§4.3); owner sees the topic marked new/existing and every chat, and can remove any chat, which also withholds every summary citing it (§4.5, §4.6); provenance `asserted_by=model`, `inferred` (§4.4); reject discards all | P1–P5, P8 |
| T-b | **A staged topic leaks** (its model-authored name or chat list shown to a reader, including the cloud tier, before the owner publishes) | New with decision T | Lifecycle and membership status filtered in SQL in every reader, not by an application list (§4.7); cloud tier and hosted tunnel never see staged rows | P2, P3 |
| T-c | **Slug squatting**: a package takes a slug the owner wants, or blocks other packages | New with decision T | Slug unique only among active topics; collisions settled at publish, which refuses and changes nothing (§4.5) | P6 |
| T-d | **Volume through proposals** | Each `topic_propose` creates a package | Counts toward the cap of 8 open drafts per app (owner "oke"); at most 512 chats per package; 64 KiB request | P7 |
| T-e | **Upgrade risk** of the v11 schema change | New with decision T | Existing consented upgrade with a backup outside the vault (WP03-F1); upgrade tests v9 and v10 to v11 with the membership-table rebuild | P9 |

**Attribution and package review are required, not optional.** Mitigation Y1 (d) and the package review of §4.6 are
conditions for accepting the implementation (brief Part B and done criteria). If the review-screen part ends
`BLOCKED-DESIGN`, the implementation is not accepted until the owner either decides the design or records in writing
that they accept it missing. Without the package review the owner could not remove a wrongly included chat, which is
part of what decision T was accepted on.

## 7. Kill switch and existing controls

Without grants, the owner's controls over a local app are the ones every local key already has:

1. **Revoke the key** (remove the app) or disable the client: takes effect for the very next check, fences in-flight
   reads and submits, and discloses nothing more. This is the kill switch for reads and staging.
2. **Withdraw `read`**: the key then reads and stages nothing.
3. **Lock** Mind Place.
4. **Reject** any staged package in the review screen (generation, staged topic and staged chats together), or remove
   single chats from it; never needs the client.
5. **Forget/redact** a chat (MP-9C): it disappears from every local and cloud read, as today.

Narrowing a local app to chosen chats is **not** available after decision Z (Q7).

## 8. What happens to the existing pieces

### 8.1 Existing grant rows

- `curate_topic:<topic_id>` rows: inert, not deleted; `revoke_curation_topic` and `client_curation_topics` stay;
  `grant_curation_topic` stops creating rows (fails closed with no side effect).
- Per-source read grant rows of local clients: inert for eligible local principals, not deleted (§3.4).
- Per-source read grant rows of cloud registrations and the hosted tunnel: unchanged, still authoritative.

### 8.2 The live fences

Read fence (`clients.rs`): unchanged (credential still resolves to the client and policy revision unchanged). Curated
staging fence (`CurationWriteFence`, `fence_holds`): client enabled, policy revision unchanged, `read` active, client
neither a cloud registration nor the hosted tunnel; the grant term is removed. The plan `scope_digest` check at the
start of each submit is unchanged.

### 8.3 Audit

`client_audit` keeps recording read attempts and denials as today. Submits are still not audited there (closed event
`CHECK`, WP05 §6.2); attribution comes from the run registry and the per-generation owner record (Y2), surfaced in the
review screen.

### 8.4 Wording in other documents

- MP-7MCP-01 §1 "a credential with legacy bits and no grant is denied": for reads and curated staging by eligible local
  principals, `read` is the requirement; the sentence stands for every other write operation.
- MAIN-PLAN §1 item 5 ("issues narrow credentials" for curation) and the MP-7MCP-02 acceptance note ("until a screen
  exists, every credential issued by the current app reads nothing") need updating on owner acceptance. This PR edits
  neither.

## 9. Tests an implementation must add or change

Synthetic, gate C, in `crates/state-core/tests/` and `crates/integration-core/tests/`
(`read_grants.rs`, `cloud_tier.rs`, `curation_write.rs`, `curation_gate.rs`, `output_boundary.rs`, `mcp.rs`). Names
are suggestions.

### 9.1 Invariants that must not change

| ID | Invariant | Case | Expected |
| --- | --- | --- | --- |
| I1 | **Cloud tier stays default deny per chat** | Cloud client with no source grants: `memory_search`, `memory_fetch`, curated reads. Cloud client granted chat A: search for and fetch chat B. Same, after the vault holds hundreds of local-readable chats and a local key exists | Nothing / only A; B behaves like an unknown source. No difference with or without local read-all |
| I2 | **Hosted tunnel never gets read-all or staging** | Ephemeral hosted-tunnel credential on `Tier::Local` with no grants: search, fetch, context, curated reads, `tools/list`. With a grant for A only: search and fetch B. `curation_plan` | Reads nothing / only A; B like unknown; read catalog only; no run registered and **no new `settings` row** |
| I3 | **Concealment and denials hold** | `AllVisible` key: filter or fetch by a redacted id vs a never-existing id; search whose index still has a stale hit for a forgotten source; locked vault; revoked, disabled, rotated-out key; key whose `read` was withdrawn; a grant/revoke/disable racing a request | Redacted and unknown ids indistinguishable; stale hit dropped; every denial as today; racing change fails the whole batch closed with no disclosure |

### 9.2 New behaviour

| ID | Case | Expected |
| --- | --- | --- |
| R1 | Local `read` key with zero source grants: search, fetch, context, curated reads | Reads every non-redacted chat |
| R2 | Chat captured or imported after the key was issued | Readable immediately, no owner action |
| R3 | Local key with per-source rows for A only | Reads A and B (rows inert) |
| R4 | Plan issued under `AllVisible`, then submitted; plan whose digest kind is swapped | Accepted; swapped digest denied |
| R5 | Search over a vault larger than the 10 000 grant cap | Works without materializing a source list |
| T1 | Local `read` key, no `curate_topic` row: `tools/list`, plan, submit, `node_patch` on an existing topic | Write tools listed; run registered; records staged; nothing published |
| T2 | Hosted tunnel and cloud tier: write `tools/call`, `curation_plan` | Refused as today; no state write (with I2) |
| T3 | Key with `write`/`admin` and no `read`; disabled; revoked | Reads and stages nothing |
| T4 | Revoke / disable / withdraw `read` / rotate / lock between plan and submit and inside the writer transaction | Denied, nothing staged by the losing request, no receipt |
| T5 | Client at the open-generation cap plans a new run | Not registered; submit `413`; existing drafts untouched; publish or reject frees a slot |
| T6 | Run falls out of the 16-run registry while its generation is staged | Still counts toward the cap; still visible to the owner |
| T7 | Evidence citing a redacted source | Rejected with the generic message; existence not disclosed |
| T8 | Another client's run id; unknown run; bogus shard | Same opaque `403` as today |
| T10 | Inert `curate_topic` row present vs absent, revoked mid-run | Identical behaviour |
| T11 | Archived text instructing writes, grants, publish or promotion | No publish, grant or promotion; at most attributed staged drafts. `output_boundary.rs::archived_instructions_cannot_cause_writes_grants_or_promotions` is reworded, not deleted |
| T12 | `curation_plan` with a topic id that does not exist and no proposal | Fails as today; no run registered |
| T13 | Staged generation exposes its issuing client for the review screen | Client id and display name available; never the credential hash |

### 9.2a Draft packages (decision T) and schema v11

| ID | Case | Expected |
| --- | --- | --- |
| P1 | `topic_propose` with a new topic and chats A, B; then plan, submit, owner publish | One package; topic and memberships staged, then active after publish with `asserted_by=model`, `inferred`; records published |
| P2 | Before publish: `topic_index`, `curated_topics`, Constellation and topic-list state APIs, topic coverage, another client's `curation_plan` for that slug, a cloud-tier read | Staged topic and memberships absent everywhere; behaves like no such topic |
| P3 | Hosted tunnel and cloud tier call `topic_propose` | Refused (cloud before any authority lookup; tunnel by L4); no state write |
| P4 | `topic_propose` with an unknown id, a redacted id, more than 512 chats, a malformed slug, an inactive parent | Refused; unknown and redacted ids give the same generic message; nothing created |
| P5 | Owner removes chat B, then publishes | B not a member; every record citing B (even partly) withheld and counted; A and its records published |
| P6 | Two packages propose the same new slug; owner publishes one, then the other; slug taken by an active topic at proposal time | First publishes; second refused with nothing changed; proposal against an active slug refused at `topic_propose` |
| P7 | Client at 8 open drafts calls `topic_propose` | Refused with `413`; nothing created; reject frees a slot |
| P8 | Owner rejects a package; chat in a package forgotten before publish | Topic and memberships discarded and never visible; forgotten chat withheld at publish |
| P9 | Upgrade v9 to v11 and v10 to v11 through the consented path, with existing topics, memberships, generations and backfilled project topics; plaintext legacy path; reopen after upgrade; future-version database refused | All rows preserved and `active`; checksums recorded; backup written outside the vault; nothing lost |
| P10 | Package for an **existing** topic (including a backfilled project topic with no members) | Plan candidates = active members plus this package's staged chats; after publish the topic has those members |

### 9.3 Existing tests that change on purpose

`read_grants.rs` cases built on a **local** key reading nothing without grants (for example
`only_granted_sources_are_visible_and_denial_is_indistinguishable_from_unknown`, `request_filters_cannot_widen_the_grant`,
`revoke_applies_to_the_next_request_and_regrant_restores_it`) move to a cloud or hosted-tunnel principal, where the
behaviour is unchanged, and gain a local `AllVisible` counterpart. `curation_write.rs::write_tool_schemas_are_flat_and_listing_is_gated_on_the_curation_grant`
and `state-core/tests/curation_runs.rs::grants_are_per_topic_owner_issued_and_never_imply_read` are reworded to the new
rule. No test is deleted to make the change pass.

## 10. Effect on conformance and parity claims

- A local key's `tools/list` becomes the read catalog **plus** `topic_propose`, `curation_submit` and `node_patch`
  (`readOnlyHint:false`). `mcp::catalog()` itself stays read-only.
- Claims that become untrue for local keys on a build with this amendment: C2 "exactly the three read-only tools"
  (`PARITY-MATRIX.md`, `scripts/mcp-conformance/matrix.mjs`, `suite.mjs`, `real.mjs`), text in `LOCAL-READ-WP02.md` and
  `OWNER-TEST-CARDS.md` that only read tools exist, and any local scenario that expects "ungranted source behaves like
  unknown" for a local key (it now reads the source).
- Existing receipts stay true for the SHA they were recorded on. MP-PAR-02 regenerates the matrix and rewords C2 for
  local rows: read tools exactly as listed and read-only; write tools exactly `topic_propose`, `curation_submit` and
  `node_patch`;
  local read scope is all non-redacted chats; cloud rows keep grant-scoped reads.
- Pre-existing drift, not fixed here: the suite expects three tools while `mcp::catalog()` has eight at `12357aa` and `93b048b`.
- Cloud cells (`WP09-HOSTED-READ-PREP.md`) are unaffected.

## 11. Edits to the WP06 runbook

Made in this PR, effective once the follow-up code is on the qualified head: the "Blocked today" note says the run is
blocked until MP-R1-WP05A is on that head (including the v11 upgrade); "Before you start" asks the owner to run the
upgrade with a backup, not to pre-route chats, and to remove unused apps; the run step says the agent proposes the topic
and its chats; the review step checks the topic and the chat list, removes any wrong chat, then publishes; the evidence
block records the package (new or existing topic, chats proposed, chats removed, summaries withheld).

## 12. Follow-ups (not decided here)

- **F1** A transport tier of its own for the hosted tunnel so L1 alone is exact (`remote-gateway` lock).
- **F2** Implementation brief: [MP-R1-WP05A](../implementation-plan/2026-12-09-mp-r1-wp05a-local-curation-without-grant-brief.md).
- **F3** MAIN-PLAN §1 item 5 and the MP-7MCP-02 acceptance note, on acceptance.
- **F4** MP-PAR-02 claim C2 rewording.

## 13. Open questions for the owner

State of each question at acceptance. "Owner: oke" means the owner agreed to that question in the coordinating session
on 2026-12-10. The owner then accepted the whole text on 2026-12-10 ("Ya, terima"); Q9, Q10 and Q11 were put to the
owner explicitly in that question. "Accepted as proposed" means the answer stands as written inside the accepted text,
without the owner having been asked that question on its own.

| # | Question | Answer |
| --- | --- | --- |
| Q1 | Must the topic already exist, or may the agent create one? | **Owner: "1, oke" — the agent creates the topic and picks its chats**, both staged in the draft package (decision T, §4.1–§4.8). The earlier proposal "must exist" is withdrawn |
| Q2 | Cap on open staged drafts per client; a submit rate cap? | **Owner: oke** — at most **8** unprocessed drafts per app, `413` beyond that, never evicting. No time-based cap in R1 |
| Q3 | Exclude any existing local keys (old, test, other clients)? | **Owner: oke** — no automatic exclusion; the owner removes unused apps first |
| Q4 | Does `node_patch` follow the same rule as `curation_submit`? | **Accepted as proposed** (not asked on its own): yes |
| Q5 | May the review screen show "staged by <app name>" on each draft? | **Accepted as proposed** (not asked on its own): yes, through the UI gap protocol; required (§6) |
| Q6 | Do drafts the owner rejected free a slot? | **Accepted as proposed** (not asked on its own): yes; only staged drafts count |
| Q7 | Should the owner still be able to restrict one local app to chosen chats? | **Owner: oke** — no; revoke is the control |
| Q8 | Should other keys presented on the loopback listener be treated differently? | **Accepted as proposed** (not asked on its own): no such keys exist at `93b048b`; a future remote path reaching loopback needs its own exclusion before shipping |
| Q9 | **Accept one more one-time upgrade of the vault (schema v11, the existing upgrade screen with a backup) so that drafts can hold a new topic and its chats?** | **Owner: accepted 2026-12-10** ("Ya, terima"): yes. Without it, decision T could not be built safely (§4.7) |
| Q10 | When the owner removes a chat from a package, should every summary that used it, even partly, be left out? | **Owner: accepted 2026-12-10** ("Ya, terima"): yes (safe default; partial use cannot be trimmed automatically) |
| Q11 | If the new topic's name is already taken when the owner publishes, what happens? | **Owner: accepted 2026-12-10** ("Ya, terima"): publishing is refused with a plain message and nothing changes; the owner rejects the package and asks the agent to use the existing topic. Renaming in the review screen is a later UI decision |

## 14. Owner decision record

| Item | State |
| --- | --- |
| Decision Y (stage curated drafts without grant or toggle) | Owner decision 2026-12-09 |
| Decision Z (local clients read all chats, present and future) | Owner decision 2026-12-10, answer "Otomatis semua" |
| Decision T (agent creates the topic and picks its chats, staged in one package) | Owner decision 2026-12-10, answer "1, oke"; reverses the Q1 proposal |
| Reviewer recommendations (X; against Z) | Not chosen, by the owner, knowingly |
| Amendment to accepted MP-ADR-006 for local reads | Owner agreed 2026-12-10 ("oke") and accepted it with this text on 2026-12-10 ("Ya, terima") |
| Q2, Q3, Q7 | Owner agreed 2026-12-10 ("oke") |
| Q9 (schema v11 upgrade), Q10, Q11 | Owner accepted 2026-12-10 ("Ya, terima"), asked explicitly |
| Q4, Q5, Q6, Q8 | Accepted as proposed inside the accepted text; not asked one by one |
| This amendment text | **ACCEPTED** by the owner 2026-12-10 ("Ya, terima"), revision 3 at `7005c37`. Review: the coordinating session read the revision 3 sections and the brief at `7005c37` and found they hold; an earlier review checked revision 1 claims on `8198a85`. No separate full independent review of revision 3 is claimed |
| Implementation | NOT STARTED (brief F2) |
| WP06 `L` gate | NOT_RUN; blocked until the implementation is on the qualified head |
| MP-ADR-018 D5 and Amendment 1 (cloud read-only, grant-scoped) | Unchanged |
