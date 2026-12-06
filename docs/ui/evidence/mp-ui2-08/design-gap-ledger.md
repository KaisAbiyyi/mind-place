# MP-UI2-08 design gap ledger: Sources

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`). It is not edited.

Screens touched:
- the Sources page (`src/ui2/sources/`);
- the Add folder dialog.

Status: written **before** the UI code. Every row below uses only the pattern catalog (`UI-PRINCIPLES.md` section 5) and the token set (section 7):
- no new colors, sizes, radii, spacings or control styles;
- the guide and `routes.ts` are not edited.

Replaces the classic `files-vault-workspace.ts` and `document-roots.ts`. The classic files stay until the cutover phase deletes them.

## Data behind the page

All calls are existing desktop owner commands. None is in the MCP catalog. The page receives only the shell's epoch-fenced invoke.

| Command | Used for |
| --- | --- |
| `list_document_roots` | The folders: `{id, canonical_path, approval_state: pending, approved or revoked, virtual_prefix}`. Nothing about index status. |
| `pick_document_source` (G3) | Opens the native folder window in Rust. Stages the picked folder as **pending** and returns it, or `null` when the owner closes the window. The path never comes from the webview. |
| `stage_document_root(path)` | The guide's "Paste a path instead" fallback. Stages as pending. |
| `approve_document_root(rootId)` | The Review step's "Approve and start". |
| `refresh_document_root_index(rootId)` | Reads the approved folder and returns counts plus whether the 5-minute check for changes is on. It answers only when indexing is finished; there is no percentage and no cancel. |
| `pause_document_root_refresh(rootId)` | Stops the 5-minute check. Approval and the index stay. |
| `revoke_document_root(rootId)` | Remove access. Permanent: the same folder cannot be added again. |

**Nothing raw on screen.** The default view, statuses and errors show only the **folder name**: the last part of the approved path. They never show:
- the full path;
- the folder ID or namespace (`virtual_prefix`);
- a stable error code or the native error text, which can echo the path.

Errors are mapped to fixed human sentences by code.

## What the guide does show (built as drawn)

- **Page head:** lead sentence `src.sub`; `Add folder` (primary) and `Add files`.
- **Folders section:** heading `src.folders`, folder rows in one card with a folder icon, a status tag and `Remove access`. Under it, the note `src.note`.
- **Remove access:** inline two-step that turns into `Cancel` and `Remove access`.
- **Add folder dialog:**
  - step line `1 Choose · 2 Review · 3 Indexing`;
  - `Choose folder…` with `dlg.folderHelp`;
  - `Change` after a pick;
  - a collapsed `Paste a path instead` with the `Folder path` field;
  - `Cancel` and `Continue`.
- **Review step:**
  - `Review before reading` with `dlg.reviewV`;
  - the picked folder;
  - `dlg.reviewNote`;
  - `Back` and `Approve and start`.
- **Copy:** EN and ID strings are verbatim from the guide.

## Design gap ledger (capability NOT shown in the guide, or deliberately different)

| # | Capability | Person's job (one sentence) | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | **Row meta is a status sentence, not the path** | "Recognise a folder and know where it stands." | Browse, Status | Sources > Folders | List row: title is the folder name, meta is one plain status sentence, then one tag. The guide draws the full path as meta. This task's rule (owner) allows only the approved folder's name on screen, and the owner's decision outranks the guide. Two folders with the same name look alike; see deviation 1. | **YES** |
| 2 | **Status words** (matrix row 15) | "Know whether a folder is ready, busy or waiting for me." | Status | Folder row tag + meta | A tag plus one sentence. <ul><li>**Waiting for your OK** (warn): nothing is read until you approve.</li><li>**Allowed**: index status not known yet.</li><li>**Indexing…**</li><li>**Ready · {n} files** (ok): checks for changes every 5 minutes while unlocked.</li><li>**Ready · {n} files** without automatic checks: index again to update.</li><li>**Paused** (muted).</li></ul> Unknown is shown as unknown: the backend reports index status only from an index run. Status is known for runs made while the page is open; after leaving the page or locking, the row reads "Allowed · index status not known yet". | **YES** |
| 3 | **Indexing has no percentage and no Stop** | "See that Mind Place is reading a folder." | Progress | Folder row tag | Inline tag `Indexing…` with the sentence "Reading the files in this folder". The guide draws `Indexing {n}%`, but the backend answers only at the end and offers no safe stop. The screen is never blocked. | **YES** |
| 4 | **Pause / Resume** (matrix gap row 15) | "Pause indexing on a shared folder when I need my machine quiet." | Configure | Folder row action | One small secondary button in the row: **Pause** while the 5-minute check is on; **Resume** when paused. Resume indexes once and turns the check back on, because that is the only backend way to restart it. It is not offered when automatic checks are unavailable; **Index again** is offered instead. | **YES** |
| 5 | **Approve and Index actions in the row** | "Finish adding a folder I left at Review, or index an allowed folder." | Add, Configure | Folder row action | Pending rows: **Approve** (primary small). It goes through the same Review step in the dialog, so nothing is read before approval. Allowed rows with unknown status: **Index now**. | y |
| 6 | **Picking a folder stages it before Review** | "Leave the dialog without reading anything." | Add | Add folder dialog | The G3 command records the picked folder as *pending* as soon as it is chosen; this is backend behaviour and nothing is read. Cancelling at Review keeps that folder in the list as **Waiting for your OK**, with Approve and Remove access. It is not removed automatically, because removal is permanent and would block adding that folder later. `Change` picks again; an earlier pick also stays pending. | **YES** |
| 7 | **Picking a folder that is already allowed** | "Avoid adding the same folder twice." | Add | Add folder dialog | The dialog closes with the status line "Mind Place can already read {name}." No Review step. | y |
| 8 | **Add files is shown disabled ("coming later")** | "Share single files." | Add | Page head | The guide's button stays in place, disabled with `(coming later)`, the same treatment as Memory's correction button. There is no backend command for single files, and the empty **Files** section is not drawn. | **YES** |
| 9 | Empty state | "Know what this page is for before adding anything." | Empty | Sources | Ring icon, "No folders yet", "Add a folder and Mind Place can search the text in its files. Nothing is read until you approve.", one action: Add folder. | y |
| 10 | Errors | "Know what went wrong in plain words." | Warning | Dialog body / page | One-sentence banner, one per view, with fixed text per code: <ul><li>picker already open;</li><li>not on this computer;</li><li>network drive;</li><li>linked or system folder;</li><li>could not add;</li><li>could not approve;</li><li>could not index;</li><li>could not remove;</li><li>could not load.</li></ul> Native error text and codes are never shown; they can contain the path. | y |
| 11 | Removed folders are not listed | "See only what Mind Place may read." | Browse | Sources | Revoked roots are hidden: removal is terminal, and the guide's removal makes the row disappear. A polite status line confirms "Access removed. Your files were not touched." | y |
| 12 | Order of rows | "Find what needs me first." | Browse | Sources | Folders waiting for approval first, then by folder name. | y |

## Not carried over from the classic Sources screens (and why)

- **Search indexed content and the verified excerpt preview:** placement matrix row 16 puts file search in Global Search (`MP-UI2-11`).
- **Folder filter by state and the Find-folder field:** not drawn. The list is short, and the path is no longer on screen.
- **Inspect folder (path, namespace, generation, chunk counts):** technical detail. The default view must not show paths or IDs, and the guide has no folder detail.
- **Generation numbers, chunk counts, extractor revisions:** machine detail, not for the default view.

## Deviations from the guide (each needs owner approval)

1. The folder name replaces the full path in row meta (row 1). Same-named folders are not told apart on screen. If that matters, the owner can allow a collapsed per-folder detail later.
2. Status words, and status unknown after leaving the page (row 2). A backend status command would remove this; see the follow-up note in the PR.
3. `Indexing…` without a percentage or Stop (row 3).
4. Pause / Resume and Index row actions (rows 4–5).
5. A pending folder stays listed after Cancel at Review (row 6).
6. `Add files` disabled; no Files section (row 8).
