# MP-ADR-018 — Remote gateway for the cloud tier (amends Phase 3D)

**Status: PROPOSED.** Date: 2026-12-05. Work package: `MP-R1-WP08` step 1 (absorbs `MP-NET-01`, `MP-NET-02`). Lock: `remote-gateway`.
**Owner decisions D1–D7 below were taken on 2026-12-05 and are recorded as decisions, not options.** The ADR as a whole becomes ACCEPTED only when the owner approves and manually merges it after independent review. Until then the [Phase 3D](../implementation-plan/phase-3d-hosted-tunnel.md) rule "no public Mind Place endpoint, no OAuth authorization server" stays in force, and no gateway code is merged.

This ADR is documentation only. It authorizes no listener, credential, tunnel or account action by itself.

## Context and problem

Phase 3D lets hosted ChatGPT reach Mind Place only through the official OpenAI Secure MCP Tunnel. It has no public endpoint, no OAuth server, no anonymous discovery and no token in a URL. Release 1 (owner decision 2026-11-27, `2026-11-27-release-1-2-work-packages.md` §1) requires **remote read from Claude and the Gemini app**. Both connect from the vendor's cloud to a **public HTTPS** MCP URL and authenticate with OAuth. The OpenAI tunnel cannot serve them. MAIN-PLAN §5 lists this exact amendment ("OAuth-protected remote gateway, cloud tier only, only while unlocked with consent", owning task `MP-NET-01`), and its §6 rule 10 fixes the OAuth shape.

Current code relevant to the amendment:

- `crates/integration-core/src/transport.rs` serves `http://127.0.0.1:43731/mcp`. It accepts only `Host: 127.0.0.1:43731` and rejects `Origin` and all forwarding headers. It has no SSE and pins the unlock epoch per exchange. This listener and its rules do not change.
- `crates/integration-core/src/mcp.rs::dispatch` has no tier parameter today. `tools/list` adds the write catalog whenever `client_has_curation_grant` is true, and `tools/call` routes write tools to `execute_client_curation_write`.
- `crates/integration-core/src/clients.rs` issues `mpc_v1_` bearer credentials. Since `MP-R1-WP08` step 0 (PR #243, Draft), `grant_curation_topic` refuses the reserved hosted-tunnel client.
- `src-tauri/src/hosted_tunnel.rs` runs the OpenAI helper inside a `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` Job Object with a stdin heartbeat, sweeps orphans and revokes orphaned ephemeral credentials (`MP-SEC-10`).

## Decision

### Amendment to Phase 3D

A public Mind Place endpoint is permitted **only for the cloud tier**, only through the remote gateway defined here, and only while Mind Place is unlocked and the owner has consented. Everything else in Phase 3D stays as it is: the OpenAI Secure MCP Tunnel path for hosted ChatGPT, the loopback-only local listener, the local tier and the owner-only Tauri commands. Local-tier credentials and owner commands are never reachable through the gateway.

### Owner decisions (2026-12-05)

**D1. Public hostname: Tailscale Funnel `*.ts.net`, read at runtime.** The public URL is the Funnel name of the owner's machine. It is read from the installed Tailscale CLI when the gateway starts and is never hard-coded, committed or stored as configuration. The tailnet owner decides the name; Mind Place does not choose it. Funnel prerequisites, verified on <https://tailscale.com/kb/1223/funnel> (page last validated 2026-01-20) on 2026-12-05:
- MagicDNS enabled for the tailnet;
- HTTPS enabled with valid certificates for the tailnet;
- a `funnel` node attribute in the tailnet policy file;
- Funnel is a **beta** feature;
- the public name is `<machine>.<tailnet-name>.ts.net`, so **the tailnet name is visible in the URL** (the setup UI must say so in plain words);
- Funnel listens publicly only on ports `443`, `8443` and `10000`.

The Tailscale CLI is installed by the owner and not bundled (MAIN-PLAN `MP-NET-02`).

**D2. Dynamic Client Registration is CLOSED.** Only pre-registered clients can connect. The owner registers each client in the local UI. The client id and client secret are shown **once** and only their hashes are stored. No `registration_endpoint` is published in R1. Client ID Metadata Documents (CIMD) are **deferred until after R1**. A DCR fallback exists only as the open-risk proposal in "Open risks" (a). It is not built unless the owner approves it.

**D3. Redirect URI allow-list per client class, exact match.** A wildcard is permitted **only** as a path prefix on the three Google hosts below. No broader pattern is permitted: no host wildcard, no scheme or port variation, no query or fragment matching.

| Client class | Allowed redirect URIs |
| --- | --- |
| **Claude** (claude.ai, Claude Desktop, Claude mobile, Cowork) | `https://claude.ai/api/mcp/auth_callback` only |
| **Gemini app** (Connected Apps) | `https://oauth-redirect.googleusercontent.com/r/*`, `https://oauth-redirect-sandbox.googleusercontent.com/r/*`, `https://oauth-redirect-test.googleusercontent.com/r/*`, and the same three hosts with `/a/*` |

Path-prefix semantics: `*` matches one or more characters within the path after the literal prefix. The scheme, host and port must match exactly, and a redirect URI with a query, a fragment, userinfo, `..` or percent-encoded `/` is rejected. Out of scope for R1 (see Non-goals): Gemini Enterprise (`https://vertexaisearch.cloud.google.com/oauth-redirect`) and Claude Code loopback redirects.

**D4. R1 client targets: Claude and the Gemini app; L gates for both are mandatory.** If Anthropic or Google blocks a cell (plan, region, feature or protocol behaviour), the implementor reports the evidence to the owner and the owner decides. There is **no silent downgrade**: the cell is not marked PASS, not dropped and not replaced by another client without an attributable owner decision. The Parity Matrix vocabulary applies (`PROVIDER_BLOCKED` with evidence, `DEFERRED`, `NOT_RUN`).

**D5. The cloud tier is read-only.** The write catalog **never** opens on the cloud tier, even when a credential holds a curation grant. The tier is an explicit input to dispatch (see T12), and no catalog decision may be inferred from grants alone. The cloud tier reads the curated layer only (MAIN-PLAN §1.3, unchanged). The list of read tools belongs to `MP-R1-WP09`, not to this ADR. Remote curated write remains Release 2 (`MP-R2-WP01`) and needs its own gate.

**D6. UI placement: Connections > Advanced.** The gateway lives on the Connections page, inside the collapsible Advanced section. It reuses the HTML guide's patterns: the "Apps with access" list, inline revoke, and collapsible `details` sections (`docs/ui/evidence/mp-ui2/wireframe-v1.html`, `vConnections`). The guide does not show the following parts, and each goes into the **design gap ledger** during implementation, under the gap protocol in `AGENTS.md`:
- turning the gateway on and off;
- registering a client with a secret shown once;
- the consent screen;
- per-topic curation grants.

This ADR records placement only, not visual design. The guide is not edited. No top-level destination is added. EN and ID copy ship together, and no hostnames, hashes or protocol names appear in default views.

**D7. Real-client testing is manual and owner-only.** Agents do not automate, sign in to, or drive claude.ai or the Gemini app. They build synthetic tests (C gate) and write the owner's runbook. The owner performs the L gate by hand.

## Technical requirements

The sources below were checked on 2026-12-05 unless marked otherwise. **UNVERIFIED** means the agent could not load an official page that states the claim. The requirement still stands as an owner decision, and the C or L gate must confirm the behaviour.

| ID | Requirement | Source and verification state |
| --- | --- | --- |
| T1 | **Protected-resource discovery at the host root.** Serve RFC 9728 metadata at `/.well-known/oauth-protected-resource`, plus the path-suffixed form for `/mcp`. An unauthenticated `/mcp` request gets `401` with `WWW-Authenticate: Bearer resource_metadata="<url>"`. The spec allows either mechanism, and the gateway serves both. `resource` equals the MCP URL **exactly** (`https://<runtime-host>/mcp`, no trailing slash variation). `authorization_servers` contains **exactly one** entry, the gateway's own issuer. Only the first entry is used: MCP leaves the choice to the client, so publishing a single entry removes the ambiguity. | RFC 9728 <https://www.rfc-editor.org/rfc/rfc9728>. MCP authorization 2025-11-25 <https://modelcontextprotocol.io/specification/2025-11-25/basic/authorization>: verified "MUST implement … RFC9728", one of two discovery mechanisms, and "selecting which authorization server … lies with the MCP client". |
| T2 | **Authorization-server discovery at the host root.** `/.well-known/oauth-authorization-server` (RFC 8414) returns `200`. `/.well-known/openid-configuration` returns `200` with the same metadata for the Gemini app. Both carry `issuer`, `authorization_endpoint`, `token_endpoint`, `response_types_supported: ["code"]`, `grant_types_supported: ["authorization_code","refresh_token"]`, `code_challenge_methods_supported: ["S256"]` and `token_endpoint_auth_methods_supported`. There is no `registration_endpoint` (D2). | RFC 8414 <https://www.rfc-editor.org/rfc/rfc8414>. MCP 2025-11-25 (verified: RFC 8414 or OIDC discovery). Google troubleshooting <https://developers.google.com/connected-apps/gpc/troubleshooting.md.txt> (verified: "RFC 8414 discovery document at `/.well-known/oauth-authorization-server` (or `/.well-known/openid-configuration`)"). The order "first URL that answers is used" comes from the owner's 2026-11-11 fetch (MAIN-PLAN §6) and is **not stated** on the current Google pages. |
| T3 | **Resource indicators.** `resource` is required on `/authorize` and `/token`, must equal the T1 value, and is bound into the code and token audience. A token minted for another resource or client is rejected. | RFC 8707 <https://www.rfc-editor.org/rfc/rfc8707>. MCP 2025-11-25 (verified). |
| T4 | **PKCE S256 only.** A missing `code_challenge`, `plain`, or any other method is rejected at `/authorize`. The verifier is checked at `/token`. | RFC 7636 <https://www.rfc-editor.org/rfc/rfc7636>. MCP 2025-11-25 (verified: S256). Google: **not found** on the current pages; owner's 2026-11-11 fetch (MAIN-PLAN §6). |
| T5 | **Token endpoint content type.** `/token` accepts `application/x-www-form-urlencoded`, per RFC 6749 §3.2 and §4.1.3, and rejects other media types. Clients authenticate with their client secret (`client_secret_basic` and `client_secret_post`). | RFC 6749 <https://www.rfc-editor.org/rfc/rfc6749>. Google: **not found** on the current pages. |
| T6 | **Response deadlines.** Claude's side allows about **10 s** for discovery and token requests and **30 s** for refresh. The gateway's own deadlines must stay strictly below these, and the C gate measures them. | **UNVERIFIED** (owner-supplied). The Claude support article tried returned 404 on 2026-12-05. Re-verify against current Anthropic connector documentation in the C gate PR. |
| T7 | **Streamable HTTP without SSE.** `POST /mcp` returns `application/json`. A `GET` stream is answered with `405`. `text/event-stream` is never produced, matching the loopback listener. | MCP transports 2025-11-25 <https://modelcontextprotocol.io/specification/2025-11-25/basic/transports>. Google prerequisites <https://developers.google.com/connected-apps/gpc/prerequisites.md.txt> (verified: Streamable HTTP; legacy SSE endpoint gets `405`). |
| T8 | **Refresh-token policy per client class.** **Claude class:** rotate. Each refresh returns a new refresh token in the same response, the old one is invalidated, and reuse of an invalidated token revokes the whole token family. **Gemini class:** do **not** rotate. The same refresh token is returned and its expiry extended. Both classes are confidential, secret-authenticated clients, so the MCP rule that public clients must rotate does not apply to the Gemini class. Refresh tokens are bound to client id, class and resource, and can be revoked instantly. | MCP 2025-11-25 (rotation for public clients). Claude rotation: **UNVERIFIED** (owner-supplied). Gemini non-rotation: **not found** on the current Google pages; owner's 2026-11-11 fetch (MAIN-PLAN §6). |
| T9 | **Short access tokens.** These are opaque, server-side, hashed at rest and bound to client, class, resource and unlock epoch. Proposed ceiling: 15 minutes; the implementation may choose lower and records the value in its PR. Authorization codes are single-use, short-lived and PKCE-bound. | MAIN-PLAN §6 rule 10. OAuth 2.1 draft <https://datatracker.ietf.org/doc/draft-ietf-oauth-v2-1/>. |
| T10 | **Per-client rate limits and an egress circuit breaker.** These are separate budgets for discovery, `/authorize`, `/token` and `/mcp`. A tripped breaker refuses that client only, and resetting it is an owner action. Limits are bounded by engine safety ceilings. | MAIN-PLAN `MP-NET-01`. |
| T11 | **Lifecycle bound to unlock and consent.** The gateway listens only while unlocked and after affirmative owner consent for the session. Lock, explicit stop, local MCP stop or helper exit closes the cloud listener, revokes **all** gateway access tokens, refresh tokens and pending codes, and stops the Funnel adapter. Restart requires fresh consent. Consequence, accepted: after each lock the owner reconnects each client in its vendor UI. Client registrations persist until the owner revokes them. | Phase 3D lifecycle, extended. MAIN-PLAN §5. |
| T12 | **Separate listener, explicit tier.** The cloud listener is a different socket from `127.0.0.1:43731`. It binds loopback on its own port, and Funnel forwards to it. `mcp::dispatch` (or its successor) takes an explicit tier. On the cloud tier, `tools/list` always returns the read catalog, write tools are refused before any authority lookup, and `mpc_v1_` local-tier bearers are never accepted. Cloud tokens are never accepted on the loopback listener. Host is checked against the runtime Funnel name. Browser `Origin` is rejected on `/mcp` and `/token`. Forwarding headers are never trusted for any authorization decision. | `transport.rs`, `mcp.rs`; D5. |
| T13 | **Consent happens locally.** `/authorize` on the public host shows no login form, password field or archive data. It creates a pending request that the owner approves or denies in the local desktop UI. An approval is bound to the exact client, redirect URI, PKCE challenge and resource. | MAIN-PLAN `MP-NET-01` ("owner approval of each client in the local UI"). The UI is a D6 gap. |
| T14 | **Funnel adapter containment.** The Tailscale process is spawned with the `hosted_tunnel.rs` containment: a kill-on-close Job Object with no breakaway, a parent heartbeat and an orphan sweep limited to Mind Place-owned processes. There is no `PATH` search, no automatic download and no shell. | `src-tauri/src/hosted_tunnel.rs` (`MP-SEC-10`). |
| T15 | **No credentials in URLs, command lines or logs.** Client secrets, access and refresh tokens and PKCE verifiers never appear in URLs, process arguments, logs, crash output or Git. Access tokens are accepted only in the `Authorization` header; an `access_token` query parameter is rejected. The OAuth authorization code travels in the redirect URL by protocol, so it is single-use, short-lived and PKCE-bound, and it is never logged. Only hashes are stored at rest. The audit is content-free. | `AGENTS.md` product invariants. Phase 3D. |

## Non-goals (R1)

- Dynamic Client Registration and CIMD (D2), except the gated fallback in risk (a).
- Gemini Enterprise (`vertexaisearch.cloud.google.com/oauth-redirect`) and Claude Code over the gateway (loopback redirects). Claude Code stays on the local tier.
- Hosted ChatGPT through the gateway. It keeps the Phase 3D OpenAI tunnel.
- Any cloud-tier write, and any raw-archive read on the cloud tier.
- The cloud read tool list (`MP-R1-WP09`) and the visual design of the D6 gap items.
- Tunnel providers other than Tailscale Funnel.

## Open risks and who decides

| Risk | Detail | Proposed handling | Decides |
| --- | --- | --- | --- |
| **(a) Vendor may reject pre-registered clients** | Claude's developer documentation reportedly names only DCR and CIMD, while a support article reportedly shows client id and secret fields. The sources conflict, and the agent could not load the article on 2026-12-05. The Gemini app may require a `registration_endpoint`: Google's current troubleshooting page offers a "Pre-registered" option with a static client id and secret, but the owner's 2026-11-11 reading described DCR as the default. | Proposal only: a **DCR fallback behind an owner toggle**, default off. Each dynamically registered client stays pending until the owner approves it in the local UI, and D3 redirect allow-lists still apply. It is **built only if the owner approves it after the manual L test shows it is needed.** | Owner |
| **(b) Gemini app flow may stop after the callback** | Forum reports say the Gemini app's custom-connector OAuth ends after the redirect callback and never calls `/token` (third-party, unverified). | The L runbook captures gateway-side evidence of whether `/token` was called. If it was not, report `PROVIDER_BLOCKED` with evidence and do not work around it. | Owner |
| **(c) Gemini account eligibility** | Account conditions such as plan, age, region and activity settings are not officially documented. The owner confirmed that their account shows the MCP connector feature. | Recorded as an owner attestation, not a verified fact. An eligibility failure is `PROVIDER_BLOCKED`. | Owner |
| (d) Google redirect form changed | Google's current troubleshooting page lists app-specific URIs of the form `https://oauth-redirect.googleusercontent.com/r/<app-id>-<sanitized-domain>` and warns that many servers reject `*` redirect URIs. It does not mention the `-sandbox`/`-test` hosts or `/a/*`. | D3 stands unchanged: the prefix rule covers the app-specific form, and exact-host matching keeps the scope narrow. The L gate records the redirect URI actually used, and any narrowing goes to the owner. | Owner |
| (e) Claude-side claims unverified | The T6 timeouts, T8 rotation and the D3 callback URL could not be checked against an official page on 2026-12-05. | Re-verify against current Anthropic documentation in the implementation PR, and confirm in the L gate. | Implementor reports, owner decides any change |

## Gates and evidence

The order is C, then IR, then L. No gate may substitute for another, and hosted CI never stands in for L.

### C — synthetic tests over a real socket (cloud CI, Windows runner)

| # | Case | Expected |
| --- | --- | --- |
| C1 | Discovery: RFC 9728 (both paths), `401` + `WWW-Authenticate resource_metadata`, RFC 8414 and `openid-configuration` | `200`, exact `resource`, one authorization server, S256 only, no `registration_endpoint` |
| C2 | PKCE `plain`, missing challenge, wrong verifier | Rejected, no code or token issued |
| C3 | Redirect URI not on the class allow-list; prefix abuse (`/r` without a slash, other host, query, fragment, encoded `/`, `..`) | Rejected before any redirect |
| C4 | Authorization code replayed | Second use rejected, and tokens from the first use revoked |
| C5 | Expired access token; revoked access token; revoked or reused refresh token (Claude family revocation; Gemini non-rotation returns the same token) | `401`; family revoked where applicable |
| C6 | Token issued to client A presented by client B, or for another `resource` | Rejected |
| C7 | Rate limit and breaker per client | Excess refused for that client only, and other clients are unaffected |
| C8 | Lock, stop and helper exit during idle and in-flight requests | Listener closed, all tokens and codes revoked, in-flight disclosure fails closed |
| C9 | `Host` mismatch, browser `Origin`, forwarding headers used for authorization | Rejected; never trusted |
| C10 | No admin or write surface: `tools/list` on the cloud tier even with a curation grant; write `tools/call`; `mpc_v1_` local bearer at the cloud listener; cloud token at loopback; owner commands | Read catalog only; write refused; cross-tier credentials refused |
| C11 | No SSE: `GET /mcp`, `Accept: text/event-stream` only | `405`, or a JSON response only; never `text/event-stream` |
| C12 | Secrets absent from argv, URLs other than the protocol's code, logs and the audit (scan) | None found |
| C13 | Deadlines for discovery, token and refresh | Measured below T6 budgets |

### IR — independent review

The independent reviewer (`AGENTS.md`: Claude Sonnet 5.5, effort High; remote and read-only) reviews the **exact head SHA** that the C gate passed. The review covers T1–T15, the D3 matcher, tier separation and token lifecycle. Any change after review invalidates it.

### L — owner, manual (D7)

The owner runs this alone, on a **disposable archive**, following the `MP-IMPORT-L1` pattern: an evidence template in the shape of `docs/qualification/MP-IMPORT-L1-template-bukti.md` and a step-by-step tutorial in Indonesian in the shape of `docs/qualification/MP-IMPORT-L1-panduan-owner.id.md`, both delivered with the implementation. The two cells, **Claude** and **Gemini app**, are each mandatory (D4). Each records:
- the SHA;
- connect;
- a read call;
- revoke, and that the next call is refused;
- lock, and that the next call is refused;
- reconnect after unlock;
- the gateway-side `/token` evidence for risk (b);
- the redirect URI used, for risk (d);
- `PASS`, `FAIL`, `PARTIAL`, `BLOCKED` or `PROVIDER_BLOCKED` with evidence.

The evidence contains no secrets, tokens, hostnames or archive content.

## Considered alternatives

- **A — keep Phase 3D only (no public endpoint).** This is the safest option, but it rules out Claude and the Gemini app, so the R1 target fails. Rejected by the owner.
- **B — public gateway with open DCR.** Any party could register a client. This contradicts D2. Rejected.
- **C — cloud-tier-only gateway, pre-registered clients, exact redirect allow-lists, read-only (this ADR).** Chosen by the owner, 2026-12-05.
- **D — a paid or self-hosted reverse proxy or a custom domain.** This adds cost and infrastructure and conflicts with MAIN-PLAN §1.7 ("one universal, zero-cost remote path"). Not chosen for R1.

## Current outcome

Owner decisions D1–D7 are recorded. The ADR is PROPOSED and is not accepted until the owner approves and merges it. The Phase 3D rule stays in force, and no gateway, OAuth or Funnel code exists. No account, tailnet, hostname or vendor connector was provisioned or used by an agent. Risks (a)–(e) are open, and the owner decides each.
