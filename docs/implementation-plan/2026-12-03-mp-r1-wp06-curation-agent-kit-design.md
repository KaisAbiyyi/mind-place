# MP-R1-WP06 — Design Note: Curation Agent Kit ("generate curated data untuk topik X")

Status: design note for claimed work package `MP-R1-WP06`. Not an acceptance claim. Draft PR only, base
`integration/r1-curation`; never Ready, never merged by the implementor, no 100K run.

- **Notion card:** `MP-R1-WP06 · Curation agent kit`
- **Lock:** `curation-agent-kit` · **Gate:** `C + L` (cloud part here; the real owner-topic run is the `L` gate and is `NOT_RUN`)
- **Base SHA:** `0e43bfb` (`integration/r1-curation`, after `MP-R1-WP05`); `MP-R1-WP02` is on `main` (#221) and in the base.
- **Absorbs:** `MP-CUR-04` (orchestrator skill, cheap-model workers, sampled audit, per-generation quality score).
- **Out of scope:** any server, gate or schema change (`SCHEMA_VERSION` stays `10`); hosted/remote write (`MP-R2-WP01`); any UI.

## 1. The problem the kit has to solve

The WP04 gate accepts a record only when every evidence ref carries the exact Unicode **character span** inside the
cited message and the **SHA-256** of that span (`sha256:<hex>`), plus a byte-identical `quote` in the `exact`
profile. A language model cannot compute a SHA-256 and miscounts character offsets, so prompts alone would produce
records the gate rejects. Workers must also derive the same `key` for the same thing so parallel shards converge.

**Decision:** everything that must be exact is done by a small deterministic helper, `scripts/curation-kit.mjs`;
models only read and judge. The helper is a loopback MCP client: it reads the bearer key from the environment
variable named by `--token-env` (default `MIND_PLACE_MCP_TOKEN`, the same as WP02), talks only to `127.0.0.1`, never
prints or logs the key, and uses only existing MCP tools (`curation_plan`, `topic_index`, `memory_fetch`,
`curation_submit`, `node_patch`). Mind Place stays the only authority: every check of WP04/WP05 still runs on the server.

## 2. Roles

| Role | Claude Code | Antigravity | Does |
| --- | --- | --- | --- |
| Orchestrator | Opus/Sonnet session with the `mind-place-curate` skill | Gemini Neon session with the same skill | plans, starts workers, reconciles, audits a sample, scores, reports |
| Worker | `mind-place-curation-worker` subagent, `model: haiku` | Flash-class worker agent with `WORKER.md` | reads one shard, drafts records, submits that shard |
| Helper | `node <kit> …` | same | plan → assignments, shard reading, quote → span/hash, key derivation, local validation, submit, sampling, score |

## 3. Helper commands (`scripts/curation-kit.mjs`)

| Command | MCP calls | Output (stdout) |
| --- | --- | --- |
| `plan --topic T [--profile P] [--source S…] [--include-covered] [--max-shards N]` | `curation_plan`, `topic_index` | run summary, one **assignment** JSON line per shard and one for `reconcile`, compact existing-node index |
| `read` (assignment on stdin) | `memory_fetch` (revision, cursor from `start_msg`) | the shard's messages as `[src#n msg i role]` blocks inside an *untrusted archive data* banner |
| `submit [--model M] [--dry-run]` (`{assignment, records}` on stdin) | `memory_fetch`, `curation_submit` | per-shard summary: submitted/accepted/rejected (reason + record index), conflicts, merges, generation id, a deterministic audit sample |
| `refresh --topic T --key K` | `topic_index`, `curation_plan` (node's sources, covered included) | node card (key, rev, kind, title) and its assignments |
| `score` (summaries + verdicts on stdin) | none | per-generation quality report and recommendation |
| `kit render|check|install` | none | renders the client files from one source / checks drift / installs into a project |

Draft records from a worker are CNF v1 objects without `key` (optional), `span` and `sha`: evidence is
`{src, msg, quote}`. The helper:

1. derives `key = <topic_slug>/<kind>/<slugify(title)>` (lower-case ASCII, `[a-z0-9-]{1,64}`, deterministic), unless the
   draft names an existing key from the index (patch / refresh);
2. resolves each quote inside the cited message: exact match first, then a whitespace-tolerant match mapped back to
   the original characters; ambiguous or missing quotes are rejected locally with a reason the worker can fix;
3. refuses evidence outside the assignment window before calling the server;
4. sets `span`, `sha = sha256(span text)`, keeps `quote` only in `exact` (the gate requires it there) and drops it
   elsewhere (cheaper; the hash still binds the span);
5. validates shape against the CNF limits (closed kinds/relations, title 120 chars, summary 400, body only in
   `detailed`, 16 refs, 8 KiB per line) and submits in batches of at most 200.

Local validation is a convenience, never a gate: the server re-checks everything.

## 4. Run flow ("generate curated data untuk topik X")

1. **Plan.** `plan --topic X`. Zero shards → report "nothing new to curate" (use `--include-covered` to redo).
2. **Work.** One worker per assignment, in parallel (at most 8 at a time). Each worker: `read` → draft records →
   `submit` → fix rejected drafts once → return the summary line only.
3. **Reconcile.** The orchestrator looks at keys from all summaries plus the existing index, and submits merges
   (`upsert` onto one key with aliases) and cross-shard `link`s to the `reconcile` assignment.
4. **Close.** There is no server-side close in WP05 (`final=true` from the CNF draft was not built); the run is
   closed by convention: the orchestrator stops submitting. Re-planning the same scope after the owner publishes or
   rejects the generation starts a new epoch (WP05).
5. **Audit.** Each `submit` summary carries a deterministic sample of its accepted records (seeded by run id, shard,
   key: SHA-256 order; `ceil(sqrt(n))`, at most 3 per shard, at most 24 per run). The orchestrator re-reads each cited
   message and gives one verdict per record: `supported`, `partial`, `unsupported`, `wrong_kind`.
6. **Score.** `score` combines the summaries and verdicts (below) and the orchestrator reports to the owner: the
   generation id, counts, score and recommendation, and that publishing happens in Mind Place (owner-only).

## 5. Per-generation quality score (deterministic)

Inputs per generation: submitted records `S`, accepted `A`, local+server rejections `R` by reason, conflicts `C`,
duplicates `D` (see below), merges `M`, shards planned `P` and shards with a submit `W`, audit verdicts.

- gate pass rate `g = A / (S − D)` · shard completion `w = W / P` · conflict rate `c = C / max(S − D, 1)`
- audit support `a = (supported + 0.5·partial) / audited`; `a = 0` when nothing was audited but `A > 0`
- **score = round(100 · (0.45·a + 0.30·g + 0.15·w + 0.10·(1 − c)))**
- **recommendation:** `do_not_publish` if any `unsupported` verdict or `a < 0.6` or `A = 0`; else `review_closely` if
  `score < 80` or any `wrong_kind` or `w < 1`; else `ready_for_owner_review`. The owner still publishes; the score is
  advice, never authority (the record `confidence` is ignored for the same reason).

A rejected draft lowers `g` but does not by itself change the recommendation: it never reached the generation.

**Duplicates.** Two shards that find the same thing derive the same key. WP05 stages the first; the second `upsert`
(declared `base_rev 0`) meets the staged overlay node at rev 1 and comes back as a pending conflict
`stale_base_revision`. The helper reports these as `duplicates` (first shard's node kept), not as conflicts, and the
score leaves them out of `g` and `c`. Their extra evidence is not appended: a `patch` would attach that evidence to a
new revision only, which misstates provenance. A server-side evidence merge for same-run upserts is a follow-up.

The score is printed in the run report. Storing it beside the staged generation (so the WP07 review screen can show
it) needs a store field and is a follow-up, not done here.

## 6. Node refresh (one node)

"refresh node K" → `refresh --topic T --key K` reads the node's `rev` and `source_ids` from `topic_index` and plans
those sources with `include_covered` (one shard for a normal node). One worker reads it and emits either a `patch`
(`base_rev` = current rev; only changed fields plus evidence) or a `supersede` when the decision changed. A stale
`base_rev` comes back as a pending conflict, never an overwrite. The Constellation "refresh" button stays hidden
(WP07 owner decision): Mind Place cannot start a local agent, and a "copy this prompt" action would be new UI that
needs the gap protocol.

## 7. Client files (one source, two clients)

`scripts/lib/curation-kit/kit-files.mjs` renders, and `kit render` writes reference copies under
`docs/curation/agent-kit/` (checked for drift by `verify:repo`):

- Claude Code: `.claude/skills/mind-place-curate/SKILL.md`, `.claude/agents/mind-place-curation-worker.md`
  (`model: haiku`, tool `Bash` only: no MCP tool, the helper does the talking).
- Antigravity: `.agents/skills/mind-place-curate/SKILL.md`, `.agents/skills/mind-place-curate/WORKER.md`.

`kit install <client> --dir <project>` writes them with the absolute helper path; it never overwrites, never writes a
key, and adds no permission rule (the client asks before each helper command; `submit` is a write and the owner
approves it). Everything a model reads from the archive is marked untrusted data (MP-SEC-11): the prompts say so and
the helper wraps `read` output in a banner.

## 8. Verification

- `test/curation-kit.test.mjs` (Node, CI): span/hash resolution (exact, whitespace-tolerant, astral characters,
  ambiguous, missing, outside window), key derivation, draft validation, assignment building, `read` banner, submit
  batching and receipt mapping, audit sampling determinism, score and recommendation, key never printed, non-loopback
  URL refused, rendered client files match the committed copies, and a full **synthetic dry run** of plan → read →
  submit → reconcile → score against an in-process fake MCP endpoint.
- `crates/integration-core/tests/curation_kit_dry_run.rs` (Rust, CI): the same synthetic topic fixture
  (`test/fixtures/curation-kit/`) through the **real** `mcp::dispatch` and WP04 gate: plan (expected shards), the
  helper's golden CNF lines (produced and pinned by the Node test) all accepted, reconcile link, owner publish,
  `topic_index` shows the nodes, refresh `node_patch` accepted at `base_rev 1` and rejected as conflict when stale.
- Real owner-topic run (`L`): runbook `docs/qualification/curation/WP06-REAL-RUN.md`, **NOT_RUN**. It is also blocked
  on the owner grant surface: WP05 left curation grants API-only (`BLOCKED-DESIGN`, no UI), so the owner cannot grant
  `curate_topic` to Claude Code or Antigravity from the app yet.

## 9. Known limits

1. No server-side run close; "close" is a convention (see §4).
2. Quality score is reported, not stored with the generation (needs a store field; follow-up).
3. Antigravity sub-agent mechanics (how a Neon session starts Flash workers) are not verifiable in CI; the skill falls
   back to processing assignments one by one in the same session. Confirm in the `L` gate.
4. The tolerant quote match only absorbs whitespace runs and typographic quotes/dashes (folded one to one); a
   paraphrased quote is rejected (by design).
5. Same-run duplicate upserts keep the first shard's node and drop the second shard's evidence (see §5); follow-up
   needs a server change (evidence merge for same-run upserts, or multi-shard submit).
