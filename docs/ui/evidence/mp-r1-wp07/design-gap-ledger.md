# MP-R1-WP07 design gap ledger

Guide version implemented: `docs/ui/evidence/mp-ui2/wireframe-v1.html` (Constellation `vMap`, empty state, node aside). The guide was not edited.

Screens touched: Constellation (map, list, empty, node aside, review of suggested changes). No new top-level destination. No change to the shell, routes or other pages beyond registering the page and its stylesheet.

Evidence: `map-*`, `list-*`, `item-*`, `review-*`, `empty-*` PNGs in this folder. Light and dark, English and Indonesian, wide (1440), laptop (1024) and narrow (390), produced by `scripts/ui2-constellation-visual.mjs` from the real shell, tokens and primitives with a mocked native layer and synthetic data. A phone-sized window starts from the list, so `map-*-narrow` is reached by choosing Map.

| capability | person's job | class | destination | pattern used | needs owner review |
| --- | --- | --- | --- | --- | --- |
| Find a topic (placement matrix row 12) | Narrow a busy map to one topic by typing its name. | Search | Constellation | One text field above the map, plus one chip per topic (first 8) and "All topics" | n |
| Item aside (rows 6 and 13, partly) | Read what an item says, where it came from and what replaced it. | Detail | Constellation | Info aside: kind tag, summary, "In {topic}", "Based on {n} chats", related list rows, quotes, Earlier versions (disclosure), Technical details (collapsed) | n |
| Replaced items | See that an older decision was replaced and open the newer one. | Detail | Constellation (map, list, aside) | Dashed circle on the map, "Replaced" tag in the list and aside, "Replaces / Replaced by" list rows | n |
| Refresh this item | Ask my AI app to re-check an item against newer chats. | Configure, Connect | Constellation aside | Secondary button that copies a plain request and shows a toast; disabled with a reason when copying is unavailable | **y**: replaced by a real action once the curation plan (WP04/WP05) and agent kit (WP06) exist |
| List alternative | Use the map without a pointer or a screen reader, or on a small window. | Browse | Constellation | Card list of the same items behind a Map / List segmented control; default on narrow windows | n |
| Waiting for review | Know an AI app proposed changes and get to them quickly. | Status, Warning | Constellation | One warning banner with one action at the top of the page, only while something is staged | n |
| Review suggested changes (MP-UX-06) | Approve or discard an AI app's proposal by looking only at what needs a decision. | Detail, Danger | Constellation (in-page view with Back) | Stat cards (counts), list card "Needs your decision", list card "A few picked at random", primary "Accept these changes", inline two-step "Discard" | **y**: in-page view because the shell renders a page only at a destination root; a child route would need a shell change |
| Empty state | Understand why the map is empty and where to start. | Empty | Constellation | Ring icon, title, one sentence, one action ("Go to Memory") | n |

Technical strings visible in default view: none. References, version numbers and model names appear only inside the collapsed "Technical details" disclosure of the item aside. Item text is AI-written and shown as written; the aside says so.

i18n: no raw strings in `src/ui2/constellation`; 125 keys added to both catalogs; parity, placeholder and product-name checks pass (`test/ui2-i18n.test.ts`).

Accessibility: every map item is a focusable button with an accessible name (title, kind, replaced) and opens with Enter or Space; the list is the accessible alternative; the aside traps focus, closes with Escape or Close and returns focus to the item that opened it; labels are decorative duplicates and hidden from assistive tech; focus ring uses the token colour. Keyboard pass is covered by `test/ui2-constellation-page.test.ts`; a real screen-reader pass is `NOT_RUN`.

Deviations from the guide: the wireframe draws the aside beside the map. The Constellation page stacks the aside under the map, because the page width (880) would shrink the map's labels below a readable size. Owner to confirm.
