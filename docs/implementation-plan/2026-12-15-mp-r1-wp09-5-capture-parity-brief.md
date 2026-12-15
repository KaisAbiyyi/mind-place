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
| **Native archive & vault validation** | `crates/archive-core/src/store.rs:396-418,444-446`, `crates/archive-core/tests/validation_boundaries.rs:306`, `crates/capture-host/tests/{adapter_regression,claude_adapter,provider_integration}.rs`, `crates/index-core/src/vault_archive.rs:730-951`, `crates/index-core/tests/vault_capture_encrypted.rs`, `src-tauri/src/native_capture_ipc.rs:549-556` | `validate_live_capture` and `validate_stored_capture` reject `"automatic-dom"` for `claude` and `gemini`. In addition, verified on `08ae9e0`: (1) `VaultCaptureStore::save_internal_with_checkpoint` does **not** yet extract inline `data_url` images into encrypted `ContentKind::Asset` blobs + `asset_path` (while `src/ui2/chats/thread.ts:29,57` only renders images from `asset_path`), and (2) `native_capture_ipc.rs:553` commits `writer.save(capture)` without refreshing the derived FTS5 search index (`sync_vault_with_check`). |
| **Claude & Gemini adapters** | `extension/providers/claude.mjs`, `extension/providers/gemini.mjs`, `extension/providers/capability-matrix.mjs` | `manualHistory: false`, `automaticLoadedDom: false`, `control: () => false`, `finish: () => {}`, `automatic: null`, `attachments: []`, positional fallback IDs (`rendered-N` / `position-N`). |
| **Automatic coordinator & observers** | `extension/automatic.mjs`, `extension/auto-observer.js`, plus new `extension/auto-observer-claude.js` & `extension/auto-observer-gemini.js` | Single global `automaticSavingEnabled` boolean and `AUTO_ORIGINS` requests/revokes all automatic origins together. `auto-observer.js` hardcodes ChatGPT selectors. |
| **Popup & worker UI** | `extension/popup.html`, `extension/popup.mjs`, `extension/worker.mjs` | Single auto-save checkbox mentioning ChatGPT only; manual-scroll checkbox says `(Gemini/Claude: loaded only)`. `worker.mjs` already supports provider-agnostic bounded jobs (`capture`, `control`, `finish`, `capture-progress`). |
| **Desktop Connections copy** | `src/ui2/i18n/catalog-en.ts:442-445`, `src/ui2/i18n/catalog-id.ts:444-447` | `conn.p.claude` and `conn.p.gemini` omit optional automatic saving wording. |
| **Automated verification scripts & JS tests** | `scripts/verify-automatic.mjs`, `test/{automatic-saving,automatic-popup,capture-adapters,claude-adapter,extension-manifest,extension-popup,extension-scroll,gemini-capture,provider-integration}.test.mjs` | Pin ChatGPT-only automatic saving and `manualHistory: false` / `automaticLoadedDom: false` for Claude and Gemini. |

---

## Execution Slices

Implementors may land `MP-R1-WP09.5` as **one clean stacked PR** (with one commit per slice) or **5 sequential Draft PRs** into `integration/r1-curation`. Keep each slice self-contained and passing all cheap checks.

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

### Part E — Encrypted-Vault Asset Persistence & Post-Capture Search Index Sync (From-Scratch Capture → Curate Flow)

**Why this slice is required (owner Gate L direction, 2026-12-15; verified in code on `08ae9e0`).**
The owner's end-to-end Gate L will start **from scratch** on a fresh encrypted vault using a real subset of the owner's chats: **capture chats first → immediately curate from those captured chats → publish → continue to remote read (`WP09`) and R1 acceptance (`WP10`)**. Two concrete gaps in `08ae9e0` would break that from-scratch experience if left unfixed:

1. **Encrypted-vault inline image asset extraction (`crates/index-core/src/vault_archive.rs`):**
   - Today `ArchiveStore::save()` (`crates/archive-core/src/store.rs:925-955`) takes `a.data_url.take()`, verifies raster magic bytes + 8/16 MiB caps, stores the image asset, and sets `a.asset_path = Some(name)`. The UI2 reader (`src/ui2/chats/thread.ts:29,57`) only displays captured images via `invoke("get_asset", { id, assetPath: attachment.asset_path })`.
   - `VaultCaptureStore::save_internal_with_checkpoint()` (`crates/index-core/src/vault_archive.rs:730-951`) currently serializes `capture` directly without extracting `data_url` into encrypted `ContentKind::Asset` blobs or populating `asset_path`.
   - **Fix:** For live captures (`!migration`), mirror `ArchiveStore::save()` inside `VaultCaptureStore::save_internal_with_checkpoint()`: decode and magic-byte-verify safe raster `data_url` attachments (PNG/JPEG/GIF/WebP, ≤ 8 MiB per image, ≤ 16 MiB total), write each encrypted blob under `ContentKind::Asset` (consistent with `VaultCaptureStore::asset()` at line 1158), clear `a.data_url`, and set `a.asset_path = Some(name)`. Preserve immutable raw evidence and lock ordering (`VaultWriterFence::privacy` → `VaultWriterFence::writer`, lease revalidation before commit). Note: keep offline legacy migration (`migration == true`) byte-exact as documented.
2. **Incremental search-index sync on live browser capture (`src-tauri/src/native_capture_ipc.rs`):**
   - Today `native_capture_ipc.rs:553` calls `writer.save(capture)` and returns immediately without refreshing the derived FTS5 search index (`index.sqlite3`). A freshly captured chat therefore returns 0 hits in `memory_search` and `curation-kit find` until the user manually triggers Rebuild search.
   - **Fix:** Immediately after `writer.save(capture)` commits (when `!receipt.unchanged`), run incremental `sync_vault_with_check` under the active unlock lease (revalidating the lease so Lock still cancels cleanly). If index sync fails or is interrupted by Lock, **do not fail or roll back the already-committed raw capture receipt** — log/surface metadata-only status so the raw capture stays durable and can be rebuilt later.
3. **Automated end-to-end rehearsal test (Capture → Search → Curate → Publish):**
   - Add a synthetic encrypted-vault integration test proving the exact from-scratch chain: fresh encrypted vault → live capture for ChatGPT, Claude, and Gemini (including a safe inline PNG attachment and `automatic-dom` revision) → `get_asset` returns the decrypted PNG → immediate `memory_search` finds all three providers with **no manual rebuild** → `topic_propose` + staged curated notes + `publish_generation` succeed on those captured chats.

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

### 3. Local Qualification (`L`) — Owner From-Scratch Real-Data End-to-End Runbook

**Owner direction (2026-12-15):** Gate L starts **truly from scratch** on a fresh encrypted Mind Place vault using **a real subset of the owner's own chats**, flowing continuously across **Capture (`WP09.5`) → Curate (`WP05A`/`WP06`) → Remote Read (`WP09`) → R1 Candidate (`WP10`)**. Because `claude.ai` and `gemini.google.com` DOM selectors were last verified live on 2026-10-24, Stage 1 also verifies current live DOM compatibility.

> **Mandatory Real-Data Privacy Rule for Gate L Evidence:**
> Never paste real chat transcripts, real conversation titles, real personal details, real credentials, or unredacted screenshots of real chats into GitHub PR comments, commits, Notion pages, or tracked files (`AGENTS.md`). Record only counts, PASS/FAIL statuses, opaque/redacted IDs, and results from the dedicated synthetic canary chat.

#### Stage 0 — Clean Start (From Scratch)
1. Initialize a **fresh, empty encrypted Mind Place vault** (strict unlock) on Windows x64 and unlock it.
2. Reload the unpacked extension (`1.4.0`) in Chrome/Edge/Brave and register the browser in Mind Place → Connections.
3. Confirm all three automatic-saving toggles (`ChatGPT`, `Claude`, `Gemini`) start **OFF** and `chrome://extensions` shows zero granted site access.

#### Stage 1 — Capture Real Chats (`WP09.5`)
1. **Per-provider permission isolation:**
   - Enable **Claude** automatic saving → confirm browser prompt asks **only** for `claude.ai`; verify `chatgpt.com` and `gemini.google.com` remain unpermitted and do not auto-save.
   - Disable **Claude** → confirm `claude.ai` permission is revoked. Repeat for **Gemini** (`gemini.google.com`).
2. **Real-chat manual scroll & attachments (ChatGPT, Claude, Gemini):**
   - Open a few real conversations (including at least one long multi-screen conversation and at least one conversation with an image and a file/artifact chip on Claude and Gemini).
   - Run **Save this conversation** with **Load older messages by scrolling** checked → verify upward sweep, floating progress overlay, scroll offset restoration, saved message count > initially visible viewport, and test **Stop & save** + **Cancel**.
   - Open the captured chats in the Mind Place UI2 reader → verify safe inline raster images render cleanly via encrypted `get_asset` (or honest `source_url` / `unavailable_reason`), zero CSP violations, and zero remote fetches during capture.
3. **Real-chat opt-in automatic saving (Claude & Gemini):**
   - Enable auto-save for Claude (then Gemini), send a new turn in a regular saved chat → confirm automatic save creates a new immutable revision without moving scroll offset and deduplicates unchanged state.
   - Switch tabs/chats → confirm zero stale-DOM leakage across conversations.
   - Open a Temporary / Incognito chat → confirm refused, nothing saved.
4. **Synthetic Secret-Shield canary chat (keep real secrets out of tests):**
   - Capture (or import) one small **synthetic canary chat** containing fake secret tokens (matching the `WP09` runbook test patterns) alongside the real captured chats so Secret-Shield masking is proven without ever using real credentials.
5. **Encrypted vault & Lock fail-closed:**
   - Lock Mind Place → trigger manual save and automatic save → confirm both fail closed with an honest error and **zero** legacy plaintext writes. Unlock Mind Place again.

#### Stage 2 — Curate Directly from the Captured Chats (`WP05A` + `WP06`)
1. **Immediate searchability:** without clicking manual Rebuild search, run local `memory_search` / `curation-kit find` for terms from the real chats just captured in Stage 1 → confirm the newly captured chats appear immediately.
2. **Propose & stage:** using the local curation agent kit (`find` → `propose` → `plan --proposal` → `submit`) with a local `read` key (no per-topic grant), propose a real topic from a subset of the captured chats (plus the canary chat if testing WP09 masking in the same run) and submit curated notes + links.
3. **Owner review & publish:** open Mind Place UI review screen → inspect proposed topic, chats, and staged notes → click **Publish package** → verify published nodes, links, and evidence drill-down in **Constellation**.

#### Stage 3 — Continue to Remote Read (`WP09`) & R1 Acceptance (`WP10`)
1. Start the remote gateway (Tailscale Funnel + OAuth) and connect hosted **Claude (`claude.ai`)** and **Gemini app**.
2. Grant the remote client **only a subset** of the real captured chats (leave at least one real captured chat **ungranted** to prove cross-chat isolation) plus the synthetic canary chat.
3. Verify on both hosted Claude and Gemini:
   - Exact 6 cloud tools exposed; local-only and write tools refused;
   - `curated_topics` / `topic_index` / `curated_node` / `curated_edges` read published curated notes from Stage 2 with Secret-Shield masking verified on the canary;
   - Grant-scoped `memory_search` / `memory_fetch` returns masked hits only from granted chats (`revision` and `> 64 KiB` refused);
   - **Ungranted real chats are 100% invisible** through curated notes, search, and direct fetch by ID;
   - **Revoke** client/grant and **Lock** Mind Place immediately cut remote access cleanly.
4. Carry the frozen SHA forward into **`MP-R1-WP10`** batched qualification and final R1 acceptance.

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
