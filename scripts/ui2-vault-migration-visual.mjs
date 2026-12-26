// MP-R1-WP03-F1: visual evidence for the saved-data upgrade screen, rendered inside
// the real UI2 shell (real tokens, primitives, page CSS) with a mocked native layer
// and synthetic data. Output: docs/ui/evidence/mp-r1-wp03-f1/.
// Usage: node scripts/ui2-vault-migration-visual.mjs [outDir]  (CHROMIUM_PATH optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp03-f1");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Saved data upgrade preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/home/home.css" />
  <link rel="stylesheet" href="/src/ui2/settings/settings.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    import { createUi2Preferences } from "/src/ui2/shell/preferences.ts";

    const params = new URLSearchParams(window.location.search);
    const memory = new Map();
    const preferences = createUi2Preferences({ storage: { getItem: (k) => memory.get(k) ?? null, setItem: (k, v) => memory.set(k, v) } });
    preferences.set({ theme: params.get("theme") || "light" });
    let upgraded = false;
    const invoke = async (command) => {
      switch (command) {
        case "get_security_status": return { configured: true, locked: false, epoch: 1, retry_after_ms: 0, vault_mode: "encrypted" };
        case "get_vault_state_migration_status":
          return { current_version: upgraded ? 10 : 9, target_version: 10, migration_required: !upgraded };
        case "migrate_vault_state_with_backup":
          upgraded = true;
          return { from_version: 9, to_version: 10, backup_written: true };
        case "get_archive_index_stats": return { sources: 128, revisions: 300, chunks: 900, generation: 4 };
        case "list_memory_inspection": return [];
        case "list_conversations": return [];
        case "list_document_roots": return [];
        case "get_setup": return { registered_browsers: [] };
        case "get_local_mcp_status": return { running: false };
        case "get_hosted_tunnel_status": return { running: false, connection_verified: false };
        case "get_cloud_gateway_status": return { running: false, waiting: 0 };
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
      preferences,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "vault-migration-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__upgrade.html") {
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
const base = `http://127.0.0.1:${port}/__upgrade.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
});
const written = [];
const overflow = [];
const shot = async (page, file, fullPage) => {
  const px = await page.evaluate(() => Math.max(0, document.documentElement.scrollWidth - window.innerWidth));
  if (px > 0) overflow.push(`${file}: ${px}px`);
  await page.screenshot({ path: path.join(outDir, file), fullPage });
  written.push(file);
};
// The shell scrolls its own content, so a full-page capture would stop at the
// window edge. A taller window of the same width shows the whole page instead.
const tall = async (page, file, vp) => {
  await page.setViewportSize({ width: vp.width, height: vp.name === "narrow" ? 2000 : 1500 });
  await shot(page, file, false);
  await page.setViewportSize({ width: vp.width, height: vp.height });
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
        const cell = `${theme}-${locale}-${vp.name}`;
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 120000 });
        await page.waitForSelector('[data-ui2-banner="upgrade"]', { timeout: 60000 });
        await shot(page, `home-${cell}.png`, false);
        await page.locator('[data-ui2-control="upgrade-go"]').click();
        await page.waitForSelector('[data-ui2-control="upgrade"]', { timeout: 15000 });
        await tall(page, `settings-${cell}.png`, vp);
        await page.locator('[data-ui2-control="upgrade"]').click();
        await page.locator('[data-ui2-control="migration-paste"] > summary').click();
        await page.locator('[data-ui2-control="migration-folder"]').fill("D:\\Backups");
        await shot(page, `choose-${cell}.png`, false);
        await page.locator('[data-ui2-control="migration-next"]').click();
        await page.locator('[data-ui2-control="migration-secret"]').fill("synthetic-secret");
        await shot(page, `review-${cell}.png`, false);
        await page.locator('[data-ui2-control="migration-start"]').click();
        await page.waitForSelector('[data-ui2-control="upgrade-status"]', { timeout: 15000 });
        await tall(page, `done-${cell}.png`, vp);
        if (problems.length > 0) throw new Error(`Browser errors for ${cell}: ${problems.join(" | ")}`);
        await context.close();
      }
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, count: written.length, overflow }, null, 2));
