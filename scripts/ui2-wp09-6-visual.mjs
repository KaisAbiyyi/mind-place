// MP-R1-WP09.6: visual evidence for the Archive list and reader, the curation skill
// card in Connections, and the extension popup. Real UI2 shell and extension popup,
// mocked native/browser layers, synthetic data only.
// Output: docs/ui/evidence/mp-r1-wp09-6/.
// Usage: node scripts/ui2-wp09-6-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";
import { createTranslator, overlayLabels } from "../extension/i18n.mjs";
import { captureConversation } from "../extension/providers/chatgpt.mjs";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp09-6");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Archive preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/chats/chats.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";

    const params = new URLSearchParams(window.location.search);
    document.documentElement.setAttribute("data-theme", params.get("theme") || "light");
    const state = params.get("state") || "list";
    const hex = (n) => "src:v1:" + n.toString(16).padStart(64, "0");
    const snap = (n) => n.toString(16).padStart(64, "0");

    const canvas = document.createElement("canvas");
    canvas.width = 480; canvas.height = 200;
    const g = canvas.getContext("2d");
    g.fillStyle = "#d4d4d8"; g.fillRect(0, 0, 480, 200);
    g.fillStyle = "#71717a"; g.fillRect(24, 24, 200, 24); g.fillRect(24, 64, 340, 16); g.fillRect(24, 96, 280, 16);
    const picture = canvas.toDataURL("image/png");

    // [title, provider, chat date or null, saved, partial]
    const sample = [
      ["Trip ideas - Google Gemini", "gemini", null, "2026-12-16", true],
      ["Capture host: Rust or Go?", "chatgpt", "2026-11-09", "2026-11-09", false],
      ["K-Means clustering study notes", "chatgpt", "2026-11-02", "2026-12-15", false],
      ["Designing a calm interface", "claude", "2026-10-30", "2026-10-30", false],
      ["Weekly planning between classes and the app", "gemini", "2026-10-21", "2026-10-22", false],
      ["Old harbor sketches", "gemini", null, "2026-12-01", false],
    ];
    const summaries = sample.map(([title, provider, chat, saved, partial], i) => ({
      id: hex(i + 1), conversation_id: "synthetic-" + i, provider, title,
      source_url: "https://example.test/chat/" + i,
      ...(chat ? { conversation_date: chat + "T10:00:00Z", date_source: "provider-updated" } : {}),
      captured_at: saved + "T10:00:00Z", message_count: 4, snapshot_count: 1,
      completeness: partial ? "partial" : "complete", warnings: [],
    }));
    const first = summaries[0];
    const message = (i, role, text, extra = {}) => ({ id: "m" + i, role, text, format: "markdown", attachments: [], ...extra });
    const messages = [
      message(1, "user", "You said\\n\\nShow me the harbor at dusk and a short plan for the visit."),
      message(2, "assistant", "Gemini said\\nHere is a calm two-hour plan.\\n\\n- Start at the old pier\\n- Walk the sea wall before sunset\\n\\nThe picture below is how the harbor usually looks.", {
        attachments: [
          { id: "a1", name: "layout.png", mime_type: "image/png", asset_path: "assets/layout.png", caption: "A synthetic sketch of the pier" },
          { id: "a2", name: "harbor.jpg", mime_type: "image/jpeg", source_url: "https://images.example.test/harbor.jpg", alt: "Harbor at dusk" },
          { id: "a3", name: "tide-table.pdf", mime_type: "application/pdf", unavailable_reason: "not downloaded" },
        ],
      }),
    ];
    const latest = {
      summary: first, snapshot_id: snap(1),
      capture: {
        schema_version: 1, provider: "gemini", conversation_id: first.conversation_id, source_url: "https://gemini.google.com/app/synthetic",
        title: first.title, captured_at: first.captured_at, capture_method: "manual-dom", completeness: "partial", warnings: [], messages,
      },
    };
    const invoke = async (command) => {
      switch (command) {
        case "list_conversations": return summaries;
        case "read_conversation": return latest;
        case "list_snapshots": return [{ snapshot_id: snap(1), captured_at: first.captured_at, message_count: 2, completeness: "partial" }];
        case "get_asset": return { mime_type: "image/png", data_url: picture };
        case "get_setup": return { registered_browsers: ["chrome"] };
        case "get_local_mcp_status": return { running: true };
        case "list_local_mcp_clients": return [];
        case "list_hosted_tunnel_status": return undefined;
        default: throw new Error("MP_PREVIEW_UNSUPPORTED");
      }
    };
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent(state === "connections" ? "/connections" : "/archive");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "archive-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__archive.html") {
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

/** A minimal stand-in for the browser APIs the popup reads. No tab, page or account is touched. */
function popupChrome(locale) {
  window.chrome = {
    i18n: { getUILanguage: () => locale },
    runtime: {
      sendMessage: async (message) => {
        if (message.type === "auto-saving-state") {
          return { providers: { chatgpt: true, claude: false, gemini: true }, statusByProvider: { chatgpt: { state: "saved", messageCount: 12 }, gemini: { state: "locked" } } };
        }
        return { job: null };
      },
    },
    permissions: { request: async () => true },
    storage: { onChanged: { addListener() {} } },
    tabs: { query: async () => [] },
    scripting: {},
  };
}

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
const origin = `http://127.0.0.1:${port}`;
const base = `${origin}/__archive.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
const written = [];
const popupHeights = [];
try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      for (const vp of viewports) {
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, reducedMotion: "reduce" });
        const page = await context.newPage();
        const shot = async (name, fullPage = false) => {
          const file = `${name}-${theme}-${locale}-${vp.name}.png`;
          await page.screenshot({ path: path.join(outDir, file), fullPage });
          written.push(file);
        };
        await page.goto(`${base}?theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector("button.ui2-list-row", { timeout: 120000 });
        await shot("archive");
        await page.locator("button.ui2-list-row", { hasText: "Trip ideas" }).click();
        await page.waitForSelector("img.ui2-chats-image", { timeout: 30000 });
        await shot("chat", true);
        await page.goto(`${base}?theme=${theme}&locale=${locale}&state=connections`, { waitUntil: "domcontentloaded" });
        await page.reload({ waitUntil: "domcontentloaded" });
        const skill = page.locator('[data-ui2-skill="antigravity"]');
        await skill.waitFor({ timeout: 120000 });
        await skill.scrollIntoViewIfNeeded();
        await shot("connections-skill");
        await context.close();
      }
      // The popup has one fixed width; the browser caps its height at 600 px.
      const context = await browser.newContext({ viewport: { width: 360, height: 600 }, colorScheme: theme, reducedMotion: "reduce" });
      const page = await context.newPage();
      await page.addInitScript(popupChrome, locale === "id" ? "id" : "en-US");
      await page.goto(`${origin}/extension/popup.html`, { waitUntil: "load" });
      await page.waitForSelector("#auto-status-gemini[data-tone]", { timeout: 60000 });
      popupHeights.push(await page.evaluate(() => ({ width: document.documentElement.scrollWidth, height: document.documentElement.scrollHeight })));
      const file = `popup-${theme}-${locale}.png`;
      await page.screenshot({ path: path.join(outDir, file), fullPage: true });
      written.push(file);
      await context.close();
      // The on-page panel, injected into a synthetic page. The request is answered
      // here and everything else is refused: nothing reaches the real site.
      const site = await browser.newContext({ viewport: { width: 1024, height: 720 }, colorScheme: theme, reducedMotion: "reduce" });
      const tab = await site.newPage();
      const chatUrl = "https://chatgpt.com/c/11111111-2222-4333-8444-555555555555";
      await tab.route("**/*", (route) => route.request().url() === chatUrl
        ? route.fulfill({ contentType: "text/html", body: `<!doctype html><title>Synthetic chat</title><body style="background:${theme === "dark" ? "#212121" : "#fff"}"><main>
<div data-message-author-role="user" data-message-id="m1">A synthetic question about a harbor visit.</div>
<div data-message-author-role="assistant" data-message-id="m2">A synthetic answer.</div></main>` })
        : route.abort());
      await tab.goto(chatUrl, { waitUntil: "domcontentloaded" });
      const t = createTranslator({ i18n: { getUILanguage: () => (locale === "id" ? "id" : "en-US") } });
      tab.evaluate(captureConversation, { loadHistory: true, operationId: "visual", settleMs: 10000, maxDurationMs: 60000, labels: overlayLabels(t) }).catch(() => {});
      const panel = tab.locator("[data-mind-place-capture]");
      await panel.locator('[role="status"]:not(:empty)').waitFor({ timeout: 30000 });
      const panelFile = `panel-${theme}-${locale}.png`;
      await panel.screenshot({ path: path.join(outDir, panelFile) });
      written.push(panelFile);
      await site.close();
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, files: written.length, popupHeights }, null, 2));
