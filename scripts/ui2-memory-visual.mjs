// MP-UI2-05: visual evidence for the Memory page (list, detail, Advanced history
// with an as-of state, empty) and "Chats behind this" in the Constellation aside.
// Rendered inside the real UI2 shell (real tokens, primitives, shell CSS) with a
// mocked native layer and synthetic data only. Output: docs/ui/evidence/mp-ui2-05/.
// Usage: node scripts/ui2-memory-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-ui2-05");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Memory preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/constellation/constellation.css" />
  <link rel="stylesheet" href="/src/ui2/memory/memory.css" />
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
    const route = params.get("route") || "/memory";
    const day = (m, d) => Date.UTC(2026, m - 1, d, 10);
    const src = (n) => "src:v1:" + n.toString(16).padStart(64, "0");
    const claim = (id, statement, disposition, when, by = "model") => ({
      claim: { id, statement, asserted_by: by, epistemic_origin: "summarized", scope_id: null, revision: 2, status: "active",
        recorded_at_ms: when, evidence: [{ source_ref: src(1), evidence_kind: "support" }] },
      score: 10, disposition, related_claim_ids: [],
    });
    const list = [
      claim("claim:a", "Keep the capture host in Rust: it handles untrusted browser input and must never corrupt the archive.", "current_candidate", day(11, 9)),
      claim("claim:b", "Clean EEG data in this order: bad channels, filter, re-reference, then ICA.", "current_candidate", day(10, 26)),
      claim("claim:c", "Save chats only when you ask; automatic saving may read the open page but never scrolls.", "current_candidate", day(10, 24), "user"),
      claim("claim:d", "Go would be simpler to build for the capture host.", "superseded", day(10, 12)),
      claim("claim:e", "The weekly plan fits classes in the mornings and app work in the evenings.", "unverified", day(10, 21)),
      claim("claim:f", "K-Means needs the number of clusters chosen up front.", "contested", day(11, 2)),
    ];
    const detail = (id) => {
      const ranked = list.find((r) => r.claim.id === id);
      if (!ranked) return null;
      return {
        ranked,
        history: [
          { revision: 1, recorded_at_ms: day(10, 3), event_type: "created", status: "uncertain", reason: null, superseded_by: null, evidence: [] },
          { revision: 2, recorded_at_ms: ranked.claim.recorded_at_ms, event_type: "transition", status: "active", reason: "Confirmed again in a later chat.", superseded_by: null, evidence: [] },
        ],
        relations: id === "claim:a" ? [
          { other_claim_id: "claim:d", direction: "outgoing", relation: "supersedes", source_ref: src(2), reason: "r", recorded_at_ms: 1, resolved_at_ms: null },
          { other_claim_id: "claim:c", direction: "outgoing", relation: "supports", source_ref: src(3), reason: "r", recorded_at_ms: 1, resolved_at_ms: null },
        ] : [],
      };
    };
    const chats = [
      { id: "archive:v1:" + "a".repeat(64), provider: "chatgpt", title: "Capture host: Rust or Go?", captured_at: "2026-11-09T10:00:00Z", message_count: 12, evidence_kind: "support" },
      { id: "archive:v1:" + "b".repeat(64), provider: "claude", title: "Mind-place save testing", captured_at: "2026-10-24T10:00:00Z", message_count: 4, evidence_kind: "support" },
    ];
    const node = {
      key: "sibambo/decision/rust-port", topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision",
      title: "Port the BOM engine to Rust", summary: "Owner chose a Rust port over patching the Ruby plugin.", status: "active", degree: 1,
    };
    const other = { key: "sibambo/concept/bom", topic_slug: "sibambo", topic_name: "Sibambo", kind: "concept", title: "Bill of materials", summary: "The list of parts a build needs.", status: "active", degree: 1 };
    const invoke = async (command, args = {}) => {
      switch (command) {
        case "list_memory_inspection": {
          if (empty) return [];
          const q = String(args.query || "").toLowerCase();
          return list.filter((r) => r.claim.statement.toLowerCase().includes(q));
        }
        case "get_memory_inspection": return detail(args.claimId);
        case "resolve_memory_evidence_chats": return args.claimId === "claim:a" ? chats : [];
        case "read_constellation":
          return { topics: [{ slug: "sibambo", name: "Sibambo", is_project: true, node_count: 2 }], topics_truncated: false,
            nodes: [node, other], edges: [{ from_key: node.key, rel: "about", to_key: other.key }], truncated: false, store_empty: false };
        case "read_constellation_node":
          return { ...node, body: null, aliases: [], asserted_by: "model", supersedes: null, superseded_by: null,
            relations: [{ rel: "about", outgoing: true, other: { key: other.key, title: other.title, status: "active" } }], relations_truncated: false,
            revisions: [{ rev: 1, op: "upsert", summary: node.summary, recorded_at_ms: day(11, 9), asserted_by: "model", is_current: true }],
            evidence: { source_count: 2, passage_count: 3, quotes: [] }, updated_at_ms: day(11, 9), current_rev: 1, model_id: null };
        case "resolve_curated_node_chats": return [chats[0]];
        case "list_staged_generations": return [];
        default: return undefined;
      }
    };
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent(route);
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "memory-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__memory.html") {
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
  // No file watching or HMR: a one-shot render must not crawl target/ and release/.
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: true },
  logLevel: "error",
});
await server.listen();
const { port } = server.httpServer.address();
const base = `http://127.0.0.1:${port}/__memory.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
const written = [];
try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) {
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, reducedMotion: "reduce" });
        const page = await context.newPage();
        const problems = [];
        page.on("pageerror", (error) => problems.push(String(error)));
        page.on("console", (message) => {
          if (message.type() === "error" && !message.location().url.endsWith("/favicon.ico")) problems.push(message.text());
        });
        // The shell scrolls its content column, so each shot first brings the part
        // being shown into view; any horizontal overflow fails the run.
        const shot = async (name, focusSelector) => {
          if (focusSelector) await page.locator(focusSelector).first().evaluate((el) => el.scrollIntoView({ block: "center" }));
          const overflowPx = await page.evaluate(() => Math.max(0, document.documentElement.scrollWidth - window.innerWidth));
          if (overflowPx > 0) throw new Error(`Horizontal overflow (${overflowPx}px) at ${name}/${theme}/${locale}/${vp.name}`);
          const file = `${name}-${theme}-${locale}-${vp.name}.png`;
          await page.screenshot({ path: path.join(outDir, file), fullPage: true });
          written.push(file);
        };
        // Memory list.
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector("button.ui2-mem-row", { timeout: 120000 });
        await shot("memory");
        // Detail: chats behind this, related, written by.
        await page.locator("button.ui2-mem-row").first().click();
        await page.waitForSelector('.ui2-mem-detail [data-ui2-evidence="chats"]', { timeout: 30000 });
        await page.waitForSelector('.ui2-mem-detail [data-ui2-section="related"]', { timeout: 30000 });
        await shot("detail");
        // Advanced: history and the as-of state of the oldest revision.
        await page.locator('[data-ui2-control="memory-advanced"] > summary').click();
        await page.locator('[data-ui2-revision="1"]').click();
        await page.waitForSelector('[data-ui2-control="memory-as-of"]');
        await shot("history", '[data-ui2-control="memory-as-of"]');
        // Constellation aside with the chats behind an item.
        await page.goto(`${base}?theme=${theme}&locale=${locale}&route=${encodeURIComponent("/constellation")}`, { waitUntil: "domcontentloaded", timeout: 180000 });
        if (vp.name === "narrow") {
          await page.waitForSelector(".ui2-list-card button.ui2-list-row", { timeout: 60000 });
          await page.locator(".ui2-list-card button.ui2-list-row", { hasText: /Port the BOM engine/ }).click();
        } else {
          await page.waitForSelector(".ui2-constellation-node", { timeout: 60000 });
          await page.locator(".ui2-constellation-node", { hasText: /Port the BOM engine/ }).click();
        }
        await page.waitForSelector('.ui2-constellation-aside:not([hidden]) [data-ui2-evidence="chats"]', { timeout: 30000 });
        await shot("constellation-item", '.ui2-constellation-aside:not([hidden]) [data-ui2-evidence="chats"]');
        if (problems.length > 0) throw new Error(`Browser errors for ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
        await context.close();
      }
      // Empty Memory (laptop only).
      const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, reducedMotion: "reduce" });
      const page = await context.newPage();
      await page.goto(`${base}?theme=${theme}&locale=${locale}&state=empty`, { waitUntil: "domcontentloaded", timeout: 180000 });
      await page.waitForSelector(".ui2-empty", { timeout: 120000 });
      const file = `memory-empty-${theme}-${locale}-laptop.png`;
      await page.screenshot({ path: path.join(outDir, file), fullPage: true });
      written.push(file);
      await context.close();
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, files: written }, null, 2));
