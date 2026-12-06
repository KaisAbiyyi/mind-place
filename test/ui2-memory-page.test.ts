import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { createMemoryPage, type MemoryPageDetail } from "../src/ui2/memory/page.js";
import { fenceUi2EpochInvoke, mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";

const SRC = (n: number) => `src:v1:${n.toString(16).padStart(64, "0")}`;
const ARCHIVE_ID = `archive:v1:${"d".repeat(64)}`;
const CLAIM_A = "claim:host-rust";
const CLAIM_B = "claim:eeg-order";
const CLAIM_C = "claim:hidden-related";

function claim(id: string, statement: string, over: Record<string, unknown> = {}) {
  return {
    id, statement, asserted_by: "model", epistemic_origin: "summarized", scope_id: null,
    revision: 2, status: "active", recorded_at_ms: Date.UTC(2026, 10, 9, 10), evidence: [{ source_ref: SRC(1), evidence_kind: "support" }],
    ...over,
  };
}

function ranked(id: string, statement: string, disposition = "current_candidate", over: Record<string, unknown> = {}) {
  return { claim: claim(id, statement, over), score: 10, disposition, related_claim_ids: [] };
}

const LIST = [
  ranked(CLAIM_A, "Keep the capture host in Rust for memory safety."),
  ranked(CLAIM_B, "Clean EEG data: bad channels, filter, re-reference, then ICA.", "contested"),
];

function detailOf(id: string) {
  if (id === CLAIM_A) {
    return {
      ranked: LIST[0],
      history: [
        { revision: 1, recorded_at_ms: Date.UTC(2026, 9, 1, 10), event_type: "created", status: "uncertain", reason: null, superseded_by: null, evidence: [{ source_ref: SRC(1), evidence_kind: "support" }] },
        { revision: 2, recorded_at_ms: Date.UTC(2026, 10, 9, 10), event_type: "transition", status: "active", reason: "Confirmed in a later chat", superseded_by: null, evidence: [] },
      ],
      relations: [
        { other_claim_id: CLAIM_B, direction: "outgoing", relation: "supports", source_ref: SRC(2), reason: "r", recorded_at_ms: 1, resolved_at_ms: null },
        { other_claim_id: CLAIM_C, direction: "incoming", relation: "contradicts", source_ref: SRC(3), reason: "r", recorded_at_ms: 1, resolved_at_ms: null },
      ],
    };
  }
  if (id === CLAIM_B) return { ranked: LIST[1], history: [], relations: [] };
  if (id === CLAIM_C) return { ranked: ranked(CLAIM_C, "Go would be simpler to build.", "superseded"), history: [], relations: [] };
  return null;
}

const CHATS = [
  { id: ARCHIVE_ID, provider: "chatgpt", title: "Capture host: Rust or Go?", captured_at: "2026-11-09T10:00:00Z", message_count: 12, evidence_kind: "support" },
];

interface RigOptions {
  list?: unknown;
  failList?: boolean;
  chats?: unknown;
  gone?: boolean;
  withHooks?: boolean;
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
      case "list_memory_inspection": {
        if (options.failList) throw new Error("MP_X");
        const q = String(args.query ?? "").toLowerCase();
        const list = (options.list ?? LIST) as typeof LIST;
        return (Array.isArray(list) ? list.filter((r) => r.claim.statement.toLowerCase().includes(q)) : list) as T;
      }
      case "get_memory_inspection":
        if (options.gone) return null as T;
        return detailOf(String(args.claimId)) as T;
      case "resolve_memory_evidence_chats":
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
  /** Text a person sees by default: collapsed disclosures and Technical details are excluded. */
  const visibleText = () => {
    const clone = page.element.cloneNode(true) as HTMLElement;
    clone.querySelectorAll("details:not([open]) > :not(summary), [data-ui2-technical-details]").forEach((n) => n.remove());
    return clone.textContent ?? "";
  };
  return { dom, doc, page, calls, i18n, settle, rows, button, visibleText, details, navigated };
}

const RAW_ID = /src:v1:|archive:v1:|claim:|[0-9a-f]{32,}|summarized|current_candidate|contested/;

test("lists visible memories in plain words, with a tag only when a memory is not current, and no identifiers", async () => {
  const r = rig();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /What Mind Place has learned from your chats, in plain words/);
  assert.equal(r.rows().length, 2);
  assert.match(r.rows()[0]!.textContent ?? "", /Keep the capture host in Rust.*Updated /s);
  assert.equal(r.rows()[0]!.querySelector(".ui2-tag"), null, "a current memory carries no tag");
  assert.match(r.rows()[1]!.querySelector(".ui2-tag")!.textContent ?? "", /Needs review/);
  assert.match(r.page.element.textContent ?? "", /2 memories/);
  assert.doesNotMatch(r.doc.body.innerHTML, RAW_ID);
  assert.deepEqual(r.calls[0], { command: "list_memory_inspection", args: { query: "" } });
  r.page.destroy();
});

test("Find narrows the list through the backend, and says so plainly when nothing matches", async () => {
  const r = rig();
  await r.settle();
  const input = r.page.element.querySelector<HTMLInputElement>('[data-ui2-control="memory-find"]')!;
  assert.equal(input.maxLength, 128);
  input.value = "eeg";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.deepEqual(r.calls.at(-1), { command: "list_memory_inspection", args: { query: "eeg" } });
  assert.equal(r.rows().length, 1);
  input.value = "nothing like this";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /No memories match/);
  r.page.destroy();
});

test("empty and failed lists are honest; the empty state offers the Archive only when the shell can navigate", async () => {
  const empty = rig({ list: [] });
  await empty.settle();
  assert.match(empty.page.element.textContent ?? "", /No memories yet/);
  empty.button("Go to Archive")!.click();
  assert.deepEqual(empty.navigated, ["/archive"]);
  empty.page.destroy();

  const noHooks = rig({ list: [], withHooks: false });
  await noHooks.settle();
  assert.equal(noHooks.button("Go to Archive"), undefined);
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

test("a memory opens in full: chats behind it, related memories, who wrote it, and no identifier in the default view", async () => {
  const r = rig();
  await r.settle();
  r.rows()[0]!.click();
  await r.settle();
  const detail = r.page.element.querySelector<HTMLElement>(".ui2-mem-detail")!;
  assert.ok(detail);
  const title = detail.querySelector<HTMLElement>('[data-ui2-control="memory-title"]')!;
  assert.equal(title.textContent, "Keep the capture host in Rust for memory safety.");
  assert.equal(r.doc.activeElement, title, "focus moves to the memory");
  const text = r.visibleText();
  assert.match(text, /Current/);
  assert.match(text, /Based on your saved chats/);
  // Chats behind this (G2).
  assert.deepEqual(r.calls.find((c) => c.command === "resolve_memory_evidence_chats")!.args, { claimId: CLAIM_A });
  const chats = detail.querySelector<HTMLElement>('[data-ui2-evidence="chats"]')!;
  assert.match(chats.textContent ?? "", /Chats behind this.*1 chat.*Capture host: Rust or Go\?.*ChatGPT · saved .*12 messages/s);
  // Related: B is on the list; C is fetched once.
  const related = detail.querySelector<HTMLElement>('[data-ui2-section="related"]')!;
  assert.match(related.textContent ?? "", /Clean EEG data.*Supports/s);
  assert.match(related.textContent ?? "", /Go would be simpler to build\..*Disputed by/s);
  assert.equal(r.calls.filter((c) => c.command === "get_memory_inspection" && c.args.claimId === CLAIM_C).length, 1);
  assert.equal(r.calls.filter((c) => c.command === "get_memory_inspection" && c.args.claimId === CLAIM_B).length, 0, "known statements need no call");
  assert.match(text, /Written by.*Summarised by AI from the chats above/s);
  assert.equal(r.button("Suggest a correction (coming later)")!.disabled, true);
  // History is collapsed, IDs live only in Technical details.
  const advanced = detail.querySelector<HTMLDetailsElement>('[data-ui2-control="memory-advanced"]')!;
  assert.equal(advanced.open, false);
  const tech = detail.querySelector<HTMLDetailsElement>("[data-ui2-technical-details]")!;
  assert.equal(tech.open, false);
  assert.match(tech.textContent ?? "", /claim:host-rust/);
  assert.doesNotMatch(text, RAW_ID);
  assert.doesNotMatch(r.doc.body.innerHTML.replace(tech.outerHTML, ""), RAW_ID);
  // Breadcrumb hook (when the shell offers it) gets the statement.
  assert.equal(r.details.at(-1)?.title, "Keep the capture host in Rust for memory safety.");
  r.page.destroy();
});

test("history and as-of state sit inside the collapsed Advanced section", async () => {
  const r = rig();
  await r.settle();
  r.rows()[0]!.click();
  await r.settle();
  const advanced = () => r.page.element.querySelector<HTMLDetailsElement>('[data-ui2-control="memory-advanced"]')!;
  assert.match(advanced().textContent ?? "", /History.*Marked current.*Remembered as uncertain/s, "newest first");
  assert.match(advanced().textContent ?? "", /Choose a point in the history/);
  const oldest = advanced().querySelector<HTMLButtonElement>('[data-ui2-revision="1"]')!;
  oldest.click();
  await r.settle();
  assert.equal(advanced().open, true);
  const asOf = r.page.element.querySelector<HTMLElement>('[data-ui2-control="memory-as-of"]')!;
  assert.match(asOf.textContent ?? "", /As of .*At that point this memory was uncertain\./s);
  assert.match(asOf.textContent ?? "", /not the words as they were then/);
  assert.equal(advanced().querySelector('[data-ui2-revision="1"]')!.getAttribute("aria-pressed"), "true");
  advanced().querySelector<HTMLButtonElement>('[data-ui2-revision="2"]')!.click();
  await r.settle();
  assert.match(r.page.element.querySelector('[data-ui2-control="memory-as-of"]')!.textContent ?? "", /Reason given: Confirmed in a later chat/);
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
  [...related.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.includes("Clean EEG data"))!.click();
  await r.settle();
  assert.equal(r.page.element.querySelector('[data-ui2-control="memory-title"]')!.textContent, "Clean EEG data: bad channels, filter, re-reference, then ICA.");
  assert.match(r.visibleText(), /Needs review.*Something in your chats disagrees/s);
  r.button("Back to Memory")!.click();
  await r.settle();
  assert.equal(r.page.element.querySelector(".ui2-mem-detail"), null);
  assert.equal(r.rows().length, 2);
  assert.equal(r.doc.activeElement, r.rows()[1], "focus returns to the memory that was open");
  assert.equal(r.details.at(-1), null, "the breadcrumb detail is cleared");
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
      command === "get_memory_inspection" ? detailOf(CLAIM_B) as T : invoke<T>(command, args),
  });
  await mismatch.settle();
  mismatch.rows()[0]!.click();
  await mismatch.settle();
  const shown = mismatch.page.element.querySelector<HTMLElement>(".ui2-mem-detail")!;
  assert.match(shown.textContent ?? "", /Could not load this view/);
  assert.doesNotMatch(shown.textContent ?? "", /Clean EEG data: bad channels/, "another memory is never shown in its place");
  mismatch.page.destroy();
});

test("every call goes through the injected, epoch-fenced invoke; a lock stops later calls", async () => {
  let current = true;
  const r = rig({ invokeWrap: (invoke) => fenceUi2EpochInvoke(invoke, () => current) });
  await r.settle();
  assert.equal(r.rows().length, 2);
  current = false; // the owner locks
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
      if (command === "get_memory_inspection") await gate;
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
  // A pending debounced search never fires after destroy.
  const s = rig({ invokeWrap: (invoke) => invoke });
  await s.settle();
  const find = s.page.element.querySelector<HTMLInputElement>('[data-ui2-control="memory-find"]')!;
  const calls = s.calls.length;
  find.value = "rust";
  find.dispatchEvent(new s.dom.window.Event("input", { bubbles: true }));
  s.page.destroy();
  await s.settle();
  assert.equal(s.calls.length, calls, "no search after destroy");
  assert.equal(s.i18n.getLocale(), "en");
  s.i18n.setLocale("id"); // no listener left to repaint a destroyed page
  assert.equal(s.page.element.childElementCount, 0);
});

test("Memory speaks Indonesian and the shell mounts it at /memory", async () => {
  const r = rig({ locale: "id" });
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Yang dipelajari Mind Place dari chatmu/);
  assert.match(r.rows()[1]!.textContent ?? "", /Perlu ditinjau/);
  r.rows()[0]!.click();
  await r.settle();
  const text = r.visibleText();
  assert.match(text, /Chat di baliknya.*1 obrolan/s);
  assert.match(text, /Ditulis oleh/);
  assert.match(text, /Lanjutan/);
  r.page.destroy();

  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  dom.window.location.hash = "#ui2=" + encodeURIComponent("/memory");
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const seen: string[] = [];
  const invoke: Invoke = async <T>(command: string) => { seen.push(command); return [] as T; };
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock: () => {}, i18n, pages: createUi2Pages({ invoke }) });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(doc.body.textContent ?? "", /No memories yet/);
  assert.deepEqual(seen, ["list_memory_inspection"]);
  shell.destroy();
});
