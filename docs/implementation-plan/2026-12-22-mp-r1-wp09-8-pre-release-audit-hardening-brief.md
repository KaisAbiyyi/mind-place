# MP-R1-WP09.8 — Implementation brief: pre-release audit fixes (security, UI/UX, performance, size and cache)

Status: **PLANNED. The owner decided O1–O6 on 2026-12-22; no owner decision is open.** Not claimed.
Written by a planner-class model (Claude Opus 5.6), 2026-12-22, from an audit of `787015972036a67b37f6f02ed35a48ad622ffb33` (`MP-R1-WP09.7`, PR #299, Draft).

## Why this work package exists

Release 1 is close: `MP-R1-WP09.7` is implemented and waits for re-review and the owner's retest. The owner asked for one careful audit of the whole product before `MP-R1-WP10` freezes the candidate, because every code change after that freeze costs another 100K run (`2026-11-27-release-1-2-work-packages.md` §7).

**Result in short.** No remote way into the archive was found in the code that was read. Release 1 is still not ready, for four reasons:

1. **Two required checks are red** (npm advisories, CodeQL Rust), so `MP-R1-WP10` cannot merge as things stand.
2. **Some screens promise something the app does not do** (recovery code, encryption, links, export).
3. **Every save does work for every saved chat.** With only 100 test chats, one search update took 24.6 s, even when nothing had changed.
4. **An existing unencrypted profile cannot be encrypted from inside the app.** The owner's default profile is one.

## Three units

The owner's answers made this package bigger, so it is split. Each unit is its own branch and Draft PR into `integration/r1-curation`, merged one at a time.

| Unit | Task ID | Contents | Resource locks | Independent review |
| --- | --- | --- | --- | --- |
| 1 | `MP-R1-WP09.8` | Parts A–F | as in the Card | Required (Parts C and D) |
| 2 | `MP-SEC-13` (existing ID, moved into R1) | Part G: the password protects the vault key; automatic lock | `crypto-migration`, `desktop-shell` | Required |
| 3 | `MP-CI-100K-02` (new ID) | Part H: faster 100K qualification | `ci-document-scale-workflow`, `folder-authority` | Required |

**Status 2026-12-22:** Unit 3 is integrated (PR #301, merge `24b95f1`), including the npm updates of Part A item 1; the 100K itself runs in WP10. **Update 2026-12-24:** the whole WP09 stack (#283, #295 to #299, #302) is integrated at `f7a3e51a4d82564d2249f68ce4fcfff17f6c8cc3` after the owner's retest passed. **Unit 1 can start from that commit.** `MP-R1-WP09.9` ([brief](2026-12-22-mp-r1-wp09-9-retest-fixes-and-remote-default-access-brief.md)) comes after Unit 1 and before Unit 2.

**Order:** Unit 1 Part A first, because the checks are red. Units 2 and 3 share no files with each other and may run side by side. Units 1 and 2 both change `src-tauri/src/main.rs` and the Settings copy, so Unit 2 starts from Unit 1's integrated head. All three must be integrated before `MP-R1-WP10` freezes.

`2026-11-27-release-1-2-work-packages.md` §2 still lists `MP-SEC-13` as "moved after R2". The first commit of Unit 2 updates that line and cites the owner decision of 2026-12-22.

## Card

This card covers Unit 1.


| Field | Value |
| --- | --- |
| **Task ID** | `MP-R1-WP09.8` |
| **Base branch** | `integration/r1-curation` after WP09.6 and WP09.7 are integrated; otherwise stacked on the accepted WP09.7 head. **Draft** PR into the integration branch. Never mark Ready, never dispatch 100K. The implementor never merges. |
| **Resource locks** | `remote-gateway` (Part D). Proposed names for the rest: `archive-index` (Part C), `ui-archive`, `desktop-shell`, `supply-chain`. `crypto-migration` belongs to Unit 2. |
| **Gates** | **C**, **IR** (required: Part D changes the remote gateway; Part C changes when integrity checks run), **L** (short owner check, below), **O** |
| **Prerequisites** | `MP-R1-WP09.7` accepted |
| **Unblocks** | `MP-R1-WP10` (together with Units 2 and 3) |
| **Out of scope** | New features, new destinations, model execution in the app, restore from backup (`MP-9C3`), code signing (`MP-REL-01`), remote curated write (R2) |

## What was measured

Release build, synthetic data only, on the owner's PC. Each chat has 20 messages of about 1.5 KB.

| Action | 10 chats | 30 chats | 100 chats |
| --- | --- | --- | --- |
| Search update when **nothing changed** | 1.9 s | 5.6 s | **24.6 s** |
| Search update after saving one chat | 2.0 s | 6.5 s | not reached |
| First full search update | 2.3 s | 6.4 s | 28.4 s |
| Open the chat list | 0.23–0.32 s | 0.65–0.67 s | not reached |
| Save one chat (without the search update) | 0.09 s | 0.09 s | 0.13 s |
| Open one chat | 0.10 s | 0.13 s | not reached |
| Open the state database / the index database | 47 / 42 ms | 66 / 97 ms | not reached |
| One search | 9 ms | 9 ms | not reached |

The time grows in step with the number of chats: about 0.2 s per chat for each search update and about 0.02 s per chat for the list. **At 500 chats that would be roughly 100–120 s per saved chat and about 11 s to open the list. These two are estimates, not measurements.** The 100-chat run was stopped by its 90 s limit, and each size was run once. The search query itself is fast. Loading the same picture 20 times took 3.1 s (about 0.16 s each).


| Size | Measured |
| --- | --- |
| Release folder `release/win32-x64` | 42.8 MB, 30 files |
| `tunnel-client.exe` (hosted ChatGPT tunnel only) | 22.6 MB, 53% of the folder |
| `mind-place.exe` | 16.5 MB (an older installed build is 7.05 MB) |
| Same folder compressed with LZMA (estimate; no installer was built) | about 11.8 MB, of which `tunnel-client.exe` is 6.1 MB |
| `dist` (web assets) | 1.80 MB, 72 files |
| KaTeX fonts in formats WebView2 does not need (`ttf`, `woff`) | 817 KB; the `woff2` files that are needed are 256 KB |
| WebView2 profile on the owner's PC | 79.8 MB, no clean-up in the app |
| Owner's default data folder (names and sizes only) | 135 MB: archive 37.6 MB, search index 71.1 MB, the rest mostly leftovers of the old Electron app |

## Findings

Severity: **P1** fix or decide before the R1 freeze, **P2** should be in R1, **P3** small or later. "Read" means confirmed in source; "Run" means also reproduced by running code.

### Release gates

| # | Sev | Finding | Evidence |
| --- | --- | --- | --- |
| G1 | P1 | The npm advisory check fails on PR #299 and on `main`. `vite` 7.3.7 has a critical advisory (GHSA-p4f5-76q4-ffq7; fixed in 7.3.8). `@types/jsdom` 27 pulls `parse5` 7.3.0 with a high advisory. Both are build/dev only. | Run: `npm audit`, CI |
| G2 | P1 | The accepted `picomatch` exception expired on 2026-12-18. `npm audit` no longer reports it. | `scripts/supply-chain/npm-accepted-advisories.json` |
| G3 | P1 | CodeQL Rust fails with two `weak-sensitive-data-hashing` alerts. The values hashed are random 256-bit tokens, not passwords, so SHA-256 is suitable. Likely false positives, but no disposition covers R1 (the 2026-12-14 owner decision covers PR #283 only). | `oauth/mod.rs:167`, `clients.rs:110` |

### Security

| # | Sev | Finding | Evidence |
| --- | --- | --- | --- |
| S1 | P1 decision | **The password does not protect the vault key.** The key is wrapped only by Windows DPAPI, with the public vault ID as extra input. A program running as the same Windows user can unwrap it without the password. This is known (`MP-SEC-13`) and was moved after R2, but "strict unlock is the default" is a binding owner rule and the app does not tell the user in Settings. | Read: `security-core/src/vault.rs:171`, `:217-240` |
| S2 | P1 decision | **An existing plaintext profile stays plaintext.** Setup refuses it (`MP_VAULT_LEGACY_MIGRATION_REQUIRED`). The converter exists only as the developer tool `mp-vault-migrate`, which is not shipped. | Read: `vault_commands.rs:20`; owner profile has no `encrypted-vault-v1` |
| S3 | P1 | **The recovery code cannot replace a forgotten password.** `unlock_vault_with_recovery` checks the password first, and no command changes or resets a password. Settings says the opposite. | Read: `vault_commands.rs:121-153`, `catalog-en.ts:798` |
| S4 | P2 decision | No automatic lock when idle, asleep or when Windows locks. Now in Part G. | Read: no such code in `src-tauri/src` |
| S5 | P2 | The remote gateway has 24 connection slots, each allowed 120 s, and no limit on how long a client may take to send its headers. A few slow clients can block remote access. The archive is not exposed. | Read: `cloud_transport.rs:68-72`, `:931-934` |
| S6 | P2 | Masking of obvious secrets before a remote reply misses Indonesian ("kata sandi", "sandi"), "password is …", and shapes such as `GOCSPX-`, `whsec_`, `sbp_` and Telegram or Discord bot tokens. | Read: `secret_shield.rs:115-125` |
| S7 | P2 | Saved chat text can use the app's own CSS classes. A saved message containing `<div class="ui2-backdrop">` keeps the class, so it could cover the page with a fake dialog. Scripts are still blocked. | Run (class kept): `reader.ts:40` |
| S8 | P3 | The MCP server reports a hard-coded version `0.2.5`. General autofill is left on in WebView2. `SECURITY.md` and the installer description still describe ChatGPT only. | Read: `mcp.rs:325`, `:441`; `tauri.conf.json` |

Known and accepted elsewhere: search hits can reveal that a masked word exists (WP10 residual); the installer is unsigned (`MP-REL-01`).

### Broken behaviour and UI/UX

| # | Sev | Finding | Evidence |
| --- | --- | --- | --- |
| U1 | P1 | **Prices and shell text become formulas.** "The basic plan is $5 per month and the pro plan is $10" is typeset as math and becomes unreadable. The same happens to `echo $HOME and $PATH`. | Run: `reader.ts:74` (single `$` delimiter) |
| U2 | P1 | **Links do nothing.** "Original page", image references and links in messages open in a new window; the app defines no handler, and WebView2's wrapper blocks the window silently. | Read: `main.rs:1857`, `reader.ts:63`, `info.ts:84`, `thread.ts:73` |
| U3 | P1 | **Export always fails for a chat with a saved image**, and the message says "Try again", which cannot help. | Run (`InvalidEvidence`) and read: `vault_archive.rs:1502-1509`, `catalog-en.ts:999` |
| U4 | P1 | **Copy that is not true:** "Reset your secret with your offline recovery code" (S3); "Your saved data upgrades by itself when needed" (S2); encryption shown as "Off" with no way to turn it on. | Read: `catalog-en.ts:774, 798, 839` and the Indonesian twins |
| U5 | P1 | **Start-up errors close the app without a message** (damaged security file, wrong data folder). There is also no log, because messages go to a console that does not exist. | Read: `main.rs:1780`, `:1968` |
| U6 | P2 | Search and Home results open the page, not the chat or memory that was clicked. This was recorded as a temporary gap; the reason (PRs #215 and #257) is gone. | Read: `global-search.ts:43`, MP-UI2-11 ledger row 4 |
| U7 | P2 | Opening the app twice gives a general error instead of showing the window that is already open. | Read: no single-instance guard |
| U8 | P2 | A failed search update is hidden: the error is discarded and Settings still shows search as Ready. | Read: `app.ts:127`, `main.rs:1031` |
| U9 | P2 decision | Small grey text (`--fg-3`) is too faint: contrast 3.2–3.4 in light and 3.9–4.1 in dark; WCAG AA needs 4.5. | Calculated from `tokens.css:11, 81, 106`; used in 9 places |
| U10 | P2 | Only the first 8 topics can be chosen on Memory and Constellation. | Read: `memory/page.ts:33`, `constellation/page.ts:27` |
| U11 | P3 | "Restore" is shown but disabled. The text is honest; keep it until `MP-9C3`. | Read: `catalog-en.ts:784` |

Good: the UI rule check passes (73 files), Windows' reduced-motion setting is respected, and keyboard focus and screen-reader labels were consistent in the pages that were read.

### Performance

| # | Sev | Finding | Evidence |
| --- | --- | --- | --- |
| PERF-1 | **P1, most urgent** | **Search update is a full pass.** One saved chat makes the app decrypt and parse every chat, write to the state database for every chat, and refresh the whole graph. The check for "already indexed" comes after the expensive read. It also runs after each unlock and import. The browser waits only 5 s for an answer and saves are handled one at a time, so with about 25 chats or more, a second save during an update may report a failure (not tested). | Run + read: `index-core/src/lib.rs:699-745`, `main.rs:1007` |
| PERF-2 | P1 | **Every database open runs a full health scan** (`quick_check`), and both databases are opened again for every MCP request and most screens. This repeats several times per chat inside PERF-1. | Run + read: `state-core/src/lib.rs:937, 1042`, `index-core/src/lib.rs:396`, `transport.rs:505`, `cloud_transport.rs:758` |
| PERF-3 | P1 | The chat list opens the encrypted database again for every chat, only to ask whether that chat was forgotten. A single query for all chats already exists (`redacted_source_ids`). | Run + read: `vault_archive.rs:1625` |
| PERF-4 | P3 | After each unlock, the first list decrypts up to 5 copies of every chat to find its date. No clear difference was measured with small chats that have one copy. | Read: `vault_archive.rs:1678` |
| PERF-5 | P2 | Each picture reads and parses its whole chat again. | Run + read: `vault_archive.rs:1520-1541` |
| PERF-6 | P3 | Home loads the complete chat list to show three rows. | Read: `home/page.ts` |

### Size, cache and disk

| # | Sev | Finding |
| --- | --- | --- |
| D1 | P2 decision | More than half of the release folder is `tunnel-client.exe`, which only hosted ChatGPT uses. |
| D2 | P3 | About 0.8 MB of fonts are shipped that WebView2 never needs. |
| D3 | P2 | The app does not show how much disk it uses and cannot clear its browser cache (79.8 MB today). |
| D4 | P2 | Every changed save keeps a full copy of the chat, so a long active chat grows quickly. This is the open WP09.7 decision about older copies. |
| D5 | P3 | `mind-place.exe` more than doubled. The cause was not measured. |

## Execution slices

One commit per part. For R1, the minimum is Parts A and B, Part C items 1–3, all of Part G and Part H phases 1–2.

### Part A — Make the required checks green

1. Update `vite` to 7.3.8 or a later 7.x. Update `@types/jsdom` (or override `parse5`) to a version without the advisory. Remove the expired `picomatch` entry.
2. CodeQL: keep SHA-256 for random tokens. Add a code comment and a test that proves the hashed values come from the random generator. The independent reviewer records the disposition; the owner dismisses the two alerts in GitHub. Do not weaken the policy or exclude the files.
3. Confirm `main`'s two `js/xss` alerts are gone on this branch (JavaScript CodeQL passes on #299).

### Part B — Fix what is broken or untrue

1. **U1:** drop the single `$` delimiter, or accept it only when it is clearly math (no space inside the delimiters, closing `$` not followed by a digit). `$$`, `\(` and `\[` stay. Test prices, shell variables and real formulas.
2. **U2:** handle new windows in Rust: allow only `http` and `https`, open them in the default browser, always refuse a window inside the app. No IPC command that takes a free URL. Test refused schemes.
3. **U3:** export chats that have images. Write the text and state clearly where an image was left out. Never fail the whole export. (Exporting the pictures too is a follow-up.)
4. **U4 / S1 / S3:** correct the English and Indonesian copy. Proposed meaning, to be finalised in the design gap ledger:
   - Recovery: until Unit 2 is integrated, "Opens your archive on another computer. You still need your password." / "Untuk membuka arsipmu di komputer lain. Kata sandimu tetap dibutuhkan." Unit 2 makes the reset real and restores that promise.
   - Encryption on: until Unit 2 is integrated, say that the archive is encrypted for this Windows account and that the password locks the app. Unit 2 changes this to say that the password is needed to open the archive.
   - Encryption off: say that this older archive is not encrypted, that Mind Place cannot convert it, and that a new, encrypted archive needs an empty data folder. The app never deletes the old one.
5. **U5:** show a native message box with plain EN/ID text and the data folder for start-up errors, then exit. Add a small local log (stable error codes only; no chat text, titles or secrets; bounded size).
6. **U7:** second start brings the open window to the front.

### Part C — Stop doing work for every chat

1. **PERF-1:** after a capture, update only that chat. For a full pass, compare the catalog's current copy with the index **before** decrypting, and skip chats that did not change. Update graph data only for changed chats. Rebuild stays a full pass. Forgotten chats must still be removed in the same transaction; keep the lock order in `main.rs:1014`.
2. **PERF-2:** run the full health scan once per unlock and per database, and again after an error or an unclean shutdown. Later opens keep the cheap checks (application ID, version, key, migration checksums). Every request must still check the unlock lease. The reviewer must confirm that a damaged database still fails closed.
3. **PERF-3, PERF-4:** use `redacted_source_ids()` once per list. Store the chat date in the encrypted catalog when a chat is saved, and fill old rows once.
4. **PERF-5:** check picture ownership from the catalog instead of parsing the chat, or cache it for the open chat until Lock.
5. **U8:** report the search state truthfully in Settings ("Updating", "Needs attention" with a Rebuild action).
6. Add the audit benchmark as a repeatable script with synthetic data. **Targets (proposed, 500 chats, same PC):** saving one chat updates search in under 0.5 s; a pass with no changes under 1 s; the chat list opens in under 0.5 s. Do not turn off `cipher_memory_security` to reach them.

### Part D — Security hardening (independent review required)

1. **S5:** give clients 10 s to send headers and close the connection after that. Keep the long wait only for the sign-in page. Test that 24 silent clients cannot block a real one for longer than that.
2. **S6:** extend masking with the shapes above and Indonesian wording. Add negative tests so normal sentences ("sandi" as a topic) are not masked.
3. **S7:** keep only the classes the reader needs (`language-*`), before math is rendered. Test with every fixed-position app class.
4. **S8:** use `CARGO_PKG_VERSION`; turn off general autofill; update `SECURITY.md` and the installer description.

### Part E — Size and disk

1. **D2:** ship only `woff2` fonts.
2. **D3:** Settings > Storage shows the size of the archive, search and cache, with "Clear cache". It must never touch the archive. Use the gap protocol.
3. **D5:** run `cargo bloat`, record the top contributors, and test fat LTO and `opt-level = 3` for SQLite and crypto only. Keep a change only if size or time improves.
4. **D1 (decided: leave it out):** stop packaging `tunnel-client.exe` and the `tunnel/` folder. The release folder drops from 42.8 MB to about 20 MB.
   - Change `tauri.windows.conf.json`, `scripts/tauri.mjs`, `scripts/generate-notices.mjs` and `scripts/verify-release-license.mjs`. The packaging check must now fail if the file is present.
   - Hide the "Remote bridge (optional)" card when the helper is not packaged. Its current error tells people to reinstall, which would not help.
   - Keep the tunnel code, its tests and the start-up sweep of old helper processes, so the feature can return later. The Tailscale remote gateway is not affected.

### Part F — Small UX improvements (may move after R1)

1. **U6:** open the exact chat or memory from Search and Home.
2. **U10:** let the person reach every topic, with an existing catalog pattern.
3. **U9 (decided: change it):** new `--fg-3` values for light and dark that reach at least 4.5 on every surface where the token is used. Change the token only; do not add a new one. Record the measured contrast in the design gap ledger.

### Part G — `MP-SEC-13`: the password protects the vault key (Unit 2)

**Today:** the vault key is wrapped by Windows (DPAPI) alone, and the password only opens a gate in the app. In product code there is one place that opens the key this way: `main.rs:1176`. The recovery code wraps the same key separately.

1. **New vault file version.** Derive a key from the password with Argon2id (same cost as today: 64 MiB, 3 passes) and its **own** random salt, never the salt or hash of the stored password check. Encrypt the vault key with it (AES-256-GCM, bound to the vault ID and the parameters), then wrap the result with DPAPI. Remove the DPAPI-only copy. Leave the recovery wrap unchanged. Check the bounds of every parameter on read.
2. **Unlock** needs both the password and this Windows account. Keep the current limit on wrong attempts. An app that has seen the new version refuses the old one.
3. **Existing encrypted vaults** (for example Gate L test vaults) are re-wrapped at the next correct unlock: write a new file, flush it, replace the old one, reopen to verify. The archive data is not re-encrypted. An old copy of the vault file can still open that vault, so **only a vault created with the new version has the full guarantee**. The owner starts from zero (O2), so this applies to the owner's archive.
4. **Change password**, and **set a new password with the recovery code**. The stored password check and the vault file must change together: use a small journal, so that after a crash exactly one password works in both. A wrong recovery code changes nothing.
5. **New passwords need at least 12 characters** (8 today), with a plain strength hint. A program on the same PC can now try passwords offline, so length matters. Existing passwords still unlock.
6. **Automatic lock** when the PC sleeps, when Windows locks (O6: on by default, with a switch in Settings), and after 30 minutes without use. "Use" means the person, a browser save, or a connected agent. Idle lock waits for a running import or backup; sleep does not. Use the existing `teardown_owner_session` path, so capture, local MCP, the remote gateway and the search update all stop.
7. **UI:** use the gap protocol, existing Settings and the locked gate only, with EN and ID together.

**Tests:** a DPAPI unwrap alone never yields the key; a wrong password, a changed parameter, a swapped salt and a downgraded file all fail closed; a crash at every step of re-wrap, password change and reset; recovery on a simulated other computer; each automatic lock trigger closes every connection; backups carry the recovery wrap and never a DPAPI-only copy.

**What this does not stop:** malware that runs while the archive is unlocked, or that records the password as it is typed. Settings and `SECURITY.md` must say so.

### Part H — `MP-CI-100K-02`: faster 100K qualification (Unit 3)

#### Where the time goes

Eight real 100K runs on `main`'s code, 7–15 December 2026:

| Step | Time |
| --- | --- |
| Source check and 100-file smoke test | about 3–11 min, including queueing |
| **Waiting for the native Windows run to finish** | **44–59 min** |
| Compile | 1.1–1.7 min |
| Create the 100,000 files | 0.8–1.7 min |
| **Index 100,000 files** | **160–265 min** (96–159 ms per file) |
| Index the first 10,000 files again | 12–22 min |
| Final search and integrity checks | 1.7–3.4 min |

A ninth run (PR #292) was cancelled after 6 h 5 min; the job limit is 6 hours. So `main` is already close to failing for time alone.

**PR #281 fixed much of the indexing, but no 100K run has tested it yet.** GitHub's 100-file smoke test shows the gain: indexing went from a median of 14.1 s to 2.8 s, and indexing again from 12.2 s to 1.2 s. That suggests about 25–65 minutes for the 100K job. With the wait in front, the total is about 1¼–2¼ hours, which matches the expected 2 hours. **These totals are estimates.** After PR #281, the wait is as large as the indexing itself.

#### What is still slow

| # | Finding | Evidence |
| --- | --- | --- |
| H1 | **The 100K job waits for the native Windows run, although it uses nothing from it.** Both results are needed for acceptance, but they can run at the same time. | `mp-10c-scale.yml` (`needs: prerequisite-coordination`), run times above |
| H2 | **The state database is opened again for writing for every file.** PR #281 removed the other repeated opens. | Run: 13–15 ms of 32–41 ms per file on the owner's PC |
| H3 | **The same storage folders are checked again for every file.** There are only 256 of them. | Run: 6–7 ms per file |
| H4 | **Unrelated changes trigger a full run.** A CSS edit, a UI text or an npm update changes the "effective input", although the 100K test compiles only five Rust crates. | Read: `mp10c_ci_gate.py` `excluded()`; `cargo tree` |
| H5 | **Dependabot PRs each start a full run**, even for a GitHub Actions or type-definition update. | In the last 300 runs: 56 runs over 1.5 h, about 286 h in total; 24 of them (about 114 h) were Dependabot |
| H6 | The native Windows run builds with one core (`CARGO_BUILD_JOBS: 1`). After H1 this run sets the total time. | `windows-product.yml`; the reason for this setting was not found |
| H7 | **The 100K test uses the unencrypted storage path. New archives in the app are encrypted.** So today's gate does not measure what people will use. | Read: `document_scale_qualification.rs` (`StateStore::open`, `DocumentIndex::open`) |

A prototype of H2 and H3 was built outside the repository and measured on the owner's PC with synthetic files:

| Test files | Version | First index (ms per file) | Index again (ms per file) |
| --- | --- | --- | --- |
| 250, two rounds | PR #299 code | 43.3 and 32.1 | 31.2 and 25.0 |
| 250, two rounds | prototype | **15.8 and 13.7** | **8.7 and 7.9** |
| 2,000, one round | PR #299 code | 36.9 | 67.2 (not reliable: other work was running) |
| 3,000, one round | prototype | 25.4 | 13.8 |

At 250 files that is about 2.3–2.7 times faster for the first index and 3.2–3.6 times for the second. The larger sizes were run once, so treat them as a rough check. The rise at 3,000 files comes mostly from the first open of each new file (7–39 ms, then 0.1 ms on the second open in a separate test), which points to the antivirus scan on this PC and not to folder size. GitHub's machines may behave differently.

#### Phase 1 — Workflow only

1. **H1:** start the 100K job right after the smoke test. Move the "native run passed on this exact source" condition from the start of the 100K job to the `provenance` and `qualification-accepted` jobs. Acceptance still needs both. If only the native run fails, rerun that run; the raw 100K receipt stays valid for the same source.
2. **H5:** treat Dependabot PRs like Drafts: cheap checks run, 100K stays "PENDING", and the acceptance job never reports a pass. Dependency updates reach `main` through one combined PR, as was done with `chore/deps-r1-safe-bumps`.
3. **H4:** replace "everything except docs" with a list of what the test really uses: the five crates (`index-core`, `state-core`, `document-core`, `archive-core`, `security-core`), `Cargo.toml`, `Cargo.lock`, toolchain and Cargo settings, `extension/public-key.txt`, and the scale job's own steps. **Safety check:** the smoke job compares this list with the files the compiler reports having used. Any file not on the list fails the gate. This needs a new policy version (`mp10c-workload/v3`); older proofs are not reused. Proofs stay limited to the same PR.
4. Add per-step times to the receipt (open, permission checks, hashing, writing, commit, search insert), so the next decision uses numbers from GitHub's machines.

#### Phase 2 — Indexing code

1. **H2:** one write connection per folder refresh. Every file keeps its own transaction, both permission checks inside it, and its own commit. Because the connection now lives longer, check the unlock lease before every transaction, as `DocumentReadScope` does, and drop the connection on any error.
2. **H3:** check each storage folder once per refresh, and check the object's own path before publishing, as today.
3. Tests: access revoked in the middle of a refresh, lock in the middle of a refresh (encrypted), a storage folder swapped for a link, and a damaged object. All must still fail closed.

#### Phase 3 — Only if phases 1–2 miss the target

1. Publish up to 64 files in one transaction. Reading and hashing stay outside it; permission is checked again for every file inside it. This removes at most about 1–2 ms per file.
2. Read and hash files on several threads, with one writer.
3. **H6:** try the native run with all cores and keep the change only if three runs in a row pass.

#### Encrypted check (H7)

Add an encrypted run with 10,000 files next to the 100K. For R1 it only reports its numbers; make it required once there is a baseline. Do not replace the 100K run with it.

#### Targets

| | Now (estimate with PR #281) | After phases 1–2 (target) |
| --- | --- | --- |
| 100K job | 25–65 min | **30 min or less** |
| Total from Ready to accepted | about 1¼–2¼ h | **about 1 h**, set by the native Windows run |
| Total if H6 also works | | about 45 min (not measured) |
| Late fix that touches only UI, extension or npm files | another full 100K | no new 100K; the native run still runs |

#### What must not change

100,000 real files, 1,000,000 search entries, one database, 10,000 files per folder, unchanged originals, full integrity checks and exact-source proof. **Rejected:** fewer files, ten small databases instead of one, weaker disk-write safety, a RAM disk, turning off antivirus to get a better number, and a self-hosted runner on a public repository.

#### Cheap step the owner can take today

Eleven Dependabot PRs (#284–#294) are open against `main` and are not Drafts. Each new push or rebase can start another run of several hours. Closing them or converting them to Draft stops that at once.

## Owner decisions

| ID | Question | Decision (owner, 2026-12-22) | Effect |
| --- | --- | --- | --- |
| **O1** | The password does not protect the vault key (S1, S4). | **Fix it first**, before R1. | `MP-SEC-13` moves into R1 as Unit 2 (Part G). |
| **O2** | The owner's current archive is not encrypted (S2). | **The owner wipes it and starts from zero.** | No conversion and no in-app "Encrypt my archive" screen in R1. See "Starting from zero". |
| **O3** | Older copies of a chat (D4). | **Keep all; show the size in Settings.** | Closes the open WP09.7 question. Part E item 2 shows the size. |
| **O4** | `tunnel-client.exe` in the release (D1). | **Leave it out.** | Part E item 4. Hosted ChatGPT through this tunnel is not part of R1. |
| **O5** | Faint grey text (U9). | **Change it.** | Part F item 3. |
| **O6** | Lock Mind Place when Windows locks? | **Yes, lock together with Windows.** On by default, with a switch in Settings to turn it off. | While locked, remote Claude cannot read and the browser cannot save; Settings says so next to the switch. With the switch off, both keep working, but anyone who gets into the Windows session finds the archive open. |

### Starting from zero (owner step)

Only the owner does this. No agent deletes, moves or reads the old data folder.

1. Wait for the build that contains Unit 2, so the new archive gets the full guarantee from the start.
2. Close Mind Place. Rename the old data folder instead of deleting it.
3. Start the new build, set a new password (12 characters or more) and store the recovery code offline.
4. Save or import the chats that matter, and check that they open.
5. Delete the renamed folder. This cannot be undone, and chats that no longer exist at the provider are gone with it.

## Verification plan

### Cloud gate

```text
npm run verify:repo
npm run typecheck
npm test
npm audit
cargo fmt --all -- --check
npm run build
cargo test -p mind-place-index --features sqlcipher-preview
cargo test -p mind-place-integration --features vault-mcp
cargo test -p mind-place
python -m unittest discover -s scripts/tests -p "test_mp10c_*.py" -v   # Unit 3
```

Run the Rust suites one at a time; some tests depend on timing. Add the design gap ledger and screenshots (light/dark, EN/ID, wide/laptop/narrow) for every changed screen. Because Parts B–D touch `src-tauri/`, run the native Windows workflow on the exact head before integration.

### Independent review checklist

- A damaged state or index database is still refused after the health scan is reduced.
- A forgotten chat never returns through the shorter search update, the cached date or the picture check.
- Lock still stops capture, the search update, local MCP and the remote gateway.
- The link handler accepts only `http` and `https`.
- The header time limit does not break the remote sign-in wait.
- Unit 2: the vault key cannot be obtained without the password or the recovery code, and the old wrap is gone after the upgrade.
- Unit 2: a crash during a password change or reset never leaves the owner locked out or two passwords valid.
- Unit 3: a failed, skipped or missing native run can never lead to acceptance, even when the 100K passed first.
- Unit 3: the input list cannot miss a file that the 100K test compiles.
- Unit 3: revoking a folder or locking the app stops a refresh at the next file, as before.
- The log contains no chat text, titles, paths to private files, or secrets.

### Owner check (Gate L)

1. Open a chat with prices in it, and read it.
2. Click "Original page"; the default browser opens it.
3. Export a chat that has a picture.
4. Start Mind Place twice; the first window comes to the front.
5. Save a chat with the full archive loaded; it appears in Search within a few seconds. Save a second one straight after; it also succeeds.
6. Read the Encryption and Recovery rows in Settings; they match what the app does.
7. Change the password; only the new one works. Reset it with the recovery code; the archive still opens.
8. Put the PC to sleep and wake it; Mind Place is locked. Lock Windows and unlock it; Mind Place is locked again. Turn the switch off and repeat; it stays open.
9. The Connections page shows no "Remote bridge" card.

## Audit coverage

**Run:** `npm audit`; the UI rule check; the reader with synthetic messages; the benchmark; contrast calculation; file and folder sizes; CI results for #299 and `main`.

**Added 2026-12-22 for Part H:** logs of eight 100K runs and thirteen 100-file smoke runs, step times of one native Windows run, and a prototype measured outside the repository (synthetic files, unencrypted storage, the owner's PC, which was also doing other work). **NOT_RUN:** any new 100K run, the prototype on GitHub's machines or with encrypted storage, the project tests against the prototype, and any workflow change.

**Read:** vault and unlock, state and index stores, capture IPC, local and remote MCP, OAuth, masking, forget, browser registration, extension popup, and most UI2 pages.

**PARTIAL:** folder and document reading, document parsers, backup, hosted tunnel, import, the extension observers and the Constellation review screen were read in outline only. Screenshots: three existing narrow images were viewed.

**NOT_RUN:** the project test suites, an app or installer build, clicking through the real app, `cargo audit` and `cargo deny` locally (CI passes), a breakdown of the exe size, memory and start-up time, uninstall behaviour. U2 comes from source and was not clicked in the app. U3 was reproduced in the storage code, not in the app.

## Claim prompts

Unit 1:

```text
Ambil MP-R1-WP09.8 (Unit 1, Part A-F) di Mind Place.
Baca AGENTS.md, docs/ui/UI-PRINCIPLES.md, dan
docs/implementation-plan/2026-12-22-mp-r1-wp09-8-pre-release-audit-hardening-brief.md.
Claim di Notion (Status=Claimed, Claim Owner, locks sesuai Card).
Base: integration/r1-curation setelah WP09.7 masuk. Buka PR Draft dan biarkan Draft;
jangan mark Ready, jangan dispatch 100K, implementor tidak merge.
Kerjakan Part A dan B dulu, lalu C, D, E, F; satu commit per part.
Jalankan semua check di brief, sertakan design gap ledger + screenshot, lalu minta
independent review read-only pada exact head SHA.
```

Unit 2:

```text
Ambil MP-SEC-13 (Unit 2, Part G) di Mind Place. Brief dan aturan sama dengan Unit 1.
O6 sudah diputuskan: ikut terkunci bareng Windows, default aktif, bisa dimatikan di Settings.
Base: integration/r1-curation setelah Unit 1 masuk. Lock crypto-migration.
Jangan sentuh data asli owner; semua test pakai vault sintetis. Independent review wajib.
```

Unit 3:

```text
Ambil MP-CI-100K-02 (Unit 3, Part H) di Mind Place. Brief dan aturan sama dengan Unit 1.
Base: integration/r1-curation. Lock ci-document-scale-workflow dan folder-authority.
Kerjakan phase 1, lalu phase 2. Phase 3 hanya kalau target belum tercapai.
Jangan ubah isi pengujian 100K, jangan dispatch 100K. Independent review wajib.
```
