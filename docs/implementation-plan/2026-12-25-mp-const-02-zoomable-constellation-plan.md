# MP-CONST-02: Constellation stage 1, a zoomable and readable map

Status: implementation plan by a planner-class model (Claude Opus 5.6), 2026-12-25. Not an acceptance claim. No product code has been written. Revised the same day after testing its assumptions with throwaway scripts and synthetic data (section 6).

- **Notion card:** `MP-CONST-02 · Constellation stage 1: zoomable, readable map`
- **Base:** `integration/r1-curation` at `ec549aa6688053cc790de888343c972c74c4c73d`. Rebase onto wherever that work lands after WP10.
- **Prerequisite:** `MP-R1-WP10`. **Unlocks:** `MP-CONST-03`.
- **Locks:** `src/ui2/constellation`, `state-core curated_graph`.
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
| `src/ui2/search/global-search.ts` | Global Search calls the same `read_constellation` command | Raising the limit globally would also enlarge every search response |

## 3. Decisions

1. **Draw with our own Canvas 2D code, no new dependency** (so no added size or licence). The prototype already does this. WebGL and graph libraries are not justified by the measurements in section 6.
2. **Limits become 5,000 notes and 10,000 links** for the map. The response still says when it was truncated.
3. **The limit is chosen by the caller.** `ConstellationQuery` gets a bounded limit. The map asks for the map limit; global Search keeps today's 120/240. The backend clamps whatever it receives.
4. **Load once, filter in the page.** Search, topic and kind filters work on the loaded notes and do not call the backend. Only when the response was truncated does picking a topic reload that topic.
5. **Stable positions, also when notes are added.** Layout is deterministic: no `Math.random`, no clock, input sorted by key.
   - Each note gets a home position from a hash of its key, and a weak pull back to that home. A hash start without the pull was tested and rejected: one new note then moved half of the others by 8 to 9% of the topic's radius or more. Do not seed by list index either, because a new note shifts every index after it.
   - The topic's base radius uses size steps (each 1.5 times the last), not the exact count. A topic that crosses a step is laid out again at the new scale; that is expected.
   - Filtering dims or hides notes; it never moves them.
6. **Notes are grouped by topic.** Each topic is laid out on its own. Topics are packed without overlap, ordered by size step and then slug, so one new note does not reorder them. Notes without links stay inside their topic's area.
7. **Layout must not freeze the page.** Repulsion uses a spatial grid with a cutoff instead of comparing every pair, and work is split into slices of at most 8 ms. Grid cells must grow with the drawn area so that far-off notes cannot create a huge grid. No Web Worker: the measurements do not call for one.
8. **The list stays** as the accessible alternative and the default on narrow windows. It is paged, 100 rows at a time, because 1,178 rows at once breaks the "paginate or virtualize" rule.
9. **Counts must agree.** Today the topic count covers active notes only, while the map also draws replaced ones. The number beside a topic name stays "active notes"; the screen reader text and tests must not claim it is the number of dots.
10. **Truncation keeps a sensible part.** Notes are cut by the existing order: active first, then most linked. Links are cut in key order, which is arbitrary, so when links are truncated the page says that some links are missing too.
11. **Security is unchanged.** The command stays desktop-only, uses the same unlock and disclosure path, and excludes notes with forgotten evidence before counting and truncating. Lock must destroy the canvas, the loaded graph, the layout job and the label cache.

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
| Click a note | Opens the existing aside with its text, links and source chats; its links are highlighted |
| "Focus" in the aside | Shows only that note and its neighbours, one or two steps away; one button returns to the full map |
| Type in the search field | Matching titles and topic names light up; Enter goes to the first match |
| Pick a topic | Camera moves to it, others fade |
| Pick a kind | Other kinds are hidden |
| Escape | Leaves focus first, then closes the aside |

Details the implementor must not miss:

- The wheel zooms only while the pointer is over the map. The rest of the page scrolls normally.
- A drag of more than 4 px is not a click.
- Camera moves are instant when reduced motion is on.
- While the first layout runs, show the existing loading state, then the finished map. Do not show dots flying around.
- The camera, selection and filters survive a language change, a theme change, a window resize and a Map/List switch.
- A note opened from global Search is centred and selected.
- Notes without links are drawn fainter, never hidden.
- Replaced notes keep their dashed outline. State is never shown by shade alone.
- Canvas text and lines read the existing tokens through `getComputedStyle` and are re-read on theme change. No colour literals.
- Drawing accounts for display scaling (100%, 150%, 175%).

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

The PR updates `UI-PRINCIPLES.md` section 7 and placement matrix row 12 to say this, citing the decision date. The HTML guide is not edited.

All new copy ships in English and Indonesian together.

## 5. Work order

One PR with four commits, so each part can be reviewed separately.

### Step 1: data limits (Rust)

Files: `crates/state-core/src/curated_graph.rs`, `crates/state-core/tests/curated_graph.rs`, `src-tauri/src/constellation_commands.rs`, `src/ui2/search/global-search.ts` (only if its call must name the smaller limit).

- Add the map limits and the clamped per-query limit. Default to today's 120/240 so an unspecified caller stays small.
- Keep `summary` in the response for now; the aside shows it while loading. Dropping it saves about 40% (section 6), but only do so if the load target is missed.
- No new index is expected: in a copy of the relevant tables both link directions already use one (`UNIQUE(from_node_id, rel, to_node_id)` and `idx_curated_edges_to`). Confirm on the real schema. If one is needed after all, stop and ask: that is a migration and outside this package.
- `graph_is_bounded_and_reports_truncation` and the 2,000-note timing test assume the default limit of 120. They stay valid because the default does not change; add separate tests for the map limit.
- Tests: all notes returned below the limit; exact truncation at limit and limit + 1; oversized requests clamped; forgotten-evidence notes still excluded before truncation; Search's limit unchanged; read time at 5,000 notes.

### Step 2: map engine (no DOM)

New files under `src/ui2/constellation/map/`:

- `layout.ts`: deterministic per-topic layout and topic packing, resumable in slices.
- `camera.ts`: world/screen conversion, zoom at a point, pan, fit, zoom limits.
- `label-placement.ts`: which labels are shown at a zoom level, without covering another label or a dot.
- `pick.ts`: which note is under the pointer, using a spatial grid.
- `visibility.ts`: search, topic, kind and focus sets.

Tests: same input gives the same positions, also with shuffled input; adding 1 and 10 notes moves existing ones no more than the section 6 targets; topic areas do not overlap; no NaN and no runaway grid with zero links, one note, coincident points or one very distant note; zoom keeps the point under the pointer fixed; label boxes never intersect each other or another note's dot; picking works at minimum and maximum zoom; focus depth one and two.

### Step 3: canvas view and page

Files: new `src/ui2/constellation/map/canvas-view.ts`; `page.ts`, `graph-view.ts`, `constellation.css`, `node-aside.ts`, `src/ui2/i18n/catalog-en.ts`, `catalog-id.ts`. Remove the SVG map and ring layout once nothing uses them.

- Page width: `.ui2-shell-view` applies `--w-page` to every page. Add one modifier class that the shell sets for Constellation only; do not change the token.
- Existing tests that must change on purpose: "find a topic and topic chips ask the backend" (now filtered in the page), "layout is deterministic, bounded and keeps every item inside the frame" (old ring layout), and tests that look for SVG notes. Replace each with an equivalent check; do not just delete it. The late-answer, retry, language-switch and Review tests must keep passing.
- Draw only when something changed, through one `requestAnimationFrame`. No idle loop.
- Skip notes, links and labels outside the window.
- Keep the map mounted across page repaints instead of rebuilding it, as `render()` does today.
- Lock already calls the page's `destroy()` through the shell, so that is the only teardown path to build. `destroy()` cancels frames, layout slices, observers and listeners, and drops the graph. A layout that finishes after Lock or navigation must do nothing.
- Keyboard and screen reader: the map is one focusable element with a name and a short instruction; every note stays reachable through the list.
- jsdom has no canvas, so page tests inject the drawing context. Behaviour is tested through the engine and the page, not by comparing pixels.

### Step 4: evidence

- Extend `scripts/ui2-constellation-visual.mjs` with a **synthetic** set of 10 topics, 1,200 notes and 400 links, including long Indonesian titles.
- Screenshots: light and dark, EN and ID, wide, laptop and narrow; far, middle and close zoom; search, focus, truncated and empty states.
- Look at them, fix the worst problems, at most two rounds. The prototype lets labels cover dots in dense areas; the card requires that they do not, so check dense topics at middle zoom.
- Add a scripted pan and zoom measurement for section 6.

## 6. Performance

Measured on the owner's PC on 2026-12-25 with the prototype. These are planning numbers, not acceptance evidence: a small 496 x 888 window at 100% scaling, in the built-in browser and not in the app.

| Measurement | Result |
| --- | --- |
| Draw time, about 1,200 notes | median 1.0 ms, p95 2.0 ms, p99 4.8 ms |
| Draw time, about 4,800 notes (data repeated) | median 1.4 ms, p95 2.6 ms, p99 4.1 ms |
| Draw time, about 10,800 notes (data repeated) | median 1.8 ms, p95 3.4 ms, p99 4.1 ms |
| Layout, one topic of 500 / 1,000 notes, comparing every pair | 388 ms / 5,119 ms (single run each) |
| Layout with grid, one topic of 170 / 1,000 / 5,000 notes | 16 ms / 185 ms / 1,749 ms in total; longest slice 3.6 ms |
| Layout with grid, 5,000 notes and 10,000 links in one topic | 3,028 ms in total; longest slice 3.7 ms |
| One note added, hash start without pull (80 to 500 notes) | half of the notes move more than 8 to 9% of the topic radius, p95 21 to 31% |
| One note added, with weak pull home (80 to 1,000 notes) | median 0.6 to 1.4%, p95 4.8 to 8.7% |
| Ten notes added, with weak pull home | median 0.9 to 2.7%, p95 5.5 to 16.7% |
| Same, stronger pull (0.15 instead of 0.05) | median 0.0 to 0.2%, p95 0.8 to 3.0%, but linked notes sit further apart |
| Closest two notes with the pull | at least 20 units apart, none touching |
| Label placement avoiding labels and dots, 1,200 notes | 4 ms or less; 49 of 1,200 labelled when far, 68 of 70 when close |
| Note query / link query, 5,000 notes and 10,000 links | median 39 ms / 47 ms, SQLite in memory, no vault encryption |
| Response size, about 1,200 notes | about 502 KB, or 299 KB without summaries |

The layout, label and query rows come from Node and Python scripts, and the links were random. Real links cluster more, so tune the pull strength on data shaped like the owner's: start at 0.05 and raise it only if the target below is missed.

Drawing is cheap. Layout of one large topic was the main risk; the grid removes it at realistic sizes. The remaining unknowns are WebView2 itself, a full-size window at high display scaling, and reading through the encrypted vault.

Targets, measured on the packaged Windows build with the existing `MP-UI2-L1` profile:

| Metric | Target |
| --- | --- |
| Pan and zoom, 1,200 notes / 400 links | p95 <= 16.7 ms, p99 <= 25 ms |
| Same, 5,000 notes / 10,000 links | p95 <= 33 ms |
| Page opened to first readable map, 1,200 notes | p95 <= 1,000 ms |
| Longest block of the page during layout | <= 50 ms |
| One note added to a topic of 80 or more, same size step | existing notes move: median <= 2%, p95 <= 10% of the topic radius |
| Ten notes added, same conditions | median <= 4%, p95 <= 20% |
| Whole-app memory | Existing owner limits: warn above 1 GB, fail above 2 GB |

The first row keeps the frame times of the current proposed target but raises the data from 120 notes / 240 links. The other timing rows are new proposals.

## 7. Acceptance

- [ ] All accepted notes appear when they are within the limits: the number drawn, with no filter, equals the notes in the backend response.
- [ ] When something is cut, the page says so in plain words.
- [ ] Every row of section 4 works with a mouse, and the touch row works on a touch screen (`NOT_RUN` if none is available); zoom, move, fit, search and focus also work with the keyboard alone.
- [ ] Labels do not overlap each other or cover dots at any tested zoom level.
- [ ] Reopening the page gives the same positions, and accepting a small curation package leaves the map recognisable.
- [ ] Lock during loading, layout and dragging leaves nothing visible and causes no late redraw.
- [ ] A forgotten chat's notes do not appear on the map, in the list, in counts or in search.
- [ ] Global Search returns no more map data than before.
- [ ] Section 6 targets are met, or the miss is reported to the owner with the numbers.
- [ ] `npm run verify:repo`, `npm run typecheck`, `npm test`, `cargo fmt --all -- --check` and `npm run build` pass.
- [ ] The design gap ledger and synthetic screenshots are in the PR.
- [ ] The owner tries it in the packaged app with their own data and accepts it.

Hosted CI does not replace the last item or the packaged-build measurements. Report those as `NOT_RUN` until done.

## 8. If something goes wrong

| Situation | Do this |
| --- | --- |
| The 1,200-note frame target is missed in WebView2 | Draw fewer labels while moving, then fewer faint links. Report before considering WebGL |
| Opening the page is too slow | Measure query, transfer and layout separately, and fix the largest. Dropping `summary` is allowed only if the aside still has a loading state |
| The full-width layout looks wrong on wide screens | Keep the map wide but cap the text around it at 880 px |
| A serious bug is found after merging | Revert the PR. Nothing is stored and nothing is migrated, so the old map returns with no data change |

## 9. Review

This package holds none of the locks that force an independent review, but the merge rule still does: the session that writes it cannot review or merge it. Ask the reviewer to check these three things first: forgotten notes stay excluded at the new limits, Lock clears everything, and Search did not grow.

If the change turns out to need a migration, an MCP change or a new dependency, stop and return to the owner.
