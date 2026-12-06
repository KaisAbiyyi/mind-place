// MP-UI2-11: visual evidence for Home (summary, checklist, empty vault) and the
// Global Search dialog (Go to, grouped results with a keyboard-active row, and
// nothing found). Rendered inside the real UI2 shell (real tokens, primitives,
// shell CSS) with a mocked native layer and synthetic data only.
// Output: docs/ui/evidence/mp-ui2-11/.
// Usage: node scripts/ui2-home-search-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-ui2-11");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Home and Search preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/home/home.css" />
  <link rel="stylesheet" href="/src/ui2/search/search.css" />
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
    const id = (n) => "x".repeat(4) + n; // synthetic, never shown
    const claim = (n, statement, at) => ({ claim: { id: id(n), statement, revision: 1, status: "active", recorded_at_ms: at, evidence: [] } });
    const chat = (n, title, provider, captured_at, completeness = "complete") => ({ id: id(n), provider, title, captured_at, completeness });
    const MEMS = [
      claim(1, "Mind Place keeps everything on this computer unless you share it.", Date.parse("2026-11-20")),
      claim(2, "The capture host stays in Rust for memory safety.", Date.parse("2026-11-18")),
      claim(3, "Thesis draft is due in March; the methods chapter comes first.", Date.parse("2026-11-12")),
      claim(4, "Prefer a calm monochrome palette with one soft amber for warnings.", Date.parse("2026-11-02")),
    ];
    const CHATS = [
      chat(1, "Capture host: Rust or Go?", "chatgpt", "2026-11-09T09:12:00Z"),
      chat(2, "Thesis outline review", "claude", "2026-11-14T15:40:00Z"),
      chat(3, "Palette ideas for the app", "gemini", "2026-10-30T11:05:00Z", "partial"),
    ];
    const invoke = async (command, args = {}) => {
      const q = String(args.query || args.find || "").toLowerCase();
      const has = (text) => text.toLowerCase().includes(q);
      switch (command) {
        case "get_archive_index_stats": return { sources: empty ? 0 : 128, revisions: 1, chunks: 1, generation: 1 };
        case "list_memory_inspection": return empty ? [] : MEMS.filter((m) => !q || has(m.claim.statement));
        case "list_conversations": return empty ? [] : CHATS;
        case "list_document_roots": return empty ? [] : [{ approval_state: "approved" }, { approval_state: "approved" }];
        case "get_security_status": return { configured: true, vault_mode: "encrypted" };
        case "get_setup": return { registered_browsers: empty ? [] : ["chrome"] };
        case "get_local_mcp_status": return { running: false };
        case "search_archive_index": return CHATS.filter((c) => has(c.title)).map((c, n) => ({ archive_id: id(n), title: c.title, snippet: "Stay with Rust. The host runs briefly and handles untrusted input from the browser." }));
        case "read_constellation": return { nodes: q.includes("rust") ? [{ title: "Capture host in Rust", topic_name: "Mind Place" }] : [] };
        case "search_document_index": return q.includes("rust") ? [{ uri: "docs/" + id(9) + "/Papers/rust-safety-notes.md", snippet: "Rust prevents use-after-free at compile time." }] : [];
        case "get_cloud_gateway_status": return { waiting: [] };
        default: return undefined;
      }
    };
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent("/home");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      search: invoke,
      searchDebounceMs: 0,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "home-search-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__home.html") {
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
const base = `http://127.0.0.1:${port}/__home.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
// Synthetic IDs, the virtual folder namespace, paths and codes must never be on screen.
const RAW = /xxxx\d|docs\/|[A-Z]:\\|MP_/;
const written = [];

async function audited(page, name, tag) {
  const audit = await page.evaluate(() => ({
    overflowPx: Math.max(0, document.documentElement.scrollWidth - window.innerWidth),
    text: document.body.innerText,
  }));
  if (audit.overflowPx > 0) throw new Error(`Horizontal overflow (${audit.overflowPx}px) at ${name}/${tag}`);
  if (RAW.test(audit.text)) throw new Error(`Raw path or ID on screen at ${name}/${tag}`);
  const file = `${name}-${tag}.png`;
  await page.screenshot({ path: path.join(outDir, file), fullPage: true });
  written.push(file);
}

try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) {
        const tag = `${theme}-${locale}-${vp.name}`;
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, reducedMotion: "reduce" });
        const page = await context.newPage();
        const problems = [];
        page.on("pageerror", (error) => problems.push(String(error)));
        page.on("console", (message) => {
          if (message.type() === "error" && !message.location().url.endsWith("/favicon.ico")) problems.push(message.text());
        });
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector('[data-ui2-section="setup"]', { timeout: 120000 });
        await audited(page, "home", tag);
        await page.locator('[data-ui2-section="setup"]').evaluate((el) => el.scrollIntoView({ block: "center" }));
        await audited(page, "home-setup", tag);
        // Search: empty field (Go to), then results with the keyboard on the chat row.
        await page.keyboard.press("Control+k");
        await page.waitForSelector('[data-ui2-control="search-query"]:focus');
        await audited(page, "search-empty", tag);
        await page.locator('[data-ui2-control="search-query"]').fill("rust");
        await page.waitForSelector('[role="option"][aria-selected="true"]');
        await page.waitForFunction(() => document.querySelectorAll(".ui2-search-group").length >= 4);
        await page.keyboard.press("ArrowDown");
        await audited(page, "search-results", tag);
        if (problems.length > 0) throw new Error(`Browser errors for ${tag}: ${problems.join(" | ")}`);
        await context.close();
      }
      // Empty vault and nothing found (laptop only).
      const tag = `${theme}-${locale}-laptop`;
      const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, reducedMotion: "reduce" });
      const page = await context.newPage();
      await page.goto(`${base}?theme=${theme}&locale=${locale}&state=empty`, { waitUntil: "domcontentloaded", timeout: 180000 });
      await page.waitForSelector('[data-ui2-section="setup"]', { timeout: 120000 });
      await audited(page, "home-empty", tag);
      await page.keyboard.press("Control+k");
      await page.locator('[data-ui2-control="search-query"]').fill("zzzz");
      await page.waitForFunction(() => /zzzz/.test(document.querySelector(".ui2-search-status")?.textContent || ""));
      await audited(page, "search-none", tag);
      await context.close();
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, files: written.length }, null, 2));
