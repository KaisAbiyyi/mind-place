# MP-UI2 Full Migration Plan (Post-WP08 Checkpoint)

**Date:** 2026-12-06  
**Base branch:** `integration/r1-curation`  
**Owner decision:** Defer `MP-R1-WP08` Gate L Gemini re-test until full UI2 migration and cutover are complete, so owner qualification runs in one consistent UI2 experience without classic-vs-preview friction.  
**Authorities:**
- `docs/ui/UI-PRINCIPLES.md`
- `docs/ui/MP-UI2-redesign-migration-plan.md`
- `docs/ui/MP-UI2-placement-matrix.md`
- `docs/ui/MP-UI2-01-backend-capability-audit.md`
- `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`)

---

## 1. Current State Inventory

| Destination / Layer | WP ID | Status on `integration/r1-curation` | Remaining Work / Blocker |
| --- | --- | --- | --- |
| Foundation (i18n, ui-kit, shell) | `MP-UI2-00..04` | Done (PR #253 fixed sidebar & sign-in toast **merged**) | Resolve 4 minor PR #253 review items in Phase 0; fix `Ctrl+R` reload-while-unlocked bug before cutover |
| `/connections` | `MP-UI2-09`, `WP08` | Done (PR #252 Gemini `/register` **merged**) | Gate L Gemini re-test deferred until after cutover |
| `/constellation` | `MP-R1-WP07` (`UI2-07`) | Done (map, list, review staged, aside) | Wire `G2` ("Chats behind this") and Settings map display name (`MAPNAMES`) |
| `/archive` | `MP-UI2-06` | Draft PR #215 (targets `main`, Import disabled) | Rebase/retarget to `integration/r1-curation` + wire `G6` native import picker & 3-step Import dialog |
| `/memory` | `MP-UI2-05` | Pending (classic: `memory-inspector.ts`, `memory-entity-lenses.ts`) | Needs `G2` (`MP-UI2-BG-02`) for "Chats behind this" |
| `/sources` | `MP-UI2-08` | Pending (classic: `files-vault-workspace.ts`, `document-roots.ts`) | Needs `G3` (`MP-UI2-BG-03`) native folder/file picker |
| `/settings` | `MP-UI2-10` | Pending (classic: `settings-workspace.ts`, `health-workspace.ts`) | No backend blocker (PIN, backup/restore, diagnostics commands already exist) |
| `/home` & `Ctrl+K` Search | `MP-UI2-11` | Pending (classic: `onboarding-workspace.ts`, `search-workspace.ts`) | Depends on Phases 1–2 so deep-links target live UI2 pages |
| Cutover & Classic Removal | `MP-UI2-12` | Hard Cutover in Draft PR (soft cutover merged in `3ec310dc`; classic UI, feature flag and "Open classic interface" removed; UI2 is the only interface) | Full visual, a11y, parity, and owner qualification gate |

---

## 2. Execution Phases & Parallelization Map

### Phase 0 — Base Stabilization, PR #253 Minor Polish & Backend Gap Unblock
Goal: Fix CI noise, resolve the 4 minor items from PR #253 review, and land the three small Tauri backend commands so UI2 pages ship complete without disabled buttons or temporary workarounds.

1. **Fix `CodeQL rust` failure** on `integration/r1-curation` so CI signal stays clean across all migration PRs.
2. **Resolve PR #253 minor review items (`src/ui2/shell/`, `src/ui2/ui-kit/primitives.css`, `test/ui2-shell.test.ts`):**
   - **Active `/connections` edge case:** Hide the floating sign-in toast while on `/connections` (avoiding duplicate polling alongside `remote.ts`), or wire `onReview` so clicking it on `/connections` always expands `<details>` and scrolls/focuses `[data-remote-focus='waiting']`.
   - **Copy separator parity:** Add an explicit `·` separator (or spacing) between the message span and the `Review`/`Tinjau` action span in `src/ui2/shell/sign-in-toast.ts` so DOM text matches the Design Gap Ledger (no `"allow itReview"` concatenation).
   - **Modal & button polish:** Close `searchDialog` if open when clicking the sign-in toast; explicitly reset button border (`border: 0`) on `.ui2-toast-floating` so WebView2 never renders a default native border.
   - **Fast unit test:** Pass a short `intervalMs` in `test/ui2-shell.test.ts` for the sign-in toast test instead of 3× `delay(2100)`.
3. **`G6` — Native Import Selection Picker (`src-tauri/src/import_commands.rs`, `src-tauri/src/main.rs`):**
   - Add a scoped native file/folder picker command that mints a backend selection grant (`grant_selection`) for `inspect_import_source` / `start_import`.
   - Desktop-only, owner unlocked lease required, never exposed to MCP, unchanged CSP.
4. **`G3` (`MP-UI2-BG-03`) — Native Sources Picker (`src-tauri/src/main.rs`):**
   - Add a scoped native folder/file picker command feeding into existing `stage_document_root(path)` (`Stage -> Approve -> Index`, revoke semantics unchanged).
5. **`G2` (`MP-UI2-BG-02`) — Memory-to-Source-Chats Resolution (`crates/state-core/src/memory_inspection.rs`, `src-tauri/src/main.rs`):**
   - Resolve opaque `{ source_ref, evidence_kind }` into bounded archive conversation/excerpt metadata.
   - Redacted/forgotten sources must remain indistinguishable from unknown references (probe-resistant).

> **Lock note:** `G6`, `G3`, and `G2` all touch `src-tauri/src/main.rs`. Sequence them or land them in one tightly scoped backend-gaps stack so there are no cascading rebase conflicts. The PR #253 minor polish is frontend-only and can run in parallel with the Rust backend gaps.

### Phase 1 — Archive + Working Import (`MP-UI2-06`)
1. Rebase and retarget **PR #215** from `main` to `integration/r1-curation`. Resolve additive overlaps in `src/ui2/shell/pages.ts`, `src/ui2/shell/entry.ts`, and EN/ID i18n catalogs with `MP-R1-WP07`.
2. Replace the disabled Import button with the **3-step Import dialog** backed by `G6` (`ChatGPT`, `Claude`, `Gemini` catalog strings from `MP-R1-WP01`) plus the encrypted-vault notice.
3. Re-run `scripts/ui2-archive-visual.mjs`, `npm run verify:repo`, `npm run typecheck`, and `npm run test:web`.

### Phase 2 — Core Workspaces in Parallel (`MP-UI2-05`, `MP-UI2-08`, `MP-UI2-10`)
Each track owns its own directory under `src/ui2/` and can run concurrently (additive registration in `pages.ts` / `entry.ts` / i18n resolved cleanly at merge):

- **Track A — `MP-UI2-05` Memory (`src/ui2/memory/`):**
  - Replace `memory-inspector.ts` and `memory-entity-lenses.ts`.
  - Curated memory list, detail view, history/as-of state inside collapsed `Advanced`, and "Chats behind this" wired to `G2` (hidden when no mapping exists; never guesses).
  - Also wire `G2` into `/constellation` node aside.
- **Track B — `MP-UI2-08` Sources (`src/ui2/sources/`):**
  - Replace `files-vault-workspace.ts` and `document-roots.ts`.
  - Add folder/file via `G3`, per-folder index status, pause/resume indexing, and two-step revoke confirmation.
- **Track C — `MP-UI2-10` Settings & Health (`src/ui2/settings/`):**
  - Replace `settings-workspace.ts` and `health-workspace.ts`.
  - Security/PIN & lock controls, atomic backup/restore (`MP-9E`), language (EN/ID), theme/density/reduced motion, Constellation display name (`MAPNAMES`), and diagnostics inside collapsed `Technical details`.

### Phase 3 — Home & Global Search `Ctrl+K` (`MP-UI2-11`)
Depends on Phases 1 and 2 so every shortcut and search result routes to a live UI2 page:
1. **Home (`src/ui2/home/`):** Archive & memory overview, quick actions (Import, Connections), and first-run onboarding state (replaces `onboarding-workspace.ts` & `knowledge-os.ts`).
2. **Global Search (`Ctrl+K`):** Replace the placeholder dialog in `src/ui2/shell/shell.ts` with cross-workspace search across Archive, Memory, Constellation, and Sources (replaces `search-workspace.ts`). Enforce focus trap, keyboard navigation, and epoch-fenced invoke.

### Phase 4 — Hardening, Default Cutover & Classic Cleanup (`MP-UI2-12`)
1. **Fix `Ctrl+R` reload-while-unlocked bug** (`src/app.ts` / lock state sync with Tauri backend) so reloading an unlocked window never falsely rejects a valid PIN.
2. **Soft Cutover (UI2 default-on):** Flip `src/ui2/shell/feature-flag.ts` so UI2 is the default shell while keeping a temporary "Switch to classic" escape hatch during owner qualification.
3. **Full Qualification Gate:**
   - Visual regression across all 7 destinations (`light`/`dark` x `en`/`id` x `wide`/`laptop`/`narrow`).
   - Keyboard-only a11y pass + real WebView2/DPI walkthrough.
   - Parity audit against `docs/ui/MP-UI2-placement-matrix.md` and `docs/ui/MP-UI-09-feature-coverage-matrix.md`.
4. **Hard Cutover (separate cleanup PR after owner sign-off; owner decided to proceed 2026-12-06, Draft PR from `work/mp-ui2-12/hard-cutover`):**
   - Remove the classic fallback flag and delete retired classic modules (`src/*-workspace.ts/css`, `src/ui-shell.*`, `src/ui-primitives.*`, `src/ui-tokens.css`, `src/knowledge-os.*`, `src/memory-inspector.*`, `src/memory-entity-lenses.*`, `src/conversation-archive.*`).
   - Run full `npm run verify:repo`, `npm run typecheck`, `npm run test:web`, `npm run build:web`, and Tauri build check.

---

## 3. Non-Negotiable Invariants (Every UI2 PR)

- **Epoch fencing & lock safety:** Every native call goes through `fenceUi2EpochInvoke`; leaving a destination calls `destroyLivePage()`; Lock destroys the shell and all active timers/state.
- **Zero raw IDs in default view:** No `src:v1:`, `request:v1:`, hashes, or internal keys outside collapsed `Technical details` (must be asserted in unit tests).
- **Bilingual parity:** Every string added in both `en` and `id` catalogs; zero raw strings (`npm run verify:repo` UI2 lint must pass).
- **Design discipline:** Tokens and primitives from `src/ui2/ui-kit/` only; any capability not drawn in `wireframe-v1.html` must be logged in a `design-gap-ledger.md` with visual evidence screenshots.
- **Governance:** Open as **Draft PR** targeting `integration/r1-curation`; do not mark Ready or merge (owner merges manually).
