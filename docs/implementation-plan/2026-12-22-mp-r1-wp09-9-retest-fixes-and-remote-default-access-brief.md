# MP-R1-WP09.7.1 and MP-R1-WP09.9 — Implementation brief: retest fixes, and web apps read every chat by default

Status: **Unit 1 is integrated** (PR #302, merge `f7a3e51a4d82564d2249f68ce4fcfff17f6c8cc3`, 2026-12-24, after the owner's retest of Gemini scrolling and spacing passed). **Unit 2 is PLANNED.** Q1 is decided and the owner accepted Amendment 2 on 2026-12-22. `MP-R1-WP09.8` unit 1 is integrated (PR #303, merge `29c64c86`), so Unit 2 can start from that commit.
Written by a planner-class model (Claude Opus 5.6), 2026-12-22, against `787015972036a67b37f6f02ed35a48ad622ffb33` (PR #299).

## Owner retest of MP-R1-WP09.7, 2026-12-22

| # | Test | Result |
| --- | --- | --- |
| 1 | Long chat stays complete after automatic saving | PASS |
| 2 | ChatGPT formatting | PASS; spacing between blocks needs a small fix (Part B) |
| 3 | Scroll to the first message | ChatGPT PASS, Claude PASS, **Gemini FAIL**: long loading, no scrolling (Part A) |
| 4 | Info panel closes on an outside click | PASS |
| 5 | Constellation and Memory | NOT_RUN in this retest. The owner skipped it because it worked in the previous run |

The owner also reported that curated notes cannot be read by Claude or Gemini on the web until the chats behind them are allowed one by one, and decided that every chat is allowed by default (unit 2).

## Units

| Unit | Task ID | Contents | Base | Locks | Independent review |
| --- | --- | --- | --- | --- | --- |
| 1 | `MP-R1-WP09.7.1` | Parts A and B | Stacked on the PR #299 head | extension capture, `ui-archive` | Required by this plan |
| 2 | `MP-R1-WP09.9` | Part C | `integration/r1-curation` after `MP-R1-WP09.8` unit 1 (both change the remote gateway) | `remote-gateway` | **Required** |

Both are Draft PRs, never marked Ready, and never dispatch the 100K. The implementor never merges or reviews its own PR. Unit 1 finishes the WP09 stack: after the owner's Gemini retest, #283, #295 to #299 and unit 1 are merged in order. Both units must be integrated before `MP-R1-WP10` freezes the candidate.

---

## Unit 1 — `MP-R1-WP09.7.1`

### Part A — Gemini manual scrolling hangs

**What is proven.** In `extension/providers/gemini.mjs`, `settle()` waits while `historyLoading()` is true or while the page keeps changing. The only limit is the whole job (3 minutes). It runs before the first upward step. In a simulated page with one loading mark that never goes away, the scroll position went `1000, 1000` and the job used its whole time budget. Without the mark it went `1000, 820, … 0` and finished. `settleAtTop()` has the same unlimited wait on `historyLoading()`.

**What is not proven.** Which element on the real Gemini page causes it. That page was not inspected. Two other causes in the same code would look alike and are fixed together:

- the page text or height keeps changing, so the quiet time never completes;
- `resolveScroller()` accepts any `infinite-scroller` with a height, even one that cannot scroll, while another element does the scrolling.

**Change**

1. **A limit per step.** `settle()` ends after a fixed time even if a loading mark is visible or the page keeps changing. Proposed: 3 s for a step away from the top.
2. **A limit at the top.** `settleAtTop()` waits at most the existing 20 s (`topPatienceMs * 10`) whatever the reason, including `historyLoading()`. Any `settle()` it calls is bounded by rule 1.
3. **Ignore marks that were there from the start.** Elements that match the loading selector when the job starts, and are still the same element, do not count as loading. A mark with no rendered size or with opacity 0 does not count.
4. **Pick the element that scrolls.** Prefer the nearest ancestor whose `scrollHeight` is larger than its `clientHeight`. Fall back to today's order when none qualifies (a short chat).
5. **Say so when a limit was hit.** Add a warning that some older messages may be missing. Never report the history as complete.
6. Apply rules 1 to 3 to the ChatGPT and Claude adapters too: they contain the same unlimited wait. Each adapter function is serialized into the page, so each keeps its own copy.

Keep: Stop & save, Cancel, the identity and private-chat checks, the 3-minute limit, restoring the scroll position, and no scrolling outside a manual save. Automatic saving is not touched.

**Tests** (`test/extension-scroll.test.mjs`)

- Gemini, Claude and ChatGPT each: a loading mark that never goes away, one in `main` and one inside the scroll area. The job reaches the first message well before its time limit.
- Text that changes on every read: the job still reaches the first message.
- An `infinite-scroller` that cannot scroll inside a parent that can: the parent is scrolled.
- A loading mark that appears at the top and disappears when older messages arrive: they are still collected (existing test stays green).
- Each new test must fail on the current code. Record that in the PR.

Raise the extension version to **1.4.2**, so the owner can see that the new version is loaded.

### Part B — Spacing between paragraphs, lists and code

**Cause.** In `src/ui2/chats/chats.css`, `.ui2-chats-content > * + *` sets the space between blocks, but `.ui2-chats-content p`, `ul`, `ol` and `pre` set `margin: 0` with a stronger selector. The space becomes 0, so blocks stick together.

**Change.** Fix the cascade so the block spacing applies, using only existing tokens:

- `--s3` between ordinary blocks;
- more space above a heading than below it;
- `--s1` between list items, and between an item and its nested list;
- no extra space above the first block or below the last one, including in the user's bubble;
- the user's own line breaks stay as they are.

Do not change font sizes, colours or the renderer. Show the same sample chat before and after, in light and dark, at wide and narrow width, in the PR. Add a check that computes the spacing between two paragraphs in a real browser; reading the CSS text is not enough.

### Unit 1 verification

`npm run verify:repo`, `npm run typecheck`, `npm test`, `npm run build`. Then the owner, on the new build: one long Gemini chat reaches its first message, and one chat reads well. Everything else in the retest stands.

---

## Unit 2 — `MP-R1-WP09.9`: web apps read every chat by default

### Decision by the owner, 2026-12-22

Mind Place is meant to replace the built-in memory of Gemini, Claude and ChatGPT on the web. So every chat is allowed by default. The owner is told clearly, and during setup picks the chats that must **not** be shared.

This reverses the "default deny" rule of MP-ADR-018 Amendment 1. The contract is written in [Amendment 2](../security/mp-adr-018-amendment-2-remote-default-access.md). The owner accepted it on 2026-12-22. The first commit of this unit adds that file to the repository.

### Why curated notes were invisible

`inspect_topic_coverage` (`crates/state-core/src/curation_coverage.rs:671`) hides a note unless **every** chat it cites is allowed for that app. A web app starts with none allowed, so it sees no notes at all, and nothing in the app says why.

### Q1 — decided by the owner, 2026-12-22: one private list for all web apps

With one list per app, a chat hidden from Claude would be readable by Gemini as soon as Gemini is added.

### Part C — Work

1. **Scope type.** Add a third `ReadScope` for a web app: every visible chat except the private ones. Replace `allow_list() -> Option<&[String]>`, where `None` means "everything", with a method that answers for one chat (`permits(source)`). A new scope must not be able to fall through to "everything" by accident. The new scope is never an eligible local principal and never opens staging or writing.
2. **Every read path.** Search, fetch, the four curated reads, the final check on results and the redaction pre-check all use the new method. Private chats are left out **before** ranking, counts and paging.
3. **Storage without a schema change.** One row per private chat in `settings`, under its own key prefix, and one capability row per web app that records that the owner finished the sharing step. Changing either raises the policy revision of every web app in the same transaction, so a read in progress fails closed. Malformed rows or too many rows mean no access, never full access.
4. **Setup step.** After "Buat akses masuk" and before the app can read anything, show one screen: what will be shared, with whom, and the chat list with everything on. The owner switches off what must stay private. Access starts only when the owner confirms. Reuse the existing Choose chats dialog and its review step.
5. **Afterwards.**
   - Connections shows a standing line per web app: it can read every chat except N private ones, with a button to change that.
   - The Info panel of a chat in Archive gets one switch for private.
   - A newly saved chat is readable by default. The setup screen says so.
6. **Existing web apps** keep their current list until the owner confirms the new step. Nothing opens silently after an update.
7. **ChatGPT.** The current ChatGPT tunnel stays on per-chat permission. It enters through the local listener, and its replies do **not** pass Secret-Shield (`mcp.rs` masks only the cloud caller). It gets the same default when it moves to the gateway. No product-name check is added: the listener decides, as today.
8. **Docs.** Update MAIN-PLAN §1 item 3, the "Cloud tier" line in `AGENTS.md`, the tool descriptions that say "the owner allowed this app to read", and the remote setup guides (EN and ID).

### Copy (both languages through i18n; final wording may be polished)

| Place | Indonesian | English |
| --- | --- | --- |
| Setup title | Pilih obrolan yang tetap privat | Choose chats to keep private |
| Setup body | {app} bisa membaca semua obrolanmu, termasuk yang kamu simpan nanti. Matikan obrolan yang tidak ingin kamu bagikan. | {app} can read all your chats, including ones you save later. Turn off any chat you don't want to share. |
| Notice | Saat {app} membaca obrolan, teksnya dikirim ke penyedianya. Mind Place menyembunyikan kata sandi dan kunci yang dikenalinya, tetapi tidak bisa menangkap semuanya. | When {app} reads a chat, its text is sent to the company behind it. Mind Place hides passwords and keys it recognizes, but it can't catch everything. |
| Confirm | Izinkan dan lanjutkan | Allow and continue |
| Connections line | Bisa membaca semua obrolan, kecuali {n} yang privat | Can read all chats except {n} private ones |
| Archive, Info | Jangan bagikan ke aplikasi AI di web | Don't share with AI apps on the web |
| Archive, Info hint | Aplikasi AI di komputer ini tetap bisa membacanya. Catatan yang mengutip obrolan ini juga disembunyikan dari aplikasi web. | AI apps on this computer can still read it. Notes that quote this chat are also hidden from web apps. |

The UI follows the gap protocol: ledger entry, catalog patterns only, screenshots in EN and ID, light and dark.

### Tests

- A new web app before confirmation reads nothing. After it, it reads chats and curated notes with no per-chat step.
- A private chat: no search hit, no change in counts or paging, and a fetch fails exactly like an unknown id.
- A note or link that cites one private chat and one shared chat stays hidden.
- Marking a chat private between two pages of a read fails the next page.
- A chat saved after confirmation is readable. A second web app never sees a chat that was already private.
- Forgotten chats stay unreadable. Lock and revoke still act on the next call.
- Broken or oversized private rows close access.
- The hosted tunnel client, given the same rows, still reads only its granted chats.
- The new scope is refused by every write and staging path.
- Search time with 0, 100 and 5,000 private chats, recorded in the PR.

### Unit 2 owner check

1. Add Claude or Gemini on the web. Finish the new screen with one chat switched off.
2. Ask it about a curated topic: it answers without any further step.
3. Ask it about the private chat: it finds nothing.
4. Save a new chat, then ask about it: it finds it.

## Order

1. Unit 1, then the owner's Gemini retest.
2. Merge the WP09 stack. On 2026-12-22 the owner allowed merging #283, #295 to #299 and the unit 1 PR into `integration/r1-curation` with the two known CodeQL Rust alerts still red (`weak-sensitive-data-hashing`, `clients.rs` and `oauth/mod.rs`, judged false positives), after the Gemini retest passes. Any other alert stops the merge. `MP-R1-WP09.8` Part A must make the check green before `MP-R1-WP10`.
3. `MP-R1-WP09.8` unit 1.
4. Unit 2 of this brief and `MP-SEC-13`. **Changed 2026-12-24:** at the owner's request they are implemented side by side, both from `29c64c86304cca472ca6581e4db7eb51ca48eac9`. Their locks differ (`remote-gateway`, `crypto-migration`); the shared files are `src-tauri/src/main.rs`, the EN/ID catalogs and `SECURITY.md`. They are still merged one after the other: the second one takes in the first, and its new head is tested and reviewed again.
5. `MP-R1-WP10`.
