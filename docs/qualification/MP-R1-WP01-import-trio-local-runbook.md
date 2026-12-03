# MP-R1-WP01 · Import trio — local runbook (absorbs MP-IMPORT-L1)

Owner-run, on Windows x64, on **real** exports, into a **disposable** archive or disposable encrypted vault. Agents never run this on real exports, never see the exports, and never touch or store PINs/vault keys. Until the owner reports a result via the filled evidence template, the local gate of MP-R1-WP01 (`MP-IMPORT-L1`) is `NOT_RUN`.

- **Versi Bahasa Indonesia (runbook lengkap):** [`MP-R1-WP01-import-trio-local-runbook.id.md`](MP-R1-WP01-import-trio-local-runbook.id.md)
- **Step-by-step owner guide (simple Indonesian):** [`MP-IMPORT-L1-panduan-owner.id.md`](MP-IMPORT-L1-panduan-owner.id.md)
- **Clean, content-free evidence template:** [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md)

## What this proves and what it does not

- Proves, for your own exports: the documented layouts are found, every record is preserved as raw evidence whose bytes match their SHA-256 identity (`raw_hash_mismatch=0` in vault mode; filename hash equality in legacy plaintext mode), the projection counts add up, a second run is idempotent (`already_complete=true`), and nothing touches your real archive.
- **Vault vs legacy execution:**
  - `import_trio_local_vault --vault` (in `mind-place-index`, feature `sqlcipher-preview`) exercises `VaultCaptureStore::import_authorized_source`, which is the same encrypted-vault import job the desktop app's `start_import` / `start_import_batch` commands run when an owner vault is present.
  - `import_trio_local` (in `mind-place-archive`, or `import_trio_local_vault` without `--vault`) exercises the legacy plaintext `ArchiveStore::import_authorized_source` job.
- **In-app picker (`G6`) vs Import dialog UI status:**
  - The native selection-grant picker `G6` (`pick_import_source` via `tauri-plugin-dialog`, Rust-only, zero webview dialog capability) and vault routing (`inspect_import_source`, `start_import`, `start_import_batch`, `cancel_import`) **have landed** in `src-tauri/src/import_commands.rs` (PR #228). The backend commands no longer fail closed with `E_IMPORT_SELECTION`.
  - **What is still missing on `integration/r1-curation`:** the frontend **Archive > Import** dialog UI is not built on this branch yet (deferred until PR #215 `MP-UI2-06` and the follow-up Import dialog PR; see `docs/implementation-plan/2026-11-29-mp-r1-wp01-phase2-vault-import-design.md` §11 and `docs/ui/evidence/mp-r1-wp01/design-gap-ledger.md`). Until that UI lands, the owner UI-dialog portion of L1 remains `NOT_RUN` (`BLOCKED` on missing frontend dialog). Do not substitute the older *"Import legacy archive"* or *"Import a generic transcript"* controls.
- Does not claim lossless import. Raw-only and partial outcomes are expected and honest (see "Reading the result").

## Before you start

1. Pull the exact commit/PR head you are qualifying and note its SHA: `git rev-parse HEAD`. Ensure `git status` is clean.
2. Download fresh exports (do not edit or unzip-and-rezip them):
   - ChatGPT: Settings → Data controls → Export data (a `.zip` by e-mail).
   - Gemini: Google Takeout → "My Activity", Gemini Apps only (a `.zip`).
   - Claude.ai: Settings → Privacy → Export data (a `.zip` by e-mail). Since 2026 the export can arrive **split**: a `manifest-*.json` plus one zip per category and part (`conversations-000.zip`, `projects-000.zip`, `memories-000.zip`, `frames-000.zip`, `claude_code_cloud-000.zip`, `light_metadata-000.zip`). In the CLI harness, run once per `conversations-NNN.zip` and once per `projects-NNN.zip` (each into a new run directory); the other categories are not import members. Note: in the desktop app (`choose_members`), a projects-only source (`projects-000.zip` or `projects.json` alone) is intentionally refused with `E_IMPORT_NO_MEMBERS`, whereas an extracted combined folder or multi-zip batch containing conversations succeeds. A memory export (`claude-memory-*.zip`, Markdown) is not the account export.
3. Put the exports in a local non-OneDrive folder outside the repository, for example `D:\mp-import-l1\exports\`, and create the parent directory first (`New-Item -ItemType Directory -Force -Path D:\mp-import-l1\exports`). Verify `D:\mp-import-l1` is not a reparse point / OneDrive directory (`(Get-Item D:\mp-import-l1).Attributes`).
4. Pick a **new** directory name for each run inside that existing parent directory, for example `D:\mp-import-l1\run-claude-vault-1`. The harness refuses a directory that is not empty, that is inside the export, or that is inside the real Mind Place data directory, and fails with OS `NotFound` (`code: 2`) if the parent directory does not exist yet.
5. Conditional Windows Antivirus note: **antivirus must not be turned off completely under any circumstances.** Do not exclude your real export folder or Rust `target` folder. Only if a run fails with a sharing violation (`EBUSY` / `EACCES`), you may temporarily exclude or pause scanning on `D:\mp-import-l1\` only, then remove that exclusion (`Get-MpPreference` clean), re-enable Real-time protection immediately, and record the AV status in your evidence.

## Run (one provider at a time)

Encrypted vault mode (Phase 2, recommended):

```powershell
cargo build --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault
```

*(The first build compiles SQLCipher and vendored OpenSSL and takes several minutes.)*

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\claude-export.zip D:\mp-import-l1\run-claude-vault-1
```

For a Claude 2026 split export, run the conversations part and projects part separately (each into its own new run directory):

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\conversations-000.zip D:\mp-import-l1\run-claude-conv-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\projects-000.zip D:\mp-import-l1\run-claude-proj-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault chatgpt D:\mp-import-l1\exports\chatgpt-export.zip D:\mp-import-l1\run-chatgpt-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault gemini D:\mp-import-l1\exports\takeout.zip D:\mp-import-l1\run-gemini-vault-1
```

The vault harness is the example `import_trio_local_vault` of `mind-place-index` (requires `--features sqlcipher-preview` and `--vault`); the plaintext harness below is `import_trio_local` of `mind-place-archive` (which refuses `--vault`). They have different names because examples of all workspace crates are built into the same `target\release\examples\` folder.

Legacy plaintext mode (Phase 1 reference, without `--vault`):

```powershell
cargo build --release -p mind-place-archive --example import_trio_local
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- claude D:\mp-import-l1\exports\claude-export.zip D:\mp-import-l1\run-claude-1
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- chatgpt D:\mp-import-l1\exports\chatgpt-export.zip D:\mp-import-l1\run-chatgpt-1
```

```powershell
cargo run --release -p mind-place-archive --example import_trio_local -- gemini D:\mp-import-l1\exports\takeout.zip D:\mp-import-l1\run-gemini-1
```

Repeat at least one provider with the **extracted folder** instead of the `.zip` (into a new empty run directory) to verify that a folder source produces matching counts and results, for example:

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\claude-extracted D:\mp-import-l1\run-claude-folder-vault-1
```

Each harness prints counts, member names of the export (for example `conversations.json`), content-free reason and warning categories, and `RESULT=PASS`, `BLOCKED`, or `FAIL`. It never prints titles, text, identifiers, or other file names.

## Reading the result

| Line | Mode | Expect |
| --- | --- | --- |
| `candidate_members` | Both | ChatGPT: `conversations.json` (or `conversations-NNN.json` shards). Gemini: `.html` file under a path component containing `gemini` (case-insensitive, e.g. `Takeout/My Activity/Gemini Apps/MyActivity.html`; localized folder names match when `gemini` appears). Claude: `conversations.json`, `conversations-NNN.json`, `projects.json`, or in a split export `projects/<id>.json` files (kind `ClaudeProjectFile`, one project per file, always raw-only; `projects` folder at source root or under one wrapper folder, and no ancestor may be `memories`, `frames`, `artifacts`, `claude_code_cloud`, or `light_metadata`; max `1000` members per job, above which the job fails with `E_MEMBERS`); **never** `user.json`, `users.json`, `login_history.json`, or anything under `memories/`, `frames/`, `artifacts/`, `claude_code_cloud/`, or `light_metadata/`. `RESULT=BLOCKED` means no candidate member was found: record only folder/structure names (never content or identity-bearing file names) and report. |
| `run=1` | Vault (`--vault`) | `already_complete=false resumed=false ... scanned = projected + raw_only + rejected + source_removed`, `index_sync=Synced` (or `NotRequested` if no sync ran). `rejected` should be `0` or very small; `source_removed` should be `0` on a fresh disposable run. |
| `run=1` | Legacy | `already_complete=false ... scanned = imported + deduplicated + raw_only + rejected`. `rejected` should be `0` or very small. |
| `run=2` | Both | `already_complete=true`, zero new items added, identical `scanned` / `projected` (or `imported`) / `raw_bytes_preserved` counts: re-import is idempotent. |
| `member_receipt` | Legacy only | `unpreserved_bytes` is small (array framing, whitespace, Takeout page chrome). A large value means records were not found where expected: report it. *(Note: `--vault` mode does not print `member_receipt`.)* |
| `vault_objects` / `index_stats` | Vault only | `raw_hash_mismatch=0`, `evidence_mismatch=0`, and `archive_mismatch=0` must all be `0`. `vault_conversations` equals `archive` objects (≤ `projected`). `index_stats` reports `sources`, `revisions`, `chunks`. |
| `raw_blobs` | Legacy only | `raw_blobs_hash_mismatch=0` must be `0`. |
| `raw_only_or_rejected_reasons` | Both | Vault prints `(from encrypted dispositions):`; legacy prints `(first N listed, M omitted):`. Claude projects are always raw-only; Claude conversations whose parent links fork are raw-only by design. ChatGPT branching DAGs without `current_node` or failing DAG checks are raw-only by design. |
| `Inconsistent ChatGPT DAG (rules: …)` | Both | Names every structural rule the conversation broke (content-free codes): `node-key-mismatch`, `parent-missing`, `no-root`, `multiple-roots`, `child-missing`, `child-parent-mismatch`, `child-listed-twice`, `child-not-listed` (also: nodes carry no `children` field), `unreachable-or-cyclic`. `unreachable-or-cyclic` is a consequence code (it also appears when a node is merely listed twice, and always with `no-root`); the other codes name the cause. The raw record is always kept. Report the code lines: they show which export structure changed. Exports in which **no** node lists any `children` (the 2026 ChatGPT shape) are **projected** when nothing else is wrong and the parent links form one tree without cycles. Expect the warning `Export nodes list no children; branch structure was derived from parent links` on most or all 2026 ChatGPT conversations: record its count, it is not unexpected. A mixed export (some parents list children, others leave one out) stays raw-only with its codes. `ChatGPT conversation mapping repeats a node key` means a duplicate node key: raw-only, nothing is resolved silently. A linear conversation without a usable `current_node` is `partial`. |
| `completeness` | Both | Gemini Takeout cards are always `partial` by design. Claude exports without parent links, or with thinking/tool blocks, or whose first parent is missing from the export, are `partial` by design (nothing is guessed). |
| `gemini_unread_time_line_shapes` | Both (`gemini`) | Masked shapes of time-like lines in Gemini cards that were not parsed (only shapes appearing `>= 3` times are printed individually; lower-frequency lines fold into `other`). Record any repeated masked shape line verbatim. |
| `lock_sentinels_removed=2` | Vault only | Confirms the harness removed both disposable `.mp9c-<hash>.privacy.lock` and `.mp9c-<hash>.import-jobs.lock` sentinels beside the run directory on exit. |
| error `E_PROVIDER_MISMATCH` | Both | The export belongs to the other provider (ChatGPT and Claude both use `conversations.json`). Nothing was published; rerun with the right provider into a **new** empty run directory. If you are sure the provider is right, report it: the layout differs from the documented one. |

## In-app UI verification (owner-only, separate from CLI harness)

When testing a build that includes the `Archive > Import` UI dialog (currently `NOT_RUN` / `BLOCKED` on `integration/r1-curation` `afe2045` until PR #215 and the Import dialog UI PR land), see **Langkah 10** of [`MP-IMPORT-L1-panduan-owner.id.md`](MP-IMPORT-L1-panduan-owner.id.md). Always enter your own PIN/vault secret directly in the app; never pass PINs to agents or CLI commands.

## Report back

Fill in [`MP-IMPORT-L1-template-bukti.md`](MP-IMPORT-L1-template-bukti.md) and paste **only** that sanitized template (and masked harness category lines if needed). Do not attach the exports, the run directories, conversation titles, message text, email addresses, or identity-bearing file names.

If you need to share structure for a parser bug, run the sanitizer first and review `RESIDUAL METADATA` on screen and in the JSON report before sharing:

```powershell
node scripts/import-sanitizer/cli.mjs --input D:\mp-import-l1\exports\claude-export.zip --output D:\mp-import-l1\sanitized-claude.zip --report D:\mp-import-l1\sanitized-claude-report.json
```

*(Note: for Claude split-export `projects-000.zip`, the sanitizer's structural allow-list does not currently preserve the `projects/` folder name and pseudonymizes `projects/<id>.json` paths — review the report output before sharing.)*

## Clean up

Delete each `D:\mp-import-l1\run-*` directory when done (`Remove-Item -Recurse -Force D:\mp-import-l1\run-*`). Plaintext runs hold full copies of your conversations in plaintext; vault runs hold them encrypted, but the vault key is wrapped for your Windows account inside the run directory, so treat them like plaintext and delete them too. If a vault run was interrupted before printing `lock_sentinels_removed=2`, also delete any leftover `D:\mp-import-l1\.mp9c-*.lock` files. If you added a temporary AV exclusion for `D:\mp-import-l1` or paused Real-time protection due to `EBUSY`/`EACCES`, remove the exclusion, check `Get-MpPreference` (no exclusion remaining), and verify Real-time protection is back On.

## If something fails

Send the failing content-free lines (and, if needed, a reviewed sanitized export) back to a cloud fix unit. Do not patch the local checkout to make the run pass.
