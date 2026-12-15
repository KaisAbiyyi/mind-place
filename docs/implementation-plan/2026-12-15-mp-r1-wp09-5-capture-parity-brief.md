# MP-R1-WP09.5 — Implementation brief: browser capture parity for Claude and Gemini

Status: **brief ready for claim; code changes gated on owner acceptance of [MP-ADR-019](../security/mp-adr-019-capture-parity-claude-gemini.md) before merge.**
Written by a planner-class model (Antigravity · Gemini 4 Neon), 2026-12-15, at the owner's request.
Absorbs `MP-PAR-03` (previously Backlog `v1.1`).

**Why this work package exists (verified on `origin/integration/r1-curation` `08ae9e0`).**
Today `extension/providers/capability-matrix.mjs` gives ChatGPT full capture support (`manualDom: true, manualHistory: true, automaticLoadedDom: true`, plus attachment references, inline raster copy, and Markdown/KaTeX rendering), while `claude.mjs` and `gemini.mjs` ship `manualDom: true, manualHistory: false, automaticLoadedDom: false` and hardcode `attachments: []`. In addition, the extension code was last updated on 2026-10-24, so real-DOM verification on current `claude.ai` and `gemini.google.com` markup is required at Gate L.

---

## Card

| Field | Value |
| --- | --- |
| **Task ID** | `MP-R1-WP09.5` |
| **Absorbs** | `MP-PAR-03` (*Capture parity for Claude and Gemini*) |
| **Base branch** | `integration/r1-curation` at tip when claimed (`08ae9e0` or later). Open **Draft** PR(s) into `integration/r1-curation`; **never mark Ready and never dispatch 100K** (per `2026-11-27-release-1-2-work-packages.md` §7). Implementor never merges. |
| **Resource locks** | `capture-parity`, `capture-claude`, `capture-gemini`, `extension-manifest` (disjoint from `MP-R1-WP09` lock `hosted-account`, so implementation can run in parallel while WP09 awaits Gate L). |
| **Gates** | **C** (synthetic JS/Rust/vault tests + repo checks), **IR** (independent read-only Sonnet-class review on exact head SHA), **L** (real Windows browser qualification on live `claude.ai` and `gemini.google.com` tabs), **O** (owner acceptance of MP-ADR-019 + Gate L receipt). |
| **Prerequisites** | `MP-7B`, `MP-7C`, `MP-7E`, `MP-7L1/U1`, `MP-7L2/U2` (all **Done**). Policy amendment [MP-ADR-019](../security/mp-adr-019-capture-parity-claude-gemini.md) (`PROPOSED`) must be accepted by the owner before integration merge. |
| **Unblocks** | `MP-R1-WP10` (Release 1 candidate and batched qualification). |
| **Out of scope** | Provider API calls; remote media downloading; `blob:` fetch workarounds; Firefox/Safari extension ports; `MP-R1-WP01` in-app export UI; `MP-R1-WP09` remote MCP gateway; automated live-account scraping in CI. |

---

## Verified Codebase Inventory (base `08ae9e0`)

Every path below was inspected on `origin/integration/r1-curation` and must be reconciled cleanly:

| Layer | Files | Current state to change |
| --- | --- | --- |
| **Policy & packaging guards** | `extension/manifest.json`, `scripts/verify-repo.mjs:44`, `scripts/tauri.mjs:58`, `test/extension-manifest.test.mjs:26`, `test/tunnel-package.test.mjs:91,260`, `AGENTS.md`, `extension/README.md`, `docs/implementation-plan/phase-7e-provider-integration.md` | Hardcodes `optional_host_permissions: ["https://chatgpt.com/*"]`. Must expand to exact three-origin allow-list (`chatgpt.com`, `claude.ai`, `gemini.google.com`) after ADR-019 acceptance. |
| **Native archive & vault validation** | `crates/archive-core/src/store.rs:396-418,444-446`, `crates/archive-core/tests/validation_boundaries.rs:306`, `crates/capture-host/tests/{adapter_regression,claude_adapter,provider_integration}.rs`, `crates/index-core/tests/vault_capture_encrypted.rs` | `validate_live_capture` and `validate_stored_capture` reject `"automatic-dom"` for `claude` and `gemini`. `capture-host` and `vault_archive.rs` already delegate validation to `archive-core` and persist inline raster images generically. |
| **Claude & Gemini adapters** | `extension/providers/claude.mjs`, `extension/providers/gemini.mjs`, `extension/providers/capability-matrix.mjs` | `manualHistory: false`, `automaticLoadedDom: false`, `control: () => false`, `finish: () => {}`, `automatic: null`, `attachments: []`, positional fallback IDs (`rendered-N` / `position-N`). |
| **Automatic coordinator & observers** | `extension/automatic.mjs`, `extension/auto-observer.js`, plus new `extension/auto-observer-claude.js` & `extension/auto-observer-gemini.js` | Single global `automaticSavingEnabled` boolean and `AUTO_ORIGINS` requests/revokes all automatic origins together. `auto-observer.js` hardcodes ChatGPT selectors. |
| **Popup & worker UI** | `extension/popup.html`, `extension/popup.mjs`, `extension/worker.mjs` | Single auto-save checkbox mentioning ChatGPT only; manual-scroll checkbox says `(Gemini/Claude: loaded only)`. `worker.mjs` already supports provider-agnostic bounded jobs (`capture`, `control`, `finish`, `capture-progress`). |
| **Desktop Connections copy** | `src/ui2/i18n/catalog-en.ts:442-445`, `src/ui2/i18n/catalog-id.ts:444-447` | `conn.p.claude` and `conn.p.gemini` omit optional automatic saving wording. |
| **Automated verification scripts & JS tests** | `scripts/verify-automatic.mjs`, `test/{automatic-saving,automatic-popup,capture-adapters,claude-adapter,extension-manifest,extension-popup,extension-scroll,gemini-capture,provider-integration}.test.mjs` | Pin ChatGPT-only automatic saving and `manualHistory: false` / `automaticLoadedDom: false` for Claude and Gemini. |

---

## Execution Slices

Implementors may land `MP-R1-WP09.5` as **one clean stacked PR** (with one commit per slice) or **4 sequential Draft PRs** into `integration/r1-curation`. Keep each slice self-contained and passing all cheap checks.

### Part A — Policy Guardrails, Manifest & Native Admission

**Prerequisites:** Owner accepts [MP-ADR-019](../security/mp-adr-019-capture-parity-claude-gemini.md) (or keep Part A in Draft until owner records acceptance).

1. **`crates/archive-core/src/store.rs`**:
   - In `validate_stored_capture` (lines 396–418): allow `"automatic-dom"` for `"gemini"` (`"manual-dom" | "automatic-dom" | "takeout-import"`) and `"claude"` (`"manual-dom" | "automatic-dom" | "export-import"`).
   - In `validate_live_capture` (lines 444–446): remove the Claude/Gemini `"manual-dom"`-only rejection so all three browser providers (`chatgpt`, `gemini`, `claude`) accept `"manual-dom" | "automatic-dom"` while keeping `completeness == "partial"`, exact HTTPS origin/route canonicalization, and `"generic"` / historical rejection untouched.
   - Check `original_conversation_date` / `meta.json` preservation (lines 750–760, 1006): verify that an automatic capture on Claude or Gemini with no newer original timestamp preserves previously evidenced dates just like ChatGPT.
2. **Rust tests**:
   - Update negative expectations that previously asserted Claude/Gemini reject `"automatic-dom"` (`crates/archive-core/tests/validation_boundaries.rs`, `crates/capture-host/tests/{adapter_regression,claude_adapter,provider_integration}.rs`) into positive `"automatic-dom"` acceptance tests **plus** negative spoofing tests (wrong origin, `completeness: "complete"`, `"generic"` with `"automatic-dom"`, invalid inline SVG `data:` URL, `asset_path` supplied by browser).
   - Add an encrypted-vault test in `crates/index-core/tests/vault_capture_encrypted.rs` proving Claude and Gemini `automatic-dom` captures with safe inline raster image attachments persist and decrypt round-trip under a valid unlock lease, and fail closed when locked.
3. **Manifest & repo scripts**:
   - `extension/manifest.json`: bump `version` to `"1.4.0"`, set `optional_host_permissions` to `["https://chatgpt.com/*", "https://claude.ai/*", "https://gemini.google.com/*"]`, update `description` accurately, keep `permissions` strictly `["activeTab", "scripting", "nativeMessaging", "storage"]`, keep zero `host_permissions` and zero `content_scripts`.
   - Update exact allow-list assertions in `scripts/verify-repo.mjs:44`, `scripts/tauri.mjs:58`, `test/extension-manifest.test.mjs:26`, `test/tunnel-package.test.mjs:91,260`.
4. **Companion docs**:
   - Apply the companion wording listed in MP-ADR-019 §4 (`AGENTS.md`, `extension/README.md`, `docs/implementation-plan/phase-7e-provider-integration.md`, and mark MP-ADR-019 `ACCEPTED` with date).

---

### Part B — Safe Attachments (& Claude Markdown) in Claude and Gemini Adapters

> **Critical Manifest V3 serialization constraint:**
> `chrome.scripting.executeScript({ func: adapter.capture })` serializes **only the function body** into the page's isolated world. Any helper referenced from module scope breaks at runtime with `ReferenceError` in Chrome/Edge/Brave. Keep all capture helpers **strictly self-contained inside `captureClaudeConversation` and `captureGeminiConversation`** (mirroring `chatgpt.mjs`). Verify this explicitly in JSDOM tests that evaluate `new Function('return (' + adapter.capture.toString() + ')')()` (as `provider-integration.test.mjs` already does).

1. **Shared attachment specification (implemented inside both `claude.mjs` and `gemini.mjs`)**:
   - Constants identical to `chatgpt.mjs`:
     - `MAX_ATTACHMENTS_PER_MESSAGE = 16`
     - `MAX_TOTAL_ATTACHMENTS = 120`
     - `MAX_INLINE_IMAGE_BYTES = 8 * 1024 * 1024`
     - `MAX_INLINE_MEDIA_BYTES = 16 * 1024 * 1024`
     - `MAX_CAPTURE_JSON_BYTES = 31 * 1024 * 1024`
   - Clone each visible message turn before extraction; strip UI controls, buttons, icons (`svg`), `script`/`style`/`noscript`, `.sr-only`, `[data-mind-place-capture]`, `[contenteditable="true"]`, and thinking/reasoning subtrees before scanning for attachments.
   - **Media elements to collect inside authored content:**
     - `img` (skip decorative avatars/tiny UI icons lacking authored context, e.g., elements inside `button`, `header`, `nav`, or marked `aria-hidden="true"` / `role="presentation"`), `video`, `audio`, `a[download]`, `a[data-testid*="attachment" i]`, `a[data-testid*="file" i]`.
     - **Claude-specific file/artifact chips:** visible uploaded file cards (`[data-testid*="file-thumbnail" i]`, `[data-testid*="attachment" i]`, file badges inside user turns) and artifact preview cards (`[data-testid*="artifact" i]` or artifact blocks inside assistant turns). When no direct `https://` download link exists, emit an attachment entry with human filename/title, inferred `mime_type` (from filename extension or `application/octet-stream`), and honest `unavailable_reason` (e.g., `"Claude attachment or artifact content is not exposed as a safe readable file URL in the DOM."`).
     - **Gemini-specific file/media cards:** visible uploaded file chips, image previews inside `user-query` / `model-response` (`img` inside `.attachment-container`, `.file-preview`, `[data-test-id*="attachment" i]`, Drive/file chips). Preserve safe inline raster `data:image/(png|jpeg|gif|webp);base64,...` within bounds; preserve safe `https://` URLs (≤ 1024 B) as `source_url`; record `blob:` URLs and non-URL file chips with honest `unavailable_reason`.
   - **Never** fetch remote URLs or `blob:` URLs, **never** copy `data:image/svg+xml` or non-raster `data:` URLs, **never** emit `asset_path`.
   - Append explicit warnings to `capture.warnings` whenever remote references (`source_url`), `unavailable_reason`, or attachment count/size omissions occur (matching `chatgpt.mjs` lines 338, 343, 401–406, 652, 660).
2. **Claude Markdown rendering (if D6 accepted; default recommended)**:
   - Upgrade `render()` in `extension/providers/claude.mjs` to emit `format: "markdown"` matching `chatgpt.mjs` (fenced code blocks with language class + adaptive backtick fence length, inline `code`, safe `http/https` links, `strong`/`em`/`del`, headings, lists, blockquotes, tables, KaTeX `annotation[encoding="application/x-tex"]`, `[Image: alt]` placeholders).
   - **Preserve** the PR `#107` relative-clock filter (`just now`, `N minutes ago`, `[data-testid*="timestamp" i]`, `time`) and thinking/reasoning exclusion (`[data-testid*="thinking"]`, `[data-testid*="reasoning"]`).
3. **Tests**:
   - Expand `test/claude-adapter.test.mjs`, `test/gemini-capture.test.mjs`, and `test/provider-integration.test.mjs` with synthetic DOM cases covering: valid inline PNG/WebP, rejected inline SVG/HTML, malformed base64, oversized >8 MiB image, >16 MiB total inline media, >16 per-message and >120 total attachments, `https://` reference vs `blob:` unavailable reason, Claude file/artifact chips, Gemini uploaded file chips, exclusion of sidebar/thinking/avatar images, and `new Function()` serialization check.

---

### Part C — Bounded Manual History Scrolling for Claude and Gemini

1. **Solve non-positional message identity BEFORE enabling scroll accumulation**:
   - **Bug to prevent:** Today `claude.mjs` falls back to `claude:${role}:rendered-${messages.length}` and `gemini.mjs` falls back to `gemini-${role}-position-${messages.length}`. During upward scrolling, older messages prepend at index `0`, shifting every existing message's index and causing collisions or corrupted ordering across scroll windows!
   - **Required design (mirroring `chatgpt.mjs` lines 319–381):**
     - Prefer verified provider attributes whenever present:
       - Claude: `data-message-id` (+ optional `data-branch-id`, `data-regeneration-index`), or enclosing turn key (`data-test-render-count` is NOT a stable message ID — do not use it; check stable UUID/token attributes on turn wrappers).
       - Gemini: `data-message-id`, `data-response-id`, `data-id`, or enclosing `conversation-container` / turn ID attribute if present.
     - When no stable provider ID exists on a turn, derive a deterministic content fingerprint (`claude:${role}:fp-${fnv1a(text + attachmentSig)}` / `gemini:${role}:fp-${fnv1a(text + attachmentSig)}`), disambiguating duplicates within a single rendered window (`-2`, `-3`, ...) and adding an explicit warning that turns lack verified provider IDs so repeated identical turns cannot guarantee order.
     - Merge windows by stable/fingerprinted ID using the same neighbor-anchor insertion algorithm as `chatgpt.mjs` lines 497–511 (retaining the longer text if a previously seen turn shrinks to a virtualization placeholder).
2. **Bounded upward-sweep scroll engine in `claude.mjs` and `gemini.mjs`**:
   - Support `options.loadHistory === true` with `options.operationId`, `options.maxDurationMs` (clamped `40..240_000`, default `180_000`), `options.pollIntervalMs` (default `40`), `options.settleMs` (default `80`, boundary `750`).
   - Acquire `globalThis.__mindPlaceManualScroll = { operationId, stop: false, cancelled: false }` and always release in `finally` (this also pauses the automatic observer automatically).
   - Render the `[data-mind-place-capture]` floating progress overlay (`Mind Place · manual capture`, live collected count, **Stop & save**, **Cancel**), excluded from DOM scraping.
   - **Scroller resolution:**
     - Claude: wait up to 5 s for visible messages inside `main`; resolve the nearest ancestor with `overflowY` in `auto|scroll|overlay` and `clientHeight > 0`, falling back to `document.scrollingElement ?? document.documentElement`.
     - Gemini: wait up to 5 s for `user-query,model-response`; prefer enclosing `infinite-scroller` or `.conversation-container` if scrollable (`clientHeight > 0`), else nearest scrollable ancestor, else `document.scrollingElement`.
   - **Bottom-then-upward sweep:**
     - Phase 1 (`bottom`): scroll to newest bottom and settle (handles lazy bottom hydration).
     - Phase 2 (`up`): step upward by `90%` of `scroller.clientHeight` up to `2,000` steps until `scrollTop <= 1`, `state.stop`, `state.cancelled`, or `timeUp()`.
     - **Important Gemini/Claude nuance:** when older history prepends at the top of `<infinite-scroller>` or Claude's scroll container, `scrollHeight` increases and `scrollTop` may jump down after hydration! The loop must continue sweeping upward whenever `scrollTop > 1` after settling (do NOT exit early just because `target === 0` once — keep stepping until `scroller.scrollTop <= 1` remains stable across `boundarySettleMs`, matching `chatgpt.mjs` lines 627–635).
     - Loading detection: wait while visible `[aria-busy="true"]`, `[role="progressbar"]`, or provider loading indicators inside the conversation surface are active, bounded by the shared time budget.
   - Enforce cross-window caps: `MAX_MESSAGES = 10_000`, `MAX_TOTAL_ATTACHMENTS = 120`, `MAX_INLINE_MEDIA_BYTES = 16 MiB`, `MAX_CAPTURE_JSON_BYTES = 31 MiB`.
   - Check `location.href === startingUrl`, `!privateMode()`, and `!state.cancelled` on every tick/step.
   - Restore `originalTop` and `scroll-behavior` in `finally` when still on `startingUrl`.
   - Implement real `control(operationId, action)` and `finish(operationId, text)` on `claudeAdapter` and `geminiAdapter` (identical protocol to `chatgpt.mjs` lines 682–700) and set `capabilities.manualHistory = true`.
3. **Worker & popup alignment**:
   - `extension/worker.mjs`: remove stale Gemini-only comment at lines 33–35; verify `run()` dispatches `loadHistory` cleanly for all three adapters and runs `adapter.finish` in `finally`.
   - `extension/popup.html` & `extension/popup.mjs`: update `#load-history` label to `"Manual Save: load older messages by scrolling"` (no longer ChatGPT-only).
4. **Tests**:
   - Add scrolling tests for Claude and Gemini in `test/claude-adapter.test.mjs`, `test/gemini-capture.test.mjs`, and `test/extension-scroll.test.mjs`: virtualized upward prepend (including `scrollHeight` growth at top), non-positional ID stability, `Stop & save` partial save, `Cancel` sends nothing, time-budget expiration warning, URL navigation abort, private/temporary mode abort, cross-window attachment/media cap enforcement, and scroll offset restoration.

---

### Part D — Per-Provider Opt-In Automatic Loaded-DOM Saving

1. **Per-provider state & migration (`extension/automatic.mjs`)**:
   - Replace the single global `automaticSavingEnabled` boolean with per-provider storage:
     - `automaticSavingProviders`: `{ chatgpt: boolean, claude: boolean, gemini: boolean }` (default all `false`).
     - `automaticSavingStatusByProvider`: `{ [providerId]: { state, message, messageCount?, at } }`.
   - **Backward-compatible one-way migration:** if `automaticSavingProviders` is absent and legacy `automaticSavingEnabled === true`, initialize `{ chatgpt: true, claude: false, gemini: false }` (only if `https://chatgpt.com/*` permission is currently held). Never silently enable `claude` or `gemini`.
   - **Per-provider permission & content-script lifecycle:**
     - `isProviderEnabled(providerId)`: `providers[providerId] === true && await chromeApi.permissions.contains({ origins: adapter.automatic.origins })`.
     - `setProviderEnabled(providerId, requested)`:
       - Increment a per-provider `generation` token and clear `lastSaved` entries only for tabs belonging to `providerId`.
       - If `requested`: verify `chromeApi.permissions.contains({ origins: adapter.automatic.origins })`; fail closed with a provider-specific message if denied.
       - Persist updated `automaticSavingProviders`.
       - If `!requested`: notify only tabs matching `adapter.automatic.origins` with `{ type: 'auto-saving-disabled', provider: providerId }`, unregister only `adapter.automatic.scriptId`, and call `chromeApi.permissions.remove({ origins: adapter.automatic.origins })`.
       - Synchronize only `providerId` (or reconcile all adapters independently in `synchronize()`, registering scripts ONLY for enabled+permitted providers and unregistering scripts for disabled/unpermitted providers).
     - `chromeApi.permissions.onRemoved`: check each automatic adapter independently and disable ONLY the provider(s) whose origin was revoked!
     - `onMessage`:
       - `auto-page-state`: determine provider from `sender.url` (`captureAdapterForPage(sender.url)`), return `{ enabled: await isProviderEnabled(adapter.id), provider: adapter.id }`.
       - `auto-saving-state`: return `{ providers: { chatgpt, claude, gemini }, statusByProvider }`.
       - `set-auto-saving`: accept `{ provider, enabled }` (keep legacy `{ enabled }` without `provider` scoped strictly to `'chatgpt'` or reject cleanly if unused — document in tests).
       - `auto-capture`: validate `sender.frameId === 0`, `!sender.tab.incognito`, live `tab.url === sourceUrl`, `isProviderEnabled(adapter.id)`, run `adapter.capture` with `{ automatic: true, loadHistory: false }`, verify `captureMatchesIdentity(adapter, identity, capture, true)`, recheck `generation` and `isProviderEnabled(adapter.id)` before `sendNativeMessage`, and deduplicate per-tab via SHA-256 of capture JSON without `captured_at`.
2. **Per-provider observers (zero scrolling, zero style edits, zero network)**:
   - Keep `extension/auto-observer.js` for ChatGPT (`scriptId: 'mind-place-loaded-auto-save'`).
   - Add `extension/auto-observer-claude.js` (`scriptId: 'mind-place-loaded-auto-save-claude'`, origin `['https://claude.ai/*']`):
     - Watches visible `main` for Claude turn selectors (`[data-testid="user-message"],[data-testid="assistant-message"],[data-message-author-role="user"],[data-message-author-role="assistant"]`), ignoring thinking blocks, relative-time clock badges, `[contenteditable="true"]`, and `[data-mind-place-capture]`.
     - Same 1.2 s quiet / 5 s streaming checkpoint / 1 s wake tick, SPA route-change stale-node guard (prevents saving old conversation DOM under a new URL), pauses during `__mindPlaceManualScroll`, stops immediately on `auto-saving-disabled` or storage change turning `claude` off.
   - Add `extension/auto-observer-gemini.js` (`scriptId: 'mind-place-loaded-auto-save-gemini'`, origin `['https://gemini.google.com/*']`):
     - Watches visible `main,[role="main"],infinite-scroller,.conversation-container` for `user-query,model-response`, ignoring `.thoughts`, `.model-thoughts`, `[contenteditable="true"]`, and `[data-mind-place-capture]`.
     - Same quiet/checkpoint/route-change/manual-scroll-pause/stop lifecycle.
   - Update `claudeAdapter` and `geminiAdapter`:
     - `capabilities.automaticLoadedDom = true`
     - `automatic: Object.freeze({ scriptId, origins, observerFile })`
     - Inside `captureClaudeConversation(options)` and `captureGeminiConversation(options)`:
       - Reject `options.automatic && options.loadHistory` (zero-scroll invariant!).
       - Reject `options.automatic && globalThis.__mindPlaceManualScroll`.
       - Emit `capture_method: options.automatic ? 'automatic-dom' : 'manual-dom'`, appropriate automatic warning text, and conversation-owner mismatch check when `data-conversation-id` is present.
3. **Popup UI (`extension/popup.html`, `extension/popup.mjs`)**:
   - Replace the single `#auto-save` checkbox with a compact, clear **Automatic saving (loaded messages only; never scrolls)** section containing three independent checkboxes (`#auto-save-chatgpt`, `#auto-save-claude`, `#auto-save-gemini`), each **OFF by default**, requesting ONLY that provider's origin synchronously inside its click handler (`chrome.permissions.request({ origins: [providerOrigin] })`).
   - Show concise per-provider status (`OFF`, `ON`, last saved count, or explicit permission/native-host error).
4. **Desktop Connections copy (`src/ui2/i18n/catalog-en.ts`, `src/ui2/i18n/catalog-id.ts`)**:
   - Update `conn.p.claude` and `conn.p.gemini` in both EN and ID to state that automatic saving is optional (matching `conn.p.chatgpt`), keeping human-first plain words with no protocol/technical jargon.
   - No new controls, colors, tokens, or destinations in the desktop UI; record copy-only update in the PR notes (and verify `npm run verify:repo` UI rules lint + `test/ui2-i18n.test.ts`).
5. **Tests**:
   - Update `test/automatic-saving.test.mjs`, `test/automatic-popup.test.mjs`, `test/provider-integration.test.mjs`, and `scripts/verify-automatic.mjs` to cover:
     - All 3 providers OFF by default;
     - Per-provider permission grant/revoke isolation (enabling Claude leaves ChatGPT and Gemini disabled and unpermitted; revoking Gemini leaves Claude running);
     - Legacy `automaticSavingEnabled: true` upgrade migrates ChatGPT only;
     - Zero scroll / zero style mutation assertions for Claude and Gemini observers;
     - SPA route navigation stale-DOM protection for Claude and Gemini;
     - Pause during `__mindPlaceManualScroll`;
     - Temporary/private chat refusal during automatic save;
     - Rejection of `automatic: true, loadHistory: true`.

---

## Verification & Qualification Plan

### 1. Cloud Gate (`C`) — Implementor runs before requesting IR

```text
npm run verify:repo
npm run typecheck
npm test
cargo fmt --all -- --check
npm run build
node scripts/verify-automatic.mjs
cargo test -p mind-place-archive
cargo test -p mind-place-capture-host
cargo test -p mind-place-index --features vault-mcp vault_capture_encrypted
```

Report every check truthfully as `PASS`, `FAIL`, or `NOT_RUN` on the exact pushed head SHA. Never mark the Draft PR Ready and never dispatch the 100K job.

### 2. Independent Review (`IR`) — Mandatory

Sonnet-class read-only reviewer (`Claude Sonnet 5.5`, effort High) reviews the exact head SHA against MP-ADR-019 §3. A new commit voids a prior verdict.

### 3. Local Qualification (`L`) — Real Windows Browser + Live Accounts Runbook

Run by the owner on Windows x64 (Chrome, Edge, or Brave with Mind Place unlocked and encrypted vault active) on the exact reviewed SHA. Because `claude.ai` and `gemini.google.com` DOM selectors were last verified live on 2026-10-24, Gate L **also serves as live DOM drift verification**:

1. **Clean defaults:** Reload unpacked extension (`1.4.0`). Confirm all three automatic toggles (`ChatGPT`, `Claude`, `Gemini`) start **OFF** and `chrome://extensions` shows zero granted site access.
2. **Per-provider permission isolation:**
   - Enable **Claude** automatic saving → browser permission prompt lists **only** `claude.ai`. Confirm `chatgpt.com` and `gemini.google.com` are not granted and do not auto-save.
   - Disable **Claude** → confirm `claude.ai` permission is removed. Repeat for **Gemini** (`gemini.google.com`).
3. **Live opt-in automatic saving (Claude & Gemini):**
   - Enable Claude auto-save, open a regular saved Claude chat, send a follow-up turn → confirm automatic save creates a new immutable revision without moving the page scroll bar, and unchanged state deduplicates.
   - Navigate to a different Claude chat → confirm no stale messages from chat 1 leak into chat 2.
   - Open a Temporary / Incognito Claude chat → confirm refused, nothing saved.
   - Repeat all three checks on Gemini (`gemini.google.com/app/<id>`).
4. **Live bounded manual history scrolling (Claude & Gemini):**
   - Open a long multi-screen conversation on Claude and on Gemini.
   - Click **Save this conversation** with **Load older messages by scrolling** checked → verify upward sweep, floating overlay progress counter, scroll offset restored after completion, and saved message count exceeds the initially visible viewport.
   - Re-run and test **Stop & save** (saves partial collected turns) and **Cancel** (saves nothing).
5. **Live attachments (Claude & Gemini):**
   - Capture a Claude chat containing an uploaded image and an uploaded file/artifact chip, and a Gemini chat containing an image and an uploaded file chip.
   - Verify in Mind Place reader: safe inline raster images display cleanly (or `https://` reference / honest `unavailable_reason` is shown), zero CSP violations, zero remote network fetch during capture.
6. **Encrypted vault & Lock fail-closed:**
   - Lock Mind Place desktop app → trigger both manual save and automatic save on Claude and Gemini → confirm both fail closed with an honest error and **zero** writes to any legacy plaintext directory.
   - Unlock Mind Place → confirm saving works again and captured Claude/Gemini turns are searchable in Mind Place.

### 4. Owner Acceptance (`O`)

- Owner explicitly accepts **MP-ADR-019** (recording decisions D1–D7).
- Owner accepts **Gate L** receipt on the exact reviewed SHA.
- Assigned reviewer merges the reviewed SHA into `integration/r1-curation` (`--no-ff`); `MP-R1-WP09.5` stays `Review` in Notion until `MP-R1-WP10` merges to `main`.

---

## Claim Prompt Template (Ready to Hand to an Implementor)

```text
Ambil MP-R1-WP09.5 di Mind Place.
Baca AGENTS.md, docs/security/mp-adr-019-capture-parity-claude-gemini.md,
docs/implementation-plan/2026-12-15-mp-r1-wp09-5-capture-parity-brief.md,
dan docs/implementation-plan/2026-11-27-release-1-2-work-packages.md (baris MP-R1-WP09.5 dan §7).
Pastikan MP-ADR-019 sudah berstatus ACCEPTED oleh owner sebelum merge (boleh mulai implementasi Draft lebih dulu jika owner sudah menyetujui D1–D7 di chat).
Claim di Notion (Status=Claimed, Claim Owner, locks: capture-parity, capture-claude, capture-gemini, extension-manifest).
Basis branch: integration/r1-curation (bukan main). Buka PR Draft dengan base itu dan biarkan Draft.
Jangan tandai Ready dan jangan dispatch qualification 100K.
Jalankan semua verifikasi Cloud Gate di brief dan laporkan PASS/FAIL/NOT_RUN apa adanya.
Minta independent review read-only (Claude Sonnet 5.5, effort High) pada exact head SHA.
Implementor tidak merge.
```
