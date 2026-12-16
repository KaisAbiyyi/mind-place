# MP-R1-WP09.6 — Implementation brief: live capture DOM fixes, extension & Archive UI2 polish, chronological sorting, and script-free MCP curation

Status: **brief ready for claim (owner-requested 2026-12-16 after `MP-R1-WP09.5` Gate L live findings).**
Written by a planner-class model (Antigravity · Gemini 4 Neon), 2026-12-16.

**Why this work package exists (direct evidence from owner Gate L on 2026-12-16, Brave on Windows x64, `8c11ca3` + `fad0293`).**
Owner live testing of `MP-R1-WP09.5` confirmed Gemini auto-save, Gemini manual save, per-provider toggles, and Lock fail-closed, but exposed six real product/UX blockers that must be resolved before Release 1 (`MP-R1-WP10`):

1. **Claude live capture completely fails** (both manual and auto-save) on current Dec 2026 `claude.ai` DOM (`"The conversation scroll area is still loading; nothing was saved"`).
2. **Gemini images are dropped & hidden labels leak:** real images inside Gemini assistant replies were not captured/rendered (`decorative()` rejects `<img>` inside clickable `<button>` lightboxes; `querySelector('.markdown')` misses sibling image blocks); Angular `.cdk-visually-hidden` (`"You said "` / `"Gemini said"`) leaked into captured text; title kept `- Google Gemini` suffix.
3. **Lock error leaks raw OS error:** when Mind Place is locked, `capture-host` surfaces `"Archive storage error: The system cannot find the file specified. (os error 2)"` instead of a plain human message.
4. **Extension popup UI is outdated:** raw HTML checkboxes/fieldset/blue button and popup scrollbar do not match Mind Place UI2 (`docs/ui/UI-PRINCIPLES.md`).
5. **Archive UX & sorting gaps:** no Reload button and no live auto-refresh when a browser capture commits; sorting falls back to `captured_at`, pushing newly loaded older Gemini chats to the top; Archive reader header, partial banner, avatar spacing, and attachment presentation need UI2 polish.
6. **Curation UX must be script-free and agent-native:** the owner does not want to run `node scripts/curation-kit.mjs ...`; the owner wants to open `agy` CLI (Antigravity) or `claude` CLI (Claude Code) from **any directory** and ask naturally (*"kurasi chat gw tentang topik X"*), with the agent calling Mind Place's local MCP tools directly via an installed skill.

---

## Card

| Field | Value |
| --- | --- |
| **Task ID** | `MP-R1-WP09.6` |
| **Base branch** | `integration/r1-curation` (after `MP-R1-WP09.5` PR #296 and `MP-R1-WP09` PR #283 are integrated — or stacked cleanly on `8c11ca3` + `fad0293` if started before integration). Open **Draft** PR(s) into `integration/r1-curation`; **never mark Ready and never dispatch 100K** (`2026-11-27-release-1-2-work-packages.md` §7). Implementor never merges. |
| **Resource locks** | `capture-claude`, `capture-gemini`, `extension-ui`, `ui-archive`, `mcp-write-local`, `curation-agent-kit` |
| **Gates** | **C** (JS + Rust + UI2 visual/i18n + vault tests), **IR** (mandatory independent read-only Sonnet-class review — touches `mcp-write-local` / `curation_gate.rs` and `extension/`), **L** (owner from-scratch real-data Gate L re-run), **O** (owner acceptance). |
| **Prerequisites** | `MP-R1-WP09.5` (PR #296, IR PASS on `8c11ca3`; `MP-ADR-019` ACCEPTED 2026-12-16) and `MP-R1-WP09` (PR #283, `fad0293`). |
| **Unblocks** | `MP-R1-WP09.5` Gate L close-out, `MP-R1-WP09` Gate L close-out, and `MP-R1-WP10` (Release 1 candidate). |
| **Out of scope** | Calling provider web APIs; downloading remote media over the network during capture (unless explicitly amended by a future ADR — see Open Decision Q1 below); changing the 7 top-level destinations in `UI-PRINCIPLES.md`; adding model execution or orchestration inside Mind Place desktop. |

---

## Execution Slices (5 Bounded Parts)

Implementors may land `MP-R1-WP09.6` as **one stacked Draft PR** (one clean commit per part) or **2–5 sequential Draft PRs** into `integration/r1-curation`. Keep every slice passing cheap checks.

### Part A — Live DOM Recovery for Claude & Gemini (`extension/providers/{claude,gemini}.mjs`, `extension/auto-observer-{claude,gemini}.js`)

1. **Claude live DOM recovery (`claude.mjs` + `auto-observer-claude.js`):**
   - **Root cause verified in Gate L (2026-12-16):** on current `claude.ai` pages, `messageCandidates()` returned 0 turns (`[data-testid="assistant-message"]` / `<main>` drifted), causing `resolveScroller()` to time out after 5 s with the misleading message `"The conversation scroll area is still loading; nothing was saved"` and preventing `auto-observer-claude.js` from ever firing.
   - **Action:**
     - Before locking selectors, capture a sanitized, text-free DOM structure dump from a live `claude.ai` conversation (tag names, `data-testid`, `role`, `class`, scroll-container hierarchy only — **zero conversation text**; ask the owner to paste the 1-snippet structure output if the implementor cannot inspect live DOM).
     - Update `selector` and `surface` in **both** `extension/providers/claude.mjs` and `extension/auto-observer-claude.js` so they match current `claude.ai` user and assistant turns (preserving backward compatibility with existing synthetic test fixtures AND supporting current Claude response containers such as `.font-claude-response`, `.font-claude-message`, `[data-is-streaming]`, etc., while excluding sidebars, composers, thinking/reasoning blocks, and `[data-mind-place-capture]`).
     - Improve `resolveScroller()` and failure diagnostics: if `messageCandidates()` finds 0 turns after the ready wait, fail with `"No recognizable Claude messages were found in this page (Claude page structure may have changed)."` instead of blaming the scroll area.
     - Add synthetic regression tests in `test/claude-adapter.test.mjs` and `test/capture-parity-adapters.test.mjs` covering the current `claude.ai` DOM shape.

2. **Gemini images, multi-block responses, visually-hidden labels, and title (`gemini.mjs` + `auto-observer-gemini.js`):**
   - **Fix 1 — Stop dropping clickable images:** In `gemini.mjs` (and `claude.mjs`), `decorative(img)` currently checks `image.closest('button,...,[role="button"]')`, which **drops every real conversation image wrapped in a clickable lightbox button**!
     - Change `decorative(img)` to check ONLY genuine UI chrome: `aria-hidden="true"`, `role="presentation"`, `width/height <= 24` (or rendered icon size ≤ 24px when available), or inside `header,nav,aside,[data-testid*="action" i],[data-test-id*="action" i],.action-button,.feedback-buttons,.mat-icon-button` — **never** blanket-reject any `button` or `[role="button"]` containing a large content image!
   - **Fix 2 — Capture ALL authored blocks inside `model-response` / `user-query`:**
     - Today `gemini.mjs:424-426` calls `element.querySelector('[data-test-id="response-text"],.markdown,...')` — **`querySelector` returns only the FIRST `.markdown` block** and skips sibling image/media cards (`single-image`, `generated-image`, `response-element`, `figure`, `figcaption`, grounded web image cards) and subsequent markdown segments!
     - Traverse the full visible authored container inside `user-query` / `model-response` (excluding action toolbars, copy/share/feedback controls, thinking/reasoning blocks `.thoughts`/`.model-thoughts`, and visually-hidden screen-reader labels) so paragraphs, inline/grounded images, captions (`figcaption`), and following sections are captured in true document order.
   - **Fix 3 — Strip Angular Material visually-hidden labels:**
     - Add `.cdk-visually-hidden`, `.visually-hidden`, `[class*="visually-hidden" i]` to `skipped()` in `gemini.mjs` (both `plainText` and `markdownText`) so `"You said "` and `"Gemini said"` never leak into captured text.
   - **Fix 4 — Strip `- Google Gemini` title suffix:**
     - Change `gemini.mjs:460` title cleanup from `/\s*[-–|]\s*Gemini\s*$/i` to `/\s*[-–|]\s*(?:Google\s+)?Gemini\s*$/i`.
   - **Fix 5 — Image attachment rendering / Owner Decision Q1 (DECIDED 2026-12-16: `Q1-A` primary):**
     - Verify whether Gemini's displayed images use `https://` URLs (e.g., `lh3.googleusercontent.com` / grounded image URLs) or `blob:` / `data:` URLs.
     - **Owner decision (`Q1-A`, active for `MP-R1-WP09.6`, zero new ADR):** keep strict MP-ADR-019 D4 zero-remote-network-fetch during capture — store `https://` images as structured `source_url` references (with `alt`, `caption`, and `source_domain` preserved) and render clean, non-fetching UI2 reference cards in the Archive reader (see Part D), while still storing inline `data_url` images as encrypted local `asset_path`.
     - **Contingency if `Q1-A` still fails (`Q1-B`, gated follow-up — do NOT implement in `MP-R1-WP09.6` without an `MP-ADR-019` amendment):** if remote image capture/download is later required, it MUST never download silently; it must show an explicit **Accept / Reject download** consent popup (with an optional, revocable **"Always accept"** toggle that defaults to OFF, bounded ≤ 8/16 MiB, zero background scraping).

---

### Part B — Clean Lock / IPC / Data-Dir Error Mapping (`crates/capture-host/src/ipc.rs`, `src-tauri/src/main.rs`, `extension/`)

1. **Human-friendly Lock/Closed error (`crates/capture-host/src/ipc.rs`):**
   - Today when Mind Place is locked or closed, `capture-ipc-v1.json` does not exist, so `SessionDescriptor::read(root)` returns raw `io::Error (os error 2)` → extension popup shows `"Archive storage error: The system cannot find the file specified. (os error 2)"`.
   - Map `ErrorKind::NotFound` (and `ConnectionRefused` on stale descriptor) to a stable, plain message: **`Mind Place is locked or closed. Unlock Mind Place to save chats.`** (without leaking filesystem paths or raw OS error codes).
   - Map it cleanly in `extension/popup.mjs`, `extension/worker.mjs`, and `extension/automatic.mjs` (never tell the user to re-register the native host when the host responded that Mind Place is simply locked!).
2. **Drive-root `MIND_PLACE_DATA_DIR` guardrail (`src-tauri/src/main.rs`):**
   - During setup, if `vault_root` would have `parent.parent().is_none()` (e.g., a 1-level `MIND_PLACE_DATA_DIR=D:\foo` placing `encrypted-vault-v1` directly under `D:\`), fail fast with a clear configuration message (`MIND_PLACE_DATA_DIR must be at least two directories deep, e.g. D:\mp-test\profile\archive-v1`) instead of letting vault creation succeed and then failing every read/write on `coordination_path`.

---

### Part C — Extension Popup & On-Page Overlay UI2 Redesign (`extension/popup.html`, `extension/popup.css`, `extension/popup.mjs`, `extension/providers/{chatgpt,claude,gemini}.mjs`)

Redesign the extension UI to match **Mind Place UI2** (`docs/ui/UI-PRINCIPLES.md` §7 + `src/ui2/ui-kit/tokens.css`):

1. **Exact UI2 visual tokens (light + dark via `prefers-color-scheme`):**
   - Extract `popup.css` (zero inline scripts, strict MV3 CSP, zero external network fonts) using the exact Mind Place UI2 monochrome zinc palette (`--bg`, `--surface`, `--sunken`, `--fg`, `--fg-2`, `--fg-3`, `--line`, `--line-strong`, `--accent` near-black/white inverted primary button, semantic `--ok-*` green and `--warn-*` amber only for status).
   - Type scale: `12px`, `13px`, `14px`, `16px` (`Inter`, system fallback); spacing scale `4/8/12/16px`; radii `7px` controls / `10px` cards.
2. **Calm, tidy popup layout (zero scrollbar, 340–360px wide):**
   - **Header:** Mind Place mark + title + subtle version badge (`1.4.1`) in one tidy row.
   - **Primary action card (top, human-first):**
     - Full-width UI2 primary button **Save this conversation** (plus inline **Stop & save** / **Cancel** row when scrolling).
     - Compact toggle/checkbox row right below: *Load older messages by scrolling* (with 1 short muted line: *Runs up to 3 min; stop anytime*).
     - Clean single-line status / alert banner (plain human text: *Saved 12 messages*, *Mind Place is locked — unlock to save*, etc.).
   - **Automatic saving card (secondary, calm):**
     - Title *Automatic saving* + 1 short muted subtitle (*Loaded messages only; never scrolls*).
     - Three clean UI2 **settings rows** (ChatGPT, Claude, Gemini): provider name + concise status tag (`Off`, `On`, `Saved 8`, `Locked`) on the left, real CSS **toggle switch** (`role="switch"`, keyboard accessible) on the right — replacing raw HTML checkboxes and `<fieldset>` chrome.
3. **On-page floating manual-capture overlay (`[data-mind-place-capture]`):**
   - Update the inline style in `chatgpt.mjs`, `claude.mjs`, and `gemini.mjs` to match UI2 floating layer styling (monochrome surface, subtle hairline border, `10px` radius, clean UI2 buttons, high contrast in dark/light).
4. **Tests:** update `test/extension-popup.test.mjs`, `test/automatic-popup.test.mjs`, and `scripts/verify-automatic.mjs` (keep all element IDs or update selectors cleanly with full keyboard/a11y assertions).

---

### Part D — Mind Place Archive & Reader UI2 Polish, Live Refresh & Chronological Sorting (`src/ui2/chats/`, `crates/archive-core/`, `crates/index-core/`, `src-tauri/`)

Follow `docs/ui/UI-PRINCIPLES.md` strictly (tokens only, EN + ID copy together, design gap ledger + light/dark/EN/ID/wide/laptop/narrow screenshots in PR).

1. **Live Archive auto-refresh + explicit Refresh button:**
   - Emit a metadata-only Tauri event `mind-place://archive-updated` (payload: `{ provider, archiveId, unchanged }` — **zero chat content or titles**) from `src-tauri/src/native_capture_ipc.rs` right after a new browser capture commits.
   - Subscribe in `src/ui2/chats/page.ts` so the Archive list reloads automatically while mounted whenever a new capture lands!
   - Add a clean secondary **Refresh** button (`arch.refresh` / `Muat ulang`) in the Archive header toolbar (keeping total controls ≤ 4 per `UI-PRINCIPLES.md` §7) so the owner can also reload on demand without switching pages.
2. **Honest Chronological Sorting (Actual Chat Time vs Last Saved):**
   - **Root cause:** `crates/archive-core/src/store.rs:750-758` falls back to `captured_at` (`observation_time`) whenever `original_conversation_date` is `None`, so capturing an older Gemini chat today puts it at #1 above genuinely newer chats.
   - **Fix across adapter + store + UI:**
     - **Adapter timestamp extraction:** in `gemini.mjs` and `claude.mjs`, extract genuine authored/conversation timestamps wherever the provider DOM exposes an ISO/parseable timestamp (never fabricate or guess relative times as exact dates).
     - **Store sort honesty:** expose both `conversation_date` (actual chat timestamp, `Option<String>`) and `captured_at` (last saved timestamp) cleanly on `ConversationSummary`. Preserve earlier known `conversation_date` when a newer partial capture lacks timestamps.
     - **Archive sort control (UI2):** add a calm sort selector in Archive controls (EN/ID):
       - **Chat date** (default): chats with a known `conversation_date` sort newest-first by actual chat time; undated chats are ordered separately (below dated chats or explicitly labeled *"Saved \<date\> · original chat date unavailable"*) so loading an older undated chat never masquerades as today's newest chat!
       - **Last saved**: sorts strictly by `captured_at` newest-first (handy right after capturing).
3. **Archive Reader visual & layout fixes (`src/ui2/chats/chat-reader.ts`, `thread.ts`, `chats.css`):**
   - **Header bar (`ui2-chats-bar`):** stop squishing the title and buttons together. Place Back link + clean action group (`Info`, `Copy`, `Export` with `flex-shrink: 0`) on a crisp top control row, and give the chat title its own breathing room (`font-size: var(--t-xl)` or `var(--t-lg)`, clean wrapping, no `- Google Gemini` suffix).
   - **Partial banner:** tighten vertical padding into a compact single-line UI2 banner (1 sentence + inline `Why?` button — no bloated double-height box).
   - **Assistant turn alignment:** fix `ui2-chats-ai` so the avatar/provider badge aligns with the first line of content and the first block inside the assistant body has `margin-top: 0` (eliminating the big empty vertical gap seen in Gate L Screenshot 2).
   - **Display-layer legacy cleanup:** strip leaked leading `"You said "` / `"Gemini said"` speaker prefixes gracefully in `display-text.ts` for already-captured Gemini snapshots (without mutating immutable raw evidence!).
   - **Attachment rendering in `thread.ts`:**
     - Inline encrypted `asset_path` images: crisp rounded frame (`var(--r-md)`), `max-width: 100%`, subtle border, and alt/caption line underneath.
     - `source_url` image/file references: clean compact UI2 reference card showing media icon, filename/alt, domain, and safe external link (honest caption that remote media was kept as a reference, never fetched).
     - `unavailable_reason` chips (Claude artifacts, uploaded PDFs, `blob:`): tidy compact pill/card with filename + plain human note.

---

### Part E — Script-Free, Agent-Native MCP Curation (`crates/integration-core/`, `scripts/lib/curation-kit/`, `src/ui2/connections/`)

**Owner direction (2026-12-16):** The owner does **not** want to run `node scripts/curation-kit.mjs ...` from a repo checkout. The owner wants to open **Antigravity (`agy` CLI / App)** or **Claude Code CLI** from **any folder** and simply ask in plain language: *"kurasi chat-chat gw tentang topik X di Mind Place"*.

1. **Server-side quote-anchored evidence resolution (`crates/integration-core/src/curation_gate.rs` + `mcp.rs`):**
   - Today `curation_gate.rs:1325-1366` requires the client to compute `span: [start_char, end_char]` and `sha: "sha256:<hex>"` — the **only** reason agents needed a Node helper script (`curation-kit.mjs`).
   - Extend the `curation_submit` and `node_patch` MCP input schema so each evidence item accepts **either**:
     - Legacy/script form: `{ src, msg, span: [start, end], sha: "sha256:...", quote? }` (100% backward compatible), **OR**
     - **Agent-native quote form:** `{ src, msg, quote: "<verbatim substring>", occurrence?: 1 }` (`span` and `sha` omitted!).
   - **Fail-closed server verification (zero weakening of provenance!):**
     - When `span`/`sha` are omitted, `curation_gate.rs` resolves `quote` directly against the immutable raw `message.text` for `(src, msg)`:
       - Reject if `quote` is empty/whitespace or not found **verbatim** in `message.text`.
       - Reject if `quote` matches multiple times and `occurrence` is omitted/out-of-range (return a clear machine-readable rejection reason telling the agent to quote a slightly longer phrase or specify `occurrence`).
       - Compute exact `[start_char, end_char]` and `sha256_span_digest(excerpt)` server-side and persist the exact same CNF v1 `EvidenceSpan`!
   - Also make `curation_plan` / `topic_propose` tool responses directly agent-friendly (include clear `run_id`, `plan_sha256`, `topic_slug`, `shards`, and concise next-step hints in the JSON response so the agent never needs to parse `curation-kit.mjs` stdout!).
   - Ensure `topic_propose`, `curation_plan`, `topic_index`, `curation_submit`, `node_patch`, `memory_search`, and `memory_fetch` are all listed in local `tools/list` with crystal-clear descriptions & JSON schemas for local MCP clients (`agy` CLI, Antigravity, Claude Code).
2. **Script-free Agent Skill (`mind-place-curate` v2) & 1-click install/copy in Connections UI:**
   - Update `scripts/lib/curation-kit/kit-files.mjs` (and re-render `docs/curation/agent-kit/`) so `mind-place-curate` for **Claude Code** and **Antigravity (`agy`)** instructs the agent to call **Mind Place MCP tools directly** (`memory_search` → `topic_propose` / `curation_plan` → parallel Haiku/Flash workers calling `memory_fetch` + `curation_submit` with verbatim `quote` → report summary and direct the owner to click **Publish package** in Mind Place) — **ZERO `node scripts/curation-kit.mjs` commands required!**
   - In **Mind Place → Connections** (under Local AI setup for Claude Code & Antigravity), add a clean **Copy curation skill** (or **Install curation skill** to `~/.claude/skills/mind-place-curate/` / `~/.agents/skills/mind-place-curate/` with explicit owner confirmation & path display, EN + ID copy) so the owner can run curation from **any directory** in `agy` CLI or `claude` CLI with zero repo checkout!
   - Keep `scripts/curation-kit.mjs` working for existing CI regression tests (or add MCP-native tests alongside it) so nothing regresses.
3. **Automated MCP-native curation rehearsal test (`crates/integration-core/tests/`):**
   - Prove end-to-end through real `mcp::dispatch` **without** `curation-kit.mjs`: local client calls `memory_search` → `topic_propose` → `memory_fetch` → `curation_submit` using **quote-only evidence** `{ src, msg, quote }` (and negative tests: non-verbatim quote rejected, ambiguous quote without `occurrence` rejected, redacted source rejected) → owner `publish_generation` → cloud-tier read & scope isolation PASS!

---

## Owner Decision Recorded (2026-12-16)

| ID | Decision | Rule |
| --- | --- | --- |
| **Q1** | **`Q1-A` APPROVED** (primary for `MP-R1-WP09.6`), with **`Q1-B` explicit-consent fallback** if `Q1-A` still proves insufficient. | **Implement `Q1-A` now:** keep strict zero remote network fetch (`MP-ADR-019` D4); fix clickable `<button>` lightbox + multi-block Gemini capture so `https://` images & captions are never silently dropped, and render them as tidy non-fetching UI2 reference cards (`src`, `alt`, `caption`, `source_domain`) in Archive (while inline `data_url` images still save locally to encrypted `asset_path`). **If `Q1-A` still fails / is insufficient later:** do **not** auto-download silently — draft a narrow `MP-ADR-019` amendment for **`Q1-B`** using an explicit **Accept / Reject download** popup prompt with an optional, revocable **"Always accept"** setting (default OFF, bounded ≤ 8/16 MiB). |

---

## Verification & Qualification Plan (`C + IR + L + O`)

### 1. Cloud Gate (`C`)
```text
npm run verify:repo
npm run typecheck
npm test
cargo fmt --all -- --check
npm run build
node scripts/verify-automatic.mjs
cargo test -p mind-place-archive
cargo test -p mind-place-capture-host
cargo test -p mind-place-index --features sqlcipher-preview --test vault_capture_encrypted
cargo test -p mind-place-integration --features vault-mcp --test capture_parity_rehearsal
cargo test -p mind-place --bin mind-place native_capture_ipc
```
Plus UI2 visual/i18n checks + design gap ledger screenshots (light/dark, EN/ID, wide/laptop/narrow) for Archive/Reader/Connections and Extension Popup!

### 2. Independent Review (`IR`) — Mandatory
Sonnet-class (or higher) read-only reviewer on exact head SHA checking:
- Quote-anchored `curation_gate.rs` evidence resolution remains strictly fail-closed (no non-verbatim quote accepted, no cross-shard/redacted leakage, exact UTF-8 char span & SHA-256).
- Claude/Gemini DOM selectors & `decorative()` changes preserve privacy/thinking/sidebar exclusions and `executeScript` self-containment.
- Extension popup UI2 redesign keeps zero inline scripts, strict MV3 CSP, and per-provider permission isolation.
- Lock/IPC error mapping never leaks paths/keys/raw OS errors.
- Archive live refresh event carries metadata only (zero chat text/titles).

### 3. Owner Gate L Re-Run (From Scratch, Real Data, Zero Scripts)
1. Fresh encrypted vault (`MIND_PLACE_DATA_DIR=D:\mp-gate-l\profile\archive-v1`) + reloaded extension `1.4.1` (new UI2 popup).
2. Capture real chats from **ChatGPT, Claude, and Gemini** (verify Claude manual + auto-save now PASS, Gemini image/caption captured, zero `"You said "`/`"Gemini said"` leaks, clean Lock message, Archive auto-refreshes + Refresh button + Chat-date sorting).
3. Open **`agy` CLI** or **Claude Code CLI** directly (from ANY directory, **ZERO `curation-kit.mjs` commands!**) and ask naturally: *"kurasi chat gw tentang <topik> di Mind Place"* → verify agent curates via MCP → click **Publish package** in Mind Place → check Constellation.
4. Continue to **Stage 3 (`WP09` remote read on Claude & Gemini)** and **`MP-R1-WP10`**.

---

## Claim Prompt Template (Ready to Hand to an Implementor)

```text
Ambil MP-R1-WP09.6 di Mind Place.
Baca AGENTS.md, docs/ui/UI-PRINCIPLES.md,
docs/implementation-plan/2026-12-16-mp-r1-wp09-6-live-capture-ux-agent-curation-brief.md,
dan hasil Gate L di Notion MP-R1-WP09.5 (https://app.notion.com/p/437c4a6aaf73814e8d5cdfbe78ad9706).
Claim MP-R1-WP09.6 di Notion (Status=Claimed, Claim Owner, locks: capture-claude, capture-gemini, extension-ui, ui-archive, mcp-write-local, curation-agent-kit).
Basis branch: integration/r1-curation (atau stack di atas PR #296 + PR #283 bila belum di-merge ke integration/r1-curation; cek dulu status PR #296 & #283). Buka PR Draft dan biarkan Draft; jangan mark Ready, jangan dispatch 100K, implementor tidak merge.
Keputusan Owner Q1 (2026-12-16): gunakan Q1-A (zero remote network fetch — tangkap metadata gambar remote https:// + caption dan render sebagai UI2 reference card rapi di Archive; inline data_url tetap disimpan lokal sebagai encrypted asset_path). JANGAN implementasikan Q1-B di PR ini; fallback Q1-B hanya bila Q1-A gagal dan harus lewat amandemen MP-ADR-019 terlebih dulu dengan UX popup Accept / Reject download + opsi Always accept (default OFF).
Untuk Part A (Claude live DOM): bila butuh struktur DOM claude.ai terbaru (tag/attribute/scroller saja, tanpa isi chat), minta 1 snippet struktur ke owner sebelum mengunci selector.
Jalankan seluruh verifikasi Cloud Gate di brief, sertakan design gap ledger + screenshot UI2 (termasuk popup extension), lalu minta independent review read-only pada exact head SHA.
```
