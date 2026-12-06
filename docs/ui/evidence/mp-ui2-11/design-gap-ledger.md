# MP-UI2-11 design gap ledger: Home and Global Search

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`). It is not edited.

Screens touched:
- the Home page (`src/ui2/home/`);
- the Search dialog opened from the top bar or `Ctrl+K` (`src/ui2/search/`), replacing the shell's "not ready" placeholder.

Status: written **before** the UI code. Every row below uses only the pattern catalog (`UI-PRINCIPLES.md` section 5) and the token set (section 7):
- no new colors, sizes, radii, spacings or control styles;
- the guide and `routes.ts` are not edited.

Replaces the classic `onboarding-workspace.ts`, `knowledge-os.ts` and `search-workspace.ts`. The classic files stay until the cutover phase deletes them.

**Base (owner decision, 2026-12-06):** built on `integration/r1-curation`, where Archive (#215), Memory (#257), Sources (#258) and Settings (#259) are still Draft PRs. Home rows and search results therefore open the **destination page**, not one record. Opening the exact chat or memory needs #215's record hooks and is a follow-up once those merge. URLs never carry a record ID (`routes.ts` contract).

## Data behind the screens

All calls are existing desktop owner commands through the epoch-fenced invoke the shell already receives. No backend change.

| Command | Home | Search |
| --- | --- | --- |
| `get_archive_index_stats` | Saved chats count | — |
| `list_memory_inspection(query)` | Memories count, latest memories | Memory group |
| `list_conversations` | Recently saved chats; checklist step 3 | — |
| `list_document_roots` | Folders shared count | — |
| `get_security_status`, `get_setup`, `get_local_mcp_status` | Checklist steps 1, 2, 4 | — |
| `search_archive_index(query, limit)` | — | Archive group |
| `read_constellation(find)` | — | Map group |
| `search_document_index(query, limit)` | — | Files group |

**Nothing technical by default.** The following are never shown:
- claim, archive, snapshot, message, node, root and version IDs;
- scores, virtual paths (only a file's own name), extractor revisions;
- error codes and native error text.

## What the guide shows (built as drawn)

- **Home:**
  - title and the one-line lead;
  - three stat cards: Memories, Saved chats, Folders and files shared;
  - Latest memories with "See all memories";
  - Recently saved chats with "Open the archive", each row "{provider} · saved {date}" and a Partial tag;
  - **Finish setting up**: a 4-step checklist with "{n} of 4 done" and a Set up button per open step. It hides when all four are done.
- **Empty Memory:** the guide's "No memories yet" card.
- **Search:**
  - one search field;
  - scope chips Everything / Memory / Archive / Files;
  - grouped results, Memory first, 3 per group in Everything and 8 in one scope;
  - "Nothing found for “{q}”. Try a shorter word."
- **Copy:** EN and ID strings are verbatim from the guide (`home.*`, `setup.*`, `q.*`). They are stored under new keys where an older key or a sibling PR already uses the name.

## Design gap ledger (capability NOT shown in the guide, or deliberately different)

| # | Capability | Person's job (one sentence) | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | **Quick actions on Home** | "Bring in old chats or connect an AI app from the start page." | Add | Home (under the lead) | Two default buttons in a row: **Import chats** → Archive (its Import dialog lives there, #215) and **Connect an AI app** → Connections. Task requirement; the guide's Home has none. | **YES** |
| 2 | **Checklist step state** | "See what is left to set up." | Status, Progress | Home > Finish setting up | Each step is judged from real data, never assumed: <ol><li>secret: the vault is set up;</li><li>extension: at least one browser registered;</li><li>first chat: at least one saved chat;</li><li>AI read access: the local AI access listener is running.</li></ol> A step whose check fails is shown as not done. Set up opens Settings, Connections, Archive and Connections respectively. Inner step dialogs (matrix row 37) are not built. | **YES** |
| 3 | **Empty vault** | "Know where to start when nothing is saved yet." | Empty | Home | No chats and no memories: stat cards show 0, the guide's "No memories yet" card, an empty-state card for chats ("No saved chats yet" + **Import chats**), and the checklist. No demo data. | y |
| 4 | **Rows open the page, not the record** | "Get to the thing I clicked." | Browse | Home, Search | A memory row opens Memory, a chat row opens Archive, a map row opens the map page, a file row opens Sources. No record handoff exists on this base (see Base above). | **YES** |
| 5 | **Map scope and group** | "Find a topic on my map." | Search | Search | A fifth chip and group for the map page, labelled with the map page's name (task requirement: search across Constellation). Rows show the item title and its topic. | **YES** |
| 6 | **Go to group** | "Jump to a page from the keyboard." | Search | Search | Matrix row 25: with an empty field the dialog lists the seven pages under **Go to**; typing filters them by name. Always last. | y |
| 7 | **Keyboard** | "Use search without a mouse." | Search | Search | The field is a combobox over one listbox of results. <ul><li>↓/↑ move;</li><li>↓/↑ wrap at the ends;</li><li>Enter opens;</li><li>Esc closes and returns focus to the opener;</li><li>Tab stays inside the dialog (dialog focus trap).</li></ul> The active row is marked with the existing selected-row style. | y |
| 8 | **Copy for an AI is not built here** | — | — | — | The guide's select-to-share bar needs `build_retrieval_context` with selected references and a separate review. Rows have no select dot. Follow-up. | **YES** |
| 9 | **Files preview aside, Advanced disclosure, Details aside** (matrix rows 16, 28, 30) | — | — | — | Not built. A file result opens Sources. | **YES** |
| 10 | **Searching / partial failure** | "Know whether search is still working." | Progress, Warning | Search | "Searching…" while a query runs. A group that fails shows one line, "Could not search {group} right now.", and the others still show. Stale answers (an older query, a closed dialog, Lock) are dropped. | y |
| 11 | **Snippets** | "Recognise the right chat." | Search | Search | An Archive or Files row shows its title (file name only), then at most one short matching excerpt as meta, trimmed to 140 characters. One row per chat even if several messages match. | y |
| 12 | **Loading and failure on Home** | "Know what is happening." | Progress, Warning | Home | Skeleton while loading. A section whose call fails shows "Could not load this part right now." with Retry; counts that failed show "—", never 0. | y |

## Not carried over from the classic screens (and why)

- **Knowledge OS overview tiles and runtime health:** DEV-04; health lives in Settings > Maintenance (`MP-UI2-10`).
- **Retrieval inspector, policy presets, token budget, multi-query:** matrix rows 28 and 30; technical-mode follow-ups.
- **Classic onboarding wizard pages:** replaced by the Home checklist (matrix row 36).

## Deviations from the guide (each needs owner approval)

1. Quick actions on Home (row 1).
2. Rows open the destination page, not the record, until #215/#257 merge (row 4).
3. A Map scope and group (row 5).
4. Copy for an AI, file preview and Advanced not built (rows 8–9).
