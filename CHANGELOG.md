# Changelog

All notable user-facing changes to Mind Place are documented here.

The project follows Semantic Versioning while the desktop app remains pre-1.0. The browser extension has an independent version because Chrome extension updates may ship without changing the desktop binary.

## Unreleased — first rights-cleared MIT distribution (pending release gate)

### License and attribution

- Target first-party license: MIT, replacing AGPL-3.0-or-later for source revisions distributed after the relicensing rights and third-party review gate passes.
- Existing AGPL-licensed source/binary distributions remain valid under their original grants; there is no retroactive revocation.
- Bundled dependencies and the OpenAI tunnel helper remain under their respective upstream license terms; the Windows package must continue including third-party notices.
- See [MIT transition audit](./docs/licensing/MIT-TRANSITION.md) for remaining provenance gates and the effective commit/tag to record after approval. No new MIT release tag has been published by this change.

### Import into the encrypted vault (MP-R1-WP01 phase 2)

Design: `docs/implementation-plan/2026-11-29-mp-r1-wp01-phase2-vault-import-design.md`.

- **Vault catalog v3, one-time migration.**
  - The encrypted archive catalog (`archive-index.sqlite3`) moves to schema v3: import jobs, evidence, dispositions, capture origin and a publication counter.
  - The first start of this version migrates a v1 or v2 catalog in one transaction. It decrypts **every** saved capture once to record its origin (live, migrated, or unknown if unreadable), so the start takes longer the larger the vault.
  - An object that cannot be read is recorded as `unknown` and is protected like a live capture: an import never replaces it as the current version.
- **No downgrade.** An older build refuses a v3 catalog and fails closed (`MP_INDEX_INVALID`). Keep a backup made before upgrading if you may need to go back.
- **Importer version `mp-import-raw-01/2`.** It is bumped with its new number 2 because the phase 1 parser changes alter results for identical export bytes. On the deprecated plaintext import path:
  - re-importing an export that a phase-1-era build imported is a new job;
  - a record whose parser metadata (`metadata_json`) changed fails with `E_EVIDENCE_CONFLICT` instead of returning the old receipt.
  
  New installations never use that path.
- **Backup format v2.**
  - Portable and online backups now include `import-raw/` and `import-evidence/`. Objects of finished import items are required; objects named only by an interrupted batch are allowed.
  - The import staging spool is never backed up, and a restored unfinished import restages from its source.
  - Older builds refuse a v2 backup, and **this build refuses v1 backups made by older builds**: make a new backup after upgrading.
  - Backups are refused while an import runs ("An import is in progress").
- **Import speed.** Importing into the encrypted vault is about 5–6× slower than the old plaintext path. Owner's real exports on Windows x64: ChatGPT 10.6 min vs 1.9 min (2,729 conversations), Gemini 15.6 min vs 2.5 min (4,112 cards).
- **New dependency `tauri-plugin-dialog =2.8.4`**, for the native file picker.
  - It is opened from Rust only. The webview has no dialog permission: `capabilities/default.json` stays `["core:default"]`, and `verify:repo` enforces that exact allowlist.
  - Measured cost (release build, Windows x64, `0505f91` against the same tree without the plugin):
    - `mind-place.exe` grows by 195,584 bytes (13,381,120 → 13,576,704, +1.5 %).
    - Idle memory of the app process about 20 s after launch shows no measurable change (median of 3 runs each):
      - working set 28.9 MiB without the plugin and 28.9 MiB with it;
      - private bytes 6.2 MiB without and 6.1 MiB with.
    - Memory while the native dialog is open was not measured.

## 0.2.5 — 2026-10-16

### Added

- Optional automatic saving for currently loaded ChatGPT messages, disabled by default and enabled through optional origin permission.
- Immutable automatic capture revisions with explicit partial-capture provenance.
- Browser activation and status handling for automatic saving.

### Improved

- Faster manual history capture with bounded bottom-first traversal and progress controls.
- Original conversation/message timestamps for archive ordering when ChatGPT exposes them.
- Local archive revision browsing, Markdown export, search, and legacy archive import.
- Windows x64 packaging with a Tauri desktop reader and native capture host.

### Privacy and safety

- Automatic saving never scrolls the page or loads older messages.
- Manual scrolling runs only during an explicit Save job and remains stoppable/cancellable.
- Temporary/private conversation checks and minimal extension permissions remain enforced.
