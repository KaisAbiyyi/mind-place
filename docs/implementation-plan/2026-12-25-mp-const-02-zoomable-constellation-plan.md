# MP-CONST-02: Constellation stage 1, a zoomable and readable map

Status: implementation plan by a planner-class model (Claude Opus 5.6), 2026-12-25. Not an acceptance claim. No product code has been written. Revised the same day after testing its assumptions with throwaway scripts and synthetic data (section 6), and again after the independent reviews of `c2e536db` and `5b10348f`.

- **Notion card:** `MP-CONST-02 · Constellation stage 1: zoomable, readable map`
- **Base:** `integration/r1-curation` at `ec549aa6688053cc790de888343c972c74c4c73d`. Rebase onto wherever that work lands after WP10.
- **Prerequisites:** `MP-R1-WP10`, and step 0 below (its own PR). **Unlocks:** `MP-CONST-03`.
- **Locks:** `ui-memory`, `graph-query` (the names the previous package used), covering `src/ui2/constellation`, `src/ui2/search`, `curated_graph.rs` and `constellation_commands.rs`. Also the single-writer folders `src/ui2/shell` and `src/ui2/i18n`. Step 0 holds `privacy-deletion`.
- **Target:** before Release 2.

## 1. Goal

The owner can see all accepted notes on one map, zoom and move around it, read the names, find a note and focus on what surrounds it.

Reference: the prototype the owner approved on 2026-12-25, with its colour switch off. It contains private notes and stays on the owner's PC: never commit, upload or screenshot it. The implementor works from section 4 and synthetic data.

### Not in this package

- Topic colours and links between topics (`MP-CONST-01`, `MP-CONST-03`).
- New MCP tools, schema changes or migrations, or any change to raw chats, curated records or Review.
- Dragging notes to new positions, saved layouts, 3D.

## 2. What exists now

| Area | Today | Consequence |
| --- | --- | --- |
| `crates/state-core/src/curated_graph.rs` | At most 120 notes and 240 links | About 1,178 published notes and 366 links exist, so roughly 90% of the notes are missing |
| `src/ui2/constellation/layout.ts` | Fixed rings in a 760 x 500 box, 40 labels | Unreadable when busy |
| `src/ui2/constellation/graph-view.ts` | One SVG element per note and link, no zoom or pan | Cannot be explored |
| `src/ui2/constellation/page.ts` | Typing or picking a topic reloads and rebuilds the page | Would reset the camera on every keystroke |
| `curated_graph.rs`, `degree` | Counts every active link, also links whose evidence or other end was forgotten | A visible note still shows that something forgotten was linked to it (step 0) |
| `src/ui2/search/global-search.ts` | Global Search calls the same `read_constellation` command | Raising the limit globally would also enlarge every search response |

## 3. Decisions

1. **Draw with our own Canvas 2D code, no new dependency** (so no added size or licence). The prototype already does this. WebGL and graph libraries are not justified by the measurements in section 6.
2. **Limits become 5,000 notes and 10,000 links** for the map. The response says separately whether notes or links were cut: add `nodes_truncated` and `edges_truncated`, and keep `truncated` as "either".
3. **The limit is chosen by the caller.** `ConstellationQuery` gets a bounded limit. The map asks for the map limit; global Search keeps today's 120/240. The backend clamps whatever it receives.
4. **Load once, filter in the page.** Search, topic and kind filters work on the loaded notes and do not call the backend. The exception is when notes were cut:
   - Picking a topic then loads that topic alone and replaces the map. "All topics" loads the overall map again. Nothing is faded, because the other notes are not there.
   - The search field says that it covers the notes on the map only, and points to the global Search, whose Memory results cover every accepted note.
   - The existing "Find a topic to see the rest" message no longer fits and is replaced.
5. **Stable positions, also when notes are added.** Layout is deterministic: no `Math.random`, no clock, input sorted by key.
   - Each note gets a home position from a hash of its key, and a weak pull back to that home. A hash start without the pull was tested and rejected: one new note then moved half of the others by 8 to 9% of the topic's radius or more. Do not seed by list index either, because a new note shifts every index after it.
   - The topic's base radius uses size steps (each 1.5 times the last), not the exact count. A topic that crosses a step is laid out again at the new scale; that is expected.
   - Filtering dims or hides notes; it never moves them.
6. **Notes are grouped by topic, and topics keep their places.** Each topic is laid out on its own and gets an equal-sized place, as large as the biggest topic needs. Places are filled outward from the centre in the order the topics were first published: the earliest `published_at_ms` of a published generation, then slug. Do not use the topic's creation time; that is set when an AI app proposes it, so a topic published late would push others aside. In a test with the owner's ten topic sizes, a new topic or a growing smaller topic moved no other topic; packing by size, the earlier idea, moved up to eight of ten. When the biggest topic crosses a size step the whole map scales up in the same arrangement. Removing a topic may move the later ones; that is accepted. The cost is a map about 20% wider for those ten sizes, and much more when one topic is huge and many are tiny (section 8).
   - The backend returns the topics already in this order, without an order number, because a gap in the numbers would reveal a topic whose notes were all forgotten.
   - Every topic that has a drawn note gets a place, also when it holds only replaced notes or falls outside the 200 listed topics. The existing list omits those, so add a separate ordered list of the slugs of all drawn topics.
7. **Layout must not freeze the page.** Repulsion uses a spatial grid with a cutoff instead of comparing every pair, and work is split into slices of at most 8 ms. Grid cells must grow with the drawn area so that far-off notes cannot create a huge grid. No Web Worker: the measurements do not call for one.
8. **The list stays** as the accessible alternative and the default on narrow windows. It is paged, 100 rows at a time, because 1,178 rows at once breaks the "paginate or virtualize" rule.
9. **Counts must agree.** Today the topic count covers active notes only, while the map also draws replaced ones. The number beside a topic name stays "active notes"; the screen reader text and tests must not claim it is the number of dots.
10. **Truncation keeps a sensible part.** Notes are cut by the existing order: active first, then most linked. Links are cut in key order, which is arbitrary, so the page says when links are missing.
11. **Forgotten chats leave no trace, including in link counts.** Notes, topic counts and returned links already exclude forgotten evidence before counting and truncating. `degree` does not, and it drives order, truncation, dot size and which titles appear first. Step 0 fixes that before the map relies on it.
12. **Access and Lock stay as they are.** The command stays desktop-only and uses the same unlock and disclosure path. Lock must destroy the canvas, the loaded graph, the layout job and the label cache.
13. **Moving the map draws fewer links on very large maps.** Up to 2,000 links are drawn while moving, chosen in this order: links of the selected, focused or hovered note, then the higher `degree` of their two ends, then key. Hovering redraws under the same cap. All of them are drawn, in slices, once the map rests. The owner's current data is far below this. Each link is its own stroke, one **device** pixel wide (`1 / devicePixelRatio` in CSS pixels): one long path with many crossing lines was clearly slower.
14. **Arrows and link names stay, but only where they help.** Selecting or hovering a note shows arrows and relation names ("Replaces", "Depends on") on its links, and the aside keeps listing them in words. The rest of the map shows plain lines. "Replaces" lines stay dashed. The hover text on a single line is dropped, because the aside says the same.

## 4. Behaviour

| Action | Result |
| --- | --- |
| Open the page | Whole map fits the window; topic names and note counts are visible |
| Wheel, pinch, `+` / `-` buttons and keys | Zoom, centred on the pointer, or on the middle for buttons and keys |
| Drag the background, arrow keys | Move the map |
| Touch | One finger moves, two fingers zoom, a tap selects |
| "Show all" button, `0` | Fit everything again |
| Zoom in | Note titles appear gradually, most-linked first, and never overlap each other or cover a dot |
| Hover a note | It and its direct neighbours stay strong, the rest fades |
| Click a topic name | Camera moves to that topic |
| Click a note | Opens the existing aside with its text, links and source chats; its links are highlighted with arrows and relation names |
| "Focus" in the aside | Shows only that note and its neighbours, one or two steps away; one button returns to the full map |
| Type in the search field | Matching titles and topic names light up; Enter goes to the first match |
| Pick a topic | Camera moves to it, others fade (or that topic is loaded alone when notes were cut, decision 4) |
| Pick a kind | Other kinds are hidden |
| Escape | Leaves focus first, then closes the aside |

Details the implementor must not miss:

- The wheel zooms only while the pointer is over the map. The rest of the page scrolls normally.
- A drag of more than 4 px is not a click.
- Camera moves are instant when reduced motion is on.
- While the first layout runs, show the existing loading state, then the finished map. Do not show dots flying around.
- The camera, selection and filters survive a language change, a theme change, a window resize and a Map/List switch.
- A note opened from global Search is centred and selected. If it is not among the loaded notes, the aside still opens, as today, and the map does not move.
- Notes without links are drawn fainter, never hidden.
- Replaced notes keep their dashed outline. State is never shown by shade alone.
- Canvas text and lines read the existing tokens through `getComputedStyle` and are re-read on theme change. No colour literals.
- Drawing accounts for display scaling (100%, 150%, 175%).

### List view

The list is the default on narrow windows and the route for screen readers, so it gets the same jobs:

- Search and the kind and topic filters shorten the list to the matches, and a live region announces how many.
- "Focus" lists the note and its neighbours, grouped by relation, with the same button to return.
- Selection, filters and focus carry over when switching between Map and List.
- Paging returns to the first page when a filter changes and keeps keyboard focus in place otherwise.

### UI rules

The guide does not show zoom, focus or a kind filter, so the gap protocol applies. The owner's approval of the prototype is the design decision; record these rows in the PR design gap ledger:

| Capability | Person's job | Class | Pattern |
| --- | --- | --- | --- |
| Zoom, move, show all | See the whole map, then read one part | Browse | Existing buttons, grouped in a map corner |
| Search in the map | Find a note by name | Search | The existing single field, relabelled to cover notes and topics |
| Kind filter | See only decisions, or only open questions | Browse | Chip group, inside a collapsed disclosure |
| Focus | See what surrounds one note | Detail | Button in the existing aside |

Two exceptions to the written rules, both approved by the owner on 2026-12-25:

- **Map width.** `UI-PRINCIPLES.md` limits pages to 880 px. The Constellation map alone may use the full content width, with the aside next to it on wide windows and below it otherwise. Other pages keep 880 px.
- **Kind filter.** Placement matrix row 12 removed the old Hive layer, origin and revision filters. A filter by note kind is allowed, inside a collapsed disclosure. The old filters stay removed.

The page does not become a toolbar. One row above the map holds the search field and the Map/List switch, with the existing topic chips under it. The kind filter is closed by default, and the zoom buttons sit in the map corner. Say this in the ledger, because `UI-PRINCIPLES.md` warns against more than four controls.

The PR also updates the written rules that this changes, citing the decision date: `UI-PRINCIPLES.md` section 7 (width), placement matrix row 12, its gap entry for row 12 and `DEV-02`, and the Constellation target and page criteria in `MP-UI2-redesign-migration-plan.md` sections 6a and 6b. The HTML guide is not edited.

All new copy ships in English and Indonesian together.

## 5. Work order

Step 0 is its own small PR. Steps 1 to 4 are one PR with four commits, so each part can be reviewed separately.

### Step 0: link counts must respect forgotten chats (own PR)

This bug is in the code today and does not depend on the new map, so it can ship earlier. It is `privacy-deletion` work and needs an independent review.

- Count a link in `degree` only if it is active, its own evidence is visible, and both ends are visible notes of active topics with status active or superseded.
- Extend `redacted_sources_remove_nodes_edges_counts_and_detail`: after forgetting, `degree` drops.
- New tests: a hidden link changes neither the order nor which notes survive truncation; the count equals the visible links of a note when nothing is cut.
- A trial query that finds the visible notes once and then counts gave correct counts at 5,000 notes and took a median of 62 ms, against 39 ms for the current query. No new index was needed.

### Step 1: data limits (Rust)

Files: `crates/state-core/src/curated_graph.rs`, `crates/state-core/tests/curated_graph.rs`, `src-tauri/src/constellation_commands.rs`, `src/ui2/search/global-search.ts` (only if its call must name the smaller limit).

- Add the map limits and the clamped per-query limit. Default to today's 120/240 so an unspecified caller stays small.
- Keep `summary` in the response for now; the aside shows it while loading. Dropping it saves about 40% (section 6), but only do so if the load target is missed.
- No new index is expected: in a copy of the relevant tables both link directions already use one (`UNIQUE(from_node_id, rel, to_node_id)` and `idx_curated_edges_to`). Confirm on the real schema. If one is needed after all, stop and ask: that is a migration and outside this package.
- `graph_is_bounded_and_reports_truncation` and the 2,000-note timing test assume the default limit of 120. They stay valid because the default does not change; add separate tests for the map limit.
- Add `nodes_truncated`, `edges_truncated` and the ordered slugs of the drawn topics to the response and to `types.ts`.
- Tests: all notes returned below the limit; exact truncation at limit and limit + 1, for notes and links separately; topic order follows first publication, also when an older proposal is published later; a fully forgotten topic leaves no gap; topics with only replaced notes are included; oversized requests clamped; forgotten-evidence notes still excluded before truncation; Search's limit unchanged; read time at 5,000 notes.

### Step 2: map engine (no DOM)

New files under `src/ui2/constellation/map/`:

- `layout.ts`: deterministic per-topic layout and topic packing, resumable in slices.
- `camera.ts`: world/screen conversion, zoom at a point, pan, fit, zoom limits.
- `label-placement.ts`: which labels are shown at a zoom level, without covering another label or a dot.
- `pick.ts`: which note is under the pointer, using a spatial grid.
- `visibility.ts`: search, topic, kind and focus sets.

Tests: same input gives the same positions, also with shuffled input; adding 1 and 10 notes moves existing ones no more than the section 6 targets; topic areas do not overlap; a new topic, and a smaller topic that grows, move no other topic; no NaN and no runaway grid with zero links, one note, coincident points or one very distant note; zoom keeps the point under the pointer fixed; label boxes never intersect each other or another note's dot; picking works at minimum and maximum zoom; focus depth one and two.

### Step 3: canvas view and page

Files: new `src/ui2/constellation/map/canvas-view.ts`; `page.ts`, `graph-view.ts`, `constellation.css`, `node-aside.ts`, `src/ui2/i18n/catalog-en.ts`, `catalog-id.ts`. Remove the SVG map and ring layout once nothing uses them.

- Page width: `.ui2-shell-view` applies `--w-page` to every page. Add one modifier class that the shell sets for Constellation only; do not change the token.
- Existing tests that must change on purpose: "find a topic and topic chips ask the backend" (now filtered in the page), "layout is deterministic, bounded and keeps every item inside the frame" (old ring layout), and tests that look for SVG notes. Replace each with an equivalent check; do not just delete it. "A slow older answer never replaces a newer one" creates its race by typing, which no longer calls the backend; rebuild it around picking a topic when notes were cut. The retry, language-switch and Review tests must keep passing.
- Draw only when something changed, through one `requestAnimationFrame`. No idle loop.
- Skip notes, links and labels outside the window.
- Measure drawing in WebView2, with 2,000 links at one device pixel while moving and with all 10,000, at the start of this step, before building on it. If decision 13 is not enough, lower the link limit and report it.
- Keep the map mounted across page repaints instead of rebuilding it, as `render()` does today.
- Lock already calls the page's `destroy()` through the shell, so that is the only teardown path to build. `destroy()` cancels frames, layout slices, observers and listeners, and drops the graph. A layout that finishes after Lock or navigation must do nothing.
- Keyboard and screen reader: the map is one focusable element with a name and a short instruction; every note stays reachable through the list.
- jsdom has no canvas, so page tests inject the drawing context. Behaviour is tested through the engine and the page, not by comparing pixels.

### Step 4: evidence

- Extend `scripts/ui2-constellation-visual.mjs` with a **synthetic** set of 10 topics, 1,200 notes and 400 links, including long Indonesian titles. Add an uneven set: one topic of 1,000 notes and 20 topics of 10.
- Screenshots: light and dark, EN and ID, wide, laptop and narrow; far, middle and close zoom; Map and List; search, focus, notes cut, links cut and empty states.
- Look at them, fix the worst problems, at most two rounds. The prototype lets labels cover dots in dense areas; the card requires that they do not, so check dense topics at middle zoom.
- Add a scripted pan and zoom measurement for section 6.

## 6. Performance

Measured on the owner's PC on 2026-12-25 with the prototype. These are planning numbers, not acceptance evidence: a small 496 x 888 window at 100% scaling, in the built-in browser and not in the app.

| Measurement | Result |
| --- | --- |
| Prototype draw time, about 1,200 notes and 400 links | median 1.0 ms, p95 2.0 ms, p99 4.8 ms |
| Prototype draw time, about 4,800 notes and 1,600 links (data repeated) | median 1.4 ms, p95 2.6 ms, p99 4.1 ms |
| Prototype draw time, about 10,800 notes and 3,500 links (data repeated) | median 1.8 ms, p95 3.4 ms, p99 4.1 ms |
| Plain drawing at 2880 x 1620 pixels, 1,200 notes and 400 links | median 5.5 ms, slowest 7.9 ms (12 frames) |
| Same, 5,000 notes without links | median 10.4 ms, slowest 12.8 ms (6 frames) |
| Same, 5,000 notes and 2,000 links, 1.5 px lines | median 26.4 ms, slowest 42.2 ms (6 frames) |
| Same, 5,000 notes and 10,000 links | 1 px lines: median 35.5 ms, slowest 40.2 ms; 1.5 px lines: 81.8 ms and 96.4 ms (5 frames each) |
| Same as the row above, 50 links per stroke | median 162.5 ms (3 frames) |
| Layout, one topic of 500 / 1,000 notes, comparing every pair | 388 ms / 5,119 ms (single run each) |
| Layout with grid, one topic of 170 / 1,000 / 5,000 notes | 16 ms / 185 ms / 1,749 ms in total; longest slice 3.6 ms |
| Layout with grid, 5,000 notes and 10,000 links in one topic | 3,028 ms in total; longest slice 3.7 ms |
| One note added, hash start without pull (80 to 500 notes) | half of the notes move more than 8 to 9% of the topic radius, p95 21 to 31% |
| One note added, with weak pull home (80 to 1,000 notes) | median 0.6 to 1.4%, p95 4.8 to 8.7% |
| Ten notes added, with weak pull home | median 0.9 to 2.7%, p95 5.5 to 16.7% |
| Same, stronger pull (0.15 instead of 0.05) | median 0.0 to 0.2%, p95 0.8 to 3.0%, but linked notes sit further apart |
| Closest two notes with the pull | at least 20 units apart, none touching |
| Label placement avoiding labels and dots, 1,200 notes | 4 ms or less; 49 of 1,200 labelled when far, 68 of 70 when close |
| Note query / link query, 5,000 notes and 10,000 links | median 39 ms (62 ms with the step 0 fix) / 47 ms, SQLite in memory, no vault encryption |
| Response size, about 1,200 notes | about 502 KB, or 299 KB without summaries |

The layout, label and query rows come from Node and Python scripts, and the links were random. Real links cluster more, so tune the pull strength on data shaped like the owner's: start at 0.05 and raise it only if the target below is missed.

Drawing is cheap at the owner's size, but links are the limit on very large maps: 10,000 links miss a 33 ms frame, which is why decision 13 exists. The large-canvas rows use few frames and force the picture to finish each time, so treat them as rough. 2,000 links at one device pixel were not measured. Layout of one large topic was the other risk; the grid removes it at realistic sizes. The remaining unknowns are WebView2 itself, labels at full window size, and reading through the encrypted vault.

Targets, measured on the packaged Windows build with the existing `MP-UI2-L1` profile:

| Metric | Target |
| --- | --- |
| Pan and zoom, 1,200 notes / 400 links | p95 <= 16.7 ms, p99 <= 25 ms |
| Moving, 5,000 notes / 10,000 links (at most 2,000 links drawn) | p95 <= 33 ms |
| Hover on a resting map, same data | p95 <= 33 ms |
| Full picture after the map rests, same data | <= 300 ms, no single block over 50 ms |
| Page opened to first readable map, 1,200 notes | p95 <= 1,000 ms |
| Longest block of the page during layout | <= 50 ms |
| One note added to a topic of 80 or more, same size step | existing notes move: median <= 2%, p95 <= 10% of the topic radius |
| Ten notes added, same conditions | median <= 4%, p95 <= 20% |
| One new topic, or a smaller topic that grows | no other topic moves |
| Whole-app memory | Existing owner limits: warn above 1 GB, fail above 2 GB |

The first row keeps the frame times of the current proposed target but raises the data from 120 notes / 240 links. The other timing rows are new proposals.

## 7. Acceptance

- [ ] All accepted notes appear when they are within the limits: the number drawn, with no filter, equals the notes in the backend response.
- [ ] When notes or links are cut, the page says which, in plain words, and picking a topic shows all of that topic's notes up to the limit.
- [ ] Every row of section 4 works with a mouse, and the touch row works on a touch screen (`NOT_RUN` if none is available); zoom, move, fit, search and focus also work with the keyboard alone.
- [ ] Labels do not overlap each other or cover dots at any tested zoom level.
- [ ] Reopening the page gives the same positions, and accepting a small curation package meets the movement targets in section 6.
- [ ] Lock during loading, layout and dragging leaves nothing visible and causes no late redraw.
- [ ] A forgotten chat's notes do not appear on the map, in the list, in topic counts, in link counts or in search, and do not change the order or size of other notes.
- [ ] Search, filters and Focus work in List view.
- [ ] Global Search returns no more map data than before.
- [ ] Section 6 targets are met, or the miss is reported to the owner with the numbers.
- [ ] `npm run verify:repo`, `npm run typecheck`, `npm test`, `cargo fmt --all -- --check` and `npm run build` pass.
- [ ] The design gap ledger and synthetic screenshots are in the PR.
- [ ] The owner tries it in the packaged app with their own data and accepts it.

Hosted CI does not replace the last item or the packaged-build measurements. Report those as `NOT_RUN` until done.

## 8. If something goes wrong

| Situation | Do this |
| --- | --- |
| The 1,200-note frame target is missed in WebView2 | Draw fewer labels while moving, then fewer links. Report before considering WebGL |
| Opening the page is too slow | Measure query, transfer and layout separately, and fix the largest. Dropping `summary` is allowed only if the aside still has a loading state |
| One huge topic leaves the map mostly empty | Keep equal places for topics up to 500 notes and put larger ones around the outside, also in publication order. Check the movement tests again |
| The full-width layout looks wrong on wide screens | Keep the map wide but cap the text around it at 880 px |
| A serious bug is found after merging | Revert the PR. Nothing is stored and nothing is migrated, so the old map returns with no data change |

## 9. Review

The session that writes a PR cannot review or merge it. Step 0 needs an independent review because of its lock. Steps 1 to 4 decide what is shown after forgetting at much higher limits, so give them the same independent review. Ask the reviewer to check these three things first: forgotten notes and links leave no trace, Lock clears everything, and Search did not grow.

If the change turns out to need a migration, an MCP change or a new dependency, stop and return to the owner.
