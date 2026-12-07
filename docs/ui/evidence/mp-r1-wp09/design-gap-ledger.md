# Design gap ledger: MP-R1-WP09 sign-in notification (Windows)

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
