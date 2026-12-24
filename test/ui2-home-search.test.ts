import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import type { Ui2OpenRequest, Ui2PageContext, Ui2PageMap } from "../src/ui2/shell/page.js";
import { createHomePage } from "../src/ui2/home/page.js";
import { asMemories, asRecentChats, providerKey } from "../src/ui2/home/types.js";
import { chatRows, clip, fileName, fileRows, mapRows, memoryRows } from "../src/ui2/search/types.js";
import { fenceUi2EpochInvoke, mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";

// Synthetic only: no real archive content or folder appears in this file.
const HEX = (n: number) => n.toString(16).padStart(64, "0");
const CURATED = (n: number, title: string, at: number, topic = "Mind Place", summary = "") => ({
  key: `mind-place/decision/n-${HEX(n)}`,
  topic_slug: "mind-place",
  topic_name: topic,
  kind: "decision",
  title,
  summary,
  status: "active",
  confidence: 0.912,
  updated_at_ms: at,
});
const CURATED_LIST = (items: Array<ReturnType<typeof CURATED>>, total = items.length) => ({
  topics: [],
  topics_truncated: false,
  items,
  total,
  truncated: false,
  store_empty: items.length === 0,
});
const CHAT = (n: number, title: string, provider: string, captured_at: string, completeness = "complete") => ({
  id: `archive:${HEX(n)}`, conversation_id: `conv-${HEX(n)}`, provider, title, source_url: `https://example.invalid/c/${HEX(n)}`,
  captured_at, message_count: 12, snapshot_count: 2, completeness, warnings: [],
});

/** Machine detail that must never be on screen: IDs, refs, hashes, paths, scores, codes. */
const RAW = /claim:|src:v1:|archive:|snapshot:|conv-|[0-9a-f]{24,}|example\.invalid|docs\/|synthetic-owner|0\.\d{3,}|MP_|E_[A-Z]/;

function assertNoRaw(html: string) {
  assert.doesNotMatch(html, RAW, "no IDs, refs, hashes, paths, scores or codes in the DOM");
}

interface HomeOptions {
  empty?: boolean;
  fail?: readonly string[];
  registered?: boolean;
  mcp?: boolean;
  migration?: unknown;
  locale?: "en" | "id";
  invokeWrap?: (invoke: Invoke) => Invoke;
}

function homeInvoke(options: HomeOptions, calls: string[]): Invoke {
  return async <T>(command: string) => {
    calls.push(command);
    if (options.fail?.includes(command)) throw new Error(`MP_STATE_IO:C:\\Users\\synthetic-owner failed`);
    switch (command) {
      case "get_archive_index_stats":
        return { sources: options.empty ? 0 : 128, revisions: 9999, chunks: 88888, generation: 31, inserted_revisions: 0 } as T;
      case "list_curated_memories":
        return (options.empty ? CURATED_LIST([]) : CURATED_LIST([
          CURATED(1, "Mind Place stays local-first", 1_700_000_000_000),
          CURATED(2, "Use Rust for the capture host", 1_760_000_000_000),
          CURATED(3, "Thesis deadline is in March", 1_750_000_000_000),
          CURATED(4, "Prefer calm monochrome palettes", 1_740_000_000_000),
          CURATED(5, "Old note", 1_600_000_000_000),
        ])) as T;
      case "list_conversations":
        return (options.empty ? [] : [
          CHAT(1, "Capture host: Rust or Go?", "chatgpt", "2026-11-09T10:00:00Z"),
          CHAT(2, "Palette ideas for the app", "gemini", "2026-11-20T10:00:00Z", "partial"),
          CHAT(3, "", "claude", "2026-11-15T10:00:00Z"),
          CHAT(4, "Oldest", "chatgpt", "2026-01-01T10:00:00Z"),
        ]) as T;
      case "list_document_roots":
        return [
          { id: `root:${HEX(1)}`, canonical_path: "C:\\Users\\synthetic-owner\\Papers", approval_state: "approved", virtual_prefix: "docs/1" },
          { id: `root:${HEX(2)}`, canonical_path: "C:\\Users\\synthetic-owner\\Old", approval_state: "revoked", virtual_prefix: "docs/2" },
        ] as T;
      case "get_security_status":
        return { configured: true, locked: false, epoch: 424242, retry_after_ms: 0, vault_mode: "encrypted" } as T;
      case "get_setup":
        return { archive_path: "C:\\Users\\synthetic-owner\\vault", extension_id: HEX(9), registered_browsers: options.registered ? ["chrome"] : [] } as T;
      case "get_local_mcp_status":
        return { running: options.mcp ?? false } as T;
      case "get_vault_state_migration_status":
        return (options.migration ?? { current_version: 10, target_version: 10, migration_required: false }) as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
}

function homeRig(options: HomeOptions = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: string[] = [];
  const raw = homeInvoke(options, calls);
  const invoke = options.invokeWrap ? options.invokeWrap(raw) : raw;
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const went: string[] = [];
  const opened: Array<Ui2OpenRequest | undefined> = [];
  const page = createHomePage({ doc, i18n, invoke, navigate: (path, open) => { went.push(path); opened.push(open); } });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => {
    for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const section = (name: string) => page.element.querySelector<HTMLElement>(`[data-ui2-section="${name}"]`);
  const control = (name: string) => page.element.querySelector<HTMLButtonElement>(`[data-ui2-control="${name}"]`);
  return { dom, doc, page, calls, i18n, went, opened, settle, section, control };
}

test("helpers keep only display fields", () => {
  assert.equal(clip("  a   b  ", 10), "a b");
  assert.equal(clip("abcdefghij", 5), "abcd…");
  assert.equal(fileName("docs/0123abcd/sub/Report final.pdf"), "Report final.pdf");
  assert.equal(providerKey("ChatGPT"), "prov.chatgpt");
  assert.equal(providerKey("some-new-app"), "prov.other");
  assert.deepEqual(chatRows([
    { source_id: "s1", archive_id: "a1", snapshot_id: "x", message_id: "m1", part: 0, kind: "message", role: "user", title: "Capture host", snippet: "Rust gives memory safety", score: 0.912 },
    { source_id: "s1", archive_id: "a1", snapshot_id: "x", message_id: "m2", part: 0, kind: "message", role: "assistant", title: "Capture host", snippet: "again", score: 0.5 },
  ]), [{ title: "Capture host", meta: "Rust gives memory safety", id: "a1" }], "one row per chat, no score");
  assert.deepEqual(fileRows([{ uri: "docs/abc/Papers/notes.md", version_id: "v:1", section: "s", snippet: "the line", score: 1, extractor_revision: "r", warnings: [] }]),
    [{ title: "notes.md", meta: "the line" }]);
  assert.deepEqual(mapRows({ nodes: [{ key: "node:1", title: "Capture host", topic_name: "Mind Place" }] }), [{ title: "Capture host", meta: "Mind Place", id: "node:1" }]);
  assert.deepEqual(memoryRows(CURATED_LIST([CURATED(1, "Stay local", 1, "Mind Place", "Runs on your device")])), [{ title: "Stay local", meta: "Runs on your device", id: CURATED(1, "", 1).key }]);
  assert.equal(memoryRows({}), null);
  assert.equal(asRecentChats([CHAT(1, "A", "x", "2026-01-01T00:00:00Z"), CHAT(2, "B", "x", "2026-02-01T00:00:00Z")], 1)?.[0]?.title, "B");
});

test("Home: real counts, latest memories first, recent chats, the checklist, and nothing technical", async () => {
  const r = homeRig();
  assert.ok(r.page.element.querySelector(".ui2-skeleton"), "a skeleton while loading");
  await r.settle();
  const stats = [...r.section("stats")!.querySelectorAll(".ui2-stat-card")].map((card) => card.textContent);
  assert.deepEqual(stats, ["5Memories", "128Saved chats", "1Folders and files shared"]);
  const memories = [...r.section("memories")!.querySelectorAll(".ui2-list-row-title")].map((el) => el.textContent);
  assert.deepEqual(memories, ["Use Rust for the capture host", "Thesis deadline is in March", "Prefer calm monochrome palettes", "Mind Place stays local-first"]);
  const chats = r.section("chats")!.textContent ?? "";
  assert.match(chats, /Palette ideas for the app.*Gemini · saved .*Partial/);
  assert.match(chats, /Untitled chat.*Claude/);
  assert.doesNotMatch(chats, /Oldest/, "three most recent only");
  const setup = r.section("setup")!.textContent ?? "";
  assert.match(setup, /Finish setting up.*2 of 4 done/);
  assert.equal(r.control("setup-1"), null, "secret is set up");
  assert.ok(r.control("setup-2"), "extension not registered yet");
  assert.equal(r.control("setup-3"), null, "chats exist");
  assert.ok(r.control("setup-4"));
  assertNoRaw(r.page.element.innerHTML);

  r.control("quick-import")!.click();
  r.control("quick-connect")!.click();
  r.control("all-memories")!.click();
  r.control("all-chats")!.click();
  r.control("setup-2")!.click();
  (r.section("chats")!.querySelector("button.ui2-list-row") as HTMLButtonElement).click();
  assert.deepEqual(r.went, ["/archive", "/connections", "/memory", "/archive", "/connections", "/archive"]);
  assert.match(r.opened.at(-1)?.id ?? "", /^archive:/, "a chat row opens that chat");
  assert.equal(r.opened.at(-1)?.kind, "chat");
  (r.section("memories")!.querySelector("button.ui2-list-row") as HTMLButtonElement).click();
  assert.equal(r.went.at(-1), "/memory");
  assert.match(r.opened.at(-1)?.id ?? "", /^mind-place\/decision/, "a memory row opens that memory");
  assert.deepEqual(r.opened.slice(0, 5), [undefined, undefined, undefined, undefined, undefined], "the other controls open a page");
  r.page.destroy();

  const done = homeRig({ registered: true, mcp: true });
  await done.settle();
  assert.equal(done.section("setup"), null, "the checklist hides when all four steps are done");
  done.page.destroy();
});

test("Home: an empty vault shows where to start, never demo data", async () => {
  const r = homeRig({ empty: true });
  await r.settle();
  const stats = [...r.section("stats")!.querySelectorAll(".ui2-stat-value")].map((el) => el.textContent);
  assert.deepEqual(stats, ["0", "0", "1"]);
  assert.match(r.section("memories")!.textContent ?? "", /No memories yet/);
  assert.match(r.section("chats")!.textContent ?? "", /No saved chats yet.*Import chats/);
  assert.equal(r.control("all-memories"), null);
  assert.match(r.section("setup")!.textContent ?? "", /1 of 4 done/);
  assert.ok(r.control("setup-3"));
  r.page.destroy();
});

test("Home: failures show — and a retry line, never 0 or a guess", async () => {
  const r = homeRig({ fail: ["get_archive_index_stats", "list_curated_memories", "list_conversations", "list_document_roots"] });
  await r.settle();
  const stats = [...r.section("stats")!.querySelectorAll(".ui2-stat-value")].map((el) => el.textContent);
  assert.deepEqual(stats, ["—", "—", "—"]);
  assert.match(r.section("memories")!.textContent ?? "", /Could not load this part right now\./);
  assert.match(r.section("chats")!.textContent ?? "", /Could not load this part right now\./);
  assertNoRaw(r.page.element.innerHTML);
  const before = r.calls.length;
  r.control("retry-memories")!.click();
  await r.settle();
  assert.equal(r.calls.length, before + 8, "retry asks again");
  r.page.destroy();
});

test("Home: Indonesian copy", async () => {
  const r = homeRig({ locale: "id" });
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Memori yang sudah rapi dulu/);
  assert.match(text, /Memori terbaru/);
  assert.match(text, /Chat yang baru disimpan/);
  assert.match(text, /Selesaikan pengaturan.*2 dari 4 selesai/);
  assert.match(text, /disimpan /);
  r.i18n.setLocale("en");
  assert.match(r.page.element.textContent ?? "", /Latest memories/);
  r.page.destroy();
});

test("Home: fenced invoke, destroy() cleanup, no Tauri import", async () => {
  let current = true;
  const r = homeRig({ invokeWrap: (invoke) => fenceUi2EpochInvoke(invoke, () => current) });
  current = false; // locked before the answers came back
  await r.settle();
  assert.equal(r.section("stats")!.textContent?.includes("128"), false, "answers after Lock are refused");
  r.page.destroy();

  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const late = homeRig({ invokeWrap: (invoke) => async <T>(command: string, args?: Record<string, unknown>) => { await gate; return invoke<T>(command, args); } });
  late.page.destroy();
  release();
  await late.settle();
  assert.equal(late.page.element.childElementCount, 0, "a late answer paints nothing");
  late.i18n.setLocale("id");
  assert.equal(late.page.element.childElementCount, 0, "no locale listener left");
  for (const file of ["src/ui2/home/page.ts", "src/ui2/home/types.ts", "src/ui2/search/global-search.ts", "src/ui2/search/types.ts"]) {
    assert.doesNotMatch(readFileSync(file, "utf8"), /@tauri-apps|__TAURI__/, `${file} only uses the injected invoke`);
  }
});

// ---------------------------------------------------------------- Search

interface SearchOptions {
  fail?: readonly string[];
  empty?: boolean;
  gate?: Promise<void>;
}

function searchRig(options: SearchOptions = {}, pages: Ui2PageMap = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true, url: "http://localhost/#ui2=%2Fconnections" });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  let current = true;
  const raw: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    if (options.gate) await options.gate;
    if (options.fail?.includes(command)) throw new Error(`MP_STATE_IO:docs/${HEX(7)} failed`);
    const q = String(args.query ?? args.find ?? "");
    if (options.empty) {
      if (command === "read_constellation") return { nodes: [] } as T;
      if (command === "list_curated_memories") return CURATED_LIST([]) as T;
      return [] as T;
    }
    switch (command) {
      case "list_curated_memories":
        return CURATED_LIST([CURATED(1, `Decision about ${q}`, 1), CURATED(2, `${q} is local-first`, 2), CURATED(3, "c", 3), CURATED(4, "d", 4)]) as T;
      case "search_archive_index":
        return [
          { source_id: "s", archive_id: `archive:${HEX(1)}`, snapshot_id: `snapshot:${HEX(1)}`, message_id: "m", part: 0, kind: "message", role: "user", title: `${q} host`, snippet: `talk about ${q}`, score: 0.8123 },
          { source_id: "s", archive_id: `archive:${HEX(1)}`, snapshot_id: `snapshot:${HEX(1)}`, message_id: "n", part: 0, kind: "message", role: "assistant", title: `${q} host`, snippet: "dup", score: 0.5 },
        ] as T;
      case "read_constellation":
        return { topics: [], topics_truncated: false, nodes: [{ key: `node:${HEX(3)}`, topic_slug: "mp", topic_name: "Mind Place", kind: "decision", title: `${q} decision`, summary: "", status: "active", degree: 1 }], edges: [], truncated: false, store_empty: false } as T;
      case "search_document_index":
        return [{ uri: `docs/${HEX(4)}/Papers/${q}-notes.md`, version_id: `v:${HEX(5)}`, section: "s", snippet: `${q} in a file`, score: 0.7777, extractor_revision: "r1", warnings: [] }] as T;
      default:
        return [] as T;
    }
  };
  const invoke = fenceUi2EpochInvoke(raw, () => current);
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock() {}, i18n, search: invoke, searchDebounceMs: 0, pages });
  const settle = async () => {
    for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const dialog = () => doc.querySelector<HTMLElement>('[data-ui2-dialog="search"]')!;
  const isOpen = () => !(dialog().parentElement as HTMLElement).hidden;
  const input = () => dialog().querySelector<HTMLInputElement>('[data-ui2-control="search-query"]')!;
  const type = (text: string) => {
    input().value = text;
    input().dispatchEvent(new dom.window.Event("input", { bubbles: true }));
  };
  const key = (name: string) => input().dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: name, bubbles: true, cancelable: true }));
  const groups = () => [...dialog().querySelectorAll(".ui2-search-group")].map((g) => ({
    label: g.querySelector(".ui2-search-group-label")?.textContent,
    rows: [...g.querySelectorAll('[role="option"] .ui2-list-row-title')].map((el) => el.textContent),
  }));
  const ctrlK = () => doc.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "k", ctrlKey: true, bubbles: true, cancelable: true }));
  return { dom, doc, shell, calls, i18n, settle, dialog, isOpen, input, type, key, groups, ctrlK, lock: () => { current = false; } };
}

test("Search: Ctrl+K, grouped results Memory first, one row per chat, file names only", async () => {
  const r = searchRig();
  r.ctrlK();
  assert.ok(r.isOpen());
  assert.equal(r.doc.activeElement, r.input(), "the field has focus");
  assert.equal(r.groups().at(-1)?.label, "Go to", "an empty field offers the pages");
  assert.match(r.dialog().textContent ?? "", /Type to search, or pick a page below\./);
  r.type("rust");
  assert.match(r.dialog().textContent ?? "", /Searching…/);
  await r.settle();
  const groups = r.groups();
  assert.deepEqual(groups.map((g) => g.label), ["Memory", "Archive", "Constellation", "Files"]);
  assert.equal(groups[0]!.rows.length, 3, "three per group in Everything");
  assert.deepEqual(groups[1]!.rows, ["rust host"], "one row per chat");
  assert.deepEqual(groups[3]!.rows, ["rust-notes.md"]);
  assert.deepEqual(r.calls.map((c) => c.command).sort(), ["list_curated_memories", "read_constellation", "search_archive_index", "search_document_index"]);
  assertNoRaw(r.dialog().innerHTML);

  // Scope: one group, up to eight rows.
  r.dialog().querySelector<HTMLButtonElement>('[data-ui2-chip="mem"]')!.click();
  await r.settle();
  assert.deepEqual(r.groups().map((g) => g.label), ["Memory"]);
  assert.equal(r.groups()[0]!.rows.length, 4);
  r.shell.destroy();
});

test("Search: keyboard moves through results, Enter opens the destination, Escape restores focus", async () => {
  const r = searchRig();
  const opener = r.doc.querySelector<HTMLButtonElement>('[data-ui2-control="search"]')!;
  opener.focus();
  opener.click();
  r.type("rust");
  await r.settle();
  const active = () => r.dialog().querySelector('[role="option"][aria-selected="true"] .ui2-list-row-title')?.textContent;
  assert.equal(active(), "Decision about rust", "the first result is active");
  assert.equal(r.input().getAttribute("aria-activedescendant"), r.dialog().querySelector('[aria-selected="true"]')?.id);
  for (let i = 0; i < 3; i += 1) r.key("ArrowDown");
  assert.equal(active(), "rust host");
  r.key("ArrowUp");
  r.key("ArrowDown");
  r.key("Enter");
  assert.equal(r.isOpen(), false);
  assert.equal(r.shell.getRoute().path, "/archive", "a chat result opens Archive");

  r.ctrlK();
  assert.equal(r.input().value, "rust", "the query stays for next time");
  r.key("ArrowUp"); // wraps to the last row: the file result
  r.key("Enter");
  assert.equal(r.shell.getRoute().path, "/sources", "a file result opens Sources");

  r.ctrlK();
  r.dialog().dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  assert.equal(r.isOpen(), false);
  // Tab stays inside the dialog.
  r.ctrlK();
  const focusables = [...r.dialog().querySelectorAll<HTMLElement>("button, input")].filter((el) => !el.hasAttribute("disabled"));
  focusables.at(-1)!.focus();
  r.dialog().dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Tab", bubbles: true, cancelable: true }));
  assert.ok(r.dialog().contains(r.doc.activeElement), "focus is trapped");
  r.shell.destroy();
});

test("Search opens the exact chat, memory or map item, and no ID enters the URL", async () => {
  const seen: Array<{ page: string; open: Ui2OpenRequest | undefined }> = [];
  let destroyed = 0;
  const page = (name: string) => ({ doc, open }: Ui2PageContext) => {
    seen.push({ page: name, open });
    return { element: doc.createElement("div"), destroy() { destroyed += 1; } };
  };
  const r = searchRig({}, { memory: page("memory"), archive: page("archive"), constellation: page("map"), sources: page("sources") });
  const pick = async (label: string) => {
    r.ctrlK();
    r.type("rust");
    await r.settle();
    const group = [...r.dialog().querySelectorAll(".ui2-search-group")].find((el) => el.querySelector(".ui2-search-group-label")?.textContent === label)!;
    group.querySelector<HTMLElement>('[role="option"]')!.click();
    return seen.at(-1);
  };
  assert.deepEqual(await pick("Archive"), { page: "archive", open: { kind: "chat", id: `archive:${HEX(1)}` } });
  assert.deepEqual(await pick("Archive"), { page: "archive", open: { kind: "chat", id: `archive:${HEX(1)}` } });
  assert.equal(seen.length, 2, "choosing a chat while Archive is open opens it too");
  assert.equal(destroyed, 1, "and the earlier page is gone");
  assert.deepEqual(await pick("Memory"), { page: "memory", open: { kind: "memory", id: CURATED(1, "", 1).key } });
  assert.deepEqual(await pick("Constellation"), { page: "map", open: { kind: "map", id: `node:${HEX(3)}` } });
  assert.deepEqual(await pick("Files"), { page: "sources", open: undefined });
  r.shell.navigate("/archive");
  assert.deepEqual(seen.at(-1), { page: "archive", open: undefined }, "a request is used once");
  assert.doesNotMatch(r.dom.window.location.href, /archive:|mind-place|node:|[0-9a-f]{16}/);
  r.shell.destroy();
});

test("Search: Go to filters pages; nothing found; one failing group does not hide the others", async () => {
  const r = searchRig({ empty: true });
  r.ctrlK();
  r.type("sett");
  await r.settle();
  assert.deepEqual(r.groups(), [{ label: "Go to", rows: ["Settings"] }]);
  r.type("zzzz");
  await r.settle();
  assert.match(r.dialog().textContent ?? "", /Nothing found for “zzzz”\. Try a shorter word\./);
  r.shell.destroy();

  const f = searchRig({ fail: ["search_archive_index", "search_document_index"] });
  f.ctrlK();
  f.type("rust");
  await f.settle();
  const text = f.dialog().textContent ?? "";
  assert.match(text, /Could not search Archive right now\./);
  assert.match(text, /Could not search Files right now\./);
  assert.ok(f.groups().some((g) => g.label === "Memory" && g.rows.length > 0));
  assertNoRaw(f.dialog().innerHTML);
  f.shell.destroy();
});

test("Search: fenced invoke after Lock, stale answers dropped, destroy() cleans up", async () => {
  const r = searchRig();
  r.ctrlK();
  r.lock();
  r.type("rust");
  await r.settle();
  assert.equal(r.calls.length, 0, "nothing reaches the backend after Lock");
  assert.match(r.dialog().textContent ?? "", /Could not search Memory right now\./);
  r.shell.destroy();
  assert.equal(r.doc.querySelector('[data-ui2-dialog="search"]'), null, "the dialog is gone with the shell");

  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const s = searchRig({ gate });
  s.ctrlK();
  s.type("alpha");
  await s.settle();
  s.type("beta");
  release();
  await s.settle();
  const rows = s.groups().flatMap((g) => g.rows);
  assert.ok(rows.some((row) => row?.includes("beta")));
  assert.ok(!rows.some((row) => row?.includes("alpha")), `the older query's answers are dropped: ${JSON.stringify(rows)}`);
  s.dialog().dispatchEvent(new s.dom.window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  s.shell.destroy();
});

test("Search: Indonesian copy, and Home is mounted at /home by the shell", async () => {
  const r = searchRig({ empty: true });
  r.i18n.setLocale("id");
  r.ctrlK();
  assert.equal(r.input().placeholder, "Cari memori, chat, dan file");
  assert.match(r.dialog().textContent ?? "", /Semua.*Memori.*Arsip.*File.*Buka halaman/);
  r.type("zz");
  await r.settle();
  assert.match(r.dialog().textContent ?? "", /Tidak ada hasil untuk “zz”/);
  r.shell.destroy();

  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true, url: "http://localhost/#ui2=%2Fhome" });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: string[] = [];
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock() {}, i18n, pages: createUi2Pages({ invoke: homeInvoke({}, calls) }) });
  for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  assert.ok(doc.querySelector('[data-ui2-page="home"]'));
  assert.match(doc.body.textContent ?? "", /Latest memories/);
  doc.querySelector<HTMLButtonElement>('[data-ui2-control="quick-connect"]')!.click();
  assert.equal(shell.getRoute().path, "/connections", "Home's shortcuts use the shell's navigate");
  shell.destroy();
});

test("Home asMemories keeps active memories ahead of newer superseded ones, and Search caps memory queries at 128 chars", async () => {
  const parsed = asMemories(CURATED_LIST([
    { ...CURATED(1, "Older active", 1_700_000_000_000), status: "active" },
    { ...CURATED(2, "Newer superseded", 1_790_000_000_000), status: "superseded" },
    { ...CURATED(3, "Newest active", 1_750_000_000_000), status: "active" },
  ]));
  assert.deepEqual(parsed?.items.map((item) => item.statement), ["Newest active", "Older active", "Newer superseded"]);

  const r = searchRig();
  r.ctrlK();
  const longQuery = "a".repeat(200);
  r.type(longQuery);
  await r.settle();
  const memCall = r.calls.find((c) => c.command === "list_curated_memories");
  const mapCall = r.calls.find((c) => c.command === "read_constellation");
  assert.equal((memCall?.args.query as string | undefined)?.length, 128);
  assert.equal((mapCall?.args.find as string | undefined)?.length, 64);
  r.shell.destroy();
});
