// MP-UI2-10: visual evidence for the Settings page (three cards, open Technical
// details, inline Rebuild confirmation, Back up dialog Choose and Review, and the
// not-encrypted state). Rendered inside the real UI2 shell (real tokens,
// primitives, shell CSS, preferences controller) with a mocked native layer and
// synthetic data only. Output: docs/ui/evidence/mp-ui2-10/.
// Usage: node scripts/ui2-settings-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-ui2-10");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Settings preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/settings/settings.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    import { createUi2Preferences, UI2_PREFERENCES_STORAGE_KEY } from "/src/ui2/shell/preferences.ts";

    const params = new URLSearchParams(window.location.search);
    const legacy = params.get("state") === "legacy";
    // Synthetic values only.
    const invoke = async (command) => {
      switch (command) {
        case "get_security_status": return { configured: true, locked: false, epoch: 424242, retry_after_ms: 0, vault_mode: legacy ? "legacy" : "encrypted" };
        case "get_archive_index_stats": return { sources: 128, revisions: 3412, chunks: 20877, generation: 31, inserted_revisions: 0 };
        case "rebuild_archive_index": return new Promise(() => {});
        case "get_local_mcp_status": return { running: true };
        case "get_hosted_tunnel_status": return { running: false, connection_verified: false };
        default: return undefined;
      }
    };
    const stored = JSON.stringify({ theme: params.get("theme") || "light" });
    const preferences = createUi2Preferences({ storage: { getItem: (k) => (k === UI2_PREFERENCES_STORAGE_KEY ? stored : null), setItem: () => {} } });
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent("/settings");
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
  name: "settings-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__settings.html") {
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
const base = `http://127.0.0.1:${port}/__settings.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
const RAW = /424242|3412|20877|synthetic|Users|[A-Z]:\\|MP_|legacy/;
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
        await page.waitForSelector('[data-ui2-control="search-status"]', { timeout: 120000 });
        await page.waitForFunction(() => !document.querySelector('[data-ui2-control="backup"]')?.disabled);
        await shot("settings");
        await shot("settings-maintenance", '[data-ui2-control="rebuild"]');
        // Technical details opened (values only; never in the default view).
        await page.locator("details[data-ui2-technical-details] summary").click();
        await page.locator("details[data-ui2-technical-details]").evaluate((el) => el.scrollIntoView({ block: "center" }));
        const file = `settings-tech-${theme}-${locale}-${vp.name}.png`;
        await page.screenshot({ path: path.join(outDir, file), fullPage: true });
        written.push(file);
        await page.locator("details[data-ui2-technical-details] summary").click();
        // Inline two-step Rebuild.
        await page.locator('[data-ui2-control="rebuild"]').click();
        await shot("rebuild-confirm", ".ui2-inline-confirm-box:not([hidden])");
        await page.locator(".ui2-inline-confirm-box:not([hidden])").getByRole("button", { name: locale === "id" ? "Batal" : "Cancel" }).click();
        // Back up dialog: Choose, then Review.
        await page.locator('[data-ui2-control="backup"]').click();
        await page.locator('[data-ui2-control="backup-paste"] > summary').click();
        await page.locator('[data-ui2-control="backup-folder"]').fill("D:\\Backups");
        await shot("backup-choose");
        await page.locator('[data-ui2-control="backup-next"]').click();
        await page.waitForSelector('[data-ui2-control="backup-start"]');
        await shot("backup-review");
        if (problems.length > 0) throw new Error(`Browser errors for ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
        await context.close();
      }
      // Not encrypted yet (laptop only): Backup and Recovery are disabled.
      const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, reducedMotion: "reduce" });
      const page = await context.newPage();
      await page.goto(`${base}?theme=${theme}&locale=${locale}&state=legacy`, { waitUntil: "domcontentloaded", timeout: 180000 });
      await page.waitForSelector('[data-ui2-control="search-status"]', { timeout: 120000 });
      await page.locator('[data-ui2-control="backup"]').evaluate((el) => el.scrollIntoView({ block: "center" }));
      const file = `settings-not-encrypted-${theme}-${locale}-laptop.png`;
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
