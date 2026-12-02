# MP-R1-WP07 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (Constellation `vMap`, empty state, node aside). The guide was not edited.

Screens touched: Constellation (map, list, empty, node aside, review of suggested changes). No new top-level destination. No change to the shell, routes or other pages beyond registering the page and its stylesheet.

Evidence: `map-*`, `list-*`, `item-*`, `review-*`, `empty-*` PNGs in this folder. Light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390), produced by `scripts/ui2-constellation-visual.mjs` from the real shell, tokens and primitives with a mocked native layer and synthetic data. A phone-sized window starts from the list, so `map-*-narrow` is reached by choosing Map.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Find a topic (placement matrix row 12) | Narrow a busy map to one topic by typing its name. | Search | Constellation | One text field above the map, plus one chip per topic (first 8) and "All topics" | n |
| Item aside (rows 6 and 13, partly) | Read what an item says, where it came from and what replaced it. | Detail | Constellation | Info aside, stacked directly under the map (implementer's choice, owner decision 2026-12-02): kind tag, summary, "In {topic}", "Based on {n} chats", related list rows, quotes, Earlier versions (disclosure), Technical details (collapsed) | n |
| Replaced items | See that an older decision was replaced and open the newer one. | Detail | Constellation (map, list, aside) | Dashed circle on the map, "Replaced" tag in the list and aside, "Replaces / Replaced by" list rows | n |
| List alternative | Use the map without a pointer or a screen reader, or on a small window. | Browse | Constellation | Card list of the same items behind a Map / List segmented control; default on narrow windows | n |
| Waiting for review | Know an AI app proposed changes and get to them quickly. | Status, Warning | Constellation | One warning banner with one action at the top of the page, only while something is staged | n |
| Review suggested changes (MP-UX-06) | Approve or discard an AI app's proposal by looking only at what needs a decision. | Detail, Danger | Constellation (in-page view with Back) | Stat cards (counts), list card "Needs your decision", list card "A few picked at random", primary "Accept these changes", inline two-step "Discard" | n: **approved by the owner on 2026-12-02** (in-page view with Back) |
| Empty state | Understand why the map is empty and where to start. | Empty | Constellation | Ring icon, title, one sentence, one action ("Go to Memory") | n |

Technical strings visible in default view: none. References, version numbers and model names appear only inside the collapsed "Technical details" disclosure of the item aside. Item text is AI-written and shown as written; the aside says so.

i18n: no raw strings in `src/ui2/constellation`; 125 keys added to both catalogs; parity, placeholder and product-name checks pass (`test/ui2-i18n.test.ts`).

Accessibility: every map item is a focusable button with an accessible name (title, kind, replaced) and opens with Enter or Space; the list is the accessible alternative; the aside traps focus, closes with Escape or Close and returns focus to the item that opened it; labels are decorative duplicates and hidden from assistive tech; focus ring uses the token colour. Keyboard pass is covered by `test/ui2-constellation-page.test.ts`; a real screen-reader pass is `NOT_RUN`.

Aside placement (implementer's call, owner decision 2026-12-02): the aside is stacked under the map. Beside the map, the 880 px page leaves the map about 380 px wide and its labels shrink to about 6 px; a floating drawer would cover half of the map at laptop width. Stacked keeps labels at their designed size, and opening an item moves focus to the aside, which scrolls it into view. This differs from the wireframe, which draws the aside beside the map; the owner no longer requires the wireframe layout.

Removed on owner request (2026-12-02): "Ask an AI app to refresh this" is not offered until the curation plan and agent kit (WP04 to WP06) make it a real action. Its copy request code and its five strings are removed from both catalogs.

Deviations from the guide: the aside placement above. Nothing else.
