import assert from "node:assert/strict";
import test from "node:test";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createConstellationPage } from "../src/ui2/constellation/page.js";
import { layoutNodes, MAP_HEIGHT, MAP_WIDTH } from "../src/ui2/constellation/layout.js";
import { asGraph, type ConstellationGraph, type NodeDetail, type StagedReview, type StagedSummary } from "../src/ui2/constellation/types.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";

const SRC = `src:v1:${"a".repeat(64)}`;
const HASH = `b3:${"c".repeat(64)}`;

function graphFixture(overrides: Partial<ConstellationGraph> = {}): ConstellationGraph {
  return {
    topics: [
      { slug: "sibambo", name: "Sibambo", is_project: true, node_count: 2 },
      { slug: "garden", name: "Home Garden", is_project: false, node_count: 1 },
    ],
    topics_truncated: false,
    nodes: [
      { key: "sibambo/decision/rust-port", topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision", title: "Port to Rust", summary: "Chosen over patching.", status: "active", degree: 2 },
      { key: "sibambo/decision/patch-ruby", topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision", title: "Patch the Ruby plugin", summary: "Earlier plan.", status: "superseded", degree: 1 },
      { key: "garden/fact/tomatoes", topic_slug: "garden", topic_name: "Home Garden", kind: "fact", title: "Tomatoes need sun", summary: "Six hours a day.", status: "active", degree: 0 },
    ],
    edges: [{ from_key: "sibambo/decision/rust-port", rel: "supersedes", to_key: "sibambo/decision/patch-ruby" }],
    truncated: false,
    store_empty: false,
    ...overrides,
  };
}

function detailFixture(key: string): NodeDetail {
  if (key === "sibambo/decision/patch-ruby") {
    return {
      key, topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision", title: "Patch the Ruby plugin", summary: "Earlier plan.", body: null,
      aliases: [], status: "superseded", asserted_by: "model",
      supersedes: null, superseded_by: { key: "sibambo/decision/rust-port", title: "Port to Rust", status: "active" },
      relations: [], relations_truncated: false,
      revisions: [{ rev: 1, op: "upsert", summary: "Earlier plan.", recorded_at_ms: 1_700_000_000_000, asserted_by: "model", is_current: true }],
      evidence: { source_count: 1, passage_count: 1, quotes: [] }, updated_at_ms: 1_700_000_000_000, current_rev: 1, model_id: "claude-haiku-5.5",
    };
  }
    return {
      key, topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision", title: "Port to Rust", summary: "Chosen over patching.", body: "Longer explanation.",
      attrs: { runtime_target: "Windows x64", verified: true },
      aliases: ["rust rewrite"], status: "active", confidence: 0.9, asserted_by: "model",
      supersedes: { key: "sibambo/decision/patch-ruby", title: "Patch the Ruby plugin", status: "superseded" }, superseded_by: null,
      relations: [
        {
          rel: "about",
          outgoing: true,
          other: { key: "garden/fact/tomatoes", title: "Tomatoes need sun", status: "active" },
          evidence: { source_count: 1, passage_count: 1, quotes: ["tomatoes came up during the Rust port chat"] },
        },
        {
          rel: "supports",
          outgoing: false,
          other: { key: "sibambo/decision/patch-ruby", title: "Patch the Ruby plugin", status: "superseded" },
          evidence: { source_count: 0, passage_count: 0, quotes: [] },
        },
      ],
      relations_truncated: false,
      revisions: [
        { rev: 2, op: "patch", summary: "Chosen over patching.", recorded_at_ms: 1_700_100_000_000, asserted_by: "model", is_current: true },
        { rev: 1, op: "upsert", summary: "Draft.", recorded_at_ms: 1_700_000_000_000, asserted_by: "model", is_current: false },
      ],
      evidence: { source_count: 2, passage_count: 3, quotes: ["we should port it"] }, updated_at_ms: 1_700_100_000_000, current_rev: 2, model_id: "claude-haiku-5.5",
    };
}

const STAGED: StagedSummary[] = [
  { generation_id: "gen:one", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1_700_200_000_000, item_count: 6 },
];

function reviewFixture(overrides: Partial<StagedReview> = {}): StagedReview {
  return {
    generation_id: "gen:one", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1_700_200_000_000,
    total: 6,
    counts: { new: 3, changed: 1, replaced: 0, removed: 1, linked: 1, unlinked: 0 },
    conflict_count: 0, exception_total: 2, withheld: 0,
    exceptions: [
      { item_ref: "shard-00:4", change: "removed", kind: null, title: "Old fact", summary: null, rel: null, other_title: null, evidence_count: 1, confidence: 0.9, reasons: ["risky"] },
      { item_ref: "shard-00:5", change: "new", kind: "fact", title: "Shaky guess", summary: "Maybe.", rel: null, other_title: null, evidence_count: 2, confidence: 0.2, reasons: ["low_confidence"] },
    ],
    exceptions_truncated: false,
    sample: [
      { item_ref: "shard-00:1", change: "new", kind: "concept", title: "Bill of materials", summary: "BOM.", rel: null, other_title: null, evidence_count: 1, confidence: 0.9, reasons: [] },
      { item_ref: "shard-00:3", change: "linked", kind: null, title: "Port to Rust", summary: null, rel: "about", other_title: "Bill of materials", evidence_count: 1, confidence: 0.8, reasons: [] },
    ],
    can_publish: true,
    is_package: false,
    ...overrides,
  };
}

interface RigOptions {
  graph?: unknown | ((args: Record<string, unknown>) => unknown | Promise<unknown>);
  staged?: StagedSummary[] | "fail";
  review?: StagedReview | ((args: Record<string, unknown>) => unknown | Promise<unknown>);
  packageChats?: unknown | ((args: Record<string, unknown>) => unknown | Promise<unknown>);
  removeMember?: (args: Record<string, unknown>) => unknown | Promise<unknown>;
  failNode?: boolean;
  goneNode?: boolean;
  nodeDetail?: unknown;
  decision?: "ok" | "fail" | "slug_conflict";
  locale?: "en" | "id";
  /** MP-UI2-05: answer for resolve_curated_node_chats (an Error is thrown). */
  nodeChats?: unknown;
}

function rig(options: RigOptions = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const invoke: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "read_constellation": {
        const source = options.graph === undefined ? graphFixture() : options.graph;
        const value = typeof source === "function" ? await (source as (a: Record<string, unknown>) => unknown)(args) : source;
        if (value instanceof Error) throw value;
        return value as T;
      }
      case "read_constellation_node":
        if (options.failNode) throw new Error("MP_X");
        if (options.goneNode) return null as T;
        if (options.nodeDetail !== undefined) return options.nodeDetail as T;
        return detailFixture(String(args.key)) as T;
      case "list_staged_generations":
        if (options.staged === "fail") throw new Error("MP_X");
        return (options.staged ?? []) as T;
      case "review_staged_generation":
        return (typeof options.review === "function" ? await options.review(args) : (options.review ?? reviewFixture())) as T;
      case "resolve_staged_package_chats": {
        const chats = typeof options.packageChats === "function"
          ? await (options.packageChats as (a: Record<string, unknown>) => unknown)(args)
          : options.packageChats;
        if (chats instanceof Error) throw chats;
        return (chats ?? []) as T;
      }
      case "remove_package_member":
        if (options.removeMember) return (await options.removeMember(args)) as T;
        return { withheld_ops: 0 } as T;
      case "publish_staged_generation":
        if (options.decision === "slug_conflict") throw new Error("MP_TOPIC_SLUG_CONFLICT:a topic with this name already exists");
        if (options.decision === "fail") throw new Error("MP_X");
        return { items_applied: 6 } as T;
      case "reject_staged_generation":
        if (options.decision === "fail") throw new Error("MP_X");
        return undefined as T;
      case "resolve_curated_node_chats":
        if (options.nodeChats === undefined || options.nodeChats instanceof Error) throw options.nodeChats ?? new Error("MP_PRIVACY_REQUIRES_VAULT");
        return options.nodeChats as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const page = createConstellationPage({
    doc,
    i18n,
    invoke,
    findDelayMs: 0,
  });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => {
    for (let i = 0; i < 10; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const button = (label: string) =>
    [...page.element.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
  const nodeButton = (title: string) =>
    [...page.element.querySelectorAll<SVGGElement>(".ui2-constellation-node")].find((n) => n.textContent?.startsWith(title));
  return { dom, doc, page, calls, i18n, settle, button, nodeButton };
}

test("map shows curated items, links and replaced items without any technical identifiers", async () => {
  const r = rig();
  await r.settle();
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-node").length, 3);
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-edge").length, 1);
  assert.equal(r.page.element.querySelector(".ui2-constellation-edge-group title")?.textContent, "Port to Rust · Replaces · Patch the Ruby plugin");
  assert.equal(r.page.element.querySelector(".ui2-constellation-edge-label")?.textContent, "Replaces");
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-node-replaced").length, 1);
  const names = [...r.page.element.querySelectorAll(".ui2-constellation-node")].map((n) => n.getAttribute("aria-label"));
  assert.ok(names.includes("Port to Rust. Decision"));
  assert.ok(names.includes("Patch the Ruby plugin. Decision. Replaced"));
  const html = r.doc.body.innerHTML;
  assert.doesNotMatch(html, /sibambo\/decision|src:v1:|b3:|sha256|gen:one|rust-port/);
  assert.match(r.page.element.textContent ?? "", /Larger circles have more links/);
  assert.deepEqual(r.calls[0], { command: "read_constellation", args: { topic: null, find: null } });
});

test("list view shows the same items as the accessible alternative", async () => {
  const r = rig();
  await r.settle();
  r.page.element.querySelector<HTMLButtonElement>('[data-ui2-seg-value="list"]')!.click();
  const rows = [...r.page.element.querySelectorAll(".ui2-list-row")];
  assert.equal(rows.length, 3);
  assert.match(rows[0]!.textContent ?? "", /Port to Rust/);
  assert.match(rows[0]!.textContent ?? "", /Decision · Sibambo/);
  assert.match(rows[1]!.textContent ?? "", /Replaced/);
  assert.equal(r.page.element.querySelector("svg.ui2-constellation-svg"), null);
});

test("empty store, no match, failed and malformed answers all have honest states", async () => {
  const empty = rig({ graph: graphFixture({ store_empty: true, nodes: [], edges: [], topics: [] }) });
  await empty.settle();
  assert.match(empty.page.element.textContent ?? "", /Your map is empty/);
  assert.match(empty.page.element.textContent ?? "", /Items appear here after an AI app writes notes/);
  empty.button("Go to Connections")!.click();
  assert.equal(empty.dom.window.location.hash, "#ui2=%2Fconnections");

  const failing = rig({ graph: new Error("MP_X") });
  await failing.settle();
  assert.match(failing.page.element.textContent ?? "", /Could not load this view/);
  assert.equal(failing.page.element.querySelector(".ui2-constellation-svg"), null, "never an empty map for an error");
  assert.ok(failing.button("Retry"));

  const malformed = rig({ graph: { nodes: "nope" } });
  await malformed.settle();
  assert.match(malformed.page.element.textContent ?? "", /Could not load this view/);
});

test("asGraph drops malformed rows and edges that point nowhere", () => {
  const graph = asGraph({
    ...graphFixture(),
    nodes: [...graphFixture().nodes, { key: 5 }, { key: "x", title: "Bad kind", kind: "weird", status: "active" }],
    edges: [...graphFixture().edges, { from_key: "ghost", rel: "about", to_key: "garden/fact/tomatoes" }, { from_key: "a", rel: "owns", to_key: "b" }],
  });
  assert.equal(graph?.nodes.length, 3);
  assert.equal(graph?.edges.length, 1);
  assert.equal(asGraph(null), null);
});

test("opening an item shows where it came from, what replaced it and related items; technical details stay collapsed", async () => {
  const r = rig();
  await r.settle();
  r.nodeButton("Port to Rust")!.dispatchEvent(new r.dom.window.MouseEvent("click", { bubbles: true }));
  await r.settle();
  const aside = r.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  assert.equal(aside.hidden, false);
  const text = aside.textContent ?? "";
  assert.match(text, /Port to Rust/);
  assert.match(text, /Chosen over patching\./);
  assert.match(text, /High confidence/);
  assert.match(text, /In Sibambo/);
  assert.match(text, /Based on 2 chats/);
  assert.match(text, /Written by an AI app/);
  assert.match(text, /Also known as: rust rewrite/);
  assert.match(text, /Details/);
  assert.match(text, /Runtime target.*Windows x64/s);
  assert.match(text, /Verified.*Yes/s);
  assert.match(text, /Replaces/);
  assert.match(text, /Patch the Ruby plugin/);
  assert.match(text, /Outgoing · About/);
  assert.match(text, /Tomatoes need sun/);
  assert.match(text, /Supported by 1 chat/);
  assert.match(text, /tomatoes came up during the Rust port chat/);
  assert.match(text, /Incoming · Supported by/);
  assert.match(text, /No supporting evidence was recorded for this link\./);
  assert.match(text, /we should port it/);
  assert.match(text, /Earlier versions/);
  const tech = aside.querySelector<HTMLDetailsElement>("[data-ui2-technical-details]")!;
  assert.equal(tech.open, false);
  assert.match(tech.textContent ?? "", /sibambo\/decision\/rust-port/);
  assert.match(tech.textContent ?? "", /claude-haiku-5\.5/);
  assert.match(tech.textContent ?? "", /90%/);
  // The default (visible) text never shows the reference, the model, a revision number or raw confidence decimal.
  const visible = aside.cloneNode(true) as HTMLElement;
  visible.querySelectorAll("details").forEach((d) => d.remove());
  assert.doesNotMatch(visible.textContent ?? "", /rust-port|claude-haiku|Version number|0\.9/);
  assert.equal(r.nodeButton("Port to Rust")!.getAttribute("aria-pressed"), "true");
  assert.deepEqual(r.calls.at(-1), { command: "read_constellation_node", args: { key: "sibambo/decision/rust-port" } });
});

test("a related or replaced item opens in the same aside, and closing returns focus to the map", async () => {
  const r = rig();
  await r.settle();
  const opener = r.nodeButton("Port to Rust")!;
  opener.dispatchEvent(new r.dom.window.MouseEvent("click", { bubbles: true }));
  await r.settle();
  const aside = r.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  const replaced = [...aside.querySelectorAll<HTMLButtonElement>("button.ui2-list-row")].find((b) => b.textContent?.includes("Patch the Ruby plugin"))!;
  replaced.click();
  await r.settle();
  assert.match(aside.textContent ?? "", /Replaced by/);
  assert.match(aside.textContent ?? "", /Port to Rust/);
  assert.equal(r.nodeButton("Patch the Ruby plugin")!.getAttribute("aria-pressed"), "true");
  assert.equal(r.nodeButton("Port to Rust")!.getAttribute("aria-pressed"), "false");
  aside.querySelector<HTMLButtonElement>('button[aria-label="Close"]')!.click();
  assert.equal(aside.hidden, true);
  assert.equal(r.nodeButton("Patch the Ruby plugin")!.getAttribute("aria-pressed"), "false");
});

test("Enter on a focused map item opens it; a missing or failing item says so and can retry", async () => {
  const r = rig();
  await r.settle();
  r.nodeButton("Tomatoes need sun")!.dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  await r.settle();
  assert.match(r.page.element.querySelector(".ui2-constellation-aside")!.textContent ?? "", /Port to Rust|Tomatoes/);

  const gone = rig({ goneNode: true });
  await gone.settle();
  gone.nodeButton("Port to Rust")!.dispatchEvent(new gone.dom.window.MouseEvent("click", { bubbles: true }));
  await gone.settle();
  assert.match(gone.page.element.textContent ?? "", /This item is no longer available\./);

  const failing = rig({ failNode: true });
  await failing.settle();
  failing.nodeButton("Port to Rust")!.dispatchEvent(new failing.dom.window.MouseEvent("click", { bubbles: true }));
  await failing.settle();
  assert.match(failing.page.element.querySelector(".ui2-constellation-aside")!.textContent ?? "", /Could not load this view/);
});

test("the item aside offers no refresh action until the curation flow exists", async () => {
  const r = rig();
  await r.settle();
  r.nodeButton("Port to Rust")!.dispatchEvent(new r.dom.window.MouseEvent("click", { bubbles: true }));
  await r.settle();
  const aside = r.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  assert.doesNotMatch(aside.textContent ?? "", /refresh|segarkan/i);
  assert.ok(![...aside.querySelectorAll("button")].some((b) => /refresh/i.test(b.textContent ?? "")));
  assert.ok(r.calls.every((c) => !/publish|reject/.test(c.command)), "opening an item changes nothing");
  r.i18n.setLocale("id");
  await r.settle();
  assert.doesNotMatch(r.page.element.textContent ?? "", /segarkan/i);
});

test("find a topic and topic chips ask the backend and keep focus in the box", async () => {
  const r = rig({
    graph: (args: Record<string, unknown>) => {
      if (args.find === "garden") {
        return graphFixture({ nodes: graphFixture().nodes.slice(2), edges: [] });
      }
      if (args.find === "zzz") return graphFixture({ nodes: [], edges: [] });
      if (args.topic === "sibambo") return graphFixture({ nodes: graphFixture().nodes.slice(0, 2) });
      return graphFixture();
    },
  });
  await r.settle();
  const input = r.page.element.querySelector<HTMLInputElement>("input.ui2-input")!;
  assert.equal(input.placeholder, "Type a topic name");
  input.value = "garden";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.deepEqual(r.calls.at(-1), { command: "read_constellation", args: { topic: null, find: "garden" } });
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-node").length, 1);
  assert.equal(r.doc.activeElement, r.page.element.querySelector("input.ui2-input"), "typing is not interrupted");

  const again = r.page.element.querySelector<HTMLInputElement>("input.ui2-input")!;
  again.value = "zzz";
  again.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /No topic matches “zzz”/);

  r.page.element.querySelector<HTMLButtonElement>('[data-ui2-chip="sibambo"]')!.click();
  await r.settle();
  assert.deepEqual(r.calls.at(-1), { command: "read_constellation", args: { topic: "sibambo", find: null } });
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-node").length, 2);
  assert.equal(r.page.element.querySelector<HTMLInputElement>("input.ui2-input")!.value, "");
});

test("a slow older answer never replaces a newer one", async () => {
  let release!: () => void;
  const slow = new Promise<void>((resolve) => { release = resolve; });
  const r = rig({
    graph: async (args: Record<string, unknown>) => {
      if (args.find === "old") {
        await slow;
        return graphFixture({ nodes: graphFixture().nodes.slice(0, 1), edges: [] });
      }
      return graphFixture();
    },
  });
  await r.settle();
  const input = r.page.element.querySelector<HTMLInputElement>("input.ui2-input")!;
  input.value = "old";
  input.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await r.settle();
  const second = r.page.element.querySelector<HTMLInputElement>("input.ui2-input");
  if (second) {
    second.value = "";
    second.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  }
  await r.settle();
  release();
  await r.settle();
  assert.equal(r.page.element.querySelectorAll(".ui2-constellation-node").length, 3);
});

test("language switch repaints in place and keeps the open item", async () => {
  const r = rig();
  await r.settle();
  r.nodeButton("Port to Rust")!.dispatchEvent(new r.dom.window.MouseEvent("click", { bubbles: true }));
  await r.settle();
  r.i18n.setLocale("id");
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Cari topik/);
  assert.match(text, /Tentang item ini/);
  assert.match(text, /Berdasarkan 2 obrolan/);
  assert.match(text, /Detail teknis/);
  assert.match(text, /Port to Rust/, "AI-written item text is shown as written");
  assert.equal(r.nodeButton("Port to Rust")!.getAttribute("aria-pressed"), "true");
  r.i18n.setLocale("en");
  assert.match(r.page.element.textContent ?? "", /Find a topic/);
});

test("review banner appears only when something is staged and the map still works without the list", async () => {
  const none = rig();
  await none.settle();
  assert.doesNotMatch(none.page.element.textContent ?? "", /suggested changes/);

  const failing = rig({ staged: "fail" });
  await failing.settle();
  assert.doesNotMatch(failing.page.element.textContent ?? "", /suggested changes/);
  assert.equal(failing.page.element.querySelectorAll(".ui2-constellation-node").length, 3);

  const staged = rig({ staged: STAGED });
  await staged.settle();
  assert.match(staged.page.element.textContent ?? "", /An AI app suggested changes/);
  assert.match(staged.page.element.textContent ?? "", /Nothing changes until you review and accept them\./);
});

test("review by exception: counts, decisions first, a small sample, then accept", async () => {
  const r = rig({ staged: STAGED });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Review suggested changes/);
  assert.match(text, /Sibambo · suggested/);
  assert.match(text, /New items/);
  assert.match(text, /Needs your decision/);
  assert.match(text, /Old fact/);
  assert.match(text, /Replaces or removes something you already accepted/);
  assert.match(text, /The AI app was not sure about this/);
  assert.match(text, /A few picked at random/);
  assert.match(text, /Bill of materials/);
  assert.match(text, /Passages cited: 2/);
  assert.doesNotMatch(r.doc.body.innerHTML, /gen:one|shard-00|src:v1:/);
  assert.deepEqual(r.calls.find((c) => c.command === "review_staged_generation"), {
    command: "review_staged_generation",
    args: { generationId: "gen:one" },
  });
  r.button("Accept these changes")!.click();
  await r.settle();
  assert.ok(r.calls.some((c) => c.command === "publish_staged_generation" && c.args.generationId === "gen:one"));
  assert.equal(r.page.element.querySelector(".ui2-constellation-svg") !== null, true, "back on the map after accepting");
  assert.ok(r.calls.filter((c) => c.command === "read_constellation").length >= 2, "the map is read again");
});

test("conflicts block accepting; discard is an inline two-step and never touches chats", async () => {
  const r = rig({
    staged: STAGED,
    review: reviewFixture({
      can_publish: false,
      conflict_count: 1,
      exceptions: [
        { item_ref: "shard-00:2", change: "changed", kind: "fact", title: "Stale edit", summary: null, rel: null, other_title: null, evidence_count: 1, confidence: 0.9, reasons: ["conflict"] },
      ],
    }),
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  assert.equal(r.button("Accept these changes")!.disabled, true);
  assert.match(r.page.element.textContent ?? "", /Changed since the AI app read it/);
  assert.match(r.page.element.textContent ?? "", /cannot be accepted as they are/);
  assert.equal(r.calls.some((c) => c.command === "reject_staged_generation"), false);
  r.button("Discard")!.click();
  assert.match(r.page.element.textContent ?? "", /Discard these suggestions\? Your chats are not affected\./);
  assert.equal(r.calls.some((c) => c.command === "reject_staged_generation"), false, "one click does nothing");
  const confirm = [...r.page.element.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "Discard").at(-1)!;
  confirm.click();
  await r.settle();
  assert.ok(r.calls.some((c) => c.command === "reject_staged_generation" && c.args.generationId === "gen:one"));
});

test("items that cite forgotten chats are reported as hidden and block accepting", async () => {
  const r = rig({ staged: STAGED, review: reviewFixture({ withheld: 2, can_publish: false }) });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Some items are hidden/);
  assert.match(r.page.element.textContent ?? "", /chats you asked Mind Place to forget/);
  assert.equal(r.button("Accept these changes")!.disabled, true);
});

test("suggestions held back for a hidden record are reported without detail and do not block the rest", async () => {
  const r = rig({ staged: STAGED, review: reviewFixture({ withheld: 2, held_back: 2 }) });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  const text = () => r.page.element.textContent ?? "";
  assert.match(text(), /Some suggestions will be left out/);
  assert.match(text(), /The rest is not affected\. Left out: 2\./);
  assert.doesNotMatch(text(), /Some items are hidden|cannot be accepted/);
  assert.equal(r.button("Accept these changes")!.disabled, false);
  r.i18n.setLocale("id");
  assert.match(text(), /Sebagian saran tidak akan disertakan/);
});

test("a draft with only held-back suggestions says there is nothing to accept", async () => {
  const r = rig({
    staged: STAGED,
    review: reviewFixture({ total: 2, withheld: 2, held_back: 2, exceptions: [], sample: [], can_publish: false }),
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Nothing left to accept/);
  assert.equal(r.button("Accept these changes")!.disabled, true);
  assert.equal(r.button("Discard")!.disabled, false);
});

test("a package counts summaries citing forgotten chats apart from held-back ones", async () => {
  const r = rig({ staged: STAGED, review: reviewFixture({ withheld: 3, held_back: 2, is_package: true, package_members: [] }) });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /1 summary will be withheld/);
  assert.match(r.page.element.textContent ?? "", /Left out: 2\./);
  assert.equal(r.button("Publish package")!.disabled, false);
});

test("a failed decision changes nothing on screen and says so; Back leaves without deciding", async () => {
  const r = rig({ staged: STAGED, decision: "fail" });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  r.button("Accept these changes")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Nothing was changed\. Try again\./);
  assert.equal(r.page.element.querySelector(".ui2-constellation-svg"), null, "still on the review, nothing applied");
  assert.equal(r.button("Accept these changes")!.disabled, false, "the owner can try again");
  r.button("Back")!.click();
  await r.settle();
  assert.equal(r.page.element.querySelector(".ui2-constellation-svg") !== null, true);
  assert.equal(r.calls.filter((c) => c.command === "reject_staged_generation").length, 0);
});

test("with several suggestions waiting the owner picks one first", async () => {
  const two: StagedSummary[] = [
    ...STAGED,
    { generation_id: "gen:two", topic_slug: "garden", topic_name: "Home Garden", asserted_by: "model", created_at_ms: 1_700_300_000_000, item_count: 1 },
  ];
  const r = rig({ staged: two });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Suggestions waiting for you/);
  assert.match(r.page.element.textContent ?? "", /1 item/);
  assert.match(r.page.element.textContent ?? "", /6 items/);
  assert.equal(r.calls.some((c) => c.command === "review_staged_generation"), false, "nothing is read before choosing");
});

test("layout is deterministic, bounded and keeps every item inside the frame", () => {
  const nodes = Array.from({ length: 120 }, (_, i) => ({
    ...graphFixture().nodes[0]!,
    key: `t${i % 5}/fact/n${i}`,
    topic_slug: `t${i % 5}`,
    degree: i % 7,
  }));
  const a = layoutNodes(nodes);
  const b = layoutNodes(nodes);
  assert.deepEqual([...a.entries()], [...b.entries()]);
  assert.equal(a.size, 120);
  for (const place of a.values()) {
    assert.ok(place.x >= 0 && place.x <= MAP_WIDTH && place.y >= 0 && place.y <= MAP_HEIGHT);
    assert.ok(place.r >= 10 && place.r <= 22);
  }
});

test("destroying the page ignores late answers and leaves nothing behind", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const r = rig({ graph: async () => { await gate; return graphFixture(); } });
  r.page.destroy();
  release();
  await r.settle();
  assert.equal(r.doc.body.querySelector(".ui2-constellation-svg"), null);
  assert.equal(r.doc.getElementById("root")!.children.length, 0);
});

test("the shell mounts the Constellation page for its destination and nothing else", async () => {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "read_constellation") return graphFixture() as T;
    if (command === "list_staged_generations") return [] as T;
    throw new Error(`unexpected ${command}`);
  };
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock: () => {}, i18n, pages: createUi2Pages({ invoke }) });
  shell.navigate("/constellation");
  for (let i = 0; i < 10; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(doc.querySelectorAll(".ui2-constellation-node").length, 3);
  assert.doesNotMatch(doc.body.textContent ?? "", /This section is not ready/);
  shell.navigate("/memory");
  assert.equal(doc.querySelectorAll(".ui2-constellation-node").length, 0, "leaving destroys the page");
  shell.destroy();
});

void SRC;
void HASH;

test("MP-UI2-05: the aside lists the chats behind an item, without any identifier, and hides the section when there are none", async () => {
  const ARCHIVE_ID = `archive:v1:${"d".repeat(64)}`;
  const r = rig({
    nodeChats: [
      { id: ARCHIVE_ID, provider: "chatgpt", title: "Capture host: Rust or Go?", captured_at: "2026-11-09T10:00:00Z", message_count: 12, evidence_kind: "cited" },
      { id: "bad" }, // malformed rows are dropped, never guessed
    ],
  });
  await r.settle();
  r.nodeButton("Port to Rust")!.dispatchEvent(new r.dom.window.MouseEvent("click", { bubbles: true }));
  await r.settle();
  assert.ok(r.calls.some((c) => c.command === "resolve_curated_node_chats" && c.args.nodeKey === "sibambo/decision/rust-port"));
  const aside = r.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  const section = aside.querySelector<HTMLElement>('[data-ui2-evidence="chats"]')!;
  assert.ok(section, "the section is shown");
  assert.match(section.textContent ?? "", /Chats behind this.*1 chat/s);
  assert.match(section.textContent ?? "", /Capture host: Rust or Go\?.*ChatGPT · saved .*12 messages/s);
  assert.equal(section.querySelectorAll(".ui2-list-row").length, 1);
  assert.doesNotMatch(r.doc.body.innerHTML, /archive:v1:|src:v1:|cited/);
  r.page.destroy();

  for (const nodeChats of [[], new Error("MP_PRIVACY_REQUIRES_VAULT"), undefined, { not: "a list" }]) {
    const empty = rig({ nodeChats });
    await empty.settle();
    empty.nodeButton("Port to Rust")!.dispatchEvent(new empty.dom.window.MouseEvent("click", { bubbles: true }));
    await empty.settle();
    const emptyAside = empty.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
    assert.match(emptyAside.textContent ?? "", /Port to Rust/);
    assert.equal(emptyAside.querySelector('[data-ui2-evidence="chats"]'), null, "nothing is guessed");
    assert.doesNotMatch(emptyAside.textContent ?? "", /Chats behind this/);
    empty.page.destroy();
  }
});

test("MP-R1-WP05A Part B: new-topic draft package shows app, time, topic badge, chat titles, inline remove, withheld count and keeps Publish enabled", async () => {
  const SRC_A = `src:v1:${"1".repeat(64)}`;
  const SRC_B = `src:v1:${"2".repeat(64)}`;
  let removedB = false;
  const staged: StagedSummary[] = [
    {
      generation_id: "gen:pkg-tax",
      topic_slug: "tax-2026",
      topic_name: "Tax 2026",
      asserted_by: "model",
      created_at_ms: 1_796_200_000_000,
      item_count: 4,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
    },
  ];
  const r = rig({
    staged,
    review: () =>
      reviewFixture({
        generation_id: "gen:pkg-tax",
        topic_slug: "tax-2026",
        topic_name: "Tax 2026",
        created_at_ms: 1_796_200_000_000,
        total: 4,
        counts: { new: removedB ? 2 : 4, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
        withheld: removedB ? 2 : 0,
        exceptions: [],
        sample: [],
        can_publish: true,
        staged_by_display_name: "Claude Code",
        topic_is_new: true,
        is_package: true,
        package_members: [
          { source_id: SRC_A, removed: false },
          { source_id: SRC_B, removed: removedB },
        ],
      }),
    packageChats: [
      { source_id: SRC_A, provider: "chatgpt", title: "Annual tax deductions checklist", captured_at: "2026-12-01T10:00:00Z" },
      { source_id: SRC_B, provider: "claude", title: "Personal grocery receipts", captured_at: "2026-12-02T11:30:00Z" },
    ],
    removeMember: (args) => {
      if (args.sourceId === SRC_B) removedB = true;
      return { withheld_ops: 2 };
    },
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();

  const text = r.page.element.textContent ?? "";
  assert.match(text, /Tax 2026/);
  assert.match(text, /New topic/);
  assert.match(text, /Staged by Claude Code/);
  assert.match(text, /Chats in this package/);
  assert.match(text, /Annual tax deductions checklist/);
  assert.match(text, /Personal grocery receipts/);
  assert.ok(r.button("Publish package"));
  assert.equal(r.button("Publish package")!.disabled, false);
  assert.doesNotMatch(r.doc.body.innerHTML, /src:v1:|gen:pkg-tax|tax-2026/, "no raw identifiers in the DOM");
  assert.ok(r.calls.some((c) => c.command === "resolve_staged_package_chats" && c.args.generationId === "gen:pkg-tax"));

  // Inline two-step removal of the second chat.
  const memberRows = [...r.page.element.querySelectorAll<HTMLElement>(".ui2-review-member")];
  assert.equal(memberRows.length, 2);
  const removeTrigger = memberRows[1]!.querySelector<HTMLButtonElement>(".ui2-inline-confirm > button")!;
  removeTrigger.click();
  assert.equal(r.calls.some((c) => c.command === "remove_package_member"), false, "first click asks for confirmation");
  assert.match(memberRows[1]!.textContent ?? "", /Your saved chat is not deleted, and summaries citing it will be withheld\./);
  const confirmBtn = [...memberRows[1]!.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].at(-1)!;
  confirmBtn.click();
  await r.settle();

  assert.ok(r.calls.some((c) => c.command === "remove_package_member" && c.args.generationId === "gen:pkg-tax" && c.args.sourceId === SRC_B));
  const afterText = r.page.element.textContent ?? "";
  assert.match(afterText, /2 summaries will be withheld/);
  assert.match(afterText, /chats removed from this package or forgotten in Mind Place/);
  assert.match(afterText, /Removed/);
  assert.equal(r.button("Publish package")!.disabled, false, "Publish stays enabled for packages with withheld summaries");
  assert.notEqual(r.doc.activeElement, r.doc.body, "focus does not drop to body after removing a chat");

  // Switch to Indonesian and verify all B2 labels.
  r.i18n.setLocale("id");
  const idText = r.page.element.textContent ?? "";
  assert.match(idText, /Topik baru/);
  assert.match(idText, /Disiapkan oleh Claude Code/);
  assert.match(idText, /Obrolan dalam paket ini/);
  assert.match(idText, /2 ringkasan tidak akan diterbitkan/);
  assert.match(idText, /Dikeluarkan/);
  assert.match(idText, /Terbitkan paket/);
  assert.doesNotMatch(r.doc.body.innerHTML, /src:v1:|gen:pkg-tax|tax-2026/);
});

test("MP-R1-WP05A Part B: single unresolvable chat falls back to Untitled chat without blocking Publish or exposing source_id", async () => {
  const SRC_A = `src:v1:${"3".repeat(64)}`;
  const SRC_B = `src:v1:${"9".repeat(64)}`;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-fallback", topic_slug: "notes", topic_name: "Notes", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 1, staged_by_display_name: "Antigravity", topic_is_new: true },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-fallback",
      topic_slug: "notes",
      topic_name: "Notes",
      total: 1,
      counts: { new: 1, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Antigravity",
      topic_is_new: true,
      is_package: true,
      package_members: [
        { source_id: SRC_A, removed: false },
        { source_id: SRC_B, removed: false },
      ],
    }),
    packageChats: [
      { source_id: SRC_B, provider: "chatgpt", title: "Resolved planning chat", captured_at: "2026-12-04T09:00:00Z" },
    ],
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Untitled chat/);
  assert.match(text, /Resolved planning chat/);
  assert.equal(r.button("Publish package")!.disabled, false, "single unresolvable chat does not block Publish");
  assert.doesNotMatch(r.doc.body.innerHTML, /src:v1:/, "never leaks source_id when one chat title is missing");

  r.i18n.setLocale("id");
  assert.match(r.page.element.textContent ?? "", /Obrolan tanpa judul/);
});

test("MP-R1-WP05A Part B: zero-summary package is readable, omits empty stat grid, and can be discarded", async () => {
  const SRC_A = `src:v1:${"4".repeat(64)}`;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-zero", topic_slug: "garden-plan", topic_name: "Garden plan", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 0, staged_by_display_name: "Claude Code", topic_is_new: true },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-zero",
      topic_slug: "garden-plan",
      topic_name: "Garden plan",
      total: 0,
      counts: { new: 0, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exception_total: 0,
      withheld: 0,
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
      is_package: true,
      package_members: [{ source_id: SRC_A, removed: false }],
    }),
    packageChats: [
      { source_id: SRC_A, provider: "gemini", title: "Raised bed soil mix", captured_at: "2026-12-05T08:00:00Z" },
    ],
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /No summaries yet/);
  assert.match(text, /Raised bed soil mix/);
  assert.equal(r.page.element.querySelector(".ui2-stat-grid"), null, "no empty stat grid for zero-summary packages");
  assert.equal(r.button("Publish package")!.disabled, false);

  r.button("Discard")!.click();
  assert.match(r.page.element.textContent ?? "", /Discard this draft package\? Your saved chats are not affected\./);
  const confirm = [...r.page.element.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "Discard").at(-1)!;
  confirm.click();
  await r.settle();
  assert.ok(r.calls.some((c) => c.command === "reject_staged_generation" && c.args.generationId === "gen:pkg-zero"));
});

test("MP-R1-WP05A Part B: existing-topic package clarifies list is only chats added by this package", async () => {
  const SRC_A = `src:v1:${"5".repeat(64)}`;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-existing", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 2, staged_by_display_name: "Claude Code", topic_is_new: false },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-existing",
      topic_slug: "sibambo",
      topic_name: "Sibambo",
      total: 2,
      counts: { new: 2, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: false,
      is_package: true,
      package_members: [{ source_id: SRC_A, removed: false }],
    }),
    packageChats: [
      { source_id: SRC_A, provider: "chatgpt", title: "New roof beam options", captured_at: "2026-12-06T08:00:00Z" },
    ],
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Existing topic/);
  assert.match(text, /Chats added by this package/);
  assert.match(text, /chats already in this topic are not shown and stay unchanged/);
  assert.match(text, /New roof beam options/);

  r.i18n.setLocale("id");
  const idText = r.page.element.textContent ?? "";
  assert.match(idText, /Topik yang sudah ada/);
  assert.match(idText, /Obrolan yang ditambahkan paket ini/);
  assert.match(idText, /obrolan yang sudah ada di topik ini tidak ditampilkan/);
});

test("MP-R1-WP05A Part B: topic name clash (MP_TOPIC_SLUG_CONFLICT) shows plain EN/ID message without error codes", async () => {
  const SRC_A = `src:v1:${"6".repeat(64)}`;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-clash", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 1, staged_by_display_name: "Claude Code", topic_is_new: true },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-clash",
      topic_slug: "sibambo",
      topic_name: "Sibambo",
      total: 1,
      counts: { new: 1, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
      is_package: true,
      package_members: [{ source_id: SRC_A, removed: false }],
    }),
    packageChats: [
      { source_id: SRC_A, provider: "chatgpt", title: "Duplicate topic chat", captured_at: "2026-12-07T08:00:00Z" },
    ],
    decision: "slug_conflict",
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();
  r.button("Publish package")!.click();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /A topic with this name already exists/);
  assert.match(text, /Another topic already uses this name, so nothing was changed\./);
  assert.doesNotMatch(r.doc.body.innerHTML, /MP_TOPIC_SLUG_CONFLICT/, "no raw error code shown to user");

  r.i18n.setLocale("id");
  assert.match(r.page.element.textContent ?? "", /Topik dengan nama ini sudah ada/);
});

test("MP-R1-WP05A Part B (finding 1): existing-topic package whose chats were all forgotten stays a package review", async () => {
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-all-forgotten", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 1, staged_by_display_name: "Claude Code", topic_is_new: false },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-all-forgotten",
      topic_slug: "sibambo",
      topic_name: "Sibambo",
      total: 1,
      counts: { new: 0, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exception_total: 0,
      withheld: 1,
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: false,
      is_package: true,
      package_members: [],
    }),
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();

  const text = r.page.element.textContent ?? "";
  assert.match(text, /Existing topic/);
  assert.match(text, /Chats added by this package/);
  assert.match(text, /No chats are left in this package\./);
  assert.match(text, /1 summary will be withheld/);
  assert.doesNotMatch(text, /Some items are hidden|cannot be accepted|Accept these changes/);
  assert.ok(r.button("Publish package"));
  assert.equal(r.button("Publish package")!.disabled, false);
  assert.equal(
    r.calls.some((c) => c.command === "resolve_staged_package_chats"),
    false,
    "no title lookup when all members were forgotten",
  );

  r.i18n.setLocale("id");
  const idText = r.page.element.textContent ?? "";
  assert.match(idText, /Topik yang sudah ada/);
  assert.match(idText, /Obrolan yang ditambahkan paket ini/);
  assert.match(idText, /Tidak ada obrolan tersisa di paket ini\./);
  assert.match(idText, /1 ringkasan tidak akan diterbitkan/);
  assert.doesNotMatch(idText, /Sebagian item disembunyikan|tidak bisa diterima|Terima perubahan ini/);
  assert.ok(r.button("Terbitkan paket"));
});

test("MP-R1-WP05A Part B (finding 2): failed resolve_staged_package_chats shows error with retry and disables Publish until titles load", async () => {
  const SRC_A = `src:v1:${"7".repeat(64)}`;
  const SRC_B = `src:v1:${"8".repeat(64)}`;
  let attempt = 0;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-chat-err", topic_slug: "tax-2026", topic_name: "Tax 2026", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 2, staged_by_display_name: "Claude Code", topic_is_new: true },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-chat-err",
      topic_slug: "tax-2026",
      topic_name: "Tax 2026",
      total: 2,
      counts: { new: 2, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
      is_package: true,
      package_members: [
        { source_id: SRC_A, removed: false },
        { source_id: SRC_B, removed: false },
      ],
    }),
    packageChats: () => {
      attempt += 1;
      if (attempt === 1) throw new Error("MP_PRIVACY_REQUIRES_VAULT");
      if (attempt === 2) return { not: "an array" };
      return [
        { source_id: SRC_A, provider: "chatgpt", title: "Annual tax deductions checklist", captured_at: "2026-12-01T10:00:00Z" },
      ];
    },
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();

  const text = r.page.element.textContent ?? "";
  assert.match(text, /Could not load chat titles/);
  assert.doesNotMatch(text, /Untitled chat/, "does not silently render Untitled chat rows when title lookup fails");
  assert.doesNotMatch(r.doc.body.innerHTML, /src:v1:|MP_PRIVACY_REQUIRES_VAULT/);
  assert.equal(r.button("Publish package")!.disabled, true, "Publish is disabled while chat titles failed to load");
  assert.equal(r.button("Discard")!.disabled, false, "Discard stays available");
  assert.ok(r.button("Retry"));

  // Verify Indonesian error copy before retrying.
  r.i18n.setLocale("id");
  assert.match(r.page.element.textContent ?? "", /Judul obrolan tidak bisa dimuat/);
  assert.equal(r.button("Terbitkan paket")!.disabled, true);
  assert.ok(r.button("Coba lagi"));
  r.i18n.setLocale("en");

  // Second attempt returns malformed non-array -> stays in error state with Publish disabled.
  r.button("Retry")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Could not load chat titles/);
  assert.equal(r.button("Publish package")!.disabled, true);

  // Third attempt succeeds with one resolved chat and one genuinely missing chat -> Publish unlocks.
  r.button("Retry")!.click();
  await r.settle();
  const after = r.page.element.textContent ?? "";
  assert.doesNotMatch(after, /Could not load chat titles/);
  assert.match(after, /Annual tax deductions checklist/);
  assert.match(after, /Untitled chat/);
  assert.equal(r.button("Publish package")!.disabled, false, "Publish unlocks once titles load");
  assert.notEqual(r.doc.activeElement, r.doc.body, "focus returns to chats heading after retry");
  assert.equal(r.calls.filter((c) => c.command === "resolve_staged_package_chats").length, 3);
});

test("MP-R1-WP05A Part B (finding 3): refresh failure after member removal reports stale state, disables Publish, and reloads on Retry", async () => {
  const SRC_A = `src:v1:${"a".repeat(64)}`;
  const SRC_B = `src:v1:${"b".repeat(64)}`;
  let reviewCalls = 0;
  let removedB = false;
  const makeReview = () =>
    reviewFixture({
      generation_id: "gen:pkg-refresh-err",
      topic_slug: "tax-2026",
      topic_name: "Tax 2026",
      total: 4,
      counts: { new: removedB ? 2 : 4, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      withheld: removedB ? 2 : 0,
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
      is_package: true,
      package_members: [
        { source_id: SRC_A, removed: false },
        { source_id: SRC_B, removed: removedB },
      ],
    });
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-refresh-err", topic_slug: "tax-2026", topic_name: "Tax 2026", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 4, staged_by_display_name: "Claude Code", topic_is_new: true },
    ],
    review: () => {
      reviewCalls += 1;
      if (reviewCalls === 2) throw new Error("MP_STATE_BUSY");
      if (reviewCalls === 3) return { broken: true };
      return makeReview();
    },
    packageChats: [
      { source_id: SRC_A, provider: "chatgpt", title: "Annual tax deductions checklist", captured_at: "2026-12-01T10:00:00Z" },
      { source_id: SRC_B, provider: "claude", title: "Personal grocery receipts", captured_at: "2026-12-02T11:30:00Z" },
    ],
    removeMember: (args) => {
      if (args.sourceId === SRC_B) removedB = true;
      return { withheld_ops: 2 };
    },
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();

  // Remove second chat: removal commits, but the follow-up review_staged_generation fails.
  const memberRows = [...r.page.element.querySelectorAll<HTMLElement>(".ui2-review-member")];
  memberRows[1]!.querySelector<HTMLButtonElement>(".ui2-inline-confirm > button")!.click();
  [...memberRows[1]!.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].at(-1)!.click();
  await r.settle();

  const staleText = r.page.element.textContent ?? "";
  assert.match(staleText, /Chat removed, but the summary could not be updated/);
  assert.doesNotMatch(staleText, /Nothing was changed/, "must not claim nothing was changed when removal committed");
  assert.equal(r.button("Publish package")!.disabled, true, "Publish is disabled on stale data");
  assert.equal(r.button("Discard")!.disabled, false, "Discard stays enabled");

  const staleRows = [...r.page.element.querySelectorAll<HTMLElement>(".ui2-review-member")];
  assert.match(staleRows[1]!.textContent ?? "", /Removed/, "removed chat is shown as Removed, not included");
  assert.equal(staleRows[1]!.querySelector(".ui2-inline-confirm"), null, "removed chat no longer offers Remove");
  assert.equal(
    staleRows[0]!.querySelector<HTMLButtonElement>(".ui2-inline-confirm > button")!.disabled,
    true,
    "remaining Remove triggers are disabled while review summary is stale",
  );

  // Check Indonesian copy while stale.
  r.i18n.setLocale("id");
  const staleId = r.page.element.textContent ?? "";
  assert.match(staleId, /Obrolan dikeluarkan, tetapi ringkasan belum bisa diperbarui/);
  assert.doesNotMatch(staleId, /Tidak ada yang diubah/);
  assert.equal(r.button("Terbitkan paket")!.disabled, true);
  r.i18n.setLocale("en");

  // Retry with malformed refresh response -> stays stale and does not call remove_package_member again.
  r.button("Retry")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Chat removed, but the summary could not be updated/);
  assert.equal(r.button("Publish package")!.disabled, true);
  assert.equal(r.calls.filter((c) => c.command === "remove_package_member").length, 1);

  // Retry succeeds -> banner clears, updated withheld count renders, Publish unlocks.
  r.button("Retry")!.click();
  await r.settle();
  const freshText = r.page.element.textContent ?? "";
  assert.doesNotMatch(freshText, /Chat removed, but the summary could not be updated/);
  assert.match(freshText, /2 summaries will be withheld/);
  assert.equal(r.button("Publish package")!.disabled, false);
  assert.equal(r.calls.filter((c) => c.command === "remove_package_member").length, 1);
  assert.notEqual(r.doc.activeElement, r.doc.body);
});

test("MP-R1-WP05A Part B (finding 3): failed remove_package_member still reports Nothing was changed and keeps chat removable", async () => {
  const SRC_A = `src:v1:${"c".repeat(64)}`;
  const r = rig({
    staged: [
      { generation_id: "gen:pkg-rm-fail", topic_slug: "tax-2026", topic_name: "Tax 2026", asserted_by: "model", created_at_ms: 1_796_200_000_000, item_count: 1, staged_by_display_name: "Claude Code", topic_is_new: true },
    ],
    review: reviewFixture({
      generation_id: "gen:pkg-rm-fail",
      topic_slug: "tax-2026",
      topic_name: "Tax 2026",
      total: 1,
      counts: { new: 1, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
      exceptions: [],
      sample: [],
      can_publish: true,
      staged_by_display_name: "Claude Code",
      topic_is_new: true,
      is_package: true,
      package_members: [{ source_id: SRC_A, removed: false }],
    }),
    packageChats: [
      { source_id: SRC_A, provider: "chatgpt", title: "Annual tax deductions checklist", captured_at: "2026-12-01T10:00:00Z" },
    ],
    removeMember: () => {
      throw new Error("MP_STATE_BUSY");
    },
  });
  await r.settle();
  r.button("Review")!.click();
  await r.settle();

  const row = r.page.element.querySelector<HTMLElement>(".ui2-review-member")!;
  row.querySelector<HTMLButtonElement>(".ui2-inline-confirm > button")!.click();
  [...row.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].at(-1)!.click();
  await r.settle();

  const text = r.page.element.textContent ?? "";
  assert.match(text, /Could not remove this chat\. Nothing was changed\. Try again\./);
  assert.equal(r.button("Publish package")!.disabled, false);
  const afterRow = r.page.element.querySelector<HTMLElement>(".ui2-review-member")!;
  assert.ok(afterRow.querySelector(".ui2-inline-confirm > button"), "chat remains removable when removal itself failed");
});

test("malformed node detail shows honest error instead of throwing, and non-scalar attrs are skipped", async () => {
  const malformed = rig({ nodeDetail: { key: "sibambo/decision/rust-port", title: "Port to Rust" } });
  await malformed.settle();
  malformed.nodeButton("Port to Rust")!.dispatchEvent(new malformed.dom.window.MouseEvent("click", { bubbles: true }));
  await malformed.settle();
  const errAside = malformed.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  assert.match(errAside.textContent ?? "", /Could not load this view/);
  malformed.page.destroy();

  const withObjects = rig({
    nodeDetail: {
      ...detailFixture("sibambo/decision/rust-port"),
      attrs: { runtime_target: "Windows x64", nested: { a: 1 }, list: [1, 2], verified: true },
    },
  });
  await withObjects.settle();
  withObjects.nodeButton("Port to Rust")!.dispatchEvent(new withObjects.dom.window.MouseEvent("click", { bubbles: true }));
  await withObjects.settle();
  const okAside = withObjects.page.element.querySelector<HTMLElement>(".ui2-constellation-aside")!;
  assert.match(okAside.textContent ?? "", /Windows x64/);
  assert.doesNotMatch(okAside.textContent ?? "", /\[object Object\]/);
  assert.doesNotMatch(okAside.textContent ?? "", /Nested|List/);
  withObjects.page.destroy();
});
