# MP-R1-WP01 · Import trio — local runbook (absorbs MP-IMPORT-L1)

Owner-run, on Windows x64, on **real** exports, into a **disposable** archive. Agents never run this and never see the exports. Until the owner reports a result, the local gate of MP-R1-WP01 is `NOT_RUN`.

## What this proves and what it does not

- Proves, for your own exports: the documented layouts are found, every record is preserved as raw evidence whose bytes hash to their name, the projection counts add up, a second run is idempotent, and nothing touches your real archive.
- Exercises the same archive-core job (`import_authorized_source`) that the app's `start_import` command calls, under a throwaway security gate. It does **not** exercise the in-app picker or Import dialog: the native selection-grant picker (`G6`) has not landed yet, so the app's import commands still refuse every request with `E_IMPORT_SELECTION`. That part stays `NOT_RUN` until the picker exists.
- Does not claim lossless import. Raw-only and partial outcomes are expected and honest (see "Reading the result").

## Before you start

1. Pull the exact PR head you are qualifying and note its SHA: `git rev-parse HEAD`.
2. Download fresh exports (do not edit or unzip-and-rezip them):
   - ChatGPT: Settings → Data controls → Export data (a `.zip` by e-mail).
   - Gemini: Google Takeout → "My Activity", Gemini Apps only (a `.zip`).
   - Claude.ai: Settings → Privacy → Export data (a `.zip` by e-mail). Since 2026 the export can arrive **split**: a `manifest-*.json` plus one zip per category and part (`conversations-000.zip`, `projects-000.zip`, `memories-000.zip`, `frames-000.zip`, `claude_code_cloud-000.zip`, `light_metadata-000.zip`). Run the harness once per `conversations-NNN.zip` and once per `projects-NNN.zip` (each into a new run directory); the other categories are not import members. A memory export (`claude-memory-*.zip`, Markdown) is not the account export.
3. Put the exports somewhere outside the repository, for example `D:\mp-import-l1\exports\`.
4. Pick a **new** directory for each run, for example `D:\mp-import-l1\run-claude-1`. The harness refuses a directory that is not empty, that is inside the export, or that is inside the real Mind Place data directory.
5. Optional: pause antivirus scanning of `D:\mp-import-l1\` only if a run fails with a sharing violation, and record that you did.

## Run (one provider at a time)

Encrypted vault mode (Phase 2, recommended):

```powershell
cargo build --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault claude D:\mp-import-l1\exports\claude-export.zip D:\mp-import-l1\run-claude-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault chatgpt D:\mp-import-l1\exports\chatgpt-export.zip D:\mp-import-l1\run-chatgpt-vault-1
```

```powershell
cargo run --release -p mind-place-index --features sqlcipher-preview --example import_trio_local_vault -- --vault gemini D:\mp-import-l1\exports\takeout.zip D:\mp-import-l1\run-gemini-vault-1
```

The vault harness is the example `import_trio_local_vault` of `mind-place-index`; the plaintext harness below is `import_trio_local` of `mind-place-archive`. They have different names because examples of all workspace crates are built into the same `target\release\examples\` folder.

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

Repeat one provider with the **extracted folder** instead of the `.zip` (new run directory) to check that a folder source behaves the same.

The harness prints counts, member names of the export (for example `conversations.json`), content-free reason and warning categories, and `RESULT=PASS` or `FAIL`. It never prints titles, text, identifiers or other file names.

## Reading the result

| Line | Expect |
| --- | --- |
| `candidate_members` | ChatGPT: `conversations.json` (or `conversations-NNN.json` shards). Gemini: the `My Activity/Gemini Apps/MyActivity.html` path (localized folder names are fine). Claude: `conversations.json` and `projects.json`, or in a split export `conversations.json` (conversations part) or `projects/<id>.json` files (projects part, kind `ClaudeProjectFile`, one project per file, always raw-only; the `projects` folder must be at the source root or under one wrapper folder, and no ancestor may be `memories`, `frames`, `artifacts`, `claude_code_cloud` or `light_metadata`; one job takes at most 1000 members, so a projects part with more files fails with `E_MEMBERS`: report it); **never** `users.json`, and nothing under `memories/`, `frames/`, `artifacts/`, `claude_code_cloud/` or `light_metadata/`. `RESULT=BLOCKED` means no member was found: record the folder names (only) and report. |
| `run=1` | `scanned = imported + deduplicated + raw_only + rejected`. `rejected` should be 0 or very small. |
| `run=2` | `already_complete=true`, same counts: re-import is idempotent. |
| `member_receipt` | `unpreserved_bytes` is small (array framing, whitespace, Takeout page chrome). A large value means records were not found where expected: report it. |
| reasons | Claude: projects are always raw-only; conversations whose parent links fork are raw-only by design. ChatGPT: branching DAGs without `current_node` are raw-only by design. |
| `Inconsistent ChatGPT DAG (rules: …)` | Names every structural rule the conversation broke (content-free codes): `node-key-mismatch`, `parent-missing`, `no-root`, `multiple-roots`, `child-missing`, `child-parent-mismatch`, `child-listed-twice`, `child-not-listed` (also: nodes carry no `children` field), `unreachable-or-cyclic`. `unreachable-or-cyclic` is a consequence code (it also appears when a node is merely listed twice, and always with `no-root`); the other codes name the cause. The raw record is always kept. Report the code lines: they show which export structure changed. Exports in which **no** node lists any `children` (the 2026 ChatGPT shape) are **projected** when nothing else is wrong and the parent links form one tree without cycles. Expect the warning `Export nodes list no children; branch structure was derived from parent links` on most or all 2026 ChatGPT conversations: record its count, it is not unexpected. A mixed export (some parents list children, others leave one out) stays raw-only with its codes. `ChatGPT conversation mapping repeats a node key` means a duplicate node key: raw-only, nothing is resolved silently. A linear conversation without a usable `current_node` is `partial`. |
| `completeness` | Claude exports without parent links, or with thinking/tool blocks, are `partial` by design (nothing is guessed). |
| `raw_blobs_hash_mismatch` | must be `0`. |
| error `E_PROVIDER_MISMATCH` | the export belongs to the other provider (ChatGPT and Claude both use `conversations.json`). Nothing was published (the staged copy was discarded); rerun with the right provider into a **new** run directory. If you are sure the provider is right, report it: the layout differs from the documented one. |

## Report back (copy into the PR or the Notion card)

```text
MP-R1-WP01 local qualification
SHA: <exact head>
Machine: Windows <version>, x64
Antivirus paused: yes/no
ChatGPT zip:   RESULT=<PASS|FAIL|BLOCKED>  scanned/imported/raw_only/rejected = ...
ChatGPT folder (optional): ...
Gemini zip:    RESULT=...  ...
Claude zip:    RESULT=...  ...
Claude folder: RESULT=...  ...
Unexpected reasons or warning categories: <paste the category lines only>
Layout notes (folder/member names only, no content): ...
Overall: PASS | FAIL | PARTIAL | BLOCKED
```

Paste **only** the harness output lines. Do not attach the exports, the run directories, or screenshots of conversations. If you want to share structure for a parser bug, run the sanitizer first and review its report before sharing:

```powershell
node scripts/import-sanitizer/cli.mjs --input D:\mp-import-l1\exports\claude-export.zip --output D:\mp-import-l1\sanitized-claude.zip --report D:\mp-import-l1\sanitized-claude-report.json
```

## Clean up

Delete each `D:\mp-import-l1\run-*` directory when done. Plaintext runs hold full copies of your conversations (raw evidence and projections) in plaintext; vault runs hold them encrypted, but the vault key is wrapped for your Windows account inside the run directory, so treat them like plaintext and delete them too. The vault harness removes its two empty lock files (`.mp9c-<hash>.privacy.lock`, `.mp9c-<hash>.import-jobs.lock`), which live beside the run directory by design, when it exits (it prints `lock_sentinels_removed=2`); if a run was interrupted, delete any leftover `D:\mp-import-l1\.mp9c-*.lock` files as well.

## If something fails

Send the failing lines (and, if needed, a sanitized export) back to a cloud fix unit. Do not patch the local checkout to make the run pass.
