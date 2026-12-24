import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import type { CuratedMemoryList, NodeDetail } from "../src/ui2/constellation/types.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { createMemoryPage, type MemoryPageDetail } from "../src/ui2/memory/page.js";
import { fenceUi2EpochInvoke, mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";

const ARCHIVE_ID = `archive:v1:${"d".repeat(64)}`;
const KEY_A = "mind-place/decision/host-rust";
const KEY_B = "research/fact/eeg-order";
const KEY_C = "mind-place/decision/host-go";

const LIST: CuratedMemoryList = {
  topics: [
    { slug: "mind-place", name: "Mind Place", is_project: true, node_count: 2 },
    { slug: "research", name: "EEG Study", is_project: false, node_count: 1 },
  ],
  topics_truncated: false,
  items: [
    {
      key: KEY_A,
      topic_slug: "mind-place",
      topic_name: "Mind Place",
      kind: "decision",
      title: "Keep the capture host in Rust",
      summary: "Memory safety and low overhead.",
      status: "active",
      confidence: 0.9,
      updated_at_ms: Date.UTC(2026, 10, 9, 10),
    },
    {
      key: KEY_B,
      topic_slug: "research",
      topic_name: "EEG Study",
      kind: "fact",
      title: "EEG cleaning order",
      summary: "Bad channels, filter, re-reference, then ICA.",
      status: "superseded",
      confidence: 0.6,
      updated_at_ms: Date.UTC(2026, 10, 8, 10),
    },
  ],
  total: 2,
  truncated: false,
  store_empty: false,
};

function detailOf(key: string): NodeDetail | null {
  if (key === KEY_A) {
    return {
      key: KEY_A,
      topic_slug: "mind-place",
      topic_name: "Mind Place",
      kind: "decision",
      title: "Keep the capture host in Rust",
      summary: "Memory safety and low overhead.",
      body: "Avoids GC pauses during native messaging.",
      attrs: { language: "Rust", local_only: true },
      aliases: ["Rust host"],
      status: "active",
      confidence: 0.9,
      asserted_by: "model",
      supersedes: { key: KEY_C, title: "Go capture host", status: "superseded" },
      superseded_by: null,
      relations: [
        {
          rel: "supports",
          outgoing: true,
          other: { key: KEY_B, title: "EEG cleaning order", status: "superseded" },
          evidence: { source_count: 1, passage_count: 1, quotes: ["Rust keeps capture responsive during long runs"] },
        },
        {
          rel: "contradicts",
          outgoing: false,
          other: { key: KEY_C, title: "Go capture host", status: "superseded" },
          evidence: { source_count: 0, passage_count: 0, quotes: [] },
        },
      ],
      relations_truncated: false,
      revisions: [
        { rev: 2, op: "patch", summary: "Confirmed in a later chat.", recorded_at_ms: Date.UTC(2026, 10, 9, 10), asserted_by: "model", is_current: true },
        { rev: 1, op: "upsert", summary: "Initial note.", recorded_at_ms: Date.UTC(2026, 9, 1, 10), asserted_by: "model", is_current: false },
      ],
      evidence: { source_count: 1, passage_count: 2, quotes: ["we should keep the capture host in Rust"] },
      updated_at_ms: Date.UTC(2026, 10, 9, 10),
      current_rev: 2,
      model_id: "claude-haiku-5.5",
    };
  }
  if (key === KEY_B) {
    return {
      key: KEY_B,
      topic_slug: "research",
      topic_name: "EEG Study",
      kind: "fact",
      title: "EEG cleaning order",
      summary: "Bad channels, filter, re-reference, then ICA.",
      body: null,
      attrs: {},
      aliases: [],
      status: "superseded",
      confidence: 0.6,
      asserted_by: "model",
      supersedes: null,
      superseded_by: null,
      relations: [],
      relations_truncated: false,
      revisions: [{ rev: 1, op: "upsert", summary: "Initial.", recorded_at_ms: Date.UTC(2026, 10, 8, 10), asserted_by: "model", is_current: true }],
      evidence: { source_count: 1, passage_count: 1, quotes: [] },
      updated_at_ms: Date.UTC(2026, 10, 8, 10),
      current_rev: 1,
      model_id: "claude-haiku-5.5",
    };
  }
  return null;
}

const CHATS = [
  { id: ARCHIVE_ID, provider: "chatgpt", title: "Capture host: Rust or Go?", captured_at: "2026-11-09T10:00:00Z", message_count: 12, evidence_kind: "cited" },
];

interface RigOptions {
  list?: unknown;
  failList?: boolean;
  chats?: unknown;
  gone?: boolean;
  nodeDetail?: unknown;
  withHooks?: boolean;
  open?: { kind: "chat" | "memory" | "map"; id: string };
  locale?: "en" | "id";
  invokeWrap?: (invoke: Invoke) => Invoke;
}

function rig(options: RigOptions = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const raw: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "list_curated_memories": {
        if (options.failList) throw new Error("MP_X");
        if (options.list !== undefined) return options.list as T;
        const q = String(args.query ?? "").toLowerCase();
        const topic = typeof args.topic === "string" ? args.topic : null;
        const filtered = LIST.items.filter(
          (item) =>
            (!topic || item.topic_slug === topic) &&
            (!q || item.title.toLowerCase().includes(q) || item.summary.toLowerCase().includes(q) || item.topic_name.toLowerCase().includes(q)),
        );
        return { ...LIST, items: filtered, total: filtered.length } as T;
      }
      case "read_constellation_node":
        if (options.gone) return null as T;
        if (options.nodeDetail !== undefined) return options.nodeDetail as T;
        return detailOf(String(args.key)) as T;
      case "resolve_curated_node_chats":
        if (options.chats instanceof Error) throw options.chats;
        return (options.chats ?? CHATS) as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const invoke = options.invokeWrap ? options.invokeWrap(raw) : raw;
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const details: Array<MemoryPageDetail | null> = [];
  const navigated: string[] = [];
  const page = createMemoryPage({
    doc, i18n, invoke, findDelayMs: 0,
    ...(options.open ? { open: options.open } : {}),
    ...(options.withHooks === false ? {} : {
      setDetail: (d: MemoryPageDetail | null) => { details.push(d); },
      navigate: (p: string) => { navigated.push(p); },
    }),
  });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => {
    for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const rows = () => [...page.element.querySelectorAll<HTMLButtonElement>("button.ui2-mem-row")];
  const button = (label: string) => [...page.element.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
  const visibleText = () => {
    const clone = page.element.cloneNode(true) as HTMLElement;
    clone.querySelectorAll("details:not([open]) > :not(summary), [data-ui2-technical-details]").forEach((n) => n.remove());
    return clone.textContent ?? "";
  };
  return { dom, doc, page, calls, i18n, settle, rows, button, visibleText, details, navigated };
}

const RAW_ID = /src:v1:|archive:v1:|mind-place\/decision|research\/fact|[0-9a-f]{32,}|claude-haiku/;

test("lists curated memories in plain words, with topic chips and no raw identifiers", async () => {
  const r = rig();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /What Mind Place has learned from your chats, in plain words/);
  assert.equal(r.rows().length, 2);
  assert.match(r.rows()[0]!.textContent ?? "", /Keep the capture host in Rust.*Decision · Mind Place · Memory safety/s);
  assert.equal(r.rows()[0]!.querySelector(".ui2-tag"), null, "an active memory carries no status tag");
  assert.match(r.rows()[1]!.querySelector(".ui2-tag")!.textContent ?? "", /Replaced/);
  assert.match(r.page.element.textContent ?? "", /2 memories/);
  assert.doesNotMatch(r.doc.body.innerHTML, RAW_ID);
  assert.deepEqual(r.calls[0], { command: "list_curated_memories", args: { topic: null, query: null } });

  r.page.element.querySelector<HTMLButtonElement>('[data-ui2-chip="research"]')!.click();
  await r.settle();
  assert.deepEqual(r.calls.at(-1), { command: "list_curated_memories", args: { topic: "research", query: null } });
  assert.equal(r.rows().length, 1);
  r.page.destroy();
});

test("Find narrows the list through the curated store, and says so plainly when nothing matches", async () => {
  const r = rig();
  await r.settle();
  const input = r.page.element.querySelector<HTMLInputElement>('[data-ui2-control="memory-find"]')!;
  assert.equal(input.maxLength, 128);
  input.value = "eeg";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.deepEqual(r.calls.at(-1), { command: "list_curated_memories", args: { topic: null, query: "eeg" } });
  assert.equal(r.rows().length, 1);
  input.value = "nothing like this";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /No memories match/);
  r.page.destroy();
});

test("empty and failed lists are honest; the empty state offers Connections only when the shell can navigate", async () => {
  const emptyList: CuratedMemoryList = { topics: [], topics_truncated: false, items: [], total: 0, truncated: false, store_empty: true };
  const empty = rig({ list: emptyList });
  await empty.settle();
  assert.match(empty.page.element.textContent ?? "", /No memories yet/);
  empty.button("Go to Connections")!.click();
  assert.deepEqual(empty.navigated, ["/connections"]);
  empty.page.destroy();

  const noHooks = rig({ list: emptyList, withHooks: false });
  await noHooks.settle();
  assert.equal(noHooks.button("Go to Connections"), undefined);
  noHooks.page.destroy();

  const failed = rig({ failList: true });
  await failed.settle();
  assert.match(failed.page.element.textContent ?? "", /Could not load this view.*Nothing was changed/s);
  assert.ok(failed.button("Retry"));
  failed.page.destroy();

  const malformed = rig({ list: { not: "a list" } });
  await malformed.settle();
  assert.match(malformed.page.element.textContent ?? "", /Could not load this view/, "a malformed answer is not an empty memory");
  malformed.page.destroy();
});

test("a memory opens in full from the same curated node: chats behind it, details, link evidence, and no raw identifiers in default view", async () => {
  const r = rig();
  await r.settle();
  r.rows()[0]!.click();
  await r.settle();
  const detail = r.page.element.querySelector<HTMLElement>(".ui2-mem-detail")!;
  assert.ok(detail);
  const title = detail.querySelector<HTMLElement>('[data-ui2-control="memory-title"]')!;
  assert.equal(title.textContent, "Keep the capture host in Rust");
  assert.equal(r.doc.activeElement, title, "focus moves to the memory");
  const text = r.visibleText();
  assert.match(text, /Decision/);
  assert.match(text, /High confidence/);
  assert.match(text, /Memory safety and low overhead\./);
  assert.match(text, /Also known as: Rust host/);
  assert.match(text, /Details/);
  assert.match(text, /Language.*Rust/s);
  assert.match(text, /Local only.*Yes/s);
  assert.deepEqual(r.calls.find((c) => c.command === "resolve_curated_node_chats")!.args, { nodeKey: KEY_A });
  const chats = detail.querySelector<HTMLElement>('[data-ui2-evidence="chats"]')!;
  assert.match(chats.textContent ?? "", /Chats behind this.*1 chat.*Capture host: Rust or Go\?.*ChatGPT · saved .*12 messages/s);
  const related = detail.querySelector<HTMLElement>('[data-ui2-section="related"]')!;
  assert.match(related.textContent ?? "", /EEG cleaning order.*Outgoing · Supports/s);
  assert.match(related.textContent ?? "", /Rust keeps capture responsive during long runs/);
  assert.match(related.textContent ?? "", /Go capture host.*Incoming · Disagrees with/s);
  assert.match(related.textContent ?? "", /No supporting evidence was recorded for this link\./);
  assert.match(text, /we should keep the capture host in Rust/);
  assert.equal(r.button("Suggest a correction (coming later)")!.disabled, true);
  const tech = detail.querySelector<HTMLDetailsElement>("[data-ui2-technical-details]")!;
  assert.equal(tech.open, false);
  assert.match(tech.textContent ?? "", /mind-place\/decision\/host-rust/);
  assert.doesNotMatch(text, RAW_ID);
  assert.doesNotMatch(r.doc.body.innerHTML.replace(tech.outerHTML, ""), RAW_ID);
  assert.equal(r.details.at(-1)?.title, "Keep the capture host in Rust");
  r.page.destroy();
});

test("Chats behind this is hidden, never guessed, when the resolver finds nothing, fails or answers badly", async () => {
  for (const chats of [[], new Error("MP_PRIVACY_REQUIRES_VAULT:needs vault"), { nope: true }, [{ id: "x" }]]) {
    const r = rig({ chats });
    await r.settle();
    r.rows()[0]!.click();
    await r.settle();
    const detail = r.page.element.querySelector<HTMLElement>(".ui2-mem-detail")!;
    assert.match(detail.textContent ?? "", /Keep the capture host in Rust/);
    assert.equal(detail.querySelector('[data-ui2-evidence="chats"]'), null);
    assert.doesNotMatch(detail.textContent ?? "", /Chats behind this|MP_PRIVACY/);
    r.page.destroy();
  }
});

test("a related memory opens in place; Back returns to the list with focus on the row", async () => {
  const r = rig();
  await r.settle();
  r.rows()[0]!.click();
  await r.settle();
  const related = r.page.element.querySelector<HTMLElement>('[data-ui2-section="related"]')!;
  [...related.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("EEG cleaning order"))!.click();
  await r.settle();
  assert.equal(r.page.element.querySelector('[data-ui2-control="memory-title"]')!.textContent, "EEG cleaning order");
  assert.match(r.visibleText(), /Replaced/);
  r.button("Back to Memory")!.click();
  await r.settle();
  assert.equal(r.page.element.querySelector(".ui2-mem-detail"), null);
  assert.equal(r.rows().length, 2);
  assert.equal(r.doc.activeElement, r.rows()[1], "focus returns to the memory that was open");
  assert.equal(r.details.at(-1), null, "the breadcrumb detail is cleared");
  r.page.destroy();
});

test("a memory chosen elsewhere opens at once; Back leads to the list", async () => {
  const item = LIST.items[0]!;
  const r = rig({ open: { kind: "memory", id: item.key } });
  await r.settle();
  assert.deepEqual(r.calls.filter((call) => call.command === "read_constellation_node").map((call) => call.args.key), [item.key]);
  assert.ok(r.page.element.querySelector(".ui2-mem-detail"));
  assert.doesNotMatch(r.visibleText(), RAW_ID);
  r.details.at(-1)!.onBack();
  assert.equal(r.page.element.querySelector(".ui2-mem-detail"), null);
  assert.equal(r.rows().length, LIST.items.length);
  r.page.destroy();
  const other = rig({ open: { kind: "chat", id: "src:v1:x" } });
  await other.settle();
  assert.equal(other.page.element.querySelector(".ui2-mem-detail"), null, "a request for another page is ignored");
  other.page.destroy();
});

test("every topic can be reached, and the chosen one stays visible", async () => {
  const topics = Array.from({ length: 20 }, (_, n) => ({ slug: `t${n}`, name: `Topic ${n}`, is_project: false, node_count: 1 }));
  const r = rig({ list: { ...LIST, topics } });
  await r.settle();
  const chips = () => [...r.page.element.querySelectorAll<HTMLButtonElement>("[data-ui2-chip]")].map((chip) => chip.textContent);
  const more = () => r.page.element.querySelector<HTMLButtonElement>("[data-ui2-topics-more]")!;
  assert.equal(chips().length, 9, "All topics and the first eight");
  assert.equal(more().textContent, "12 more topics");
  assert.equal(more().getAttribute("aria-expanded"), "false");
  more().click();
  assert.equal(chips().length, 21);
  assert.equal(more().textContent, "Fewer topics");
  assert.equal(r.doc.activeElement, more(), "focus stays on the control that was used");
  r.page.element.querySelector<HTMLButtonElement>('[data-ui2-chip="t19"]')!.click();
  await r.settle();
  assert.equal(r.calls.at(-1)?.args.topic, "t19");
  more().click();
  assert.deepEqual(chips().at(-1), "Topic 19");
  assert.equal(chips().length, 10);
  assert.equal(more().textContent, "11 more topics");
  r.i18n.setLocale("id");
  assert.equal(more().textContent, "11 topik lagi");
  r.page.destroy();
});

test("a forgotten memory says so; a mismatched answer is refused", async () => {
  const gone = rig({ gone: true });
  await gone.settle();
  gone.rows()[0]!.click();
  await gone.settle();
  assert.match(gone.page.element.textContent ?? "", /This memory is no longer available/);
  gone.page.destroy();

  const mismatch = rig({
    invokeWrap: (invoke) => async <T>(command: string, args?: Record<string, unknown>) =>
      command === "read_constellation_node" ? detailOf(KEY_B) as T : invoke<T>(command, args),
  });
  await mismatch.settle();
  mismatch.rows()[0]!.click();
  await mismatch.settle();
  const shown = mismatch.page.element.querySelector<HTMLElement>(".ui2-mem-detail")!;
  assert.match(shown.textContent ?? "", /Could not load this view/);
  assert.doesNotMatch(shown.textContent ?? "", /EEG cleaning order/, "another memory is never shown in its place");
  mismatch.page.destroy();
});

test("every call goes through the injected, epoch-fenced invoke; a lock stops later calls", async () => {
  let current = true;
  const r = rig({ invokeWrap: (invoke) => fenceUi2EpochInvoke(invoke, () => current) });
  await r.settle();
  assert.equal(r.rows().length, 2);
  current = false;
  const before = r.calls.length;
  r.rows()[0]!.click();
  await r.settle();
  assert.equal(r.calls.length, before, "nothing reaches the backend after the lock");
  assert.match(r.page.element.textContent ?? "", /Could not load this view/);
  assert.doesNotMatch(r.doc.body.innerHTML, /MP_UI_SESSION_EXPIRED/);
  r.page.destroy();
  for (const file of ["src/ui2/memory/page.ts", "src/ui2/memory/detail.ts", "src/ui2/memory/evidence-chats.ts"]) {
    assert.doesNotMatch(readFileSync(file, "utf8"), /@tauri-apps|__TAURI__/, `${file} only uses the injected invoke`);
  }
});

test("destroy() clears the page, cancels a pending search and ignores late answers", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const r = rig({
    invokeWrap: (invoke) => async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "read_constellation_node") await gate;
      return invoke<T>(command, args);
    },
  });
  await r.settle();
  r.rows()[0]!.click();
  const listHidden = (r.page.element.querySelector(".ui2-mem-find")!.parentElement as HTMLElement).hidden;
  r.page.destroy();
  release();
  await r.settle();
  assert.equal(r.page.element.childElementCount, 0);
  assert.equal(r.page.element.isConnected, false);
  assert.equal(listHidden, true, "the list is hidden while a memory is open");

  const s = rig({ invokeWrap: (invoke) => invoke });
  await s.settle();
  const find = s.page.element.querySelector<HTMLInputElement>('[data-ui2-control="memory-find"]')!;
  const calls = s.calls.length;
  find.value = "rust";
  find.dispatchEvent(new s.dom.window.Event("input", { bubbles: true }));
  s.page.destroy();
  await s.settle();
  assert.equal(s.calls.length, calls, "no search after destroy");
  s.i18n.setLocale("id");
  assert.equal(s.page.element.childElementCount, 0);
});

test("Memory speaks Indonesian and the shell mounts it at /memory", async () => {
  const r = rig({ locale: "id" });
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Yang dipelajari Mind Place dari chatmu/);
  assert.match(r.rows()[1]!.textContent ?? "", /Sudah diganti/);
  r.rows()[0]!.click();
  await r.settle();
  const text = r.visibleText();
  assert.match(text, /Keyakinan tinggi/);
  assert.match(text, /Chat di baliknya.*1 obrolan/s);
  assert.match(text, /Juga dikenal sebagai: Rust host/);
  assert.match(text, /Keluar · Mendukung/);
  assert.match(text, /Tidak ada bukti yang dicatat untuk tautan ini\./);
  r.page.destroy();

  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  dom.window.location.hash = "#ui2=" + encodeURIComponent("/memory");
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const seen: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    seen.push(command);
    return { topics: [], topics_truncated: false, items: [], total: 0, truncated: false, store_empty: true } as T;
  };
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock: () => {}, i18n, pages: createUi2Pages({ invoke }) });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(doc.body.textContent ?? "", /No memories yet/);
  assert.deepEqual(seen, ["list_curated_memories"]);
  shell.destroy();
});

test("malformed node detail fails honestly in Memory detail and skips non-scalar attrs", async () => {
  const malformed = rig({ nodeDetail: { key: KEY_A, title: "Partial only" } });
  await malformed.settle();
  malformed.rows()[0]!.click();
  await malformed.settle();
  assert.match(malformed.page.element.textContent ?? "", /Could not load this view/);
  malformed.page.destroy();

  const withBadAttrs = rig({
    nodeDetail: {
      ...detailOf(KEY_A)!,
      attrs: { language: "Rust", nested: { bad: true }, tags: ["x"] },
    },
  });
  await withBadAttrs.settle();
  withBadAttrs.rows()[0]!.click();
  await withBadAttrs.settle();
  const text = withBadAttrs.visibleText();
  assert.match(text, /Language.*Rust/s);
  assert.doesNotMatch(text, /\[object Object\]/);
  assert.doesNotMatch(text, /Nested|Tags/);
  withBadAttrs.page.destroy();
});
