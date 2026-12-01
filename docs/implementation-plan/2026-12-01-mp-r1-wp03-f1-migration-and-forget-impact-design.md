# MP-R1-WP03-F1 — Design Note: Consented encrypted v9→v10 migration and curated forget impact

Status: implementation note for claimed task `MP-R1-WP03-F1`. Not an acceptance claim; requires CI at the exact head, independent read-only review (Sonnet 5.5 High) and the owner's merge decision.

- **Notion card:** `MP-R1-WP03-F1 · Consented encrypted v9->v10 migration flow and curated forget preview` (GitHub issue #229)
- **Origin:** follow-up from the independent review of PR #220 (`MP-R1-WP03`); blocks `MP-R1-WP10`.
- **Resource locks:** `vault-unlock`, `memory-privacy-forget`
- **Base SHA:** `f390e7a29ece70528fc455a4ef6f28d1248bb43b` (`main`)
- **Environment:** Cloud/worktree. No native Windows qualification is claimed or replaced.

## 1. Problem

1. `StateStore::open_encrypted` refuses to upgrade an existing encrypted state database (`MP_STATE_MIGRATION_REQUIRED`), correctly: a silent in-place upgrade without a backup is unsafe and a plaintext snapshot would leak. `StateStore::migrate_encrypted_with_backup` exists but nothing called it, so an owner with a v9 encrypted vault could unlock yet every state-backed command (curation, forget, MCP reads) failed with no way forward.
2. `SourceForgetPreview` counted claims and import evidence only. Since v10 a tombstone also conceals curated nodes, edges and topic memberships, so the owner confirmed an irreversible step on a disclosure that omitted most of what it hides.

## 2. Decisions

### 2.1 Migration is a separate, owner-consented maintenance path, not part of unlock

Unlock stays unchanged. State opens are lazy per command, so a v9 vault already unlocks; the failure only appears on the first state-backed command. Folding migration into unlock would upgrade without a chosen backup destination or an explicit act, which is the behaviour the refusal exists to prevent. Two commands are added instead:

| Layer | API | Behaviour |
| --- | --- | --- |
| `state-core` | `StateStore::encrypted_schema_status(path, key, gate, lease)` | Read-only. `None` = no database yet. Validates identity, key and recorded migration checksums like an ordinary open. Future or unversioned databases are errors, never "migratable". |
| `index-core` | `VaultCaptureStore::state_migration_status()` | Derives the vault state key, calls the above. |
| `index-core` | `VaultCaptureStore::migrate_state_with_backup(dest)` | No-op (no backup) when already current; otherwise checks `dest`, runs `migrate_encrypted_with_backup`, then re-reads the stored version before reporting. |
| `src-tauri` | `get_vault_state_migration_status` | Read-only unlocked check. |
| `src-tauri` | `migrate_vault_state_with_backup(destination, secret)` | Requires a fresh owner re-authentication, an absolute path, and commits serialized with Lock. |

### 2.2 Consent and Lock serialization

- The owner re-enters the unlock secret for this call. The proof is bound to the live lease and is not stored or reused; failures share the unlock backoff.
- The migration commits under `document_authority_gate` via the existing `commit_serialized_with_lock`, so exactly one ordering exists: Lock first → nothing is written and the error is truthful; migration first → Lock waits and the command reports the committed result. The gate is held for the backup plus schema upgrade of a single SQLite file, so a Lock pressed meanwhile is delayed, never skipped.
- No MCP, renderer-held secret or token exposure: the renderer receives `{ current_version, target_version, migration_required }` and a receipt `{ from_version, to_version, backup_written }`. No path, key or secret is ever returned or logged.

### 2.3 Backup destination safety

`migrate_encrypted_with_backup` rejects a destination lexically inside the vault. A lexical `starts_with` is bypassable (`..` segments, differently cased spellings), so `check_backup_destination` additionally requires: absolute path; no `.`/`..` components; an existing parent whose **canonical** form is not inside the **canonical** vault root; and a file that does not exist (never overwrite or adopt). The original spelling is what is then used, so state-core's own symlink/reparse-point refusal still applies at the moment of use.

### 2.4 Curated forget impact

`SourceForgetPreview.curated_impact: CuratedForgetImpact { nodes, edges, topic_memberships }`, always counted in the same transaction as the claim impact. The counts follow the **read-surface concealment rules** (`curated_node_has_redacted_source`, `list_topic_curated_edges`, `membership_is_redacted`), so the preview cannot promise less than the tombstone does:

- **nodes:** distinct accepted nodes with *any revision* whose evidence cites the source (a concealed node hides its whole history);
- **edges:** edges whose own evidence cites the source, **or** either endpoint of which is a concealed node;
- **topic memberships:** the source's own membership, memberships citing it as evidence, and memberships holding a concealed curated node or a memory claim that cites it.

The sorted identifiers (not just counts) are bound into `preview_sha256`, so a different set of equal size also invalidates the preview. Preview and confirm share one `full_impact` function (claims → import hook → curated), so they cannot drift. Staged, unpublished generations are not counted: they are not accepted records, and redaction already blocks them from publishing.

## 3. Non-claims and residual limits

- **Not a vault backup.** The migration backup is `state.sqlite3` only, encrypted under the vault-derived state key; it is restorable only with the same vault. It does not copy archive, index or document databases. Use the online backup for a vault backup. No restore flow is added.
- **A logical tombstone keeps immutable curated quotes until physical erase** (unchanged; `physical_inventory_complete` stays `false`). The curated counts disclose what is *concealed*, not what is erased.
- **Legacy plaintext** state is untouched; its migration keeps its existing automatic `VACUUM INTO` backup.
- **No graphical surface** is added (see §5). The commands are reachable by native callers and tests only until the owner decides the UI.
- A failure after the backup file was created leaves it in place for the owner to dispose of; nothing is deleted.
- Native Windows/WebView2 behaviour is not exercised by this task.

## 4. Verification

See the PR for exact-head results. Tests added:

- `state-core/tests/encrypted_migration.rs` — schema status: no DB, v9, idempotent and non-mutating, wrong key, after migration.
- `state-core/tests/source_forget_curated.rs` — counts for nodes/edges/memberships including the endpoint-concealed edge and evidence-cited membership, a zero-impact control, hash invalidation when curated state changes between preview and confirm, and that the previewed numbers equal what the readers actually stop returning.
- `index-core/src/vault_state_migration.rs` — v9 vault status/migrate through the real vault key, no-op when current, absent DB, unsafe destinations (relative, inside vault, `..` detour, cased-spelling, missing parent, existing file), locked vault.
- `src-tauri/src/state_migration_commands.rs` — wrong secret / relative path change nothing, consented migration unblocks `open_state_store`, existing file never overwritten with a specific error, sanitized errors (no OS paths), Lock-before-commit refuses without mutation.

## 5. Design gap ledger (UI work rules)

| Field | Entry |
| --- | --- |
| **Job** | "My vault was created by an older version; let me upgrade it safely, with a backup I choose." Also "show me what forgetting this chat will hide before I confirm." |
| **Classification** | Settings → Storage (maintenance) for migration; the forget preview belongs to the not-yet-built Memory/Library forget flow. |
| **Existing guide coverage** | None. The placement matrix lists "graphical legacy migration UI" and forget UI as not built, with "no fake controls". |
| **Pattern considered** | The Settings → Storage online-backup card (destination path + confirm) is the nearest catalog pattern, but it asks for a generation number and shows raw paths and counts, and it would add a destructive-adjacent control to a surface the guide does not show. |
| **Outcome** | **`BLOCKED-DESIGN` for the graphical surface.** Nothing was built in `src/` and no copy was added to the i18n catalogs. This task delivers the native API and the error contract (`MP_STATE_MIGRATION_REQUIRED`, `MP_VAULT_BACKUP_DESTINATION_EXISTS`, `MP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED`, and `MP_INDEX_AUTHORITY:unsafe state path` for a destination inside the vault) a UI will key on. |
| **Needs owner decision** | Where the upgrade prompt appears (on the locked gate after unlock vs. Settings → Storage) and the human wording EN/ID, with technical detail behind Details/Info. |
| **Evidence** | N/A: no UI change, so no light/dark, EN/ID or breakpoint screenshots apply. |
