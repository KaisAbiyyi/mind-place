# MP-R1-WP01 phase 2 — design note: in-app import into the encrypted vault

Status: **DESIGN, revision 3** (consolidates two independent reviews; see the review log in §18). Implementation starts from this text. Not acceptance; the owner merges.

- Card: Notion "MP-R1-WP01 · Import trio" (phase 2, reopened 2026-11-29).
- Builds on:
  - MP-IMPORT-RAW-01 (raw-first job, `2026-11-13-mp-import-raw-01-design.md`; its §9 decisions apply unless this note says otherwise);
  - MP-IMPORT-APP-01 (zip sources, Tauri commands, selection grants, `2026-11-14-mp-import-app-01-design.md`);
  - WP01 phase 1 (Claude importer; real-export gate PASS at `main` `62b5579`).
- Exclusive logical resources:
  - `capture-import`;
  - the vault import path in `index-core`;
  - the new content kinds and backup inventories in `security-core`;
  - `src-tauri/Cargo.toml`, `tauri.conf.json`, `capabilities/`, `import_commands.rs`;
  - `scripts/verify-repo.mjs` (ACL check).
  
  **Not** `src/ui2/chats` until PR #215 (MP-UI2-06) merges.

## Owner decisions (2026-11-29, in chat)

1. **Ownership:** no other Release 1 work package prepares in-app import, so WP01 does it (WP04 waits).
2. **Picker dependency:** the native picker may use the official `tauri-plugin-dialog`. A small size or memory cost is acceptable for better security; measure both and report.
3. **Target store: the encrypted vault.** The owner's current vault is development data and may be deleted, and the choice was delegated. New installations never create the plaintext archive (`src-tauri/src/main.rs` setup), so a plaintext-only import would be unusable at release.
4. **Order:** backend first; the Archive > Import dialog comes after PR #215 merges.
5. **Re-import:** never required. A newer importer may replace **derived** data, never raw evidence (owner: "overwriting is fine").
6. **Review flow:** independent design review by Claude Opus 5.5 High, then implementation by a Claude Sonnet 5.5 High subagent, reviewed by the author session.

## 1. Problem

- **Plaintext only.** `inspect_import_source` / `start_import` go through `legacy_archive`, which exists only in a legacy plaintext profile. On new installations they fail with `MP_VAULT_NOT_READY`.
- **The vault store has no import path.**
  - `VaultCaptureStore::save` accepts live DOM captures only: `validate_live_capture` refuses `export-import`, `takeout-import` and `legacy-import`.
  - `import_legacy_consented` is reserved for the consented offline migration.
- **Plaintext staging.** RAW-01's job stages raw payloads and projected captures as plaintext files. A vault forbids plaintext at rest.
- **No grant can be minted.** No command mints a selection grant, so every import fails with `E_IMPORT_SELECTION`.
- **Parser output inside immutable evidence.** The evidence record contains parser output: `metadata_json` (for example Gemini `provider_event_time`), `record_index`, `source_identifier` and `envelope_domain`. An improved parser therefore changes the record of an identical source slice (`E_EVIDENCE_CONFLICT`). Raw-only reasons are already in the replaceable disposition link (RAW-01 D-F01).

## 2. Design summary

1. **Immutable source facts, versioned parser output** (§3).
2. **Vault import job** (§4, §5): the RAW-01 phases with every at-rest byte encrypted, an intent row before object writes, and a lock order that never holds the gate mutex across vault work.
3. **Authorized historical projection** (§6): a single-use proof, source registration, and an explicit current-revision rule that keeps RAW-01 D-F02.
4. **Privacy and forget** (§7): no object is written for a removed source; forget counts and covers import evidence.
5. **Backups** (§8): the new object categories are part of every inventory.
6. **Native picker G6** (§9): the dialog is opened from Rust only, and the webview has no dialog permission.
7. **Routing and batch authorization** (§10).
8. **UI** (§11): after PR #215.

## 3. Versioning policy

| Data | Mutable | Key |
| --- | --- | --- |
| Raw payload: the exact source bytes of one record | never | payload SHA-256 |
| **Evidence record: source facts only**, i.e. manifest SHA-256, member path, member SHA-256, offset, length, payload SHA-256, payload length | never | `evidence_id` = RAW-01 formula, unchanged (it uses only these facts) |
| **Disposition**: outcome (projected / raw-only / rejected / source-removed), reason, `archive_id`, `snapshot_id`, `record_index`, `source_identifier`, `envelope_domain`, `source_key`, `metadata_json` | append-only rows; the latest row per importer version is effective | (`evidence_id`, `importer_version_number`, `job_key`) |
| Projection: the capture revision | immutable revision; the *current* pointer moves by §6 | (`archive_id`, `snapshot_id`) |

- **This supersedes RAW-01 D-F01 for the vault path.** The legacy plaintext path is deprecated, unchanged, and unreachable on new installations.
- **Version bumps.** `IMPORTER_VERSION` (string) and `IMPORTER_VERSION_NUMBER: u32` are bumped together whenever a parser change can change any disposition for the same bytes. The number is stored with every disposition and every imported snapshot. It is used for display, audit and diagnosis only; current-revision ordering uses the publication counter (§6).
- **Re-import is never required.**
  - Re-importing the same source with a newer importer reuses the raw and evidence objects (byte-identical) and appends new dispositions.
  - Changed projections are published as new revisions and become current by §6; older revisions stay readable and selectable.
  - Forget uses the union of source keys over all dispositions of an evidence record.

## 4. Vault storage model

### 4.1 Immutable objects (`ImmutableVaultStorage`)

Two new `ContentKind`s. They use the AEAD/MPOS framing, keyed storage names and keyed content commitments, noclobber, ciphertext-only temporaries, and adoption of an identical payload after a crash. Kinds share the vault DEK and are separated by their AAD label, like the existing kinds.

| Kind | Label | Category folder | Identity |
| --- | --- | --- | --- |
| `ImportRaw` | `import-raw/v1` | `import-raw/` | payload SHA-256 |
| `ImportEvidence` | `import-evidence/v1` | `import-evidence/` | `evidence_id` |

- Both are at most 64 MiB, the same as the parsers' record limit.
- `write_immutable` gains an existence-first path: when the object exists, it is read and compared before any temporary file is encrypted.

### 4.2 Spool (temporary, ciphertext only)

- **Folder:** `<vault root>/import-spool/<storage_name(ImportSpool, job_key)>/`. Never the bare job key, which is an unkeyed hash and would let someone holding the same export recognise a paused job.
- **Framing:** a mutable spool variant of the MPOS chunked framing, with 1 MiB chunks and no 32 MiB cap, written with temp + rename.
- **Per-chunk AAD:** `"import-spool/v1" ‖ job_key (32 B) ‖ seq (u64 BE) ‖ role (1 B: item | raw) ‖ stage_nonce (16 B) ‖ file header (total length, chunk count) ‖ chunk index (u32 BE)`. The header is bound into every chunk, as in `ImmutableVaultStorage`. `stage_nonce` is random per staging run and stored in `import_jobs`.
- **Per-file check:** each spool file's plaintext SHA-256 and length are stored in `import_staged` and checked when consumed. A mismatch or failed authentication fails closed (`E_STAGING_CORRUPT`).
- **Reading:** spool files are read chunk by chunk.

### 4.3 Catalog (`archive-index.sqlite3`, SQLCipher, schema v3)

```
import_jobs(job_key PK, provider, importer_version, importer_version_number, manifest_sha256,
            phase  -- staging | verified | complete | restage_required
            , stage_nonce, item_count, staged_root_sha256, published_through,
            created_at, completed_at, receipt_json)
import_staged(job_key, seq, role, sha256, bytes, PRIMARY KEY(job_key, seq, role))
import_intents(job_key, seq, evidence_id, payload_sha256, PRIMARY KEY(job_key, seq))
import_evidence(evidence_id PK, payload_sha256, payload_bytes, manifest_sha256,
                member_path, member_sha256, offset, length)
import_dispositions(evidence_id, importer_version_number, job_key, seq, outcome, reason,
                    archive_id, snapshot_id, record_index, source_identifier,
                    envelope_domain, source_key, metadata_json,
                    PRIMARY KEY(evidence_id, importer_version_number, job_key))
import_items_done(job_key, seq, evidence_id, outcome, PRIMARY KEY(job_key, seq))
vault_capture_origin(archive_id, snapshot_id, origin  -- live | import | migrated | unknown
                     , importer_version_number NULL, publication_counter,
                     PRIMARY KEY(archive_id, snapshot_id))
import_superseded(archive_id PK, superseded_since_counter)
catalog_counters(name PK, value)  -- 'publication'
```

- **Migration v1→v3 and v2→v3**, in `VaultCaptureStore::open`, under the writer fence and with the vault available:
  - backfill `vault_capture_origin` by reading each existing capture object's `capture_method` (`manual-dom` / `automatic-dom` → `live`, historical methods → `migrated`);
  - an object that cannot be read gets `unknown`, which §6 treats like `live`, so it is never displaced;
  - backfill `publication_counter` in existing `captured_at` order.
- `integrity()` and the backup catalog verification cover the new tables. An older build fails closed on a v3 catalog (`InvalidIndex`); this goes in the release notes.
- `archive_objects_present` also checks `import-raw/` and `import-evidence/`, so a lost catalog with import objects fails closed instead of creating an empty catalog.

### 4.4 Job lock

A cross-process job lock lives **outside the whole profile**, derived exactly like the privacy lock (`vault_fence::privacy_path`, `.mp9c-<hash>.import-jobs.lock`). That keeps it out of the vault inventories and the legacy migration inventory. The existing test for the privacy-lock location is extended to cover it.

## 5. Job protocol (vault mode)

1. **Preflight.** A disk-space check: spool plus objects need about 2–3× the raw bytes. Under the writer fence, stale `*.tmp` files left by a crash are swept from `import-raw/`, `import-evidence/`, `archive/` and the job's spool folder.
2. **Measure, authorize, re-measure.** Unchanged (`SourceManifest`, `authorize_import_session`, the zip rules of MP-IMPORT-APP-01).
3. **Stage.** Members are parsed through the hashing reader. Each staged item and raw payload is written to the spool (§4.2), and `import_staged` rows are committed with the item. Limits are as today.
4. **Verify.** One transaction moves the job to `verified` with `staged_root_sha256`.
5. **Publish, per batch of up to 64 items:**
   1. Commit `import_intents` for the batch in one transaction.
   2. For each item, in this order:
      1. Take the **privacy fence** (exclusive, once per item). **Lock order: privacy → writer → SQLite.** The gate mutex is never held while waiting on a file lock and is never held across vault work.
      2. Read the staged item; compute the candidate source key; check redaction (§7). For a removed source: write no object, record the `source-removed` disposition and the done row, and go to the next item.
      3. Take the writer fence; check `verify_import_capability_bound` (it returns and holds nothing). Every vault primitive then re-validates the lease, so a Lock stops at the next primitive.
      4. `ImportRaw` object (existence-first); `ImportEvidence` object (existence-first; a mismatch is `E_EVIDENCE_CONFLICT`, and with source-facts-only records it can only mean corruption).
      5. Projection through §6, for `Conversation` items that validate.
      6. **One catalog transaction:** the `import_evidence` row (insert or verify), the capture catalog rows, `vault_capture_origin`, the current pointer, the disposition row, the done row, the publication counter, and `published_through`.
      7. Release the fences.
   - A Lock, revoke or cancel may stop an item part-way. Intents plus existence-first adoption make the resume converge.
6. **Complete.**
   - The receipt is built from the done rows and the phase becomes `complete`.
   - The spool folder is deleted.
   - Then one search-index sync through `serialized_archive_index_writer` and `disclosure_fence`, as the existing sync does. A failed sync does not undo the import; it is reported and retried by the existing sync path.
7. **Re-run of a completed job.** Return the stored receipt after checking that the objects of every done row exist (Windows has no directory fsync). `source-removed` done rows have no objects.
8. **Restage.** `restage_required`, or a corrupt spool, triggers a new staging run:
   - keep the done rows and intents;
   - use a new `stage_nonce`;
   - require the same `staged_root_sha256` before publishing continues.
9. **Discard.** It deletes the spool and the job row. Intents and done rows stay as the record of objects already written.

**Re-entrancy rule.** While the publish path holds the privacy fence it must not call any public read, list or snapshot API, because `privacy_reader` does not refuse a thread that holds the exclusive lock and would hang. It uses only `*_under_privacy` helpers, enforced by a thread-local guard that panics in debug builds and returns an error in release builds.

## 6. Authorized historical projection (index-core)

`VaultCaptureStore::save_authorized_import(&self, proof: VerifiedImportItem, capture: Capture) -> Result<SaveReceipt>` calls an internal `save_under_privacy`. That function never takes a second privacy handle.

- **`VerifiedImportItem`**
  - Minted only by the job after the per-item checks of §5.
  - Single-use: consumed by value, and neither `Clone` nor `Copy`.
  - Bound to the lease epoch, job id, provider, `evidence_id` and the staged (`archive_id`, `snapshot_id`).
  - `save_authorized_import` re-validates the lease, recomputes the ids with the **shared** identity functions exported from archive-core (one implementation for both stores), and takes the provider from the proof.
- **Validation.**
  - `validate_historical_capture(capture, proof.provider)`.
  - `capture_method` is `export-import` or `takeout-import`.
  - No inline `data_url` or `asset_path`.
  - At most `MAX_CAPTURE_BYTES`.
- **Privacy.** `register_source` is called only after the redaction check of §5 has passed. `MemoryDenied` is mapped to the `source-removed` outcome.
- **Current-revision rule** (RAW-01 D-F02 kept). It also applies when the snapshot already exists:
  1. If the current snapshot's origin is `live` or `unknown`, it stays current.
  2. Otherwise the projection **published last** becomes current. The total order is the publication counter, then seq, then `snapshot_id`.

  So re-importing an older export makes it current again. This is the owner's choice of order, it is said in plain words in the Review step, and older revisions stay selectable.
- **Superseded conversations.** A newer importer can map the same evidence to a different `archive_id`, for example when an id derivation changes.
  - The old `archive_id` is marked in `import_superseded` when no other effective disposition or live capture points at it.
  - It is unmarked when new support arrives: a later disposition or a live capture.
  - Superseded conversations are hidden from lists, never deleted.

## 7. Privacy, forget and disclosure (MP-9C)

- **Source registration.** A source is registered for **every** record that names a provider id, including raw-only and rejected records, so all of them can be forgotten. Gemini `-occN` and duplicate ChatGPT ids are separate source keys.
- **Removed sources.** Before any object write, the item's source key is checked against redaction under the privacy fence (§5.5.2). A removed source gets **no** raw or evidence object, only a content-free `source-removed` disposition.
- **Forget hooks between crates.**
  - `source_forget` preview and confirm, in state-core, take an optional callback that runs **inside** their own privacy lock.
  - index-core supplies a callback that counts import evidence and dispositions by source key. The count is bound into the preview hash, so an import between preview and confirm invalidates the preview, and the confirm path re-counts under the same lock.
  - After the tombstone commit, index-core deletes every import spool and marks active jobs `restage_required`. This step is best-effort: a failure is logged as content-free and retried on the next job start.
- **Disclosure.** Import evidence is not shown by any reader today. A future reader must check `require_visible` for every source key of the evidence (§3 union).
- **Not claimed.** Physical erasure of raw objects (MP-9C2). Evidence that names no provider id cannot be forgotten per source.

## 8. Backups and restore

- **Inventories.** Online backup, portable backup, restore and `verify_coherent_snapshot` / `verify_exact_object_tree` include `import-raw/` and `import-evidence/`. Version the backup format, and an older build refuses the newer format.
- **Expected object sets come from the catalog.**
  - Objects named by **done** rows (outcome other than `source-removed`) are **required**.
  - Objects named **only by intents** are **allowed but optional**. A crash between an intent and its object write can never break a backup.
  - Any other object, or a stale temporary file, is still refused; the preflight sweep (§5.1) removes temporaries first.
- **Spool and lock.** The spool folder is excluded from backups. A restored job in `staging` or `verified` becomes `restage_required`. The job lock is outside the profile (§4.4).

## 9. Native picker G6 (src-tauri)

- **Dependency.** `tauri-plugin-dialog`, pinned to an exact version compatible with `tauri = "=2.12.3"`. The PR includes a lockfile, license and supply-chain note.
- **No webview permission.**
  - The plugin is initialized, but no capability grants any of its commands. `capabilities/default.json` stays `["core:default"]`.
  - `verify:repo` gains an **exact allowlist** check over every capability file and over inline `app.security.capabilities` in `tauri.conf.json` and `tauri.windows.conf.json`.
  - A runtime test asserts that `plugin:dialog|open` from the webview is refused.
  - The plugin's JS `open`, which widens fs and asset scopes, is never permitted.
- **Command `pick_import_source { provider, mode: "zip" | "folder", multiple }`:**
  - **Preconditions.** Requires an unlocked owner session. It holds a one-dialog-at-a-time slot and refuses while an import or inspection is running.
  - **Dialog.** Opened with the Rust `FileDialogBuilder` on a worker thread (not the main thread). `multiple` applies to `zip` mode only.
  - **After the dialog returns:**
    - re-validate the lease and refuse if the epoch changed, so a Lock while the dialog was open mints nothing;
    - refuse more than 8 files, since the dialog cannot cap the count;
    - validate each path: absolute, local, not UNC or a device namespace, not a mapped network drive (`GetDriveTypeW == DRIVE_REMOTE`), no link or reparse point in the chain, a regular `.zip` file or a directory. OneDrive files stay reparse points even when downloaded, so they are refused with plain EN/ID copy telling the owner to copy the export to a local folder;
    - mint grants with `grant_selection`, bound to the lease epoch. The grant cap rises from 4 to 8.
  - **Returns** `{ selections: [{ selection, label }] }`, where `label` is the file or folder **name only**. A cancelled dialog returns an empty list. No path reaches the webview or a log.
- **Measurements (owner condition).**
  - Release `mind-place.exe` size, before and after the dependency.
  - Idle working set, before and after.
  - Working set while the dialog is open.

## 10. Command routing and batch authorization

- **Routing.** `inspect_import_source` and `start_import` use the vault when `owner_vault(&state)` is present; otherwise the legacy job (deprecated, unchanged). All other rules of MP-IMPORT-APP-01 stay: one job or inspection at a time, count-only progress, cancel, token check, and no MCP or extension reachability.
- **Batch (Claude split export).**
  - One provider per selection.
  - **Authorization:** one re-authentication mints one capability per selected zip. Each is bound to its own freshly measured manifest and shares the gate's TTL (1 h) from minting. The credential is not kept after minting.
  - **Execution:** parts run one after another, one job each. A failed part does not undo the others.
  - **Expiry:** a part whose capability expired before it ran is reported as "needs confirmation again" and is not started.
  - **Result:** reported per part.

## 11. UI (after PR #215; separate PR)

- **Placement.** Archive > Import dialog (placement matrix row 22, wireframe v1).
- **Steps** (UI-PRINCIPLES §5, Add):
  - **Choose:** provider, then the native picker; several zips for Claude.
  - **Review:** counts from `inspect_import_source`, plain words for what is kept as evidence only, and a note that importing an older export makes it the current version of those conversations.
  - **Progress:** counts only, Cancel.
  - **Result:** per part.
- **Copy and evidence.** EN and ID together. No paths, hashes or codes in default views. OneDrive and network-drive refusals in plain words. Design gap ledger with screenshots.

## 12. Threat model additions

| # | Threat | Defense | Residual |
| --- | --- | --- | --- |
| V1 | Plaintext at rest in a vault | Spool and objects are AEAD; catalog is SQLCipher; stale temporaries are ciphertext and swept | Process memory holds plaintext while parsing, as for live capture |
| V2 | Webview gets a dialog or a path primitive | Exact capability allowlist; Rust-only dialog; opaque, epoch-bound, capped grants | A compromised renderer can ask the owner to pick a file |
| V3 | Import resurrects or re-writes a removed source | Redaction check before any object write; `source-removed` outcome | Objects written before the forget stay until MP-9C2 |
| V4 | Cross-vault linkability | Keyed storage names and commitments; spool folder name keyed | Object sizes visible on disk |
| V5 | Parser change silently rewrites history | Immutable evidence and revisions; append-only dispositions; older revisions selectable | Newest published import is current by design |
| V6 | Lock, revoke or cancel during an import | Every primitive re-validates the lease; gate mutex never held across vault work | An item may stop part-way; intents make resume converge |
| V7 | Hostile export names someone else's conversation id | Never displaces a live capture | It can become current over earlier imported revisions of that id (stated) |

## 13. Limits and performance

- **Limits.** Record and object limits are 64 MiB. Spool chunking removes the 32 MiB seal cap.
- **Expected volume** (the owner's real exports): ChatGPT 2,729 records (about 250 MB), Gemini 4,112 cards (about 25 MB), Claude 244 records.
- **Cost per item:** two fsynced objects plus one catalog transaction. Intents add one transaction per batch of 64.
- **Benchmarks before the implementation PR leaves draft:**
  - the owner's real ChatGPT export through the vault harness;
  - a synthetic 64 MiB record;
  - a 40 MiB item.

## 14. Test plan

- **Policy**
  - Evidence bytes are identical across importer versions, including a `record_index` shift.
  - A newer version appends dispositions and becomes current.
  - Live and `unknown` origins stay current.
  - Re-projecting an older identical snapshot follows the rule.
  - Older revisions stay readable.
- **Schema**
  - v1→v3 and v2→v3 with the origin backfill (live captures stay protected).
  - Older build on a v3 catalog fails closed.
  - Lost catalog with only import objects present.
- **Job**
  - No plaintext anywhere: scan the vault root, the app data folder and `%TEMP%` at every fault hook.
  - Spool tamper or swap → `E_STAGING_CORRUPT`.
  - Crash after the intent, after raw, after evidence, after the projection, and between batches → resume converges.
  - Lock, revoke and cancel during an item; the app stays lockable (no deadlock), and Lock plus forget run concurrently with a publish.
  - Restage after a partial publish.
  - Discard after a partial publish.
  - Completed re-run with a missing object.
  - Disk preflight.
  - Size boundaries: 32–64 MiB raw, a 40 MiB item.
- **Privacy**
  - A removed source writes no object.
  - `MemoryDenied` mapping.
  - Forget preview is invalidated by a concurrent import.
  - Forget while a job is paused deletes the spool and marks the job for restage.
  - Raw-only sources can be forgotten.
- **Backup**
  - Backup and restore after an import, with a spool present, and after a crash that left intent-only objects (must pass).
  - Unknown objects are still refused.
  - Restored job becomes `restage_required`.
- **Picker**
  - ACL allowlist check and runtime refusal.
  - Lock during the dialog.
  - 9 files refused.
  - Network drive, reparse point, UNC, wrong extension.
  - Labels hold names only.
  - One dialog at a time.
- **Concurrency**
  - MCP and UI reads during an import.
  - A second app instance (job lock).
  - The re-entrancy guard.
- **Fixtures:** all three providers through the vault job on the committed sanitized fixtures.

## 15. Qualification

- **Harness.** `import_trio_local --vault` creates a disposable **encrypted** vault in the run directory. It runs the same checks (counts, idempotency, raw equality through vault reads) on the owner's real exports, once per provider and per Claude part, on Windows x64.
- **In-app run, after the UI.** Picker, review, progress, cancel, lock mid-import, and the result visible in Archive. This is the WP01 part of the WP10 batched runbook.

## 16. Residual risks

1. Physical erasure of import objects (MP-9C2).
2. Export assets (images, files) are measured but not ingested.
3. A folder of still-zipped Claude parts is not one source; the owner multi-selects the zips or picks an extracted folder.
4. Evidence without a provider id cannot be forgotten per source.
5. Windows crash durability (directory fsync) is not claimed; a completed re-run checks that objects exist.
6. Legacy plaintext imports carried into the vault by the legacy migration stay opaque archive objects (not deduplicated, not forgettable per record).
7. Re-importing an older export makes it current (owner's ordering, said in the UI).
8. A hostile export can become current for a conversation id over earlier imported revisions (never over a live capture).

## 17. Owner questions

1. Current revision = live capture stays, otherwise last published import (§6). **Adopted as recommended**; the owner may object before the implementation PR leaves draft.
2. Multi-select of up to 8 zips of one provider, one job per zip, one re-authentication (§9, §10). **Adopted as recommended**, same condition.

## 18. Review log

### Round 1 — Claude Sonnet 5.5 High, at `14ddbd7`: CHANGES-REQUESTED (1 P0, 6 P1)

| Finding | Where it is resolved |
| --- | --- |
| P0-1: vault writes inside `with_verified_import_capability_bound` would deadlock the gate | §5.5 lock order, §6 `save_under_privacy`, V6 |
| R1-1: backups fail on new folders; lost-catalog detection | §8, §4.3 |
| R1-2: orphan objects after a crash | §5.5.1 intents, §8 optional intent objects |
| R1-3: 32 MiB seal cap; AAD; per-file hashes | §4.2 |
| R1-4: current-revision rule reversed D-F02 and was not deterministic | §6, §4.3 counter and origin |
| R1-5: evidence still held parser output | §3 |
| R1-6: removed source rewritten before the visibility check | §5.5.2, §7 |
| P2/P3 items: superseded conversations, single transaction, migration, cross-database forget, keyed spool name, proof value, picker, ACL check, job lock, index sync, existence-first writes, memory and disk, Windows re-check, append-only dispositions, shared identity functions, residual risks | §§3–10, §13, §16 |

### Round 2 — Claude Opus 5.5 High, at `1763c17`: CHANGES-REQUESTED (2 P1, 4 P2, 10 P3)

Comment: https://github.com/KaisAbiyyi/mind-place/pull/227#issuecomment-7255642134

| Finding | Where it is resolved |
| --- | --- |
| P1: intent-only objects would still break the exact-tree backup check | §8: done-row objects required, intent-only objects optional |
| P1: origin of pre-upgrade rows unknown; live captures could be displaced | §4.3 backfill in `open` with the vault; `unknown` treated as live (§6) |
| P2: job lock inside the profile breaks the legacy migration inventory | §4.4: outside the profile, derived like the privacy lock |
| P2: stale `*.tmp` files from a crash rejected by the exact-tree check | §5.1 sweep, §8 |
| P2: cross-crate forget hooks, TOCTOU | §7: callback inside state-core's lock, re-count on confirm, post-commit spool clean-up |
| P2: `privacy_reader` re-entrancy hang | §5 re-entrancy rule and guard |
| P3-1: body contradicted the decisions | This revision folds every decision into §§3–10 |
| P3-2: spool header binding | §4.2 AAD |
| P3-3: `source-removed` rows have no objects | §5.7, §8 |
| P3-4: cancel or revoke mid-item | §5.5, V6 |
| P3-5: picker count, zip-only multi, OneDrive | §9 |
| P3-6: shared TTL for a batch | §10 |
| P3-7: intent batching | §5.5.1, §13 |
| P3-8: older export becomes current | §6, §11, §16 |
| P3-9: superseded schema and undo | §4.3, §6 |
| P3-10: restage after a partial publish | §5.8 |
