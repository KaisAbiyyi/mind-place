# MP-R1-WP06 · Real topic run: local runbook (the `L` gate)

Owner-run, on Windows x64, on **one real topic of your own**. Agents never run this on their own and never see the
archive outside the run you start. Until the owner reports a result, the `L` gate of MP-R1-WP06 is **`NOT_RUN`**.

> **Blocked until MP-R1-WP05A is on the head you qualify.** The owner decided that a local client reads **all** saved
> chats automatically (decision Z, 2026-12-10) and may stage drafts **without** a per-topic grant and without any switch
> in the app (decision Y, 2026-12-09) ([Amendment A](../../security/mp-7mcp-01-amendment-local-curation-without-grant.md),
> PROPOSED). Until the
> follow-up code ([MP-R1-WP05A](../../implementation-plan/2026-12-09-mp-r1-wp05a-local-curation-without-grant-brief.md))
> is on the PR head you qualify, `curation_submit` still answers "Write not permitted" and you report `BLOCKED`.
> Do not work around this by editing the store, by issuing a grant through the API, or by building a one-off tool.

## What this proves and what it does not

- Proves: the prompt "generate curated data untuk topik X" runs end to end on a real topic, over local MCP, from
  Claude Code (orchestrator with Haiku workers) or Antigravity; the run stages **one** generation; the report gives a
  score and recommendation; and the owner can open that generation in Mind Place and publish it.
- Proves (optional step): "refresh node K" stages one patch for one node.
- Does not prove: anything about topics or clients you did not run. Antigravity worker mechanics (whether it starts
  Flash workers or works one by one) are recorded, not assumed.

## Before you start

1. Pull the exact PR head you are qualifying and note its SHA: `git rev-parse HEAD`.
2. Mind Place is open, **unlocked**, with local MCP sharing on, and the local read setup from MP-R1-WP02 works for the
   client you will use (`docs/setup/mcp-local-read.en.md`). The key is in the `MIND_PLACE_MCP_TOKEN` environment
   variable of the shell that starts the client. Never paste it into chat, a file in the repository, or a command line.
3. Pick a small real topic (tens of conversations, not thousands) that already has its conversations routed to it.
4. No grant and no chat choice is needed (see the note above): the client's key reads all your saved chats and can
   stage drafts for any existing topic. Before the run, open the list of apps with access in Mind Place and remove
   every app you do not use, because each of them can now read everything too. Removing an app is how you stop it.
5. Install the kit into the project folder you will run the client from. It never overwrites and writes no key or
   permission rule:

```powershell
node scripts/curation-kit.mjs kit install claude-code --dir D:\path\to\your\project
```

```powershell
node scripts/curation-kit.mjs kit install antigravity --dir D:\path\to\your\project
```

## Run

1. Start the client in that project folder and type: `generate curated data untuk topik <your topic>`.
2. Approve each helper command when the client asks. `submit` is a write: read what it will send before you approve.
3. Let it finish: plan, workers, reconcile, audit and the final report. Do not publish from the client; it cannot.
4. Copy the final report (generation id, counts, score, recommendation, reasons) into your evidence. Do not copy
   archive text.
5. Open the topic in Mind Place and look at the staged generation. Spot-check at least three records against the
   cited messages. Publish it only if you agree with it.
6. Optional refresh: type `refresh node <key>` for one published node, approve, and check that one patch is staged
   (or that a stale base revision shows as a conflict, never an overwrite).

## Reading the result

- `ready_for_owner_review`: the score and audit look fine; you still decide.
- `review_closely`: look at the reasons (score below 80, a wrong kind, or a shard that never submitted).
- `do_not_publish`: an audited record was not supported by its evidence, audit support was below 0.6, or nothing was
  accepted. Reject or leave the generation.
- `duplicates` in a shard summary are normal: two shards found the same thing and the first one is kept.

## Evidence (paste into the PR, sanitized)

```text
MP-R1-WP06 L gate
SHA:                      <git rev-parse HEAD>
Date / machine:           <date>, Windows x64
Client and version:       <Claude Code x.y.z | Antigravity x.y.z>, orchestrator model <name>, worker model <name>
Topic:                    <slug only; no titles or text>
Plan:                     <shard_count> shards, <message total> messages
Workers:                  <parallel | one by one>
Report:                   generation <id>, submitted <S>, accepted <A>, duplicates <D>, conflicts <C>, score <n>, <recommendation>
Owner spot-check:         <n> records checked, <n> agree
Published by owner:       <yes | no, why>
Refresh (optional):       <patch staged | conflict shown | NOT_RUN>
Result:                   PASS | FAIL | PARTIAL | BLOCKED
Notes:                    <anything that surprised you; no archive text, no key>
```

PASS needs: one staged generation from a real topic run, a report with score and recommendation, and the owner able
to publish it. Report `BLOCKED` while MP-R1-WP05A is not on the qualified head.
