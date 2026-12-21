# MP-R1-WP09.7 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 `2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`). The guide was not edited.

Screens touched: Constellation (map link labels/arrows and item aside details/link evidence), Memory (unified list and detail backed by the curated store, owner decision D1), Home (latest memories and count from the curated store), Global Search (Memory scope from the curated store), Archive chat reader (Markdown typography, plain-text line breaks, outside-click dismissal of chat Info), and Security gate (plain folder-permission unlock error). No new top-level destination, no new route.

Evidence: `constellation-aside-*`, `memory-list-*`, `memory-detail-*`, `chat-reader-*`, and `gate-folder-*` in light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390). Produced by `node scripts/ui2-wp09-7-visual.mjs` with synthetic data over the real UI2 shell and gate with mocked native calls.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Named directional links on the map | See what each connection on the map means without guessing. | Browse | Constellation | Directional arrow markers, SVG tooltips on every edge, and token-styled midpoint relation labels (always shown on small maps up to 16 links, or on connected links when an item is selected) | y |
| Relation evidence and missing-evidence notice | Check why two curated items were linked, or know plainly when the AI gave no quote. | Detail | Constellation, Memory | Paired evidence block under each related-item row with verbatim `blockquote` quotes, chat count, or a single plain sentence when no evidence was recorded | y |
| Item aliases, attributes, and plain confidence | Read extra facts and certainty recorded on a curated note without raw scores or JSON. | Detail | Constellation, Memory | Plain-word confidence tag (High/Medium/Low; exact percentage tucked in Technical details), "Also known as" line, and a calm token key-value `dl` under Details | y |
| Unified Memory list and detail (owner decision D1) | Read and filter the same curated memories shown on Constellation as a calm list. | Browse, Detail | Memory | Topic chip group (`createUi2ChipGroup`), Find input, list rows with kind/topic/summary meta, and full-page detail reusing the shared curated-item sections | n (owner approved D1) |
| Chat reader Markdown typography and plain line breaks | Read saved ChatGPT headings, lists, tables, quotes, code, and multiline user prompts cleanly. | Detail | Archive | Token-only typography rules in `chats.css` and `white-space: pre-wrap` on `.message-plain` | n |
| Close chat Info by clicking outside | Dismiss the chat Info overlay naturally by clicking back on the chat. | Detail | Archive | Capture-phase outside-click listener scoped strictly to chat Info; Escape, internal controls, and focus return stay intact | n |
| Folder permission unlock message | Understand when Windows folder permissions prevent Mind Place from unlocking. | Warning | Security gate | Mapped `MP_VAULT_IPC_OWNER_DACL_FAILED` to plain EN/ID error text explaining the data folder permission issue | n |

Technical strings visible in default view: none. Node keys, revision numbers, model IDs, and numeric confidence percentages stay inside the collapsed Technical details disclosure; backend error codes never reach the gate view.

i18n: no raw user-facing strings added to v2 modules; English and Indonesian keys added together and verified by `test/ui2-i18n.test.ts` and `test/ui2-rules-lint.test.ts`.

Accessibility: keyboard navigation, focus traps, Escape dismissal, and focus return remain intact across Constellation, Memory, Archive chat Info, and the Security gate; map edges carry accessible `<title>` descriptions while decorative midpoint labels stay `aria-hidden="true"`. A real screen reader pass is `NOT_RUN`.

Not verified: live provider scrolling on real ChatGPT/Claude/Gemini tabs (`NOT_RUN`), native Windows Tauri window visual pass (`NOT_RUN`), and live Gate L owner retest of items 1 to 5 (`NOT_RUN`).

Deviations from the guide: none known. Empty Constellation now links to Connections (where AI curation is set up) instead of Memory now that both share one store (D1).
