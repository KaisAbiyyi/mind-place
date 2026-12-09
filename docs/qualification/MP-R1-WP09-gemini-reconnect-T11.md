# MP-R1-WP09: Gemini reconnect after Lock (T11), investigation

Status: **investigation and documentation only. T11 is unchanged.** Gate L follow-up 1 from [`MP-R1-WP08-L-hasil.md`](MP-R1-WP08-L-hasil.md).

## What the owner saw (Gate L, 2026-12-06)

After Lock and unlock, Claude did not need a manual reconnect in its own UI. The Gemini app needed the full connect flow from its settings again, including the Allow step in Mind Place.

## What the gateway does on Lock (code facts)

- Lock changes the unlock epoch. Every pending sign-in, authorization code, access token and refresh token is bound to the epoch (`oauth/mod.rs`, `purge`). The lifecycle also calls `OAuthCore::revoke_all`. Client registrations persist.
- The cloud listener and the Funnel close (`cloud_gateway.rs`, `stop_session`). After unlock remote access stays **off** until the owner turns on Sharing, gives consent and presses Start (T11: "Restart requires fresh consent").
- After restart, an old access token gets `401` with `WWW-Authenticate: Bearer error="invalid_token", resource_metadata="…"` (RFC 6750, RFC 9728). An old refresh token gets `400 invalid_grant` (RFC 6749 §5.2). Both are covered by `tests/oauth_core.rs::t11_lock_and_revoke_all_invalidate_everything` and the socket tests in `tests/cloud_gateway.rs`.

Both clients therefore receive exactly the same, standard signals. The server does not treat Claude and Gemini differently after Lock.

## Why the clients behave differently (assessment)

These points are **inferred from the observed behaviour and the protocol, not verified** against vendor source code.

1. **Claude** reacts to `invalid_token` / `invalid_grant` by starting a new authorization in the background or on the next tool use. It opens the consent page, the owner presses Allow in Mind Place, and the connector keeps its place in Claude's UI. From the owner's point of view this is "no manual reconnect", even though a fresh consent did happen.
2. **The Gemini app** (Connected Apps) appears to mark the connection as disconnected when the refresh fails. If the gateway is off at that moment (between Lock and the owner's restart), the request may fail with "could not be reached" first. Either way, the user then has to reconnect from Gemini's settings.
3. **Timing makes it worse.** Gemini waits only a short time for `/authorize` to answer (shorter than the gateway's 110 s), so the owner must find the Mind Place window quickly.

## Options considered

| Option | Keeps T11? | Decision |
| --- | --- | --- |
| Keep refresh tokens across Lock | No: Lock must revoke all tokens | Rejected |
| Auto-approve a known client after Lock | No: T13 needs the owner's consent for every authorization | Rejected |
| Keep the gateway running while locked | No: the gateway may run only while unlocked | Rejected |
| Return a different error so Gemini retries silently | No standard error makes a client re-authorize without the user; inventing one risks breaking Claude | Rejected |
| **Make the consent step fast:** a Windows notification with Allow/Deny bound to the one waiting request | Yes | **Done in WP09** (follow-up 3) |
| Keep registrations so only consent is asked again | Already the case (registrations persist; only tokens die) | No change |

**Light fix shipped:** none on the protocol side, because the server already sends the standard signals. The owner-facing friction is reduced by the sign-in notification (`src-tauri/src/sign_in_notice.rs`). It lets the owner press Allow within Gemini's short wait without finding the window.

## How to confirm in the next L run

In [`MP-R1-WP09-L-runbook.md`](MP-R1-WP09-L-runbook.md), step "Lock", record for each client:

- whether the client asked again on its own;
- whether the Windows notification appeared;
- whether Allow from the notification completed the reconnect;
- whether Gemini still needed its settings page.

That evidence decides whether anything more is worth asking Google about.
