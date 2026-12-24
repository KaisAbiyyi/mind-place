# MP-R1-WP09.7.1 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 `2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`). The guide was not edited.

Screens touched: Archive chat reader (space between blocks only). No new destination, control, string, color or size.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Space between paragraphs, lists, code, quotes and tables in a saved chat | Read a long answer without its parts running together. | Detail | Archive | Existing chat reader; spacing tokens `--s1` to `--s4` only | y |

Spacing: `--s3` between blocks; `--s4` above a heading and `--s2` below it; `--s1` between list items and before a nested list; `--s2` between other blocks inside one list item; nothing above the first block or below the last one. Line breaks the person typed stay as they are.

Evidence: `chat-spacing-before-*` (light and dark, wide and narrow, English) and `chat-spacing-after-*` (light and dark, English and Indonesian, wide 1440, laptop 1024, narrow 390). The windows are taller than usual so that the whole sample fits. Produced with invented text by `node scripts/ui2-chat-spacing-visual.mjs --before=<chats.css of the base commit>`, which also measures the distances between the laid-out boxes in Chromium and fails when one is wrong.

Technical strings visible in default view: none. i18n: no strings added or changed. Accessibility: spacing only; no change to focus, names or order. A screen reader pass is `NOT_RUN`.

Not verified: the native Windows window (`NOT_RUN`) and the owner's reading check (`NOT_RUN`).

Deviations from the guide: none known.
