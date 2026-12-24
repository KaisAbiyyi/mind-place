# MP-ADR-018 Amendment 2: web apps read every chat except the private ones

**Status: ACCEPTED by the owner on 2026-12-22** (answer "Setuju" to a plain-language summary of the rule and its main risks). Written 2026-12-22 by a planner-class model (Claude Opus 5.6) from the owner's direction of the same day. Work package: `MP-R1-WP09.9`. Lock: `remote-gateway`. It changes no code or live setting by itself.

## Owner direction

Mind Place should replace the built-in memory of Claude, Gemini and ChatGPT on the web. Allowing chats one by one makes that unusable: curated notes stay invisible until every chat they cite is allowed. So all chats are allowed by default, the owner is told, and during setup the owner picks what must not be shared.

## Decision

1. **Default open after one confirmation.** Once the owner confirms the sharing step for a web app, that app may read every chat that is not private and not forgotten, including chats saved later. Before that confirmation it reads nothing.
2. **One private list.** A private chat is hidden from **every** web app, including apps added later. The owner chose this over a list per app on 2026-12-22.
3. **Web apps that already exist** keep their per-chat list until the owner confirms the new step for them.

This replaces invariant 1 of Amendment 1 for confirmed web apps, and the sentence there that the grant is the real boundary. The boundary is now the confirmation plus the private list.

## What does not change

- **Private behaves like unknown.** No search hit, no count, no different error.
- **Notes and links stay hidden if any chat they cite is private.** Otherwise a note could quote a private chat.
- **Forgotten chats** are never readable.
- **Changes act on the next call.** A change to the private list fails a read in progress.
- **Secret-Shield**, the 64 KiB limit, no whole-conversation reads, and the untrusted-text envelope stay as they are.
- **The web tier never writes**, and never gets `context_build` or `curation_plan`.
- **Lock, revoke, and the sign-in approval** stay as they are.
- **Apps on this computer** follow their own rule (they read every chat). A private chat is still readable by them. The screen says so.

## ChatGPT through the current tunnel

Not included. The tunnel enters through the local listener, and its replies are not masked by Secret-Shield. It stays on per-chat permission until it uses the gateway. Then it gets this rule, like any other web app.

## Risks the owner accepts with this change

- **Much more text can leave the computer.** Before, a mistake exposed the chats that were allowed. Now it exposes everything that was not marked private. Health, money and work chats are included unless switched off.
- **New chats are shared at once.** There is no pause between saving a chat and a web app being able to read it.
- **Misleading instructions from elsewhere.** A web page or document that Claude or Gemini reads may tell it to look things up in Mind Place and pass them on. The app cannot change the archive, but it can now read far more of it.
- **Masking is not complete.** A password in an unusual form can pass.
- **A stolen sign-in is worth more.** Lock and revoke are the way to stop it.

## Fail-closed rules

Missing confirmation, a malformed or oversized private list, or a state error means **no access**. It never means full access. The code must not use an empty or missing list to mean "everything".

## Acceptance

The owner accepted this amendment on 2026-12-22. An independent reviewer still checks the implementation against it before integration. Required tests are listed in the [work package brief](../implementation-plan/2026-12-22-mp-r1-wp09-9-retest-fixes-and-remote-default-access-brief.md).
