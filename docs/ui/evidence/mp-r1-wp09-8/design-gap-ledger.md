# MP-R1-WP09.8 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (sha256 `2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`). The guide was not edited.

Screens touched: Settings (Encryption, Backup, Search status, Space used), Connections (the hosted helper card is gone), Memory and Constellation (topic chips), Archive chat reader (formulas, faint text), Home and Search (rows open the exact record), Security gate (faint text), extension popup (faint text). No new top-level destination, no new route.

Evidence: `settings-*`, `settings-storage-*`, `settings-attention-*`, `settings-updating-*`, `memory-topics-*`, `memory-topics-all-*`, `map-topics-*`, `map-topics-all-*`, `chat-formulas-*` (opened by clicking the chat on Home), `connections-no-helper-*` (end of the page, where the card used to be) and `gate-*`, in light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390). `extension-popup-*` in light and dark, English and Indonesian; the popup has one fixed width. Produced by `node scripts/ui2-wp09-8-visual.mjs`, and by `node scripts/ui2-wp09-6-visual.mjs` for the popup, with synthetic data over the real UI2 shell, gate and popup with mocked native calls.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Search status: updating, needs attention | Know whether new chats can already be found, and what to do if not. | Status | Settings, Storage & maintenance | Existing Search row with its status tag and one plain sentence | y |
| Space used and Clear cache | See what takes up disk space, and free the part that is safe to free. | Maintenance | Settings, Storage & maintenance | One settings row with one secondary button and an inline result; no confirmation because nothing of the person's is deleted | y |
| Reach every topic | Choose a topic that is not among the first eight. | Browse | Memory, Constellation | Existing topic chips plus one chip-styled "5 more topics" / "Fewer topics" toggle; the chosen topic always stays visible | y |
| Open the exact chat, memory or map item | Get to the thing just chosen, not to its page. | Browse | Home, Search | Existing rows and results; Back leads to the list, and no ID enters the URL | n |
| Helper card hidden when the helper is not packaged (owner decision O4) | Not be offered something this version cannot do. | Connect | Connections | Card not rendered; it returns if a build contains the helper | n (owner approved O4) |
| Readable faint text (owner decision O5) | Read small grey text without effort. | Appearance | Everywhere `--fg-3` is used | Token value changed only | n (owner approved O5) |

## Measured contrast of `--fg-3`

Measured in the browser by `scripts/ui2-wp09-8-visual.mjs`, which fails below 4.5. The extension popup uses the same values.

| surface | light, before (`#8b8b94`) | light, now (`#6b6b74`) | dark, before (`#71717a`) | dark, now (`#85858e`) |
| --- | --- | --- | --- | --- |
| `--bg` | 3.24 | 5.05 | 4.12 | 5.44 |
| `--surface` | 3.38 | 5.28 | 3.90 | 5.16 |
| `--sunken` | 3.07 | 4.80 | 3.67 | 4.85 |

Technical strings visible in default view: none added. Storage sizes are shown in MB and GB, without paths or file names.

i18n: English and Indonesian keys added together; verified by `test/ui2-i18n.test.ts` and `test/ui2-rules-lint.test.ts`.

Accessibility: the topic toggle carries `aria-expanded` and keeps the focus. Records opened from Home or Search use the existing detail views with their Back control. A real screen reader pass is `NOT_RUN`.

Not verified: the native Windows window (`NOT_RUN`), and Gate L (`NOT_RUN`).

Deviations from the guide: the `--fg-3` value, by owner decision O5.
