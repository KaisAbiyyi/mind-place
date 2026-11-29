# MP-R1-WP01 phase 2 — design note: in-app import into the encrypted vault

Status: **DESIGN, for independent security review before any implementation.** Not acceptance, not a merge request. The owner merges.

- Card: Notion "MP-R1-WP01 · Import trio" (phase 2, reopened 2026-11-29).
- Builds on: MP-IMPORT-RAW-01 (raw-first publication, `2026-11-13-mp-import-raw-01-design.md`), MP-IMPORT-APP-01 (zip sources and Tauri commands, `2026-11-14-mp-import-app-01-design.md`), MP-R1-WP01 phase 1 (Claude importer; real-export gate PASS at `main` `62b5579`).
- Exclusive logical resources: `capture-import`; `src-tauri/Cargo.toml`, `tauri.conf.json`, `capabilities/` (dialog plugin); `src-tauri/src/import_commands.rs`; the vault import path in `index-core` and the new content kinds in `security-core`. **Not** `src/ui2/chats` until PR #215 (MP-UI2-06) is merged.

## Owner decisions (2026-11-29, in chat)

1. No other Release 1 work package prepares in-app import, so WP01 does (WP04 waits).
2. The native picker may use the official `tauri-plugin-dialog`: a small size or memory cost is acceptable for better security. Measure both and report.
3. The owner's current vault is development data and may be deleted; the decision on encrypted-vault import was delegated. **Decision (this note): the import must target the encrypted vault**, because new installations never create the plaintext archive (`src-tauri/src/main.rs`, "New installations must not create legacy plaintext archive directories before an independently verified encrypted vault is provisioned"). A plaintext-only import would be unusable at release.
4. Backend first; the Archive > Import dialog is built after PR #215 merges.
5. Versioning: the owner asked why a newer importer would require re-importing the same zip, and said overwriting should be fine. Policy in §3: re-import is never required; a newer importer may **replace derived data**, never raw evidence.

## 1. Problem

- `inspect_import_source` / `start_import` go through `legacy_archive`, which exists only in a legacy plaintext profile. On every new installation the store is `None` and the commands fail with `MP_VAULT_NOT_READY`. The encrypted archive (`index-core::vault_archive::VaultCaptureStore`) has no import path: `save` accepts live DOM captures only (`validate_live_capture` refuses `export-import`, `takeout-import`, `legacy-import`) and `import_legacy_consented` is reserved for the consented offline migration.
- RAW-01's job stages raw payloads and projected captures as **plaintext** files in `imports/jobs/<key>/items/`. A vault forbids plaintext at rest ("All temporary files contain ciphertext only", `security-core::vault_storage`).
- No command can mint a selection grant (`grant_selection` has no production caller), so every import is refused with `E_IMPORT_SELECTION`.
- Parser output (for example Gemini `provider_event_time` in `metadata_json`, and `record_index`, `source_identifier`, `envelope_domain`) is part of the immutable evidence record, so an improved parser makes an identical source slice produce a different record (`E_EVIDENCE_CONFLICT`). (Raw-only reasons are not in it: they live in the replaceable disposition link, RAW-01 D-F01.)

## 2. Design summary

1. **Versioned derived data, immutable raw evidence** (§3). Raw bytes and their provenance are immutable and parser-independent; everything a parser produces is keyed by importer version and may be replaced by a newer version.
2. **Vault import job** (§4, §5): the RAW-01 protocol (measure, stage, verify, re-check, publish item by item, resume) with every at-rest byte encrypted: raw payloads and evidence as immutable AEAD objects of new content kinds, the staging spool as job-scoped sealed files, and job state, evidence index, dispositions and receipts in the vault's SQLCipher catalog.
3. **Authorized historical projection in the vault** (§6): a new `VaultCaptureStore` entry point that accepts only historical captures, only inside a verified import capability, registers the source for privacy, and follows an explicit current-revision rule.
4. **Privacy and forget** (§7): imported conversations and their raw evidence are bound to the owner's source keys, so the MP-9C forget model covers them.
5. **Native picker G6** (§8): one backend command opens the OS dialog through `tauri-plugin-dialog` from Rust only; the webview gets no dialog permission and never names a path.
6. **Routing** (§9): import commands use the vault when the owner session has one, the legacy plaintext job otherwise (deprecated, unchanged).
7. **UI** (§10) after PR #215, under the gap protocol.

## 3. Versioning policy

| Data | Mutable? | Keyed by |
| --- | --- | --- |
| Raw payload (exact source bytes of one record) | never | payload SHA-256 |
| Evidence record (provenance: provider, envelope domain, member path, member SHA-256, manifest SHA-256, offset, length, record index, payload SHA-256 and length) | never | `evidence_id` (as RAW-01) |
| Parser output: projection (capture), disposition (projected / raw-only / rejected + reason), parser metadata (`provider_event_time`, ...) | replaced by a newer importer | `(evidence_id, importer_version)` |

- The evidence record contains **no parser output**. `metadata_json` moves from the evidence record to the versioned disposition row, so the evidence record of a given source slice is byte-identical under every importer version, and `E_EVIDENCE_CONFLICT` can only mean real corruption or tampering.
- `IMPORTER_VERSION` is bumped whenever a parser change can change any parser output for the same bytes. It enters the job key (as today), so a newer importer starts a new job instead of returning the old receipt.
- **Re-import is never required.** Data imported by an older importer stays valid and readable. Re-importing the same source with a newer importer reuses the raw objects and evidence records (byte-identical, no new storage), records new dispositions for the new version, and publishes new projections as new immutable capture revisions. The current revision is chosen by §6, so the owner sees the newer parse; older revisions stay as history and are never deleted by an import.
- The legacy plaintext path is not migrated to this model. It is deprecated, keeps its current behaviour and is not reachable on new installations.

## 4. Vault storage model

### Content kinds (security-core)

`ContentKind` gains three kinds with their own storage categories. They share the vault DEK and are separated by the AAD label (as the existing kinds are), not by derived subkeys:

| Kind | Label | Category | Identity | Contents |
| --- | --- | --- | --- | --- |
| `ImportRaw` | `import-raw/v1` | `import-raw/` | payload SHA-256 (32 bytes) | exact raw bytes of one record (at most 64 MiB, equal to the parsers' record limit and `ImmutableVaultStorage`'s object limit) |
| `ImportEvidence` | `import-evidence/v1` | `import-evidence/` | `evidence_id` | canonical JSON provenance record (§3) |
| `ImportSpool` | `import-spool/v1` | none (sealed with `CryptoVault::seal`, not an immutable object) | job key + item sequence in the AAD | staged item or staged raw payload |

Immutable objects reuse `ImmutableVaultStorage::write_immutable` (AEAD chunks, keyed storage names and content commitments, noclobber, ciphertext-only temporaries, identical-payload adoption after a crash). Names are HMAC-derived, so equal content across vaults is not linkable.

### Catalog (SQLCipher, `archive-index.sqlite3`, schema version bump with a forward migration)

```
import_jobs(job_key PK, provider, importer_version, manifest_sha256, phase, item_count,
            staged_root_sha256, published_through, created_at, completed_at, receipt_json)
import_evidence(evidence_id PK, provider, payload_sha256, payload_bytes, member_path,
                member_sha256, manifest_sha256, offset, length, record_index,
                source_key NULL)            -- index of the immutable evidence objects
import_dispositions(evidence_id, importer_version, outcome, archive_id NULL,
                    snapshot_id NULL, reason NULL, metadata_json,
                    PRIMARY KEY(evidence_id, importer_version))
import_items_done(job_key, seq, evidence_id, outcome, PRIMARY KEY(job_key, seq))
```

All member paths and reasons live only inside the encrypted catalog. Nothing source-controlled names a file.

### Spool

`<vault root>/import-jobs/<job_key>/` holds sealed spool files (`<seq:08>.item`, `<seq:08>.raw`), each sealed with `ImportSpool` and AAD `job_key || seq || role`. The spool is deleted when the job completes or is discarded. A spool file that fails to open, or whose plaintext hash differs from the staged root, fails closed (`E_STAGING_CORRUPT`); the owner restages from the source.

## 5. Job protocol (vault mode)

Same phases and guarantees as RAW-01 §4 and its review decisions D-F01..D-F19, with these changes:

1. **Measure / authorize / re-measure:** unchanged (`SourceManifest`, `authorize_import_session`, zip rules from MP-IMPORT-APP-01).
2. **Stage:** parse members through the hashing reader as today; each staged item and raw payload is sealed into the spool. Limits as today (`max_items`, staged bytes, record size).
3. **Verify:** root hash over the staged item plaintexts; the job row moves to `verified` in one catalog transaction.
4. **Publish item by item**, holding the vault fences in their documented order (privacy, then writer) and the import capability verified per item:
   1. `ImportRaw` object (adopted if present and identical, `E_RAW_CORRUPT` otherwise);
   2. `ImportEvidence` object (adopted if identical, `E_EVIDENCE_CONFLICT` otherwise);
   3. projection through §6 for `Conversation` items that validate;
   4. one catalog transaction: `import_evidence` row (insert or verify), `import_dispositions` row for this importer version (insert or replace), `import_items_done` row, and `published_through` every 64 items.
5. **Complete:** receipt from the done rows, phase `complete`, spool deleted, then one search-index sync (`IndexStore::sync_vault_with_check`) under the same lease. A failed sync does not undo the import; it is reported and retried by the existing sync path.

Crash and fence behaviour follow RAW-01: objects are content-addressed and adopted only when identical, catalog rows are written in one transaction after the objects exist, and a done row is the only completion point. Lock or revoke stops at the next item with `E_AUTHORIZATION`, and the spool stays sealed for resume. Cancel behaves as in MP-IMPORT-APP-01.

## 6. Authorized historical projection (index-core)

`VaultCaptureStore::save_authorized_import(&self, capability: &VerifiedImportItem, capture: Capture) -> Result<SaveReceipt>`:

- Callable only with a proof value minted by the import job inside `gate.with_verified_import_capability_bound`, not constructible elsewhere.
- Validation: `validate_historical_capture(capture, provider)`; `capture_method` must be `export-import` or `takeout-import`; no inline `data_url` or `asset_path`; size within `MAX_CAPTURE_BYTES`.
- Privacy: `register_source` (namespace from the provider, kind `conversation`, external key = provider conversation id) and then `require_visible`. A source the owner has forgotten is **not** re-imported: the item becomes `rejected` with reason "source was removed by the owner"; raw and evidence follow §7.
- Identity: the same `archive_id` and `snapshot_id` functions as live captures, so one conversation has one archive id whatever its origin.
- **Current-revision rule** (replaces the plain "newer `captured_at` wins" for imports):
  1. a live DOM capture (`manual-dom`, `automatic-dom`) that is current stays current;
  2. otherwise a newer `captured_at` wins;
  3. on equal `captured_at` between imports, the projection with the newer importer version wins (this is what makes a re-import with a better parser visible).

## 7. Privacy, forget and disclosure (MP-9C)

- Every projected conversation is a registered source. Raw-only and rejected items carry `source_key` when the record names a provider conversation id, and `NULL` otherwise (for example an unparseable record).
- Raw evidence and evidence records are not shown by any reader today. Any future reader must check `require_visible` for the evidence's `source_key`.
- Forget preview (`source_forget::impact`) must count the import evidence linked to a source. Logical forget hides projections and blocks re-import. Physical erasure of raw objects stays with MP-9C2 and is not claimed here.
- Evidence with `source_key NULL` cannot be forgotten per source. It is listed in the residual risks and covered by whole-vault deletion.

## 8. Native picker G6 (src-tauri)

- Dependency: `tauri-plugin-dialog`, pinned to an exact version compatible with `tauri = "=2.12.3"`. Lockfile and license review are part of the PR.
- **The webview gets no dialog permission.** The plugin is initialized, but the app capability files grant none of its JS commands. The dialog is opened from Rust only, inside one new command.
- `pick_import_source { provider, mode: "zip" | "folder", multiple: bool }`:
  - requires an unlocked owner session (`begin_unlocked`) and refuses while an import is running;
  - opens the native dialog (zip filter for `zip` mode; at most 8 files when `multiple`, for the Claude split export);
  - validates each path (absolute, local, not UNC or a device namespace, no link or reparse point in the chain, regular `.zip` file or directory) and mints one grant per path with the existing `grant_selection`;
  - returns `{ selections: [{ selection, label }] }`, where `label` is the file or folder **name** only, for display.
- Cancelling the dialog returns an empty list. The paths themselves never reach the webview or any log.
- **Size and memory:** measure the release `mind-place.exe` size and idle working set before and after the dependency, plus the working set while the dialog is open, and report all three in the PR (owner condition).

## 9. Command routing (src-tauri)

`inspect_import_source` and `start_import` take the vault when `owner_vault(&state)` is present; otherwise they use the legacy plaintext job (deprecated, unchanged). Encrypted vaults are no longer refused. All other rules from MP-IMPORT-APP-01 stay: one import or inspection at a time, credential re-authentication, count-only progress, cancel, the token check, and no MCP or extension reachability.

## 10. UI (after PR #215; not in the backend PR)

- **Placement:** Archive > Import dialog (placement matrix row 22, wireframe v1). The steps follow UI-PRINCIPLES §5 (Add): **Choose** (provider, then the native picker), **Review** (counts from `inspect_import_source`: files, conversations found, and plain words for what will be kept as evidence only), **Progress** (counts only, with Cancel), then a plain result.
- **Claude split export:** the Choose step accepts several zips and imports them one after another. Plain copy explains that conversations and projects come as separate files.
- All copy goes through i18n (EN and ID together), and no paths, hashes or codes appear in default views. A design gap ledger with screenshots is required, as for every UI PR.

## 11. Threat model additions

| # | Threat | Defense | Residual |
| --- | --- | --- | --- |
| V1 | Plaintext at rest in a vault | Spool and all objects are AEAD; catalog is SQLCipher | Process memory holds plaintext while parsing (as for live capture) |
| V2 | Webview obtains a dialog or a path primitive | No plugin permission in any capability; one backend command; grants are opaque, short-lived, capped and forgotten on Lock | A compromised renderer can still ask the owner to pick a file through the native dialog |
| V3 | Import resurrects a forgotten source | `require_visible` before projection; rejected with a generic reason | Raw objects of a forgotten source stay until MP-9C2 physical erasure |
| V4 | Cross-vault linkability of identical exports | Keyed storage names and keyed content commitments | Sizes of objects are visible on disk |
| V5 | Parser change silently rewrites history | Evidence immutable; projections are new revisions; old revisions are kept | Owner sees the newer parse as current (by design, §6) |
| V6 | Lock during import | Lease checked by every vault primitive and per spool write; the import stops `E_AUTHORIZATION`; spool stays sealed | An item may stop part-way; intents make resume converge (§17 P0-1, R1-2) |

## 12. Limits and performance

The record and object limits are both 64 MiB. Expected volume is that of the owner's real exports: ChatGPT 2,729 records (about 250 MB raw), Gemini 4,112 cards (about 25 MB), Claude 244. Each record costs two AEAD objects with fsync plus one catalog transaction. A benchmark on the owner's real ChatGPT export, through the vault harness (§14), is required before the PR leaves draft. If needed, catalog commits can be batched without changing the done-row rule.

## 13. Test plan

- **Policy:**
  - evidence bytes identical across two importer versions;
  - a newer version creates new dispositions and a new current revision;
  - a live capture stays current;
  - older revisions remain readable.
- **Vault job:**
  - no plaintext file under the vault root at any fault hook (scan the tree);
  - spool tamper → `E_STAGING_CORRUPT`;
  - crash after the raw object, after evidence, after the projection, and between checkpoints → resume converges;
  - lock and revoke mid-job;
  - cancel;
  - idempotent re-run;
  - re-import from a different export reuses raw objects and creates new evidence.
- **Privacy:**
  - a forgotten source is not re-imported;
  - forget impact counts import evidence;
  - an object written in one vault cannot be found from another vault's names.
- **Picker:**
  - no dialog permission in any capability file (repo contract check);
  - path validation (UNC, device, link, wrong extension);
  - grant cap, expiry and Lock;
  - label carries no directory part.
- **Routing:** vault present → vault job; legacy → legacy job; neither → existing error.
- **Fixtures:** all three providers through the vault job on the committed sanitized fixtures.

## 14. Qualification

- **Harness:** `import_trio_local --vault` creates a disposable **encrypted** vault in the run directory and runs the same checks (counts, idempotency, raw hash equality through vault reads) on the owner's real exports. Windows x64 only; one run per provider and per Claude part.
- **In-app run:** after the UI lands, the owner imports from the app on Windows: picker, review, progress, cancel, lock mid-import, and the result visible in Archive. This is the WP01 part of the WP10 batched runbook.

## 15. Not claimed / residual risks

1. Physical erasure of imported raw objects (MP-9C2).
2. Assets inside exports (images, files) are still measured but not ingested.
3. A folder that holds the zipped parts of a Claude split export is not one source. The owner picks the zips (multi-select) or an extracted folder.
4. Evidence without a provider conversation id cannot be forgotten per source.
5. Windows crash durability (directory fsync) is not claimed, as in RAW-01.
6. The legacy plaintext import path stays as it is: deprecated, and unreachable on new installations.

## 16. Questions for the owner

1. Current revision: a live capture stays current; otherwise the projection published last becomes current (RAW-01 D-F02, kept), so a re-import with a newer importer shows the newer parse. Older revisions stay selectable as a way back. **Recommended: yes.** (Replaces the earlier rule; see §17 R1-4.)
2. Allow multi-select of up to 8 zips of one provider in one picker call, imported one job per zip under one re-authentication. **Recommended: yes.** (Conditions in §17 R2-picker.)

## 17. Security review round 1 (independent reviewer, read-only, advisory) — decisions

Verdict at `14ddbd7`: CHANGES-REQUESTED, with 1 P0 and 6 P1. **Where this section differs from §§2–16, this section wins.**

| Finding | Decision |
| --- | --- |
| **P0-1** Vault writes inside `with_verified_import_capability_bound` deadlock the gate: it holds the non-reentrant gate mutex while the action runs, and every vault primitive calls `validate_lease`. Lock would then hang, and a redaction holding the privacy lock deadlocks against it | Per item: (1) take the **privacy fence** exclusively, once, then the writer fence; (2) verify the import capability with `verify_import_capability_bound` (a check that returns, holding nothing); (3) do every vault write **outside** any gate closure. Each primitive re-validates the lease, so a Lock stops at the next primitive. **Lock order:** privacy → writer → SQLite; the gate mutex is only ever taken briefly inside primitives and never held while waiting on a file lock. `save_authorized_import` uses an internal `save_under_privacy` (no second privacy handle; that would self-deadlock). Fences are released before the index sync, which takes `privacy_reader`. **V6 reworded:** a Lock may stop an item part-way; intents (R1-2) make the resume converge |
| **R1-1** New object folders make every online and portable backup fail; lost-catalog detection looks only at `archive/` | `import-raw/` and `import-evidence/` join the inventories of online backup, portable backup, restore and `verify_coherent_snapshot`. The expected storage-name sets are derived from the catalog (§4 tables plus intents). The spool folder is **excluded** from backups; a restored job in `staging` or `verified` is marked restage-required. `archive_objects_present` also checks the import categories, so a lost catalog with import objects fails closed (`InvalidIndex`) instead of creating an empty catalog |
| **R1-2** A crash, cancel or discard can leave objects with no catalog row, which then breaks backups | Before writing an item's objects, commit an **intent** row `import_intents(job_key, seq, evidence_id, payload_sha256)`. Backup verification expects objects named by done rows **or** intents. Objects are immutable and never deleted; an intent whose item never completed stays as the record of its objects, and the next import of the same bytes adopts them. Discard keeps intents. Tested with crashes at every step |
| **R1-3** `CryptoVault::seal` is capped at 32 MiB, but staged raw payloads reach 64 MiB and items about 40 MiB; the AAD encoding was ambiguous; one root hash cannot catch a swapped file | The spool uses the **chunked MPOS framing** (a mutable spool variant of `ImmutableVaultStorage` with per-chunk AAD), so there is no 32 MiB cap. AAD = `"import-spool/v1" ‖ job_key (32 B) ‖ seq (u64 BE) ‖ role (1 B) ‖ stage_nonce (16 B random, stored in import_jobs) ‖ chunk index`. Each staged file's plaintext SHA-256 is stored in a catalog row `import_staged(job_key, seq, role, sha256, bytes)` and checked when the file is consumed (`E_STAGING_CORRUPT`) |
| **R1-4** The current-revision rule went back on RAW-01 D-F02 and was not deterministic (`captured_at` = create time or fallback `now`; no per-snapshot importer version; no ordering of version strings; the "snapshot exists" path flips current unconditionally) | **Rule:** (1) a live DOM capture that is current stays current; (2) otherwise the projection **published last** becomes current, with the total order: catalog publication counter, then seq, then snapshot_id. The catalog stores per snapshot its origin (`live`, `import`, `migrated`) and a **numeric** importer version (`IMPORTER_VERSION_NUMBER: u32`, bumped with `IMPORTER_VERSION`); migrated or unversioned records sort as oldest. The same rule applies on the "snapshot already exists" path. Older revisions stay readable and selectable, so a bad newer parse can be undone by choosing an older revision (UI later) |
| **R1-5** Fields in the evidence record are still parser output (`record_index`, `source_identifier`, `envelope_domain`, `source_key`), so a re-import with a newer parser would still conflict | The immutable evidence record holds **source facts only**: manifest SHA-256, member path, member SHA-256, offset, length, payload SHA-256, payload length. `evidence_id` is unchanged (it already uses only these). `record_index`, `source_identifier`, `envelope_domain`, `source_key` and `metadata_json` move to the versioned disposition. Forget uses the union of source keys over all versions. **This supersedes RAW-01 D-F01 for the vault path**; the legacy plaintext path is not changed |
| **R1-6** Re-import writes the raw bytes of a forgotten source to disk again before the visibility check; `register_source` on a redacted source fails hard (`MemoryDenied`) and would block resume forever | Under the privacy fence and **before any object is written**, the staged source key is checked for redaction. For a removed source nothing is written: no raw object, no evidence, only a content-free disposition "source removed by the owner". The check runs before `register_source`, and `MemoryDenied` maps to the same outcome. A redaction commit deletes every import spool (ciphertext, temporary) and marks active jobs restage-required |
| P2 Stale duplicate conversation when a newer parse changes the conversation id | When a newer version maps evidence to a different `archive_id`, the old archive id is marked `superseded` in the catalog when no other evidence or live capture supports it. Superseded conversations are hidden from lists, not deleted |
| P2 Projection and disposition in separate transactions | The capture catalog rows, the current pointer, the disposition, the done row and the intent clean-up commit in **one** `archive-index.sqlite3` transaction |
| P2 Catalog migration | Forward v1→v3 and v2→v3 in `ensure_schema`; `integrity()` and `verify_backup_catalog` extended; an older build fails closed (`InvalidIndex`) on a v3 catalog (stated in release notes) |
| P2 Forget across databases | The import evidence count for a source is computed in index-core and bound into the forget preview hash, so an import between preview and confirm invalidates the preview. A source is registered for **every** record that names an id (raw-only and rejected too), so it can be forgotten. Gemini `-occN` and duplicate ChatGPT ids are separate source keys (stated) |
| P2 Job folder linkable | The spool folder is named `storage_name(ImportSpool, job_key)`, never the bare job key |
| P2 Proof value | `VerifiedImportItem` is single-use (consumed by value, neither `Clone` nor `Copy`), bound to lease epoch, job id, provider, evidence id and the staged (archive_id, snapshot_id). `save_authorized_import` re-validates the lease, recomputes the ids, and takes the provider from the proof, never from the capture |
| P2 Picker | Grant cap raised from 4 to 8 for one batch; grants are bound to the lease epoch and re-validated after the dialog returns, so a Lock while the dialog is open mints nothing. One dialog at a time (a slot). `check_path` also refuses mapped network drives (`DRIVE_REMOTE`) and cloud placeholders that are not local. Only the Rust `FileDialogBuilder` is used, off the main thread; the plugin's JS `open` (which widens fs and asset scopes) is never permitted |
| P2 Tauri ACL check | `verify:repo` gains an **exact allowlist** check of every capability, including inline `app.security.capabilities` in `tauri.conf.json` and `tauri.windows.conf.json` (today only `core:default`). A runtime test asserts that `plugin:dialog\|open` from the webview is refused |
| P2 Cross-process job lock | A job lock file outside the vault root (app data folder), so backup inventories are unaffected |
| P2 Index sync | Through `serialized_archive_index_writer` and `disclosure_fence`, as the existing sync does |
| P3 Cost of deduplicated raw | An existence check (read and compare) runs before encrypting a full temporary copy |
| P3 Memory and disk | The spool is read chunk by chunk; a disk-space preflight (spool plus objects ≈ 2–3× the raw size) runs before staging; a synthetic 64 MiB-record benchmark joins the real-export benchmark |
| P3 Windows durability | A completed-job re-run verifies that the objects of every done row are present (as legacy `verify_published`) |
| P3 Dispositions | Append-only (one row per evidence, version and job), with the latest per version as the effective row; no history is lost |
| P3 Identity functions | One shared `archive_id` / `snapshot_identity` function exported from archive-core and used by both stores |
| P3 Residual risks added | RAW-01 imports carried into the vault by the legacy migration stay opaque archive objects (not deduplicated, not forgettable per record). A hostile export can name any conversation id and become current over earlier imported revisions (never over a live capture) |
| Test plan additions | Lock and forget during publish (the app stays lockable); backup and restore after an import, with a spool present and after a crash with orphans; schema upgrade and downgrade; lost catalog with import objects; size boundaries (32–64 MiB raw, 40 MiB item); `record_index` shift between versions; current-revision cases (equal create time, Gemini fallback time, migrated captures, older snapshot re-projected); forget while a job is paused, preview staleness, no raw for a removed source; picker (Lock during the dialog, 8 selections, network drive, ACL runtime test); MCP and UI reads during an import; a second app instance; plaintext scan of the vault root, the app data folder and `%TEMP%` |
| Owner Q2 conditions | One re-authentication mints one capability per selected zip, each bound to its own measured manifest; the credential is not kept between jobs. Each part is its own job: a failed part does not undo the others and is reported per part. One provider per selection |
