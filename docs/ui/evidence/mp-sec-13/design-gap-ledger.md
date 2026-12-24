# MP-SEC-13 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 `2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`). The guide was not edited.

Screens touched: the locked gate (first run, unlock errors, offline recovery) and Settings, "Privacy & lock". No new destination, route, color, size or control style.

Evidence: `gate-setup-*`, `gate-cannot-open-*`, `gate-recovery-*`, `settings-security-*` and `settings-password-*`, in light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390). Produced by `node scripts/ui2-mp-sec-13-visual.mjs` over the real UI2 shell and gate with mocked native calls and synthetic values. The script fails if a screen scrolls sideways.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Change password | Replace the password that opens the archive. | Security | Settings, Privacy & lock | One settings row with a secondary button and a dialog with three fields; inline result | y |
| Length hint for a new password | Know whether the new password is long enough. | Security | Gate first run and recovery, the password dialog | Existing field hint line under the field | y |
| Reset a forgotten password | Get back in with the recovery code. | Recovery | Locked gate | Existing recovery form, now code plus new password twice | y |
| Lock with Windows | Choose whether locking Windows also locks Mind Place. | Security | Settings, Privacy & lock | One settings row with a switch; the description says what each position means | y |
| Automatic lock | Not leave the archive open when away. | Security | Settings, Privacy & lock | Sentence in the existing Lock row | n |
| What encryption does not stop | Not believe more is protected than is. | Security | Settings, Privacy & lock; first run note | Existing row description | y |

Technical strings visible in default view: none added.

i18n: English and Indonesian keys added together.

Accessibility: every field has a label, the length line is a polite status, errors are alerts, the switch is named by its row title, the dialog keeps the existing focus trap and returns focus to its button. A real screen reader pass is `NOT_RUN`.

Not verified: the native Windows window, real sleep and Windows lock, and Gate L (all `NOT_RUN`).

Deviations from the guide: none.
