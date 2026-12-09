# MP-UI2 security gate: design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`). It is not edited.

Screens touched: the security gate shown before unlock (`src/ui2/security/gate.ts`, `gate.css`), which replaces the classic `src/security.ts` markup and `src/security.css`. `src/security.ts` now only re-exports the gate. The 17 classic tokens left in `src/base.css` are removed; `base.css` keeps element resets and reads UI2 tokens.

All rows use only the pattern catalog (`UI-PRINCIPLES.md` §5) and the token set (§7): no new colors, sizes, radii, spacings or control styles. Copy goes through the UI2 catalog (`gate.*`, 42 keys, EN and ID). No error code, path, hash or revision is ever shown; backend reasons map to plain words (`securityErrorKey`).

## What the guide shows (built as drawn)

`lockScreen()` in the guide: centered card, brand mark, title "Mind Place is locked", one lead line, "PIN or password" field, wide primary "Unlock", ghost "Use recovery code". Built with the guide's own EN/ID strings (`lock.title`, `lock.sub`, `lock.field`, `lock.unlock`, `lock.recovery`).

## Design gap ledger (states the guide does not draw)

| capability | person's job | class (§5) | destination (§6) | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| First-run setup | "Create the secret that keeps Mind Place locked." | Add / create (single step) | Security gate (pre-unlock, existing) | Same lock card; field + hint below, second field "Type it again", one primary | n |
| Honest encryption note on first run | "Know what locking does and does not protect." | Status | Security gate | One muted sentence under the form (replaces the classic technical sentence) | n |
| Wrong secret / rate limit / weak secret / bad state | "Understand why it did not open and what to do." | Status | Security gate | Field error line (`ui2-field-error`, `role=alert`, assertive) | n |
| Offline recovery unlock | "Open the vault with my recovery code." | Add / create | Security gate (guide's "Use recovery code" button) | Same card: lead hint, two fields, one primary, ghost Cancel; Escape cancels | n |
| Recovery-code ceremony (encrypted vault setup) | "Save my recovery code before the vault is created." | Add / create (Review step) | Security gate | Card with code block (mono token, sunken surface), confirm field, checkbox, one primary | y (code display treatment) |
| Locking in progress | "See that Mind Place is locking." | Status | Security gate | One status sentence (`role=status`) | n |
| Lock not confirmed (+ retry) | "Know Mind Place may still be open and retry the lock." | Status | Security gate | Card with title + one alert sentence + one primary "Try locking again"; never an unlock form | n |
| Fail-closed startup | "Know the lock screen failed and that nothing is open." | Status | Security gate | Card with title + one alert sentence; no form | n |
| Language and theme before unlock | "See the lock screen in my language and theme." | Configure (read-only reuse) | Security gate | Reads the saved UI2 language and appearance (device-only, no secret); defaults to English and the system theme | y (behaviour change: the lock screen after Lock now stays in the saved language instead of English) |

## Security contract (reused, not redesigned)

- Starts locked; the shell mounts only through `onUnlocked`, after the native unlock.
- Secrets are read once and cleared from inputs before any await; never stored, logged or put in a URL. The recovery code is inserted only with `textContent`.
- Reload while unlocked (#262, `Ctrl+R`): the orphaned native session is revoked and Lock confirmed before an unlock form appears; if Lock is not confirmed, no form is shown. An unlock that races a still-live session is retried exactly once after a confirmed Lock.
- Empty input never reaches the backend (so it cannot consume rate-limit attempts).
- Lock still renders "Lock not confirmed" with retry when the native Lock is not proven.

## Evidence

Screenshots: `docs/ui/evidence/mp-ui2-security-gate/` (`audit.json` lists all 32), produced by `node scripts/ui2-security-gate-visual.mjs` (local run used `GATE_VISUAL_CHANNEL=msedge`).
- Lock screen: light + dark × EN + ID × wide (1280), laptop (1024), narrow (400).
- Gap states (setup, wrong secret, recovery, recovery-code ceremony, lock not confirmed): light + dark × EN + ID at laptop width.
- Every screenshot asserts: no browser errors, zero horizontal overflow, no technical strings, correct `lang`, heading/lead/error contrast ≥ 4.5:1.

Technical strings visible in default view: none (the recovery code is the owner's own secret, shown once by design during setup).
i18n: 42 `gate.*` keys in EN and ID; catalog parity and UI2 lint pass (`npm run verify:repo`).
Accessibility: secret field focused on mount; Enter submits; errors announced (`role=alert`, `aria-live=assertive`); busy forms carry `aria-busy`; recovery Escape/Cancel returns focus to "Use recovery code"; retry button focused on "Lock not confirmed".
Deviations from the guide: none in the drawn lock screen. The guide's title is `h3` inside a modal; here it is the page `h1` of a standalone screen (same text and scale token `ui2-h2`).
