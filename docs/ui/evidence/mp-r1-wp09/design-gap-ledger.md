# Design gap ledger: MP-R1-WP09

## 1. Sign-in notification (Windows)

| Field | Entry |
| --- | --- |
| Job (one sentence) | When Claude or Gemini asks to sign in, I can allow or refuse it right away, without finding the Mind Place window. |
| Classification | Notification for an existing decision (remote sign-in consent, MP-ADR-018 T13). Not a new destination or a new flow. |
| Destination | Windows notification centre, plus the existing places: the shell's floating sign-in toast and Connections > Advanced "Waiting for you". Nothing is added inside the app. |
| Pattern | Native Windows toast (`ToastGeneric`): two text lines and two buttons. It is drawn by Windows, not by the app, so app tokens do not apply. No new colour, size or control style is added to the app. |
| Copy (i18n, EN + ID together) | Reuses existing keys: title `conn.remote.bannerOne` ("{app} is waiting for you to allow it" / Indonesian equivalent), body `conn.remote.bannerV`, buttons `conn.remote.allow` / `conn.remote.deny`. The shell sends them in the current language; the desktop fills in `{app}` only. |
| Default view content | Only the name the owner gave the app. No request id, client id, address, code or token (T15). Checked by `sign_in_notice.rs` unit tests and `test/ui2-sign-in-notice.test.ts`. |
| Security behaviour | Bound to one waiting request and the unlock epoch through a single-use ticket kept in memory. It expires with the request, is withdrawn when the request is decided in the app or the gateway stops, and does nothing when locked or after an epoch change (`tests/oauth_core.rs::consent_notice_is_bound_single_use_and_fails_closed`). |
| Screenshots | **NOT_RUN.** A native toast cannot be captured by the headless visual harness. The owner captures it in the WP09 L run (light/dark Windows theme, EN and ID). The in-app surfaces did not change. |
| Owner review items | (1) The toast stays until acted on, expired or withdrawn (`duration="long"`). (2) Clicking the toast body does nothing yet (it does not focus the window). (3) The toast appears only on installed builds whose Start-menu shortcut carries the app id `com.kaisabiyyi.mindplace`; a `npm run dev` session may show no toast. |

## 2. Remote notice on Choose chats (MP-ADR-018 Amendment 1, follow-up #4)

| Field | Entry |
| --- | --- |
| Job (one sentence) | Before I let Claude or Gemini on the web read a chat, I understand that the chat's text goes to that company and that hiding passwords and keys is best-effort. |
| Classification | Explanatory notice inside an existing decision (granting chats to an app). Not a new destination, flow or control. |
| Destination | The existing Choose chats dialog (Connections > Remote apps > Choose chats), on the Choose step under the lead line and on the Review step under the intro. Shown only for remote apps (`remote: true` from `connections/remote.ts`); the local AI app access list (`ai-access.ts`) does not show it. |
| Pattern | Existing banner primitive `createUi2Banner` with the neutral tone (role `status`, not `alert`, so it is not announced as an error). No new colour, size, radius, spacing or control style. |
| Copy (i18n, EN + ID together) | New keys `grants.remoteNoticeTitle` ("The chats you allow are sent to {app}'s AI provider" / "Obrolan yang kamu izinkan dikirim ke penyedia AI {app}") and `grants.remoteNoticeBody` (text leaves this computer; Mind Place hides passwords, keys and private links it can recognise but cannot catch everything; do not allow chats with secrets you would not share). Only the name the owner gave the app is filled in. |
| Default view content | No ids, protocol names, masking rules or byte limits. The technical detail (Secret-Shield, 64 KiB fetch cap) lives in MP-ADR-018 Amendment 1 and the tool descriptions, not in the UI. |
| Tests | `test/ui2-choose-chats-dialog.test.ts`: "remote apps get a plain-words notice on both steps, in English and Indonesian; local apps do not". |
| Screenshots | **NOT_RUN** in this session (no visual harness run for this dialog here). The owner captures light/dark, EN/ID, wide/laptop/narrow during the WP09 L run, step "Per cell 1". |
| Owner review items | (1) Wording: is "AI provider" clear enough, or should it name the company (Anthropic, Google)? The app name is owner-chosen, so the company is not known for certain. (2) The notice is shown every time the dialog opens; there is no "don't show again". |
