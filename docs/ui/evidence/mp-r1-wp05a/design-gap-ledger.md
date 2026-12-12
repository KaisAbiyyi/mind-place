# MP-R1-WP05A Part B design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (`sha256: 2b4bbce50a079516e7db2326345cfd0bd227ff7b6a5dd347616fc9c790bc3a8c`, v1 revision 2). The guide was not edited.

Screens touched:
- Connections (`src/ui2/connections/ai-access.ts`)
- Constellation review screen (`src/ui2/constellation/review.ts`, `types.ts`, `labels.ts`, `constellation.css`)
- i18n catalogs (`src/ui2/i18n/catalog-en.ts`, `src/ui2/i18n/catalog-id.ts`)

No new top-level destination was added. No new colors, font sizes, spacing values, radii, or control styles were introduced.

Evidence: PNG screenshots in `docs/ui/evidence/mp-r1-wp05a/` rendered in light and dark themes, English and Indonesian, across wide (`1440×900`), laptop (`1024×720`), and narrow (`390×844`) viewports via `scripts/ui2-wp05a-visual.mjs` using the real UI2 shell, tokens, and primitives with synthetic data only:
- `connections-{light,dark}-{en,id}-{wide,laptop,narrow}.png` (B1: local apps read all saved chats without Choose chats; hosted tunnel retains default-deny per-chat controls)
- `package-review-{light,dark}-{en,id}-{wide,laptop,narrow}.png` (B2: new-topic draft package with app name, time, New topic tag, resolved chat titles, inline remove controls, summaries, Publish package + Discard)
- `package-withheld-{light,dark}-{en,id}-laptop.png` (Gap 3: removed chat marked Removed, withheld summary count banner, Publish package stays enabled)
- `package-existing-{light,dark}-{en,id}-laptop.png` (Gap 5: Existing topic tag, "Chats added by this package" clarifying existing topic chats are not shown)
- `package-zero-{light,dark}-{en,id}-laptop.png` (Gap 4: zero-summary package with "No summaries yet", no empty stat grid, readable and discardable)
- `package-conflict-{light,dark}-{en,id}-laptop.png` (`MP_TOPIC_SLUG_CONFLICT` plain topic-name clash notice without raw error codes)

| capability | person's job | class (section 5) | destination (section 6) | pattern used | needs owner review (y/n) |
| --- | --- | --- | --- | --- | --- |
| Local AI app read-all status (B1) | Know that local AI apps can read all saved chats and suggest drafts, and revoke unused apps without choosing individual chats. | Connect, Danger | Connections | Existing `createUi2ListRow` with one neutral `createUi2Tag` ("All saved chats"), one-line meta stating read-all and revoke-to-stop, and inline two-step `createUi2InlineConfirm` ("Revoke access"). Hosted tunnel and cloud-tier remote apps keep "Choose chats" and default-deny tags unchanged. | n (owner decisions Y and Z accepted 2026-12-10, Amendment A §3.5) |
| Draft package attribution and topic status (B2) | See which AI app staged a draft package, when it was staged, and whether the topic is new or existing before publishing. | Detail, Status | Constellation (in-page review view with Back) | Topic heading (`ui2-h3`) paired with one `createUi2Tag` ("New topic" / "Existing topic") and one muted attribution + `Intl.DateTimeFormat` (`datetime`) line; picker rows show the same app attribution and topic tag. | n (owner decision T and Q5 accepted 2026-12-10, Amendment A §4.6) |
| Draft package chat list and removal (B2, Gaps 1, 2, 5) | Check which chats an AI app proposed for a package by their human titles and remove any unwanted chat before publishing. | Browse, Danger | Constellation (in-page review view with Back) | `createUi2Card` placed above summaries and Publish, containing paged `createUi2ListCard` rows (25 per page + "Show more chats") with titles from owner-only `resolve_staged_package_chats` ("Untitled chat" fallback, never raw IDs), inline two-step "Remove" (`createUi2InlineConfirm` reassuring saved chats are never deleted), and "Removed" tag after removal. Existing-topic packages use "Chats added by this package" and state that existing topic chats are not shown and stay unchanged. | n (owner decision T accepted 2026-12-10, Amendment A §4.5, §4.6) |
| Withheld summaries notice for packages (B2, Gap 3) | Know how many summaries will be left out because they cite removed or forgotten chats while still publishing the rest. | Warning | Constellation (in-page review view with Back) | Single warning `createUi2Banner` with pluralized count ("{count} will be withheld") covering both removed and forgotten chats; Publish package remains enabled unless conflicts exist. Legacy non-package generations retain the blocking forgotten-chat banner. | n (owner Q10 accepted 2026-12-10, Amendment A §4.5) |
| Zero-summary draft package state (B2, Gap 4) | Read and publish or discard a draft package that proposes a topic and chats before any summaries are staged. | Empty, Detail | Constellation (in-page review view with Back) | Plain `createUi2Card` ("No summaries yet") explaining the topic and chats can still be published or discarded; empty stat grid omitted; Publish package and inline two-step Discard stay usable. | n |
| Topic name clash error on publish (B2) | Understand why publishing failed when an active topic already has that name and know nothing changed. | Warning | Constellation (in-page review view with Back) | Single danger `createUi2Banner` ("A topic with this name already exists") explaining nothing changed and suggesting discard or proposing another name; raw error code never shown. | n (owner Q11 accepted 2026-12-10, Amendment A §4.5) |

Technical strings visible in default view: none (`source_id`, `generation_id`, `topic_slug`, `client_id`, and `MP_TOPIC_SLUG_CONFLICT` are never rendered in the DOM).

i18n: no missing keys, no raw strings; EN and ID catalogs updated in parity and verified by `scripts/verify-ui-rules.mjs` and `test/ui2-i18n.test.ts`.

Accessibility: keyboard-operable inline two-step confirmations for Revoke, Remove chat, and Discard (Escape and Cancel restore focus to the trigger); after removing a package chat, focus moves to the package chats heading (`tabIndex = -1`) instead of dropping to `document.body`; automated keyboard and focus assertions pass in `test/ui2-connections-page.test.ts` and `test/ui2-constellation-page.test.ts`; live screen-reader pass is `NOT_RUN`.

Deviations from the guide: none.
