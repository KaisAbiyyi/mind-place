# MP-ADR-018 Amendment 1: the cloud tier reads in three layers

**Status: ACCEPTED by the owner on 2026-12-09** (at the MP-R1-WP09 Gate L run on `61a87fe`, items A1 to A6 included; adopted by the planner, Opus 5.5, on 2026-12-07). Owner direction 2026-12-07. Work package: `MP-R1-WP09` (realign). Lock: `hosted-account`.

**Authorship and planner-class rule.** A Sonnet-class model drafted this amendment at the owner's request (commit `6bbf21f`). Under the role rule in `AGENTS.md`, a plan, ADR or DAG change from a lower tier is a draft until a planner-class model adopts it and the owner accepts it. On 2026-12-07 a planner-class model (Claude Opus 5.5) audited the draft against `MP-ADR-018`, the code on this branch and the independent review on `6bbf21f`. It **adopts** the draft with the changes listed under "Planner audit". This adoption is **not** owner acceptance. It changes no live setting, grants no account action and merges nothing. The code on this branch implements an adopted amendment that the owner has not accepted yet. It needs independent review by a session that did not write it. Gate L/O cells stay `NOT_RUN` until the owner runs them.

## Why this amendment

MP-ADR-018 D5 and MAIN-PLAN §1 (item 3) say the cloud tier reads the curated layer only. The owner found that too strict in daily use. A remote AI should also know small things (a coffee setting, a casual chat) without every such chat first being turned into curated notes. Read-only does not make raw reading safe. The risk of a read is **disclosure** (the text leaves the machine for a model provider) and **prompt injection** (raw text is untrusted), not mutation. So the answer is not "open raw". It is a scoped, masked, revocable raw read next to the curated one.

## Decision: three layers

| Layer | What the remote AI reads | Tools on the cloud tier | In `MP-R1-WP09`? |
| --- | --- | --- | --- |
| **1. Curated** (default) | Accepted notes, links and short cited quotes: "what is true now". Only `Active` nodes and links between them. | `topic_index`, `curated_topics`, `curated_node`, `curated_edges` | Yes |
| **2. Auto-recall** (planned) | Notes derived automatically, with a pointer to the source message, marked "auto, not reviewed". No manual approval for small things. | The same curated tools, once such notes exist | No (follow-up) |
| **3. Raw, owner-scoped** | The chats the owner allowed for this app: "what did I say". | `memory_search`, `memory_fetch` | Yes, per-chat grants only |

`context_build` (bulk packing) and `curation_plan` stay local-tier only. No write ever runs on the cloud tier (D5 is unchanged for writes).

## Invariants of layer 3 (enforced in code; tests named under Verification)

1. **Default deny.** A cloud client with no grant reads nothing. Every client read, local or cloud, is limited to the sources the owner granted that client (Connections > Choose chats). The grant is read again on every call and its policy revision is checked again during the call, so a grant, revoke or rotation fails the current request and every later one that is out of scope. A client that pages through a message loses the next page the moment its grant changes.
2. **An ungranted source behaves like an unknown one.** Search finds nothing in it, and a fetch of it fails the same way as a fetch of an id that does not exist (`400`). No existence signal.
3. **A redacted source is gone, even when granted.** Search finds nothing in it, even before the index is rebuilt. A direct fetch fails closed with no text. It is refused as revoked access (`403`), not as unknown (`400`). This client held the grant, so it already knew the chat existed. The shared client-read rule (MP-7MCP-02) refuses a direct reference to a granted-then-redacted source before any archive byte is read.
4. **Revoke and Lock act on the next call.** Revoking all chats leaves the client able to call, with nothing to read. Lock closes the listener and signs every app out (T11).
5. **Secret-Shield on every cloud reply, before any cut.** Every string in a cloud reply, curated or raw, passes the masking step for obvious secrets and private links. This includes Mind Place's own token shapes (`mpc_v1_`, `mpg_at_v1_`, `mpg_rt_v1_`, `mpg_ac_v1_`, `mpg_cn_v1_`). For raw reads, filtering the finished reply is not enough, because the client chooses where text is cut:
   - `memory_fetch` masks each whole message first. The byte budget and cursor then apply to the masked text, so offsets differ from the local tier and cannot be used to cut inside a secret.
   - `memory_search` builds each snippet from the **masked whole message**: about 240 bytes around the first query word found in the masked text, or from the start of the message when the query only matched inside a secret. A marker is never cut. The index's own snippet is cut and highlighted from unmasked text, so the cloud tier never sends it. If the message cannot be read back, the hit carries no snippet.

   Masking is a best-effort filter, not a guarantee (see risks). The grant is the real boundary.
6. **Cloud-only fetch bounds.** On the cloud tier `memory_fetch` refuses `granularity = "revision"` (whole-conversation reads) and any `budget.max_bytes` above **64 KiB** (`remote_read::CLOUD_MAX_FETCH_BYTES`). Both are refused with `400` before any archive byte is read. The cap is refused, not clamped, so the cursor contract (same request, same budget) stays exact. The cloud `tools/list` advertises both bounds in the schema. The local tier is unchanged (256 KiB, revision allowed).
7. **Curated first.** The cloud tool descriptions send a model to the curated tools for "what is true now", and to `memory_search` / `memory_fetch` only for details the curated notes do not hold.
8. **Untrusted-data envelope.** Raw replies carry the archived-capture origin and the MP-SEC-11 envelope, so a client can tell archived text from a memory claim and treat it as data.
9. **Writes never open on the cloud tier,** even with a curation grant. The tier, not the grant, decides.

## Planner audit (Opus 5.5, 2026-12-07)

What was checked: the draft above against `MP-ADR-018` (D1 to D5, T1 to T15), the cloud dispatch (`mcp.rs`), the shared client-read path (`clients.rs`, `lib.rs`), the fetch view (`index-core/src/fetch.rs`), the curated read model (`state-core/src/curation_coverage.rs`), Secret-Shield, and the independent review on `6bbf21f` (Neon, `CHANGES REQUESTED`).

Adopted as drafted: the three layers, default deny, ungranted = unknown, mask before cut for `memory_fetch`, the envelope, local-only `context_build` / `curation_plan`, writes closed by tier.

Changed on adoption (all implemented on this branch):

| # | Change | Why |
| --- | --- | --- |
| A1 | `memory_search` snippets are cut from the masked whole message (follow-up #0 of the draft), instead of `[snippet withheld]`. | Without a snippet a model has to fetch every hit, which sends more text, not less. A snippet cut from masked text discloses nothing a `memory_fetch` of the same granted message would not. |
| A2 | Cloud fetch bounds: no `revision` granularity, 64 KiB per call (draft follow-up #4). | Bounds the text one call can send to a provider. Combined with A1, a model rarely needs a large read. |
| A3 | Curated reads are `Active` only: `curated_node` and `curated_edges` no longer return `Superseded` nodes or links to them, matching `curated_topics` (IR finding 2). | Layer 1 is "what is true now". Past versions stay in raw (layer 3) and in local tools. |
| A4 | Secret-Shield also masks the gateway's own token shapes `mpg_(at\|rt\|ac\|cn)_v1_` (IR finding 1). | A pasted diagnostic must not leak a live gateway token. |
| A5 | Invariant 3 is new. It states the observed `403` for a granted-then-redacted fetch instead of folding it into invariant 2 (IR finding 3 asked for `400`). | This is the shared MP-7MCP-02 rule, kept on purpose. Changing it only for the cloud tier would split one authority path in two. The reviewer may ask for a follow-up if `400` is preferred. |
| A6 | A plain-words notice on the Choose chats screen for remote apps (EN + ID): allowed chats are sent to the AI provider, filtering is best-effort (draft follow-up #4). | The owner's grant is the real boundary, so the owner must see what a grant means. Recorded in `docs/ui/evidence/mp-r1-wp09/design-gap-ledger.md`. |

## Companion changes (applied after owner acceptance)

Applied on `integration/r1-curation` by the MP-R1-WP09 Gate L follow-up, after the owner accepted this amendment on 2026-12-09. Each one is a text replacement; kept here as the record of what changed.

**1. `docs/MAIN-PLAN.md` §1, items 3 and 4**

- Item 3, replace the whole item with:
  > 3. **Cloud tier reads in three layers (MP-ADR-018 Amendment 1).** Hosted clients read the curated layer first: accepted, current notes and the short quotes they cite. They may also search and read raw chats, but only the chats the owner allowed for that app, masked for obvious secrets, bounded per call and marked as untrusted archived text. Curated data may be as detailed as raw; its fidelity is set by the curation request. When a decision changed over time (A → B), the curated layer carries B and links A as superseded.
- Item 4, replace "Cloud tier (hosted clients through the remote gateway): read curated; write later." with:
  > Cloud tier (hosted clients through the remote gateway): read curated, read owner-granted raw chats (masked, bounded); write later.

**2. `docs/implementation-plan/2026-11-27-release-1-2-work-packages.md`**

- Replace the paragraph that starts "**Unchanged rule that shapes R1:**" with:
  > **Rule that shapes R1 (MP-ADR-018 Amendment 1, owner direction 2026-12-07):** the cloud tier reads in three layers. Remote Claude and Gemini read curated nodes, topics, links and their evidence excerpts first (layer 1), and may search and read the raw chats the owner allowed for that app (layer 3), masked by Secret-Shield, bounded to message or window reads of at most 64 KiB, and wrapped as untrusted archived text. Bulk packing (`context_build`) and curation plans stay on the local tier (Claude Code, Antigravity). Auto-recall (layer 2) is a later package.
- In "Not relaxed", replace "curated-only cloud tier" with "grant-scoped, masked, read-only cloud tier".
- In the `MP-R1-WP09` row, replace the scope cell's first sentence with:
  > **Remote read: Claude and Gemini.** Cloud-tier reads in two layers (MP-ADR-018 Amendment 1): curated topics, nodes, edges and evidence excerpts, plus owner-granted raw `memory_search` / `memory_fetch` with masked snippets and cloud fetch bounds; Secret-Shield masking of obvious secrets on every reply; a plain-words notice on Choose chats for remote apps;

  The rest of the cell (setup guides, qualification, Parity Matrix hosted-read cells) stays.

**3. `docs/curation/CURATED-NODE-FORMAT.md` §6, last paragraph**

- Replace "Raw archive search stays local-tier only." with:
  > Only `Active` nodes and links between them are read remotely. Hosted apps may also search and read the raw chats the owner allowed for them (MP-ADR-018 Amendment 1, layer 3); bulk packing and curation plans stay local-tier only.

## Risks that remain, and who decides

- **Disclosure of a granted chat to the model provider.** By design. The owner chooses which chats an app may read; nothing is readable before that. The Choose chats screen says so for remote apps.
- **A search hit can confirm a guess.** A client can ask whether a granted chat contains a word, including a weak password. Only granted chats answer, and prefix operators are not accepted. A masked snippet does not show the secret, but the hit itself still answers "yes".
- **Secret-Shield misses a secret** that does not look like a known shape. Granting a chat that contains secrets is the owner's call; the Choose chats notice says the filtering is best-effort.
- **Pre-truncated curated excerpts.** `curated_node` returns `evidence[*].excerpt` exactly as the curator stored it. If a curator quoted only a fragment of a secret, too short to match a Secret-Shield pattern, masking cannot recognise it. The excerpt is short and was chosen by a curator from a granted chat, but it is not re-masked against the whole message.
- **Prompt injection through raw text.** The reply is marked as untrusted archived text and the cloud tier cannot write, so an injected instruction cannot change the archive. It can still steer the model's other tools outside Mind Place; that is outside this boundary.
- **Stale facts.** Raw keeps every version of a changing fact (a coffee setting changed three times). Curated answers "what is true now". Layer 3 does not replace layer 1, and the tool descriptions send a model to curated first.
- **Search cost.** A cloud search reads and verifies each hit's revision once to cut masked snippets (at most `limit` hits, 100 maximum). This is bounded but slower than the local tier's index snippet. Not yet measured at 100K.

## Follow-ups, not part of `MP-R1-WP09`

1. **Collection label "readable by remote apps"** (for example casual chats), so the owner can allow a whole set at once. Needs a state-schema change (lock `memory-state-schema`, independent review).
2. **Time-limited grant** ("let this app search everything for one hour"), confirmed with the quick Allow / Deny notification already in WP09, bound to one request and one epoch (T13). Never for chats marked private.
3. **Layer 2, auto-recall:** background curation with a provenance guard, notes marked "auto".
4. ~~Apply the companion changes above after owner acceptance.~~ Done (MP-R1-WP09 Gate L follow-up).
5. Measure cloud `memory_search` latency with masked snippets in the 100K gate.

## Verification

Local Windows, 2026-12-07, on the head that carries this text: see the PR body for the exact commands and results. Cloud-tier tests in `crates/integration-core/tests/cloud_tier.rs`:

- catalog, refusals and tiers: `cloud_tier_lists_curated_reads_and_grant_scoped_raw_reads_even_with_a_curation_grant`, `cloud_tier_refuses_write_tools_before_any_authority_lookup_and_changes_nothing`, `cloud_tier_refuses_local_only_read_tools_before_any_authority_lookup`, `tiers_never_accept_each_others_credentials`;
- default deny, ungranted = unknown, revoke, masking, envelope: `cloud_tier_raw_reads_are_grant_scoped_masked_and_revocable`;
- mask before cut (fetch paging and masked search snippets for queries inside a secret or a private link): `cloud_tier_raw_reads_cannot_split_a_secret_past_the_mask`;
- grant revoke and rotation between pages: `cloud_tier_grant_revoke_or_rotation_mid_paging_fails_the_next_page_closed`;
- redacted granted source (vault, `--features vault-mcp`): `cloud_tier_redacted_granted_source_has_no_hits_and_fetch_fails_closed`;
- cloud fetch bounds and catalog wording: `cloud_tier_fetch_is_bounded_tighter_than_local`;
- curated layer through the envelope: `cloud_tier_reads_curated_memory_through_the_envelope_scoped_and_masked`;
- the owner's Gate L run end to end (local `topic_propose`, owner publish, masked cloud read of chat A only, revoke, lock), with the runbook chats: `crates/integration-core/tests/wp09_gate_l_rehearsal.rs`.

Unit tests: `remote_read::tests` (snippet window, marker never cut, fallback when the query hit inside a secret, fetch bounds), `secret_shield::tests::masks_vendor_tokens` (including `mpg_*_v1_`), and `state-core/tests/curated_store.rs::curated_reads_serve_only_active_nodes_and_never_leak_superseded_ones`.

`npm run build`, the 100K gate and the owner L/O gates are `NOT_RUN`.
