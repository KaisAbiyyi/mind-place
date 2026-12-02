// MP-R1-WP07: visual evidence for the Constellation page, rendered inside the real
// UI2 shell (real tokens, primitives, shell CSS) with a mocked native layer and
// synthetic data. Output: docs/ui/evidence/mp-r1-wp07/.
// Usage: node scripts/ui2-constellation-visual.mjs [outDir]  (CHROMIUM_PATH optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp07");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Constellation preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
  <link rel="stylesheet" href="/src/ui2/constellation/constellation.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";

    const params = new URLSearchParams(window.location.search);
    document.documentElement.setAttribute("data-theme", params.get("theme") || "light");
    const empty = params.get("state") === "empty";
    const staged = params.get("state") !== "nostaged" && !empty;

    const topics = [
      { slug: "sibambo", name: "Sibambo", is_project: true },
      { slug: "garden", name: "Home Garden", is_project: false },
      { slug: "budget", name: "Household budget", is_project: false },
    ];
    const n = (topic, kind, slug, title, summary, degree, status = "active") => ({
      key: topic + "/" + kind + "/" + slug, topic_slug: topic, topic_name: topics.find((t) => t.slug === topic).name,
      kind, title, summary, status, degree,
    });
    const nodes = [
      n("sibambo", "decision", "rust-port", "Port the BOM engine to Rust", "Owner chose a Rust port over patching the Ruby plugin.", 5),
      n("sibambo", "decision", "patch-ruby", "Patch the Ruby plugin", "The earlier plan, replaced by the Rust port.", 1, "superseded"),
      n("sibambo", "concept", "bom", "Bill of materials", "The list of parts and quantities a build needs.", 4),
      n("sibambo", "task", "bench", "Benchmark the new engine", "Compare build times before the release.", 2),
      n("sibambo", "entity", "plugin", "Ruby plugin", "The plugin that ships today.", 2),
      n("sibambo", "question", "windows", "Does the engine run on Windows?", "Still open.", 1),
      n("garden", "fact", "tomatoes", "Tomatoes need six hours of sun", "Planted on the south side.", 2),
      n("garden", "event", "frost", "First frost in November", "Covers went on the beds.", 1),
      n("garden", "concept", "compost", "Compost schedule", "Turn the pile every two weeks.", 1),
      n("budget", "decision", "solar", "Install solar panels", "Approved for next spring.", 3),
      n("budget", "fact", "bill", "Electricity bill", "Average of the last six months.", 2),
      n("budget", "artifact", "sheet", "Budget spreadsheet", "Lives in the shared folder.", 1),
    ];
    const edges = [
      { from_key: "sibambo/decision/rust-port", rel: "supersedes", to_key: "sibambo/decision/patch-ruby" },
      { from_key: "sibambo/decision/rust-port", rel: "about", to_key: "sibambo/concept/bom" },
      { from_key: "sibambo/task/bench", rel: "depends_on", to_key: "sibambo/decision/rust-port" },
      { from_key: "sibambo/entity/plugin", rel: "part_of", to_key: "sibambo/concept/bom" },
      { from_key: "sibambo/question/windows", rel: "about", to_key: "sibambo/decision/rust-port" },
      { from_key: "garden/fact/tomatoes", rel: "related_to", to_key: "garden/event/frost" },
      { from_key: "garden/concept/compost", rel: "supports", to_key: "garden/fact/tomatoes" },
      { from_key: "budget/decision/solar", rel: "about", to_key: "budget/fact/bill" },
      { from_key: "budget/artifact/sheet", rel: "mentions", to_key: "budget/decision/solar" },
    ];
    const graphFor = (args) => {
      if (empty) return { topics: [], topics_truncated: false, nodes: [], edges: [], truncated: false, store_empty: true };
      let list = nodes;
      if (args.topic) list = list.filter((x) => x.topic_slug === args.topic);
      if (args.find) list = list.filter((x) => x.topic_name.toLowerCase().includes(String(args.find).toLowerCase()));
      const keys = new Set(list.map((x) => x.key));
      return {
        topics: topics.map((t) => ({ ...t, node_count: nodes.filter((x) => x.topic_slug === t.slug && x.status === "active").length })),
        topics_truncated: false,
        nodes: list,
        edges: edges.filter((e) => keys.has(e.from_key) && keys.has(e.to_key)),
        truncated: false,
        store_empty: false,
      };
    };
    const detail = (key) => {
      const node = nodes.find((x) => x.key === key);
      if (!node) return null;
      const related = edges
        .filter((e) => e.from_key === key || e.to_key === key)
        .map((e) => {
          const outgoing = e.from_key === key;
          const other = nodes.find((x) => x.key === (outgoing ? e.to_key : e.from_key));
          return { rel: e.rel, outgoing, other: { key: other.key, title: other.title, status: other.status } };
        })
        .filter((r) => r.rel !== "supersedes");
      const replaces = edges.find((e) => e.rel === "supersedes" && e.from_key === key);
      const replacedBy = edges.find((e) => e.rel === "supersedes" && e.to_key === key);
      const link = (k) => { const o = nodes.find((x) => x.key === k); return { key: o.key, title: o.title, status: o.status }; };
      return {
        key, topic_slug: node.topic_slug, topic_name: node.topic_name, kind: node.kind, title: node.title, summary: node.summary,
        body: null, aliases: [], status: node.status, asserted_by: "model",
        supersedes: replaces ? link(replaces.to_key) : null, superseded_by: replacedBy ? link(replacedBy.from_key) : null,
        relations: related, relations_truncated: false,
        revisions: [
          { rev: 2, op: "patch", summary: node.summary, recorded_at_ms: 1796000000000, asserted_by: "model", is_current: true },
          { rev: 1, op: "upsert", summary: "First version.", recorded_at_ms: 1795000000000, asserted_by: "model", is_current: false },
        ],
        evidence: { source_count: 3, passage_count: 4, quotes: ["We agreed the Rust port is worth the cost of the rewrite."] },
        updated_at_ms: 1796000000000, current_rev: 2, model_id: "claude-haiku-5.5",
      };
    };
    const item = (item_ref, change, kind, title, extra = {}) => ({
      item_ref, change, kind, title, summary: null, rel: null, other_title: null, evidence_count: 2, confidence: 0.9, reasons: [], ...extra,
    });
    const review = {
      generation_id: "gen:demo", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1796100000000,
      total: 14, counts: { new: 8, changed: 3, replaced: 1, removed: 1, linked: 1, unlinked: 0 },
      conflict_count: 0, exception_total: 3,
      exceptions: [
        item("a:1", "replaced", "decision", "Ship the engine in two stages", { reasons: ["risky"] }),
        item("a:2", "removed", "fact", "The plugin supports Windows 7", { reasons: ["risky"] }),
        item("a:3", "new", "question", "Is the benchmark fair?", { reasons: ["low_confidence"], confidence: 0.3 }),
      ],
      exceptions_truncated: false,
      sample: [
        item("b:1", "new", "concept", "Lockfile"),
        item("b:2", "changed", "task", "Benchmark the new engine"),
        item("b:3", "linked", null, "Benchmark the new engine", { rel: "depends_on", other_title: "Port the BOM engine to Rust" }),
      ],
      can_publish: true,
    };
    const invoke = async (command, args = {}) => {
      switch (command) {
        case "read_constellation": return graphFor(args);
        case "read_constellation_node": return detail(args.key);
        case "list_staged_generations":
          return staged ? [{ generation_id: "gen:demo", topic_slug: "sibambo", topic_name: "Sibambo", asserted_by: "model", created_at_ms: 1796100000000, item_count: 14 }] : [];
        case "review_staged_generation": return review;
        default: return undefined;
      }
    };
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent("/constellation");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "constellation-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__constellation.html") {
        const html = await server.transformIndexHtml(req.url, PAGE_HTML);
        res.statusCode = 200;
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        res.end(html);
        return;
      }
      next();
    });
  },
};

const viewports = [
  { name: "wide", width: 1440, height: 900 },
  { name: "laptop", width: 1024, height: 720 },
  { name: "narrow", width: 390, height: 844 },
];

fs.mkdirSync(outDir, { recursive: true });
const server = await createServer({
  root: rootDir,
  plugins: [previewPlugin],
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: true },
  logLevel: "error",
});
await server.listen();
const { port } = server.httpServer.address();
const base = `http://127.0.0.1:${port}/__constellation.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
});
const written = [];
const shot = async (page, file) => {
  await page.screenshot({ path: path.join(outDir, file), fullPage: true });
  written.push(file);
};
try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) {
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
        const page = await context.newPage();
        const problems = [];
        page.on("pageerror", (error) => problems.push(String(error)));
        page.on("console", (message) => {
          if (message.type() === "error" && !message.location().url.endsWith("/favicon.ico")) problems.push(message.text());
        });
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 120000 });
        if (vp.name === "narrow") {
          // A phone-sized window starts from the list; the map stays one tap away.
          await page.waitForSelector(".ui2-list-card .ui2-list-row", { timeout: 60000 });
          await shot(page, `list-${theme}-${locale}-${vp.name}.png`);
          await page.getByRole("radio", { name: /Map|Peta/ }).click();
          await page.waitForSelector(".ui2-constellation-node", { timeout: 15000 });
          await shot(page, `map-${theme}-${locale}-${vp.name}.png`);
        } else {
          await page.waitForSelector(".ui2-constellation-node", { timeout: 60000 });
          await shot(page, `map-${theme}-${locale}-${vp.name}.png`);
          await page.locator(".ui2-constellation-node", { hasText: /Port the BOM engine/ }).click();
          await page.waitForSelector(".ui2-constellation-aside:not([hidden]) .ui2-tag", { timeout: 15000 });
          await shot(page, `item-${theme}-${locale}-${vp.name}.png`);
        }
        await page.getByRole("button", { name: /^(Review|Tinjau)$/ }).click();
        await page.waitForSelector(".ui2-stat-grid", { timeout: 15000 });
        await shot(page, `review-${theme}-${locale}-${vp.name}.png`);
        if (problems.length > 0) throw new Error(`Browser errors for ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
        await context.close();
      }
    }
    for (const locale of ["en", "id"]) {
      const context = await browser.newContext({ viewport: { width: 1024, height: 720 } });
      const page = await context.newPage();
      await page.goto(`${base}?theme=${theme}&locale=${locale}&state=empty`, { waitUntil: "domcontentloaded", timeout: 120000 });
      await page.waitForSelector(".ui2-empty", { timeout: 60000 });
      await shot(page, `empty-${theme}-${locale}-laptop.png`);
      await context.close();
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, count: written.length, files: written }, null, 2));
