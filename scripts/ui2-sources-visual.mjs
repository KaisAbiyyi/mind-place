// MP-UI2-08: visual evidence for the Sources page (folders and their states,
// the Add folder dialog's Choose and Review steps, inline Remove access, empty).
// Rendered inside the real UI2 shell (real tokens, primitives, shell CSS) with a
// mocked native layer and synthetic data only. Output: docs/ui/evidence/mp-ui2-08/.
// Usage: node scripts/ui2-sources-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-ui2-08");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Sources preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/sources/sources.css" />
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
    // Synthetic folders only.
    const base = "C:\\\\Users\\\\synthetic\\\\Documents\\\\";
    const mk = (n, name, approval_state) => ({ id: "root:" + String(n).padStart(64, "0"), canonical_path: base + name, approval_state, virtual_prefix: "docs/" + n });
    const roots = empty ? [] : [
      mk(1, "Papers", "approved"),
      mk(2, "Lab reports", "approved"),
      mk(3, "Datasets", "approved"),
      mk(4, "Thesis notes", "pending"),
      mk(5, "Old drafts", "revoked"),
    ];
    const invoke = async (command, args = {}) => {
      switch (command) {
        case "list_document_roots": return roots.map((r) => ({ ...r }));
        case "pick_document_source": { const r = mk(6, "Field notes", "pending"); if (!roots.some((x) => x.id === r.id)) roots.push(r); return { ...r }; }
        case "approve_document_root": { const r = roots.find((x) => x.id === args.rootId); r.approval_state = "approved"; return { ...r }; }
        case "refresh_document_root_index":
          // "Datasets" stays mid-run so the Indexing state can be shown.
          if (args.rootId === mk(3, "", "").id) return new Promise(() => {});
          return { root_id: args.rootId, scanned_files: 214, indexed_files: 212, skipped_files: args.rootId === mk(1, "", "").id ? 2 : 0, indexed_chunks: 900, generation: 1, auto_refresh_active: true };
        case "pause_document_root_refresh": return undefined;
        case "revoke_document_root": return undefined;
        default: return undefined;
      }
    };
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent("/sources");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "sources-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__sources.html") {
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
const base = `http://127.0.0.1:${port}/__sources.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
const RAW = /root:0|docs\/\d|synthetic|Users|C:\\/;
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
        // being shown into view; horizontal overflow or a raw path/ID fails the run.
        const shot = async (name, focusSelector) => {
          if (focusSelector) await page.locator(focusSelector).first().evaluate((el) => el.scrollIntoView({ block: "center" }));
          const audit = await page.evaluate(() => ({
            overflowPx: Math.max(0, document.documentElement.scrollWidth - window.innerWidth),
            text: document.body.innerText,
          }));
          if (audit.overflowPx > 0) throw new Error(`Horizontal overflow (${audit.overflowPx}px) at ${name}/${theme}/${locale}/${vp.name}`);
          if (RAW.test(audit.text)) throw new Error(`Raw path or ID on screen at ${name}/${theme}/${locale}/${vp.name}`);
          const file = `${name}-${theme}-${locale}-${vp.name}.png`;
          await page.screenshot({ path: path.join(outDir, file), fullPage: true });
          written.push(file);
        };
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector(".ui2-src-row", { timeout: 120000 });
        await shot("sources");
        // Folder states: Papers ready, Lab reports paused, Datasets indexing.
        const rowControl = async (name, action) => {
          const row = page.locator(".ui2-src-row", { hasText: name });
          await row.locator(`[data-ui2-control$="-${action}"]`).click();
        };
        await rowControl("Papers", "index");
        await page.locator(".ui2-src-row", { hasText: "Papers" }).locator('[data-ui2-control$="-pause"]').waitFor();
        await rowControl("Lab reports", "index");
        await rowControl("Lab reports", "pause");
        await page.locator(".ui2-src-row", { hasText: "Lab reports" }).locator('[data-ui2-control$="-resume"]').waitFor();
        await rowControl("Datasets", "index");
        await shot("status");
        // Inline two-step Remove access on Papers.
        await rowControl("Papers", "remove");
        await shot("remove", '.ui2-src-row:has-text("Papers")');
        await page.locator(".ui2-src-row", { hasText: "Papers" }).getByRole("button", { name: locale === "id" ? "Batal" : "Cancel" }).click();
        // Add folder: Choose (picked), then Review.
        await page.locator('[data-ui2-control="sources-add"]').click();
        await page.locator('[data-ui2-control="folder-choose"]').click();
        await page.waitForSelector("[data-ui2-picked]");
        await shot("add-choose");
        await page.locator('[data-ui2-control="folder-continue"]').click();
        await page.waitForSelector('[data-ui2-control="folder-approve"]');
        await shot("add-review");
        if (problems.length > 0) throw new Error(`Browser errors for ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
        await context.close();
      }
      // Empty Sources (laptop only).
      const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, reducedMotion: "reduce" });
      const page = await context.newPage();
      await page.goto(`${base}?theme=${theme}&locale=${locale}&state=empty`, { waitUntil: "domcontentloaded", timeout: 180000 });
      await page.waitForSelector(".ui2-empty", { timeout: 120000 });
      const file = `sources-empty-${theme}-${locale}-laptop.png`;
      await page.screenshot({ path: path.join(outDir, file), fullPage: true });
      written.push(file);
      await context.close();
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, files: written.length }, null, 2));
