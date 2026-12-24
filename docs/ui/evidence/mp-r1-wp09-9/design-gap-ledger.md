# Design gap ledger: MP-R1-WP09.9

Contract: [MP-ADR-018 Amendment 2](../../../security/mp-adr-018-amendment-2-remote-default-access.md).
Screenshots: `scripts/ui2-wp09-9-visual.mjs` (real shell, mocked native calls, synthetic data), named
`<screen>-<theme>-<locale>-<size>.png`. No new destination, colour, size, radius, spacing or control style.

## 1. Choose chats to keep private (sharing step of a web app)

| Field | Entry |
| --- | --- |
| Job (one sentence) | Before a web app reads my chats, I pick the ones it must never read and confirm once. |
| Classification | An existing decision (what an AI app may read) with the default turned around. |
| Destination | Connections > Advanced > Web apps with access. Opens by itself after "Create sign-in"; "Finish setup" reopens it; "Change private chats" edits the list later. |
| Pattern | The existing Choose chats dialog: search, rows with one switch, "Show more", a review step, neutral banner. A switch that is on means shared. "Remove all access" is not shown. |
| Copy (EN + ID) | `grants.private.*`, `conn.remote.finishSetup`, `conn.remote.changePrivate`. |
| Default view content | Chat titles, app, date. No ids, protocol names or masking rules. |
| Security behaviour | Nothing is saved before the confirm button on the review step. Confirming with nothing private is allowed, but only after the list has loaded. |
| Screenshots | `setup-*`, `review-*` |

## 2. Standing line on the app row

| Field | Entry |
| --- | --- |
| Job (one sentence) | I can see at a glance what a web app may read. |
| Classification | Status text in an existing row. |
| Destination | The app row's meta line: "Can read all chats except {n} private ones". |
| Pattern | Existing list row. An app added earlier and not yet confirmed keeps its count tag and its "Choose chats" button. |
| Copy (EN + ID) | `conn.remote.readsAll`, `readsAllOne`, `readsAllNone`, `line`. |
| Screenshots | `connections-*` |

## 3. "Don't share with AI apps on the web" in a chat's Info

| Field | Entry |
| --- | --- |
| Job (one sentence) | While reading a chat, I can mark it private. |
| Classification | A setting of one chat. |
| Destination | Archive > chat > Info, group "Web apps". Hidden for chats no app can read. |
| Pattern | Existing settings row with the switch primitive. |
| Copy (EN + ID) | `arch.info.sharing`, `arch.info.private`, `arch.info.privateHint`, `arch.info.privateError`. |
| Security behaviour | The switch shows the saved value only; a failed save keeps it and says nothing changed. |
| Screenshots | `info-*` |

## Owner review items

1. Resolved: the private list does not change what a ChatGPT connection reads (it stays per chat, Amendment 2). The
   Info hint, the dialog's scope line, its review and empty texts and the setup guides now say so (EN and ID). The
   packaged app does not include the connection helper, so the ChatGPT section of Connections is hidden there.
