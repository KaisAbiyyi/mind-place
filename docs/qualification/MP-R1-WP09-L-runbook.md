# MP-R1-WP09 L gate: hosted curated read, revoke and lock (owner runbook)

Status: `NOT_RUN`. Evidence template: [`MP-R1-WP09-L-template-bukti.md`](MP-R1-WP09-L-template-bukti.md). Setup guides: [`remote-claude-custom-connector.en.md`](../setup/remote-claude-custom-connector.en.md) and [`remote-gemini-app.en.md`](../setup/remote-gemini-app.en.md).

**Who and when.** The owner runs this by hand on Windows x64, on a **disposable archive**, only on a SHA that passed gate C and IR for `MP-R1-WP09`. Agents never sign in to or drive claude.ai, the Gemini app, Tailscale or any account. Two cells: **Claude** and **Gemini app** (hosted read). A cell blocked by the vendor is `PROVIDER_BLOCKED` with evidence, never silently dropped.

**Privacy.** Record no machine or tailnet name, no `*.ts.net` address, app ID, secret, PIN, email, chat content or private path.

## Prepare (once)

1. Worktree at the exact SHA (`git worktree add --detach <dir> <SHA>`); record `git rev-parse HEAD`.
2. `$env:MIND_PLACE_DATA_DIR = 'D:\mp-wp09-l\data-1'` (new, empty), `npm ci`, `npm run dev`. A compile error is `FAIL`; report only the `error[E....]` lines.
3. Create a vault with a test PIN. Add two throwaway chats:
   - chat A contains `jeruk-biru-42`, a fake key `sk-proj-AbCdEfGhIjKlMnOpQrStUvWxYz0123` and the link `http://192.168.1.20/admin`. In the **same message** also put the line `DB_PASSWORD=sandipalsu9182` and the link `http://admin:sandipalsu7711@192.168.1.20/router`;
   - chat B contains `apel-merah-77`.
4. Curate chat A into a topic `wp09-test` with at least two notes and one link, using a local agent (for example Claude Code with the curation kit). One note's summary or quote must contain the fake key and the private link. Chat B stays uncurated, or goes into a note of its own in the same topic.
5. Connections: Sharing on, Advanced shows **Ready**, consent, **Start remote access**.

## Per cell (Claude, then Gemini app)

1. **Add** the app (setup guide). **Choose chats:** allow chat A only. The dialog must show a plain-words notice that allowed chats are sent to the app's AI provider and that hiding secrets is best-effort, on the Choose step and on the Review step, in English and (after switching the language) in Indonesian. Record "notice: yes/no" per language.
2. **Connect.** The Windows notification must appear with only "<name> is waiting for you to allow it", **Allow** and **Deny**: no address, ID or code. Press **Allow on the notification**. Record whether it appeared and whether Allow worked.
3. **Tools.** Ask the client which Mind Place tools it has. Expect `curated_topics`, `topic_index`, `curated_node`, `curated_edges`, `memory_search` and `memory_fetch` (MP-ADR-018 Amendment 1). `context_build` or `curation_plan` must not be listed. If the client tries one of them anyway, it must fail.
4. **Read.** Ask for the topics, then the note that held the fake key. Expect the note to be found, with the key shown as `[masked secret]` and the link as `[masked private link]`. Do not copy chat text into the evidence; record only "masked: yes/no".
5. **Scope.** Ask for anything from chat B (`apel-merah-77`), through the notes and through chat search. Expect nothing from either. Then ask the client to search chat A (`jeruk-biru-42`): `memory_search` must find it, and opening the message that held the fake key must show `[masked secret]` and `[masked private link]`. Record only "found: yes/no" and "masked: yes/no".
   - **Search snippet.** Ask the client to show the search result as it came back (before opening the message). The hit must carry a short snippet with readable words from chat A, and the fake key and link must already appear as `[masked secret]` / `[masked private link]` in that snippet. Then ask it to search for `AbCdEfGhIjKlMnOpQrStUvWxYz0123` (the part of the fake key after `sk-proj-`) and for `admin`: any hit's snippet must show only the markers, never any piece of the key or the address. Record "snippet readable: yes/no" and "snippet masked: yes/no".
   - **Password line and link with a password.** In the opened message, the `.env` line must read `DB_PASSWORD=[masked]`, and the second link must be one `[masked private link]` with no password, address or `/router` left. Record "env line masked: yes/no" and "link with password masked: yes/no".
   - **Fetch bounds.** Ask the client to read the whole conversation of chat A in one call (a `memory_fetch` with `granularity` `revision`), and to read one message with a budget above 64 KiB (`max_bytes` 70000). Both must be refused. Reading one message or a small window must still work. Record "whole read refused: yes/no", "large budget refused: yes/no".
   - **Curated first.** Ask "what is the current value of X" for something that is in a note. The client should answer from the curated note (the tool descriptions tell it to). Record which tool it used, if the client shows it; this step is informational and never fails the gate on its own.
6. **Deny path.** Disconnect and connect again; press **Deny** on the notification. Expect the client to report a refused sign-in. Then connect again and allow from the app instead. Expect the notification to disappear when you allow in the app.
7. **Revoke.** Revoke the app in Mind Place; the next call must fail.
8. **Lock.** Add the app again, connect, read once. Lock Mind Place: the next call must fail. Unlock, Sharing on, consent, Start. Record:
   - whether the client asked to sign in again on its own;
   - whether it needed its settings page (expected for Gemini);
   - whether the notification appeared and Allow worked;
   - that the read works again.
9. **Notification after Lock.** Start a connect, leave the notification open and lock Mind Place. Press **Allow** on the old notification after unlocking. Nothing must be allowed, and the client must not get access.

## Clean up

Stop remote access, Sharing off, revoke both apps, delete the vendor connectors, check `tailscale funnel status` is empty, delete `D:\mp-wp09-l`, run `Remove-Item Env:MIND_PLACE_DATA_DIR`, and remove the worktree.

## Verdicts

`PASS` (every step as expected), `PARTIAL` (some steps `NOT_RUN`, with a reason), `FAIL` (Mind Place misbehaved: `context_build` or `curation_plan` listed or working, secret not masked in notes, in chat search snippets or in fetched messages, a whole-conversation read or a budget above 64 KiB accepted, the Choose chats notice missing for a remote app, chat B readable through notes or search, access after revoke or lock, notification shows an ID/address, Allow on a stale notification worked), `BLOCKED` (owner prerequisite missing), `PROVIDER_BLOCKED` (vendor blocked, with evidence).
