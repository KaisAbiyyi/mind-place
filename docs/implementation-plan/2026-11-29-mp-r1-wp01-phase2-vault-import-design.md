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
- Parser output (for example Gemini `provider_event_time`, raw-only reasons) is part of the immutable evidence record, so an improved parser makes an identical source produce a different record (`E_EVIDENCE_CONFLICT`) under the same `IMPORTER_VERSION`.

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

`ContentKind` gains three kinds with their own derived keys and storage categories:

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
| V6 | Lock during import | Lease checked per item and per spool write; next item fails `E_AUTHORIZATION`; spool stays sealed | One item in flight completes |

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

1. §6 rule 3: when the same conversation is imported again by a newer importer from the same export, the newer parse becomes current. **Recommended: yes.**
2. §8: allow multi-select of up to 8 zips (Claude split export) in one picker call. **Recommended: yes.**
