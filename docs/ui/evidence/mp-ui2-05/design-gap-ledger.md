# MP-UI2-05 design gap ledger: Memory (and "Chats behind this" in the Constellation aside)

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 prefix `2b4bbce50a079516`).
Screens touched:
- Memory list and Memory detail (`src/ui2/memory/`);
- the Constellation node aside (one new section, `src/ui2/constellation/node-aside.ts`).

Status: written **before** the UI code. Every row below uses only the pattern catalog (`UI-PRINCIPLES.md` section 5) and the token set (section 7):
- no new colors, sizes, radii, spacings or control styles;
- the guide and `routes.ts` are not edited.

Replaces the classic `memory-inspector.ts` and `memory-entity-lenses.ts`. The classic files stay until the cutover phase deletes them.

## Data behind the page

Memory shows the authoritative **memory claims**, the same data the classic inspector read:
- `list_memory_inspection` returns up to 50 visible global claims. Scoped and forgotten claims are never listed.
- `get_memory_inspection` returns one claim with its ranked disposition, revision history and recorded relations.
- `resolve_memory_evidence_chats` (G2, `MP-UI2-BG-02`) returns the archive chats behind one claim.

Constellation shows the separate **curated graph** (`read_constellation`, `read_constellation_node`). Its node keys are not claim IDs, and nothing links a node to a claim, so G2 cannot answer for a node. Owner decision (2026-12-06): add a node resolver in this PR.

`resolve_curated_node_chats(node_key)` follows exactly the same rules as G2:
- desktop owner command, not in the MCP catalog;
- unlocked lease checked around and inside the blocking worker;
- encrypted vault only;
- at most 16 chats;
- only conversations cited by the node's **current** revision;
- unknown, malformed or redacted nodes answer with an empty list, the same way;
- a redaction that lands during the read wins;
- catalogue metadata only (title, app, saved date, message count), never message text or source IDs.

## What the guide does show (built as drawn)

- **Memory page head:** the lead sentence `mem.sub`, the list of memories in one card, and the empty state (`mem.empty`, `mem.emptySub`).
- **Memory detail:**
  - kind tag, title and lead;
  - `What Mind Place remembers`;
  - `Chats behind this` as a card of chat rows;
  - `Related`;
  - `Written by` with `mem.byV`;
  - a disabled `Suggest a correction (coming later)`.
- **Constellation node aside:** `Chats behind this` as a group of chat rows (guide `vMap` aside).

## Design gap ledger (capability NOT shown in the guide, or deliberately different)

| # | Capability | Person's job (one sentence) | Class | Destination | Pattern used | Needs owner review |
| --- | --- | --- | --- | --- | --- | --- |
| 1 | **No Topics / Projects / People tabs and no List/Cards switch** | "Look through what Mind Place remembers." | Browse | Memory | One list card of rows (the guide's default view). Claims carry no kind, so tabs would have to guess a kind. Cards add nothing over rows for one-sentence memories. | **YES** |
| 2 | **Row text is the memory statement; no "{n} chats" count on rows** | "Recognise a memory at a glance." | Browse | Memory | List row: title = the statement (two lines at most), meta = "Updated {date}". A tag is shown only when the memory is **not** the current one (Needs review, Superseded, Past version, Unverified, With context). Claims have one statement, not a title plus summary. A chat count per row would need one resolver call per row (up to 50), and evidence count is not the same as chat count, so it is not shown. | **YES** |
| 3 | Find a memory | "Find the memory about a word I remember." | Search | Memory (above the list) | One search field (catalog Field, `type=search`), the same pattern as Constellation's "Find a topic". The search is debounced and goes to `list_memory_inspection` (max 128 characters). Replaces the classic name-lens screen. | y |
| 4 | **Detail is shown inside the page, not as a separate route** | "Read one memory in full and come back to the list." | Detail | Memory | The page swaps the list for the detail, with **Back to Memory**. The breadcrumb stays `Home > Memory`. A third crumb needs the optional `setDetail` page hook from PR #215 (Archive). This page already calls it when the shell provides it, so no shell or route change is made here. No IDs in the URL. | **YES** |
| 5 | Detail title and lead | "Know what this memory says and how sure Mind Place is." | Detail | Memory detail | Tag (plain disposition word) + `h2` statement + one plain sentence for the disposition (for example "Based on your saved chats. Open a chat to check the original words."). The guide's bullet list under "What Mind Place remembers" has no source: a claim is one statement, so that section is dropped and the `h2` is the statement itself. | y |
| 6 | Chats behind this | "See which chats this memory came from." | Detail | Memory detail; Constellation aside | Section heading + list card of chat rows (title, "App · saved date · n messages"). **Hidden** when the resolver returns nothing, fails, or the archive is not encrypted. It never guesses or shows a placeholder. The rows are not clickable yet: opening a chat from another page needs the Archive reader (PR #215) and a shell "open chat" hook. Recorded as follow-up. | **YES** |
| 7 | Related | "See memories that support, dispute or replace this one." | Detail | Memory detail | List card of rows (other memory's statement, meta = plain relation word). Each row opens that memory in the same page. Related statements come from the loaded list, plus up to 8 extra fetched ones. A related memory that is not visible (forgotten, scoped) is not shown. IDs never are. | y |
| 8 | **History and as-of state** (matrix gap row 7) | "See how this memory changed over time." | Advanced | Memory detail > collapsed **Advanced** | Disclosure `Advanced` → `History` list card, one row per revision (date, what happened in plain words). Choosing a row shows an **As of {date}** panel: the state on that date, its reason when one was recorded, and a note that only the state is kept for earlier points. The inspection API returns no historical statement text, so none is invented. | **YES** |
| 9 | Written by | "Know who wrote this memory." | Detail | Memory detail | The guide's `Written by` section, with the sentence chosen from who asserted the claim: you, AI from your chats (`mem.byV`), an import, or Mind Place itself. | no |
| 10 | Technical details | "Give support details." | Advanced | Memory detail > collapsed Technical details | Catalog Technical details: memory reference, revision, origin. The only place an ID appears. | no |
| 11 | Loading, empty, error | "Know what is happening." | Empty, Warning, Progress | Memory | UI-kit skeleton, empty state (`mem.empty`), and an error banner with Retry. A memory that is gone shows "This memory is no longer available" with Back. | no |
| 12 | Correction | "Fix a memory that is wrong." | Disabled | Memory detail | The drawn disabled `Suggest a correction (coming later)` button (matrix row 10). No fake writes, no pin. | no |

## Not carried over from the classic Memory screens (and why)

- **Collections by disposition:** replaced by tags on rows (ledger 2).
- **View-only pin:** not a real state; matrix row 10 says no fake controls.
- **Copy source reference** and **copy correction request:** these put raw IDs on the clipboard. Proof references stay under Technical details only.
- **Lifecycle buttons** (Create / Update / Forget, disabled): replaced by the single drawn disabled control.
- **Projects / People / Topics name lenses:** replaced by Find (ledger 3).

## Deviations from the guide (each needs owner approval)

1. No kind tabs and no List/Cards switch (row 1).
2. Rows show the statement and date, no chat count (row 2).
3. Detail inside the page; third breadcrumb waits for the shell hook from PR #215 (row 4).
4. Chat rows are not clickable until the Archive reader lands (row 6).
5. History and as-of inside a collapsed Advanced (row 8, matrix gap row 7).
