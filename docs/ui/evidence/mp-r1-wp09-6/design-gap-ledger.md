# MP-R1-WP09.6 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 `2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`). The guide was not edited.

Screens touched: Archive list, chat reader, Connections (one new card), the browser extension popup and the on-page panel shown during a manual save. No new top-level destination, no new route.

Evidence: `archive-*`, `chat-*`, `connections-skill-*` in light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390). `popup-*` and `panel-*` in light and dark, English and Indonesian at their single fixed width. All produced by `node scripts/ui2-wp09-6-visual.mjs` with synthetic data: the real UI2 shell and `extension/popup.html` over mocked native and browser layers, and the real capture function run on a locally answered synthetic page (no request reaches a provider).

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Refresh, and reload after a save | See a chat that was just saved without restarting. | Action, Status | Archive | Secondary button beside Import; the list also reloads quietly when a save is committed | n |
| Order by chat date or last saved | Find a chat by when it happened, or the one saved last. | Browse | Archive | Segmented control beside the provider chips; chats with no known date follow the dated ones and say so | y |
| Picture or file that is only a link, or was not saved | Know what was in the chat even when the file is not here. | Detail | Chat reader | Bordered reference card: icon, name, source domain as a link, one plain note | y |
| Copy the curation skill | Give Claude Code or Antigravity the instructions to tidy a topic. | Action | Connections | Settings card with one row and Copy button per app, one sentence, "Show the skill text" disclosure | y |
| Extension popup | Save the open chat and choose what saves automatically. | Action, Status | Extension (outside the guide) | UI2 tokens: card, primary button, switch, tag; collapsed notes; no scrollbar at 360 x 600 | y |
| On-page manual save panel | Watch, stop or cancel a save that is scrolling the chat. | Status, Action | Provider page (outside the guide) | UI2 token values: card, primary and secondary button | y |

Technical strings visible in default view: two, both in the Connections card, because the person has to type or save them: the skill file path (`~/.claude/skills/mind-place-curate/SKILL.md`, `~/.agents/skills/mind-place-curate/SKILL.md`) and the server name `mind-place`. The skill text itself (English, written for an AI agent, with tool names) is collapsed.

i18n: no raw user-facing strings added to v2 modules; English and Indonesian keys added together (`test/ui2-i18n.test.ts`). Extension strings live in `extension/i18n.mjs` (English and Indonesian). Provider adapter error and warning messages are still English only.

Accessibility: new controls are native buttons, switches and a disclosure with the token focus ring; each Copy button has its own accessible name and keeps focus after copying; the copy failure message is a status region and the skill text can be focused and copied by hand. A real screen reader pass is `NOT_RUN`.

Not verified: the native window (`NOT_RUN`), the popup inside a real browser (`NOT_RUN`), and opening a reference card link from the native app (`NOT_RUN`; it uses the same link pattern as Info, "Original page").

Deviations from the guide: none known. The rows marked `y` are additions the guide does not show.
