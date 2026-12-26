# Design gap ledger: MP-R1-WP10 Gate L fixes

Screenshots: `scripts/ui2-wp10-gate-l-visual.mjs` (real shell and gate, mocked native calls, synthetic data), named
`<screen>-<theme>-<locale>-<size>.png`. No new destination, colour, size, radius, spacing or control style.

| Capability | Person's job | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- |
| Browser connected to another Mind Place | I see that my browser uses a different copy of Mind Place, and I can switch it to this one. | Connect, with a danger/revoke step | Connections > Browsers | List row with one status tag; inline two-step (Cancel + Use this copy) that says what is not affected | y (wording) |
| Why a browser could not be registered | I learn what went wrong and whether trying again helps. | Warning | Connections > Browsers, above the rows | One-sentence banner; replaces the title plus "Unlock or try again" line | n |
| A required password field is empty | I see which field is still empty without typing everything again. | Configure (validation) | Locked gate (first run, recovery); Settings > Change password | Existing error line and banner; focus moves to the field | n |
| Pick the backup folder | I choose where the backup goes without typing a path. | Add / create, step 1 | Settings > Back up; Settings > Upgrade your saved data | Same as Add folder in Sources: system window, folder name with Change, "Paste a path instead" disclosure | n |

Copy (EN + ID): `conn.otherInstall*`, `conn.switch*`, `conn.regErr.*`, `gate.err.need*`, `set.pw.needCurrent`,
`set.bk.pick*`, `set.bk.errPick`, `set.bk.folderHint`, `set.mig.folderHint`.

Screens: `browser-other`, `browser-confirm`, `browser-error`, `setup-required`, `recover-required`,
`password-required`, `backup-choose`, `backup-picked`. The upgrade dialog uses the same folder step and is covered by a
test, not by its own screenshots.

The switch control has the red look of the inline two-step pattern; the pattern has no neutral variant.
