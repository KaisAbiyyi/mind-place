// MP-SEC-13: visual evidence for the locked gate and Settings changes. Real UI2
// shell and gate over mocked native calls, synthetic values only.
// Output: docs/ui/evidence/mp-sec-13/.
// Usage: node scripts/ui2-mp-sec-13-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2] ? path.resolve(process.argv[2]) : path.join(rootDir, "docs", "ui", "evidence", "mp-sec-13");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>MP-SEC-13 preview</title>
  <link rel="stylesheet" href="/src/base.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/settings/settings.css" />
  <link rel="stylesheet" href="/src/ui2/security/gate.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { createUi2Preferences } from "/src/ui2/shell/preferences.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    import { mountSecurityGate } from "/src/ui2/security/gate.ts";

    const params = new URLSearchParams(window.location.search);
    const theme = params.get("theme") || "light";
    const screen = params.get("screen") || "settings";
    document.documentElement.setAttribute("data-theme", theme);
    const storage = { getItem: () => null, setItem: () => {} };
    const preferences = createUi2Preferences({ storage });
    preferences.set({ theme: theme === "dark" ? "dark" : "light" });
    const i18n = createI18nController({ initialLocale: params.get("locale") || "en", storage });
    const invoke = async (command) => {
      switch (command) {
        case "get_security_status": return { configured: screen !== "gate-setup", locked: screen.startsWith("gate"), epoch: 1, retry_after_ms: 0, vault_mode: "encrypted" };
        case "unlock_security": throw new Error("MP_SECURITY_CRYPTO");
        case "get_archive_index_stats": return { sources: 12, revisions: 20, chunks: 300, generation: 3 };
        case "get_storage_use": return { archive: 1240000000, search: 84400000, cache: 79800000 };
        case "get_vault_state_migration_status": return { current_version: 12, target_version: 12, migration_required: false };
        case "get_auto_lock_settings": return { lock_with_windows: true };
        case "get_local_mcp_status": return { running: true };
        case "get_hosted_tunnel_status": return { running: false, connection_verified: false };
        default: throw new Error("MP_PREVIEW_UNSUPPORTED:" + command);
      }
    };
    const root = document.getElementById("root");
    if (screen.startsWith("gate")) {
      await mountSecurityGate({ root, invoke, onUnlocked: () => {}, i18n });
    } else {
      window.location.hash = "#ui2=" + encodeURIComponent("/settings");
      mountUi2Shell(root, { onLock: () => {}, i18n, preferences, search: invoke, pages: createUi2Pages({ invoke }) });
    }
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "mp-sec-13-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] !== "/__mpsec13.html") { next(); return; }
      const html = await server.transformIndexHtml(req.url, PAGE_HTML);
      res.statusCode = 200;
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      res.end(html);
    });
  },
};

const viewports = [
  { name: "wide", width: 1440, height: 900 },
  { name: "laptop", width: 1024, height: 720 },
  { name: "narrow", width: 390, height: 844 },
];
// Synthetic, typed only to draw the strength line.
const TYPED = "made up words here";

fs.mkdirSync(outDir, { recursive: true });
const server = await createServer({
  root: rootDir,
  plugins: [previewPlugin],
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: false, include: ["dompurify", "marked", "katex", "katex/contrib/auto-render"] },
  logLevel: "error",
});
await server.listen();
const { port } = server.httpServer.address();
const base = `http://127.0.0.1:${port}/__mpsec13.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
let written = 0;
const overflow = [];

async function capture(theme, locale, vp) {
  const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme, reducedMotion: "reduce" });
  const page = await context.newPage();
  const open = (screen) => page.goto(`${base}?theme=${theme}&locale=${locale}&screen=${screen}`, { waitUntil: "domcontentloaded", timeout: 180000 });
  const shot = async (name, fullPage = true) => {
    const label = `${name}-${theme}-${locale}-${vp.name}`;
    if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1)) overflow.push(label);
    await page.screenshot({ path: path.join(outDir, `${label}.png`), fullPage });
    written += 1;
  };

  await open("gate-setup");
  await page.waitForSelector("#security-secret", { timeout: 60000 });
  await page.fill("#security-secret", TYPED);
  await shot("gate-setup");

  await open("gate");
  await page.waitForSelector("#security-secret", { timeout: 60000 });
  await page.fill("#security-secret", TYPED);
  await page.click("#security-submit");
  await page.waitForSelector("#security-error:not([hidden])");
  await shot("gate-cannot-open");
  await page.click("#vault-recover-open");
  await page.fill("#vault-recover-password", "short");
  await shot("gate-recovery");

  await open("settings");
  await page.waitForSelector('[data-ui2-control="lock-windows"]', { timeout: 60000 });
  await page.locator('[data-ui2-control="password"]').evaluate((el) => el.scrollIntoView({ block: "center" }));
  await shot("settings-security", false);
  await page.click('[data-ui2-control="password"]');
  await page.fill('[data-ui2-control="password-new"]', TYPED);
  await shot("settings-password", false);
  await context.close();
}

try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) await capture(theme, locale, vp);
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ files: written, overflow }, null, 2));
assert.deepEqual(overflow, [], "no screen scrolls sideways");
