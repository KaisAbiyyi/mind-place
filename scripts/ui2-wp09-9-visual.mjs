// MP-R1-WP09.9: visual evidence for web-app default access with a private list
// (MP-ADR-018 Amendment 2). Real UI2 shell over mocked native calls, synthetic
// data only. Output: docs/ui/evidence/mp-r1-wp09-9/.
// Usage: node scripts/ui2-wp09-9-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2] ? path.resolve(process.argv[2]) : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp09-9");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>WP09.9 preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
  <link rel="stylesheet" href="/src/ui2/chats/chats.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    import { createUi2Preferences } from "/src/ui2/shell/preferences.ts";

    const params = new URLSearchParams(window.location.search);
    const theme = params.get("theme") || "light";
    const screen = params.get("screen") || "connections";
    document.documentElement.setAttribute("data-theme", theme);
    const storage = { getItem: () => null, setItem: () => {} };
    const preferences = createUi2Preferences({ storage });
    preferences.set({ theme: theme === "dark" ? "dark" : "light" });
    const hex = (n) => n.toString(16).padStart(64, "0");
    const chats = ["Weekly planning for the launch", "Notes on backup and restore design", "Trip ideas for December", "Budget review"]
      .map((title, i) => ({ source_id: "src:v1:" + hex(i + 1), title, provider: ["chatgpt", "claude", "gemini", "chatgpt"][i], captured_at: "2026-10-1" + i + "T10:00:00Z", private: i === 3 }));
    const app = (n, name, cls) => ({ id: "client:v1:cloud:" + n, display_name: name, class: cls, mode: "confidential", state: "enabled", paused: false, facts: null });
    const apps = [app(1, "Claude on the web", "claude"), app(2, "Gemini at work", "gemini_app")];
    const confirmed = new Set(["client:v1:cloud:1"]);
    const summary = {
      id: hex(1), conversation_id: "synthetic", provider: "claude", title: "Budget review",
      source_url: "https://claude.ai/chat/11111111-2222-4333-8444-555555555555",
      conversation_date: "2026-12-20T09:00:00Z", date_source: "provider-updated",
      captured_at: "2026-12-20T09:05:00Z", message_count: 2, snapshot_count: 1, completeness: "complete", warnings: [],
    };
    const conversation = { summary, snapshot_id: hex(2), capture: {
      schema_version: 1, provider: "claude", conversation_id: summary.conversation_id, source_url: summary.source_url,
      title: summary.title, captured_at: summary.captured_at, capture_method: "manual-dom", completeness: "complete", warnings: [],
      messages: [
        { id: "m1", role: "user", format: "plain", text: "Draft a simple monthly budget.", attachments: [] },
        { id: "m2", role: "assistant", format: "plain", text: "Here is a short synthetic example with three lines.", attachments: [] },
      ] } };
    const invoke = async (command, args = {}) => {
      switch (command) {
        case "get_local_mcp_status": return { running: true, endpoint: "x" };
        case "list_local_mcp_clients": return [];
        case "list_local_mcp_client_sources": return args.clientId === "client:v1:cloud:2" ? [chats[0].source_id] : [];
        case "get_hosted_tunnel_status": return { running: false, tunnel_id: null, connection_verified: false };
        case "get_setup": return { registered_browsers: ["chrome"] };
        case "check_cloud_gateway_setup": return { ready: true, problem: null, address: "https://laptop.example-tailnet.ts.net/mcp" };
        case "get_cloud_gateway_status": return { running: true, address: "https://laptop.example-tailnet.ts.net/mcp", waiting: 0 };
        case "list_cloud_sign_ins": return [];
        case "list_cloud_clients": return apps;
        case "get_web_sharing": return { confirmed: args.clientIds.filter((id) => confirmed.has(id)), private: 1 };
        case "list_web_sharing_chats": return { total: chats.length, private: 1, rows: chats };
        case "list_conversations": return [summary];
        case "read_conversation": return conversation;
        case "list_snapshots": return [{ snapshot_id: hex(2), captured_at: summary.captured_at, message_count: 2, completeness: "complete" }];
        case "get_chat_private": return true;
        default: return undefined;
      }
    };
    const i18n = createI18nController({ initialLocale: params.get("locale") || "en", storage });
    window.location.hash = "#ui2=" + encodeURIComponent(screen === "info" ? "/archive" : "/connections");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {}, i18n, preferences,
      pages: createUi2Pages({ invoke, preferences, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "wp099-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__wp099.html") {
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

async function show(page, screen) {
  if (screen === "info") {
    await page.locator("button.ui2-list-row").first().click();
    await page.getByRole("button", { name: /^(Info)$/ }).click();
    await page.locator("[data-ui2-web-private]").scrollIntoViewIfNeeded();
    return;
  }
  const summary = page.locator("summary", { hasText: /let Claude|Claude dan Gemini/ });
  await summary.waitFor({ timeout: 60000 });
  await summary.click();
  await page.getByRole("button", { name: /^(Change private chats|Ubah obrolan privat)$/ }).waitFor({ timeout: 15000 });
  if (screen === "connections") {
    await page.getByRole("button", { name: /^(Change private chats|Ubah obrolan privat)$/ }).evaluate((el) => el.scrollIntoView({ block: "center" }));
    return;
  }
  await page.getByRole("button", { name: /^(Finish setup|Selesaikan penyiapan)$/ }).click();
  await page.locator(".ui2-dialog [role=switch]").first().waitFor({ timeout: 15000 });
  if (screen === "setup") return;
  await page.locator(".ui2-dialog [role=switch]").nth(1).click();
  await page.getByRole("button", { name: /^(Review changes|Tinjau perubahan)$/ }).click();
}

fs.mkdirSync(outDir, { recursive: true });
const server = await createServer({
  root: rootDir,
  plugins: [previewPlugin],
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: true },
  logLevel: "error",
});
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}/__wp099.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
let count = 0;
try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) {
        for (const screen of ["connections", "setup", "review", "info"]) {
          const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height } });
          const page = await context.newPage();
          const problems = [];
          page.on("pageerror", (error) => problems.push(String(error)));
          await page.goto(`${base}?theme=${theme}&locale=${locale}&screen=${screen}`, { waitUntil: "domcontentloaded", timeout: 120000 });
          await show(page, screen);
          await page.screenshot({ path: path.join(outDir, `${screen}-${theme}-${locale}-${vp.name}.png`) });
          if (problems.length > 0) throw new Error(`Browser errors for ${screen}/${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
          count += 1;
          await context.close();
        }
      }
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(`${count} screenshots in ${outDir}`);
