# MP-ADR-018 Amendment 1: the cloud tier reads in three layers

**Status: PROPOSED (owner direction, 2026-12-07; not yet adopted).** Work package: `MP-R1-WP09` (realign). Lock: `hosted-account`.

**Authorship and planner-class rule.** This amendment was drafted by a Sonnet-class model at the owner's request. Under the work-package plan's role rule, a plan, ADR or DAG change from a lower tier is a **draft until a planner-class model (Opus-class or higher) adopts it** and the owner accepts it. It changes no live setting, grants no account action and merges nothing. The code that follows it (in the `MP-R1-WP09` Draft PR) is an implementation of a proposal, not of an accepted rule, and needs independent review by a session that did not write it.

## Why this amendment

MP-ADR-018 D5 and MAIN-PLAN §1.3 say the cloud tier reads the curated layer only. The owner found that too strict in daily use: a remote AI should also know small things (a coffee setting, a casual chat) without every such chat first being turned into curated notes. Read-only does not make raw reading safe, because the risk of a read is **disclosure** (the text leaves the machine for a model provider) and **prompt injection** (raw text is untrusted), not mutation. So the answer is not "open raw", it is a scoped, masked, revocable raw read next to the curated one.

## Decision: three layers

| Layer | What the remote AI reads | Tools on the cloud tier | In `MP-R1-WP09`? |
| --- | --- | --- | --- |
| **1. Curated** (default) | Accepted notes, links and short cited quotes: "what is true now". | `topic_index`, `curated_topics`, `curated_node`, `curated_edges` | Yes |
| **2. Auto-recall** (planned) | Notes derived automatically, with a pointer to the source message, marked "auto, not reviewed". No manual approval for small things. | The same curated tools, once such notes exist | No (follow-up) |
| **3. Raw, owner-scoped** | The chats the owner allowed for this app: "what did I say". | `memory_search`, `memory_fetch` | Yes, per-chat grants only |

Stays local-tier only: `context_build` (bulk packing) and `curation_plan`. Never on the cloud tier: any write (D5 is unchanged for writes).

## Invariants of layer 3 (enforced in code; test coverage noted under Verification)

1. **Default deny.** A cloud client with no grant reads nothing. Every client read, local or cloud, is limited to the sources the owner granted that client (Connections > Choose chats). The grant is re-read live on every call, and its policy revision is re-checked, so a grant, revoke or rotation during a request fails the request.
2. **An ungranted source behaves like an unknown one.** Search finds nothing in it, and a fetch of it fails the same way as a fetch of an id that does not exist. No existence signal.
3. **Revoke and Lock act on the next call.** Revoking all chats leaves the client able to call, with nothing to read. Lock closes the listener and signs every app out (T11).
4. **Secret-Shield on every cloud reply, before any slicing.** Every string in a cloud reply, curated or raw, passes the masking step for obvious secrets and private links. For raw reads, filtering the finished reply is not enough, because the client chooses where text is cut:
   - `memory_fetch` masks each whole message first; the byte budget and cursor then apply to the masked text, so offsets differ from the local tier and cannot be used to cut inside a secret;
   - `memory_search` returns **no snippet** on the cloud tier (a snippet is cut and highlighted from unmasked index text). Hits still identify the message, which is read with `memory_fetch`.

   Masking is a best-effort filter, not a guarantee (see risks); the grant is the real boundary.
5. **Untrusted-data envelope.** Raw replies carry the archived-capture origin and the MP-SEC-11 envelope, so a client can tell archived text from a memory claim and treat it as data.
6. **Privacy fence and redaction.** The existing disclosure fence and redaction checks apply unchanged; a forgotten or redacted source is never returned.
7. **Writes never open on the cloud tier,** even with a curation grant. The tier, not the grant, decides.

## What this changes in the text

- `MP-ADR-018` D5: the sentence "the cloud tier reads the curated layer only" is replaced by this three-layer rule (done in this PR, marked PROPOSED).
- `docs/security/mp-7mcp-01-write-authority-contract.md`: the "Consequence for reads" paragraph no longer removes `memory_search` / `memory_fetch` from cloud clients (done in this PR).
- **Not in this branch, to be amended by the planner-class adopter:** MAIN-PLAN §1.3, the "Unchanged rule that shapes R1" paragraph and the `MP-R1-WP09` row of `docs/implementation-plan/2026-11-27-release-1-2-work-packages.md`, and the last paragraph of §6 in `docs/curation/CURATED-NODE-FORMAT.md` ("Raw archive search stays local-tier only"). These files live on `main` / the sync branch, not here.

## Risks that remain, and who decides

- **Disclosure of a granted chat to the model provider.** By design. The owner chooses which chats an app may read; nothing is readable before that.
- **A search hit can confirm a guess.** A client can ask whether a granted chat contains a word, including a weak password. Only granted chats answer, and prefix operators are not accepted.
- **Secret-Shield misses a secret** that does not look like a known shape. Granting a chat that contains secrets is the owner's call; the Choose chats screen should say so in plain words (follow-up copy, EN and ID).
- **Prompt injection through raw text.** The reply is marked as untrusted archived text and the cloud tier cannot write, so an injected instruction cannot change the archive. It can still steer the model's other tools outside Mind Place; that is outside this boundary.
- **Stale facts.** Raw keeps every version of a changing fact (a coffee setting changed three times). Curated answers "what is true now". Layer 3 does not replace layer 1; the tool descriptions should send a model to curated first for current facts.
- **Large reads.** `memory_fetch` is bounded by the request budget and the 512 KiB response cap, but there is no cloud-specific tighter cap yet (follow-up).

## Follow-ups, not part of `MP-R1-WP09`

0. **Masked snippets for remote search,** cut from the masked whole message, so a model does not have to fetch each hit.

1. **Collection label "readable by remote apps"** (for example casual chats), so the owner can allow a whole set at once. Needs a state-schema change (lock `memory-state-schema`, independent review).
2. **Time-limited grant** ("let this app search everything for one hour"), confirmed with the quick Allow / Deny notification already in WP09, bound to one request and one epoch (T13). Never for chats marked private.
3. **Layer 2, auto-recall:** background curation with a provenance guard, notes marked "auto".
4. **Cloud-specific fetch bounds** (a smaller byte cap, no whole-revision fetch) and a plain-words warning on the Choose chats screen.
5. Amend MAIN-PLAN §1.3 and the work-package plan, as listed above.

## Verification at the time of writing

Local Windows. PASS: `cargo test -p mind-place-integration` (default features and `vault-mcp`), `cargo test -p mind-place-index`, `cargo fmt --all -- --check`, `verify:repo`, typecheck, `test:web`.

Cloud-tier tests cover the catalog, default deny, ungranted sources, revoke, masking (including `cloud_tier_raw_reads_cannot_split_a_secret_past_the_mask`, which failed before invariant 4 was fixed), the envelope origin and write refusal. The mid-request policy re-check and the redaction fence rely on the shared client-read path and have **no new cloud-tier test**. `build`, the 100K gate and the owner L gate are `NOT_RUN`.
