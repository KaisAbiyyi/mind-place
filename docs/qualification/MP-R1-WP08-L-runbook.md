# MP-R1-WP08 L gate: owner runbook (short English version)

The full step-by-step guide is in Indonesian: [`MP-R1-WP08-L-panduan-owner.id.md`](MP-R1-WP08-L-panduan-owner.id.md). Evidence template: [`MP-R1-WP08-L-template-bukti.md`](MP-R1-WP08-L-template-bukti.md). Status: `NOT_RUN`.

**Who and when.** The owner runs this by hand (MP-ADR-018 D7), on Windows x64, on a **disposable archive**, only on a SHA that passed gate C and was reviewed in gate IR. Agents never sign in to or drive claude.ai, the Gemini app, Tailscale or any account. Two cells are mandatory (D4): **Claude** and **Gemini app**. A cell blocked by the vendor is `PROVIDER_BLOCKED` with evidence. It is never silently dropped or marked PASS.

**Privacy.** The evidence never contains the machine name, tailnet name, `*.ts.net` address, app ID, secret, PIN, email, account name, chat content or private paths. The vendor redirect URI may be recorded (risk (d)).

## Steps

1. **Prerequisites.** Tailscale is installed at `C:\Program Files\Tailscale\tailscale.exe` and is connected and signed in. MagicDNS, HTTPS certificates and Funnel (policy `funnel` attribute) are enabled in the admin console. No other Funnel uses public port 443. Claude has custom connectors; the Gemini account shows MCP connectors (owner attestation, risk (c)).
2. **Worktree** at the exact SHA (`git worktree add --detach <dir> <SHA>`). Record `git rev-parse HEAD`.
3. **Disposable archive.** In that PowerShell window only, set `$env:MIND_PLACE_DATA_DIR = 'D:\mp-wp08-l\data-1'` (a new, empty, absolute path), then run `npm ci` and `npm run dev`. **The first compile of `src-tauri` is part of the test:** no agent or Draft CI has compiled it yet. A compile error is `FAIL`: report the `error[E....]` lines only. Create a vault with a test PIN and add one throwaway chat containing only a test phrase (for example `jeruk-biru-42`).
4. **New interface.** If needed, in DevTools run `localStorage.setItem("mind_place.ui2.shell.preview", "enabled")`, reload and unlock. Go to Connections, turn on Sharing, open "Advanced: let Claude and Gemini reach your memory" and press Check again until it shows **Ready**.
5. **Start, then check Host first.** Turn on the consent switch and press Start remote access. From a device **outside the tailnet**, open `https://<machine>.<tailnet>.ts.net/.well-known/oauth-protected-resource`. Expect `200` and JSON with a `resource` ending in `/mcp`. **`421` means Funnel did not forward the original `Host`:** stop and report it as a product finding.
6. **Claude cell.** Work through these in order.
   - A. Add a web app (Claude, "Sign in without a secret" off). Copy the server address, app ID and secret. Use Choose chats to allow only the test chat (default deny).
   - B. In Claude, add a custom connector with the URL, Client ID and Client Secret, then press Connect. Allow the sign-in in Mind Place.
   - C. **Before revoking**, open "What the last sign-in looked like" and record:
     - the redirect URI;
     - whether `resource` was sent on `/authorize` and on `/token`;
     - whether `/token` was called;
     - whether its key request was refused (`Yes` means the app reached `/token` but its secret or method was refused: that is risk (f), not risk (b));
     - the auth method (`client_secret_basic`, `client_secret_post` or `none`);
     - whether a refresh was seen.
   - D. Read call: ask Claude to search Mind Place for the test phrase. Expect it to be found. Do not copy the answer.
   - E. Revoke the app; the next call must fail.
   - F. Add a new app and connect again, then confirm the read works. Lock Mind Place; the next call must fail. Unlock, turn Sharing on, give consent and Start again. Claude must sign in again and you allow it; the read works again.
   - If the secret is refused, the owner may decide to retry once in public mode ("Sign in without a secret", Client ID only) and record which mode worked (risk (f)).
7. **Gemini app cell.** Same as step 6, with these differences:
   - Choose Gemini and use the Gemini app's **Pre-registered** option. No such option is `PROVIDER_BLOCKED` (risk (a)).
   - If `/token` is never called after Allow, record `PROVIDER_BLOCKED` (risk (b)), with no workaround. If `/token` was called but the key request was refused, it is risk (f) instead.
   - Record the exact redirect URI (risk (d)); narrowing `/r/*` to it is an owner decision.
8. **Optional (T14).** End `mind-place.exe` in Task Manager while remote access is on. Then run `tailscale funnel status` and record only `empty` or `still present`. If present, reopen the app (the startup sweep removes it) and check again. Mind Place removes its entry with the documented `tailscale funnel --https=443 <target> off` form and, if that fails, retries without the target; record which outcome you saw only as `empty` or `still present`.
9. **Clean up.**
   - Stop remote access, turn off Sharing, and revoke both apps.
   - Delete the vendor connectors and confirm `tailscale funnel status` is empty.
   - Delete `D:\mp-wp08-l`, run `Remove-Item Env:MIND_PLACE_DATA_DIR`, and remove the worktree.
   - Fill in and return the template.

## Verdicts

- `PASS`: every step behaved as expected, and the `/token` facts and redirect URI are recorded.
- `PARTIAL`: some steps passed and others were `NOT_RUN`, with a reason.
- `FAIL`: Mind Place misbehaved. Examples: a compile error, `421`, a call that still works after revoke or lock, no consent prompt.
- `BLOCKED`: an owner-side prerequisite is missing.
- `PROVIDER_BLOCKED`: Anthropic or Google blocked the cell, with evidence.
