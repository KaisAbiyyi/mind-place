# MP-ADR-019: Browser capture parity for Claude and Gemini (manual scroll, per-provider opt-in auto-save, and safe attachments)

- **Status:** **ACCEPTED by the owner (2026-12-16)** — D1–D5 and D7 accepted 2026-12-15; D6 (user verbatim `plain`, assistant escaped `markdown` with verbatim fenced code/Mermaid/HTML, matching PR #296) and full ADR accepted 2026-12-16.
- **Author:** Antigravity · Gemini 4 Neon (planner-class, 2026-12-15).
- **Work package:** `MP-R1-WP09.5` (absorbs `MP-PAR-03`).
- **Implementation brief:** [2026-12-15-mp-r1-wp09-5-capture-parity-brief.md](../implementation-plan/2026-12-15-mp-r1-wp09-5-capture-parity-brief.md).
- **Amends:**
  - `AGENTS.md` ("Automatic saving is opt-in and may inspect only the loaded ChatGPT DOM...")
  - `docs/implementation-plan/phase-7e-provider-integration.md` (capability matrix and optional origin invariant)
  - `extension/README.md` (capture boundary and provider adapters)
  - `scripts/verify-repo.mjs` and `scripts/tauri.mjs` (manifest `optional_host_permissions` allow-list)
  - `crates/archive-core/src/store.rs` (`validate_live_capture` and `validate_stored_capture` live `automatic-dom` admission for `claude` and `gemini`)

---

## 1. Context

When Phase 7 (`MP-7A`–`MP-7E`, October 2026) added Claude (`claude.ai`) and Gemini (`gemini.google.com`) browser capture adapters alongside ChatGPT (`chatgpt.com`), only ChatGPT was granted:

1. **Bounded manual history scrolling** (`manualHistory: true`) during an explicit Save job;
2. **Opt-in automatic loaded-DOM saving** (`automaticLoadedDom: true`, backed by `optional_host_permissions: ["https://chatgpt.com/*"]`);
3. **Safe attachment capture** (URL references, inline raster `data:image/*` copy within strict byte caps, and explicit `unavailable_reason` records).

Claude and Gemini remained **manual loaded-DOM only** (`manualHistory: false`, `automaticLoadedDom: false`, `attachments: []`), enforced across:

- `AGENTS.md` (ChatGPT-only automatic-saving rule),
- `extension/manifest.json` (`optional_host_permissions: ["https://chatgpt.com/*"]`),
- `scripts/verify-repo.mjs` line 44 and `scripts/tauri.mjs` line 58,
- `crates/archive-core/src/store.rs` lines 397, 415, 444 (`validate_live_capture` and `validate_stored_capture` reject `"automatic-dom"` for `claude` and `gemini`),
- `test/extension-manifest.test.mjs`, `test/provider-integration.test.mjs`, `test/tunnel-package.test.mjs`, and Rust capture-host/archive-core tests.

Because Mind Place targets full cross-provider parity across ChatGPT, Claude, and Gemini in Release 1, the owner requested **`MP-R1-WP09.5`** on 2026-12-15 to bring Claude and Gemini browser capture up to parity with ChatGPT before the Release 1 candidate (`MP-R1-WP10`).

---

## 2. Decision

Extend ChatGPT's bounded capture guarantees to **Claude (`https://claude.ai`)** and **Gemini (`https://gemini.google.com`)** without weakening any security, privacy, minimal-permission, or raw-evidence invariant.

### D1. Per-provider optional host permissions (never bundled, never unconditional)

- `extension/manifest.json` keeps required `permissions` strictly equal to:
  ```json
  ["activeTab", "scripting", "nativeMessaging", "storage"]
  ```
- Unconditional `host_permissions` and static `content_scripts` remain **strictly forbidden** and rejected by `scripts/verify-repo.mjs` and `scripts/tauri.mjs`.
- `optional_host_permissions` is expanded from `["https://chatgpt.com/*"]` to the exact three-origin allow-list:
  ```json
  [
    "https://chatgpt.com/*",
    "https://claude.ai/*",
    "https://gemini.google.com/*"
  ]
  ```
- **Per-provider opt-in isolation:** automatic saving is **OFF by default** for every provider independently (`chatgpt`, `claude`, `gemini`).
  - Enabling automatic saving for one provider requests **only that provider's origin** inside the user gesture (`chrome.permissions.request({ origins: [providerOrigin] })`) and registers **only that provider's dynamic content script**.
  - Disabling automatic saving for one provider unregisters only that provider's script, notifies only that provider's tabs, and revokes only that provider's optional origin permission (`chrome.permissions.remove({ origins: [providerOrigin] })`).
  - Existing users upgrading from `extension 1.3.1` with legacy `automaticSavingEnabled: true` migrate strictly to `{ chatgpt: true, claude: false, gemini: false }`. Upgrade must **never** silently enable or request permissions for Claude or Gemini.

### D2. Zero-scroll automatic saving invariant (unchanged across all three providers)

- Opt-in automatic saving for ChatGPT, Claude, and Gemini may inspect **only the currently rendered DOM** inside an explicitly matched, regular (non-incognito), non-temporary/private conversation tab in the top frame (`frameId === 0`).
- Automatic observers must **never** scroll, modify scroll offsets or `scroll-behavior`, load older history, call provider APIs, download remote media, or keep a persistent native messaging host process open.
- Automatic saving pauses automatically whenever a manual history-loading job (`__mindPlaceManualScroll`) is active in that tab.
- Every automatic capture records `capture_method: "automatic-dom"` and `completeness: "partial"` as a new immutable revision; a smaller automatic window never deletes or overwrites earlier larger manual revisions.

### D3. Bounded manual history scrolling for Claude and Gemini

- Manual history scrolling is allowed **only** when triggered by an explicit popup **Save this conversation** action with the **Load older messages by scrolling** option checked.
- Every provider's manual scroll job must enforce the same bounded execution contract as ChatGPT:
  - Hard time budget: max `180_000 ms` (3 minutes); hard step limit: max `2,000` steps; hard message limit: `10,000` messages; hard payload limit: `31 MiB` serialized capture JSON.
  - Visible on-page floating control (`[data-mind-place-capture]`, excluded from scraping) plus popup controls exposing **Stop & save** (keeps collected history so far) and **Cancel** (sends nothing).
  - Exact official HTTPS conversation URL, non-incognito state, and non-temporary/private UI markers are re-verified on every collection step and immediately before native submission.
  - Original scroll offset and `scroll-behavior` are restored in `finally` if the tab stays on the same conversation.
  - Output always carries `capture_method: "manual-dom"`, `completeness: "partial"`, and explicit warnings (reaching a scroll boundary never certifies full remote history, unseen branches, or remote attachments).

### D4. Safe attachment capture boundary for Claude and Gemini

- Claude and Gemini adapters extract rendered attachments (images, audio/video elements, downloadable file links, and provider uploaded-file / artifact chips inside visible message turns) under the exact same safety rules as ChatGPT:
  - **No remote fetching:** Mind Place never fetches `https://`, `http://`, or `blob:` URLs during capture and never calls provider APIs.
  - **Bounds:** max `16` attachments per message, max `120` total attachments per capture, max `8 MiB` per inline raster image, max `16 MiB` total inline media bytes across all collected windows, max `1,024` bytes for extension-emitted `source_url` (independently bounded by native validation).
  - **Inline raster allow-list:** only valid base64 `data:image/png`, `data:image/jpeg`, `data:image/gif`, and `data:image/webp` are copied into `data_url` (verified again by magic bytes in `archive-core`). `data:image/svg+xml`, `data:text/html`, and all other inline schemes are rejected with an honest `unavailable_reason`.
  - **Honest unavailability:** `blob:` URLs, uploaded document/file cards, and artifact chips without a safe readable `https://` URL are preserved as attachment metadata (`id`, `name`, `mime_type`, `unavailable_reason`) rather than dropped silently or fabricated.
  - **Exclusions:** UI chrome, avatars/icons outside authored message content, `[contenteditable="true"]`, sidebars, and thinking/reasoning blocks are excluded. Never emit `asset_path` from browser code.

### D5. Native and encrypted-vault admission

- `crates/archive-core/src/store.rs` (`validate_live_capture` and `validate_stored_capture`) permits `"automatic-dom"` alongside `"manual-dom"` for `"claude"` and `"gemini"`, matching `"chatgpt"`.
- `"generic"` continues to reject both `"manual-dom"` and `"automatic-dom"`.
- Historical imports (`validate_historical_capture`) continue to reject `"manual-dom"` and `"automatic-dom"`.
- Encrypted-vault installations continue to route browser captures exclusively through authenticated desktop IPC (`crates/capture-host/src/lib.rs` → `crates/index-core/src/vault_archive.rs`), failing closed when locked without legacy fallback.

### D6. Claude and Gemini message text format (ACCEPTED 2026-12-16)

- Today `claude.mjs` originally emitted `format: "plain"` while `chatgpt.mjs` and `gemini.mjs` emitted `format: "markdown"`.
- **Owner decision (accepted 2026-12-16, matching PR #296):** store the **user's** messages verbatim as `format: "plain"`, and render **assistant** answers as **escaped `format: "markdown"`** — escaping prose Markdown/HTML characters so literal HTML/Markdown stays literal, preserving code/Mermaid/HTML/SVG blocks verbatim inside adaptive fences, and emitting explicit placeholders (`[Diagram]`, `[Embedded content]`, `[Artifact: ...]`) for non-readable visual embeds. Existing stored snapshots remain valid and immutable.

---

## 3. Security & Privacy Review Criteria (IR Required)

Because this ADR expands `optional_host_permissions` and native live-capture method admission, `MP-R1-WP09.5` requires **independent read-only review (Sonnet-class, effort High)** on the exact head SHA before integration into `integration/r1-curation`, verifying:

1. No unconditional `host_permissions`, no manifest `content_scripts`, and required `permissions` unchanged.
2. Per-provider permission grant/revoke isolation (granting Claude never grants Gemini or ChatGPT; revoking one never leaves its script registered or breaks another).
3. Legacy `automaticSavingEnabled: true` upgrade migrates ChatGPT only.
4. Zero scroll / zero style mutation in all three automatic observers.
5. `executeScript` serialization safety (no broken external module references inside serialized page functions).
6. Fail-closed identity, incognito, temporary/private chat, cross-provider spoofing, and locked-vault IPC denial.
7. Inline media allow-list (no SVG/HTML `data:` URLs, no `asset_path` from browser, byte/count caps enforced both per-window and across manual scroll accumulation).

---

## 4. Companion Updates Required Upon Acceptance

Once the owner accepts this ADR, the implementing PR for `MP-R1-WP09.5` updates:

1. `AGENTS.md` — amend the "Automatic saving is opt-in..." bullet to cover ChatGPT, Claude, and Gemini per-provider opt-in loaded-DOM saving (still zero scrolling, minimal optional host permissions).
2. `scripts/verify-repo.mjs` and `scripts/tauri.mjs` — update exact `optional_host_permissions` allow-list to the three official origins (`chatgpt.com`, `claude.ai`, `gemini.google.com`).
3. `extension/README.md` — document per-provider opt-in automatic saving, manual scrolling, and attachments for all three providers.
4. `docs/implementation-plan/phase-7e-provider-integration.md` — update the capability matrix and invariant #1.
5. `docs/security/mp-adr-019-capture-parity-claude-gemini.md` — mark `Status: ACCEPTED by the owner (YYYY-MM-DD)`.

---

## 5. Owner Decisions (ACCEPTED 2026-12-16)

| ID | Decision | Status |
| --- | --- | --- |
| **D1** | Per-provider optional host permissions (`chatgpt.com`, `claude.ai`, `gemini.google.com`) with independent OFF-by-default toggles | **ACCEPTED (2026-12-15)** |
| **D2** | Zero-scroll loaded-DOM automatic saving for Claude and Gemini | **ACCEPTED (2026-12-15)** |
| **D3** | Bounded manual history scrolling (3 min / 2,000 steps / Stop & save / Cancel) for Claude and Gemini | **ACCEPTED (2026-12-15)** |
| **D4** | Safe attachment capture (refs + safe inline raster ≤ 8/16 MiB + honest `unavailable_reason`, zero remote fetch) for Claude and Gemini | **ACCEPTED (2026-12-15)** |
| **D5** | Native `archive-core` admission of `"automatic-dom"` for `claude` and `gemini` (legacy + encrypted vault) | **ACCEPTED (2026-12-15)** |
| **D6** | User messages verbatim `plain`; assistant answers escaped `markdown` with verbatim fenced code/Mermaid/HTML (PR #296 design) | **ACCEPTED (2026-12-16)** |
| **D7** | Gate `MP-R1-WP10` (Release 1 candidate) on `MP-R1-WP09.5` | **ACCEPTED (2026-12-15)** |
