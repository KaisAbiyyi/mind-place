// MP-R1-WP10 Gate L fixes: visual evidence for the browser switch, the required
// password fields and the backup folder picker. Real UI2 shell and gate over
// mocked native calls, synthetic data only. Output: docs/ui/evidence/mp-r1-wp10-gate-l/.
// Usage: node scripts/ui2-wp10-gate-l-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2] ? path.resolve(process.argv[2]) : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp10-gate-l");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>WP10 preview</title>
  <link rel="stylesheet" href="/src/base.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
  <link rel="stylesheet" href="/src/ui2/settings/settings.css" />
  <link rel="stylesheet" href="/src/ui2/security/gate.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    import { createUi2Preferences } from "/src/ui2/shell/preferences.ts";
    import { mountSecurityGate } from "/src/ui2/security/gate.ts";

    const params = new URLSearchParams(window.location.search);
    const theme = params.get("theme");
    const view = params.get("view");
    document.documentElement.setAttribute("data-theme", theme);
    const storage = { getItem: () => null, setItem: () => {} };
    const preferences = createUi2Preferences({ storage });
    preferences.set({ theme });
    const others = ["chrome", "brave"].map((browser) => ({ browser, token: "synthetic" }));
    const invoke = async (command) => {
      switch (command) {
        case "get_security_status": return { configured: view !== "setup", locked: true, epoch: 1, retry_after_ms: 0, vault_mode: "encrypted" };
        case "get_local_mcp_status": return { running: false };
        case "list_local_mcp_clients": return [];
        case "get_hosted_tunnel_status": return { running: false, tunnel_id: null, connection_verified: false };
        case "get_setup": return { registered_browsers: [], other_installs: others };
        case "register_extension": throw new Error("MP_BROWSER_UNKNOWN_ENTRY:synthetic");
        case "get_archive_index_stats": return { sources: 12, revisions: 20, chunks: 300, generation: 3 };
        case "get_storage_use": return { archive: 1240000000, search: 84400000, cache: 79800000 };
        case "get_vault_state_migration_status": return { current_version: 12, target_version: 12, migration_required: false };
        case "get_auto_lock_settings": return { lock_with_windows: true };
        case "pick_backup_folder": return "D:\\\\Synthetic\\\\Backups";
        default: return undefined;
      }
    };
    const i18n = createI18nController({ initialLocale: params.get("locale"), storage });
    const root = document.getElementById("root");
    if (view === "setup" || view === "recover") {
      await mountSecurityGate({ root, invoke, onUnlocked: () => {}, i18n });
    } else {
      window.location.hash = "#ui2=" + encodeURIComponent("/" + view);
      mountUi2Shell(root, { onLock: () => {}, i18n, preferences, pages: createUi2Pages({ invoke, preferences, clipboard: { writeText: async () => {} } }) });
    }
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "wp10-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] !== "/__wp10.html") { next(); return; }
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
const TYPED = "made up words here"; // synthetic

fs.mkdirSync(outDir, { recursive: true });
const server = await createServer({
  root: rootDir,
  plugins: [previewPlugin],
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: false, include: ["dompurify", "marked", "katex", "katex/contrib/auto-render"] },
  logLevel: "error",
});
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}/__wp10.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
let count = 0;
const overflow = [];

async function capture({ theme, locale, vp }) {
  const cell = `${theme}-${locale}-${vp.name}`;
  const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme, reducedMotion: "reduce" });
  const page = await context.newPage();
  const problems = [];
  page.on("pageerror", (error) => problems.push(String(error)));
  const open = (view) => page.goto(`${base}?theme=${theme}&locale=${locale}&view=${view}`, { waitUntil: "domcontentloaded", timeout: 60000 });
  const control = (name) => page.locator(`[data-ui2-control="${name}"]`);
  const shot = async (name) => {
    if (await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth + 1)) overflow.push(`${name}-${cell}`);
    await page.screenshot({ path: path.join(outDir, `${name}-${cell}.png`) });
    count += 1;
  };

  await open("connections");
  const row = page.locator('[data-ui2-other-install="chrome"]');
  await row.waitFor({ timeout: 60000 });
  await control("browsers").evaluate((el) => el.scrollIntoView({ block: "center" }));
  await shot("browser-other");
  await row.locator("button").first().click();
  await shot("browser-confirm");
  await page.getByRole("button", { name: /^(Register|Daftarkan) Edge$/ }).click();
  const alert = page.locator(".ui2-banner-danger");
  await alert.waitFor({ timeout: 15000 });
  await control("browsers").evaluate((el) => el.scrollIntoView({ block: "center" }));
  await shot("browser-error");

  await open("setup");
  await page.locator("#security-secret").fill(TYPED);
  await page.keyboard.press("Enter");
  await page.locator("#security-error").waitFor({ timeout: 15000 });
  await shot("setup-required");

  await open("recover");
  await page.locator("#vault-recover-open").click();
  await page.locator("#vault-recover-code").fill(TYPED);
  await page.locator("#vault-recover-password").fill(TYPED);
  await page.keyboard.press("Enter");
  await page.locator("#vault-recover-error").waitFor({ timeout: 15000 });
  await shot("recover-required");

  await open("settings");
  await control("password").click();
  await control("password-current").fill(TYPED);
  await control("password-new").fill(TYPED);
  await page.keyboard.press("Enter");
  await page.locator('[data-ui2-error="password"]').waitFor({ timeout: 15000 });
  await shot("password-required");
  await control("password-cancel").click();
  await control("backup").click();
  await control("backup-choose").waitFor({ timeout: 15000 });
  await shot("backup-choose");
  await control("backup-choose").click();
  await page.locator("[data-ui2-picked]").waitFor({ timeout: 15000 });
  await shot("backup-picked");
  if (problems.length > 0) throw new Error(`Browser errors for ${cell}: ${problems.join(" | ")}`);
  await context.close();
}

try {
  const cells = ["light", "dark"].flatMap((theme) => ["en", "id"].flatMap((locale) => viewports.map((vp) => ({ theme, locale, vp }))));
  await capture(cells.shift()); // the first page load also warms the dev server
  await Promise.all([0, 1, 2].map(async () => { for (let next = cells.shift(); next; next = cells.shift()) await capture(next); }));
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, count, overflow }));
