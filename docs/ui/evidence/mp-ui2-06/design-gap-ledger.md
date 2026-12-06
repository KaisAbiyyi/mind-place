# MP-UI2-06 design gap ledger: Archive and chat reader

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`).
Screens touched: Archive (list), Import dialog, chat reader, Info aside, Export aside. The shell gains a small page-to-shell hook (see "Shell wiring").
Status: written **before** the code (first commit of the branch). The Import section was updated before the dialog code in the 2026-12-06 rebase onto `integration/r1-curation`. Every row below uses only the pattern catalog (`UI-PRINCIPLES.md` section 5) and the token set (section 7). No new colors, sizes, radii, spacings or control styles. The guide is not edited.

## What the guide does show (built as drawn)

- Archive page head with lead sentence and a primary **Import** button; provider chips (All, ChatGPT, Claude, Gemini); one card containing rows (title, one-line meta "Provider, saved date", one `Partial` tag); "Showing n of N"; empty states.
- Chat reader: back button, title, **Info**, **Copy**, **Export**; one-sentence partial banner with **Why?**; thread with the user bubble on the right and assistant text on the left (with a small provider initial).
- Info aside: groups Source, Saved copies, Completeness, and a collapsed **Technical details** (chat id, copy id).
- Breadcrumb `Home > Archive > chat title`.

## Design gap ledger (capability NOT shown in the guide, or deliberately different)

| # | Capability | Person's job (one sentence) | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | **Import dialog: Claude kind, passphrase confirmation, progress, per-part result** | "I want to add a ChatGPT, Claude or Gemini export to my archive." | Add (three-step dialog) | Archive page head (as drawn, matrix row 22) | The drawn three-step modal (steps strip, kind list with dots, wide **Choose file…**, picked item with **Change**, Review with the bold summary, keep-as-is sentence and muted note). Differences from the drawing are listed in "Import: what differs from the guide". | **YES** |
| 2 | Tool and system messages in the thread | "See that a tool or system step happened without it competing with the conversation." | Detail (thread) | Archive > chat | Left-aligned like assistant text, with a 12px muted role caption above (`Tool`, `System`); no bubble, no avatar. | **YES** |
| 3 | Pictures and files attached to a message | "See the pictures and files that were part of the chat." | Detail (thread) | Archive > chat | Image inside the message, captioned with its name (12px muted); other files are one muted line with the file name. Images load through the existing `get_asset` command with the same MIME allow-list and data-URL validation as the classic reader; failures say so in words. | y |
| 4 | Switching between saved copies | "Look at an earlier saved copy of this chat." | Connect (rows with a status tag and one action) | Archive > chat > Info aside > Saved copies | One row per copy (date, message count). The copy being shown carries the tag `Showing`; other rows have one `View this copy` button. First 8 rows, then `Show more`. Matrix row 4 moves the revision picker here. | y |
| 5 | Long chats | "Read a very long chat without the window freezing." | Browse (pagination) | Archive > chat | The list pager pattern (Previous, range status, Next), 40 messages per page, in a `Messages 1 to 40 of 312` status line. Focus goes to the first message of the new page. | y |
| 6 | Export result | "Save or copy this chat as a Markdown file." | Detail (aside) | Archive > chat > Export aside | The guide opens an aside with format buttons. Mine opens the same aside with one **Markdown** button (the only format the app can produce; plain text is covered by **Copy**). After running: either "Saved as a file" with the location, or "Ready. Nothing was saved to disk yet." with `Copy Markdown` and `Save as...` (which says so in words when the window cannot offer a save dialog). The app decides whether a file is written; an encrypted archive never writes one. | y |
| 7 | How a copy was saved | "Know whether I saved this chat myself, it was saved automatically, or it came from an older archive." | Detail | Info aside > Source > How | One row of text: `Saved by you, from the browser`, `Saved automatically from the open page`, `Imported from an older Mind Place archive`. | no (extends the drawn `How` row) |
| 8 | Original page link | "Open the page this chat came from." | Detail | Info aside > Source | One row `Original page` with the host name as a link (http and https only, `noopener`). | no |
| 9 | Notes written while saving (`warnings`) | "Give support details if a save looked wrong." | Advanced | Info aside > Technical details (collapsed) | Appear only inside Technical details as one entry; never in a default view. | no |
| 10 | Provider names for filter chips | "Show only chats from one AI app." | Browse (chips) | Archive | The three drawn chips always exist; chips for any other provider found in the archive are added after them. Provider names are not translated. | no |
| 11 | Loading, empty, error, partial states | "Understand what is happening when a list is slow, empty or failed." | Empty, Warning, Progress | Archive, chat | UI-kit skeleton, empty state (ring icon, title, sentence, at most one action) and banner. List failure offers `Try again`. A chat that cannot be opened shows an empty state with `Back to Archive`. | no (matrix row 39) |
| 12 | Provider chrome text in the thread | "Read only what was said, not the button labels the website put around it." | Detail | Archive > chat (display layer only) | A pure display function removes a leading `Claude responded:`, `ChatGPT said:` or `Gemini said:` label and a trailing relative-time line (`just now`, `5 minutes ago`) from **assistant** messages. Stored evidence is never changed. The owner's own messages are never edited. | no |

## Import: what differs from the guide (update, 2026-12-06)

The native picker (`pick_import_source`, matrix `G6`) landed with `MP-R1-WP01` phase 2 (#228), so the Import button is now enabled and opens the drawn dialog. Every call goes through the shell's epoch-fenced invoke: `pick_import_source` → `inspect_import_source` → `start_import` (or `start_import_batch`), plus `cancel_import` and `get_security_status` (only to decide whether the encrypted notice is true). The page never holds a path: only opaque, epoch-bound selection tokens and the file name the backend returns.

| # | Difference | Why | Pattern used |
| --- | --- | --- | --- |
| 1a | Kinds are **ChatGPT export, Claude export, Gemini (Google Takeout)**. The guide's `A transcript file` kind is not offered. | The backend imports exactly these three providers. Transcript import stays deferred (feature matrix). | The drawn kind list (rows with a dot). Claude copy adds one sentence: choose every part if the export came split. |
| 1b | Claude allows **several .zip files** (up to 8), imported with one confirmation through `start_import_batch`. The button reads `Choose files…`. | Claude splits large exports into parts (WP01 §11). | Same picked-item list, one row per part. |
| 1c | Review shows **size and file count** (`48 MB export, 214 files`) instead of `{n} conversations found`. | `inspect_import_source` measures the export without parsing it, so the number of conversations is not known before the import. Showing a guess would break "never invented". The real count is shown in the result. | The drawn bold line. |
| 1d | Review adds a **Passphrase** field (password input with a hint). **Import** stays disabled until it is filled. | The backend re-authenticates the owner for every import (WP01 §10). The value is read once and the field is cleared at once. It is never kept in page state, logged or shown. A wrong passphrase returns to Review with the reason. | Field (catalog), the lock screen's existing `Passphrase` label. |
| 1e | Review adds an **encrypted-archive notice** (ok banner `Stored encrypted`) only when the archive is the encrypted vault. On a legacy archive no encrypted claim is made. | Matrix row 22 asks for the notice. It must be true. | Banner (catalog). |
| 1f | The muted note adds one sentence: importing an older export makes its copy the one you see. | WP01 §11 review requirement. | The drawn muted note. |
| 1g | Step 3 shows **Importing** with a plain status line, **Stop import**, and "You can close this window. The import keeps going." It does not show a progress bar. | The UI2 shell has no native event subscription yet, so `import-progress` events are not available to the page. A bar without real numbers would be invented. Stop calls `cancel_import`. | Status text plus a secondary button. |
| 1h | The result is shown **in the dialog** with counts per part (added, already in your archive, kept as the original only, left out, search catching up), then **Done**. The guide shows a toast. | A real import can partly fail or need confirming again per part. A toast cannot hold that. | Dialog body text, one block per part. |
| 1i | Refusals are **plain words**, with the next step: OneDrive or other synced folder, network drive, busy, choice expired, file changed, no conversations in the file, wrong passphrase, too many tries, locked, stopped. Unknown errors get one generic sentence. Codes, paths and hashes never appear. | WP01 §11 and `UI-PRINCIPLES.md`. | Inline warning note (`role="alert"`) and the drawn footer buttons (**Choose again** or **Back**, and **Done**). |
| 1j | The dialog's corner button reads **Close**. The footer keeps the drawn **Cancel**. | Two buttons named Cancel in one dialog would be ambiguous. | Dialog primitive (catalog). |

Evidence: `import-choose-*`, `import-review-*`, `import-done-*` (light and dark, EN and ID, wide, laptop and narrow), and `import-running-*-laptop`. All are rendered with synthetic data from `scripts/ui2-archive-visual.mjs`.

Tests (`test/ui2-archive-page.test.ts`):
- the full flow, with exact command arguments;
- no selection token, inspection token, member path, code or passphrase anywhere in the DOM;
- the dialog is removed with the page;
- every call goes through the injected invoke, and the modules never import Tauri;
- a lock during an import is refused by the real `fenceUi2EpochInvoke` and shown as "Mind Place locked", with no later call reaching the backend;
- Stop;
- wrong passphrase;
- picker refusals;
- a cancelled picker;
- an export with no conversations;
- a Claude batch with a per-part result;
- Indonesian.

Owner question (non-blocking): is a status line without a bar acceptable for step 3 until the shell can subscribe to `import-progress`?

## Shell wiring (minimal)

- `Ui2PageContext` gains two **optional** members: `setDetail(detail | null)` (the page tells the shell the title of the open chat and what Back does) and `navigate(path)`. While a detail is set, the shell shows `Home > Archive > {title}` in the breadcrumb (the `Archive` crumb returns to the list) and lets the page own the heading. No route, destination or URL changes; chat ids never appear in the URL.
- `createUi2Pages` registers the `archive` page; `ensureUi2Styles` loads `src/ui2/chats/chats.css`.

## Reuse and one deliberate duplication

The chat text is rendered with the existing exported `renderMessageContent` from `src/reader.ts` (the shared marked + DOMPurify sanitizer); it is not modified. The classic reader keeps its picture check (`isSafeImageDataUrl`) private, and this task may not edit it, so `src/ui2/chats/assets.ts` carries an identical copy of the rule (raster MIME allow-list, 32 MiB cap, exact `data:<mime>;base64,` prefix, strict base64) with its own tests. A follow-up could export the one function and delete the copy.

## Not carried over from the classic Archive (and where it lives instead)

Title filter and completeness filter (global Search, MP-UI2-11); per-message "Copy answer" (Copy copies the whole chat); "Open Curated Memory" button (Memory owns the link to chats, matrix row 8); "Capture and import setup" button (Connections owns capture setup); legacy-archive and generic-transcript import buttons (not offered: the Import dialog covers ChatGPT, Claude and Gemini exports; transcript import stays deferred).

## Deviations from the guide (each needs owner approval)

1. Import dialog differences 1a–1j (row 1).
2. User bubble corner radius uses the 14px `--r-lg` token instead of the guide's 18px, and the assistant initial uses `--r-pill` (tokens only; no new radius).
3. Export aside offers Markdown only (row 6); the guide's prototype also lists plain text.
4. Provider chips come from the guide's fixed three plus any other provider present (row 10).
