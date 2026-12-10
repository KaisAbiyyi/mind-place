# MP-R1-WP03-F1 design gap ledger (migration screen)

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (Settings, Storage & maintenance card). The guide was not edited.

Screens touched: Settings (one new row in Storage & maintenance, one new dialog), Home (one quiet banner, only while an upgrade is needed). No new top-level destination, no change to the locked gate or unlock flow.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Upgrade older encrypted saved data | "My vault was created by an older version; let me upgrade it safely, with a backup I choose." | Configure, Add/create, Status | Settings > Storage & maintenance | Settings row (tag when current, "Upgrade" button when needed); dialog with steps Choose / Review / Upgrading (same as the online backup dialog); typed full folder path, as in the backup dialog (no native picker exists for it in the catalog) | y: placement chosen by the reviewer, owner may veto; typed path instead of a native picker |
| Notice an upgrade is waiting | Find out without visiting Settings by chance. | Warning | Home | One warn banner with one action ("Open Settings"); hidden when current, unknown or failed | y |

Technical strings visible in default view: none. Versions appear only in the collapsed Technical details. Backend codes map to fixed EN/ID sentences. The folder is shown only as typed (trailing separator tidied); the backup file name is generated.

i18n: 33 `set.mig.*`/`set.tech.data*` keys in both catalogs; parity, placeholder and raw-detail checks in `test/ui2-vault-migration.test.ts`.

Evidence:
- Screenshots in this folder (60): `home-*` (pointer), `settings-*` (upgrade needed), `choose-*`, `review-*`, `done-*` (result and up-to-date row), in light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390). Produced by `scripts/ui2-vault-migration-visual.mjs` from the real shell, tokens and primitives with a mocked native layer and synthetic data. Settings captures use a taller window of the same width, because the shell scrolls its own content. The script reports no horizontal overflow and no browser errors.
- Seen in the narrow Indonesian captures: the top-bar breadcrumb shortens "Pengaturan". That is the existing shell, not changed here.
- `tsc --noEmit`, `verify-ui-rules`, `verify-repo` and all `test/ui2-*.test.ts`: pass locally.
- Full `test:web` and cargo locally: **NOT_RUN** (CI runs them). Native Windows/WebView2: **NOT_RUN** (covered by the WP10 Gate L).
- Keyboard/focus: covered in tests (focus return, Enter once, Escape clears the secret); screen-reader pass **NOT_RUN**.
