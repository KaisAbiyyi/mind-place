// MP-R1-WP09.8: visual evidence for the screens changed by the audit fixes.
// Real UI2 shell and gate over mocked native calls, synthetic data only. It also
// measures the contrast of the faint text (--fg-3) on every surface that uses it
// and fails below 4.5 (owner decision O5).
// Output: docs/ui/evidence/mp-r1-wp09-8/.
// Usage: node scripts/ui2-wp09-8-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2] ? path.resolve(process.argv[2]) : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp09-8");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>WP09.8 preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
  <link rel="stylesheet" href="/src/ui2/constellation/constellation.css" />
  <link rel="stylesheet" href="/src/ui2/memory/memory.css" />
  <link rel="stylesheet" href="/src/ui2/settings/settings.css" />
  <link rel="stylesheet" href="/src/ui2/home/home.css" />
  <link rel="stylesheet" href="/src/ui2/search/search.css" />
  <link rel="stylesheet" href="/src/ui2/chats/chats.css" />
  <link rel="stylesheet" href="/src/ui2/security/gate.css" />
  <link rel="stylesheet" href="/node_modules/katex/dist/katex.min.css" />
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
    const hex = (n) => n.toString(16).padStart(64, "0");
    const chatId = hex(1);
    const names = ["V60 Pour-over", "Mind Place", "Thesis", "Home lab", "Bike repair", "Tax 2026", "Indonesian history", "Photography", "Sourdough", "Job search", "Garden", "Chess openings", "Travel to Japan"];
    const topics = names.map((name, n) => ({ slug: "topic-" + n, name, is_project: n === 1, node_count: 3 }));
    const items = ["1:16 brew ratio", "45-second bloom", "Medium-fine grind"].map((title, n) => ({
      key: "topic-0/fact/" + n, topic_slug: "topic-0", topic_name: names[0], kind: n ? "fact" : "decision", title,
      summary: ["15 g coffee to 240 ml water at 93 C.", "Start with 45 ml water.", "Target a 3:00 drawdown."][n],
      status: "active", confidence: 0.9, degree: 1, updated_at_ms: Date.UTC(2026, 11, 20 - n, 10),
    }));
    const summary = {
      id: chatId, conversation_id: "synthetic", provider: "claude", title: "Lens equation and a budget",
      source_url: "https://claude.ai/chat/11111111-2222-4333-8444-555555555555",
      conversation_date: "2026-12-20T09:00:00Z", date_source: "provider-updated",
      captured_at: "2026-12-20T09:05:00Z", message_count: 2, snapshot_count: 1, completeness: "complete", warnings: [],
    };
    const conversation = { summary, snapshot_id: hex(2), capture: {
      schema_version: 1, provider: "claude", conversation_id: summary.conversation_id, source_url: summary.source_url,
      title: summary.title, captured_at: summary.captured_at, capture_method: "manual-dom", completeness: "complete", warnings: [],
      messages: [
        { id: "m1", role: "user", format: "plain", text: "Explain the thin lens equation. The kit costs $5 and the stand is $10.", attachments: [] },
        { id: "m2", role: "assistant", format: "markdown", attachments: [], text: [
          "The **thin lens equation** links three distances:", "", "$$\\\\frac{1}{f} = \\\\frac{1}{d_o} + \\\\frac{1}{d_i}$$", "",
          "Here $f$ is the focal length, and $d_o$ and $d_i$ are the two distances.", "",
          "Together the parts cost $5 plus $10, so $15 in total."].join("\\n") },
      ] } };
    const invoke = async (command, args = {}) => {
      switch (command) {
        case "get_security_status": return { configured: true, locked: screen === "gate", epoch: 1, retry_after_ms: 0, vault_mode: "encrypted" };
        case "get_archive_index_stats": return { sources: 512, revisions: 900, chunks: 20000, generation: 3, update: screen === "settings-attention" ? "attention" : screen === "settings-updating" ? "updating" : "ready" };
        case "get_storage_use": return { archive: 1240000000, search: 84400000, cache: 79800000 };
        case "get_vault_state_migration_status": return { current_version: 12, target_version: 12, migration_required: false };
        case "get_local_mcp_status": return { running: true };
        case "get_hosted_tunnel_status": return { running: false, tunnel_id: null, connection_verified: false, packaged: false };
        case "read_constellation": return { topics, topics_truncated: false, nodes: items, edges: [{ from_key: items[0].key, rel: "depends_on", to_key: items[1].key }], truncated: false, store_empty: false };
        case "list_curated_memories": return { topics, topics_truncated: false, items, total: items.length, truncated: false, store_empty: false };
        case "list_staged_generations": return [];
        case "list_conversations": return [summary];
        case "read_conversation": return conversation;
        case "list_snapshots": return [{ snapshot_id: hex(2), captured_at: summary.captured_at, message_count: 2, completeness: "complete" }];
        case "get_setup": return { registered_browsers: ["chrome"] };
        case "list_local_mcp_clients": return [];
        default: throw new Error("MP_PREVIEW_UNSUPPORTED:" + command);
      }
    };
    const root = document.getElementById("root");
    if (screen === "gate") {
      await mountSecurityGate({ root, invoke, onUnlocked: () => {}, i18n });
    } else {
      const target = { memory: "/memory", map: "/constellation", chat: "/home", connections: "/connections" }[screen] || "/settings";
      window.location.hash = "#ui2=" + encodeURIComponent(target);
      mountUi2Shell(root, { onLock: () => {}, i18n, preferences, search: invoke, pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }) });
    }
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "wp09-8-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] !== "/__wp098.html") { next(); return; }
      const html = await server.transformIndexHtml(req.url, PAGE_HTML);
      res.statusCode = 200;
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      res.end(html);
    });
  },
};

/** Contrast of every visible text that uses --fg-3 against what is behind it. */
function measureFaintText() {
  const parse = (value) => (value.match(/[\d.]+/g) || []).map(Number);
  const probe = document.createElement("span");
  probe.style.color = "var(--fg-3)";
  document.body.append(probe);
  const faint = getComputedStyle(probe).color;
  probe.remove();
  const light = ([r, g, b]) => [r, g, b].map((c) => c / 255).map((c) => (c <= 0.03928 ? c / 12.92 : ((c + 0.055) / 1.055) ** 2.4))
    .reduce((sum, c, i) => sum + c * [0.2126, 0.7152, 0.0722][i], 0);
  const out = {};
  const ratio = (one, two) => {
    const [a, b] = [light(parse(one)), light(parse(two))].sort((x, y) => y - x);
    return Math.round(((a + 0.05) / (b + 0.05)) * 100) / 100;
  };
  // Every surface colour, also where no faint text is on screen right now.
  for (const token of ["--bg", "--surface", "--sunken"]) {
    const patch = document.createElement("span");
    patch.style.backgroundColor = `var(${token})`;
    document.body.append(patch);
    out[token] = ratio(faint, getComputedStyle(patch).backgroundColor);
    patch.remove();
  }
  for (const el of document.querySelectorAll("body *")) {
    const style = getComputedStyle(el);
    if (style.color !== faint || !el.getClientRects().length) continue;
    if (![...el.childNodes].some((n) => n.nodeType === 3 && n.textContent.trim())) continue;
    let back = el;
    let color = [255, 255, 255];
    while (back) {
      const c = parse(getComputedStyle(back).backgroundColor);
      if (c.length === 3 || c[3] === 1) { color = c; break; }
      back = back.parentElement;
    }
    out[`${el.className || el.tagName} on rgb(${color.slice(0, 3).join(",")})`] = ratio(faint, `rgb(${color.slice(0, 3).join(",")})`);
  }
  return out;
}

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
  optimizeDeps: { entries: [], noDiscovery: false, include: ["dompurify", "marked", "katex", "katex/contrib/auto-render"] },
  logLevel: "error",
});
await server.listen();
const { port } = server.httpServer.address();
const base = `http://127.0.0.1:${port}/__wp098.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
let written = 0;
const contrast = {};

async function capture(theme, locale, vp) {
  const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme, reducedMotion: "reduce" });
  const page = await context.newPage();
  const open = (screen) => page.goto(`${base}?theme=${theme}&locale=${locale}&screen=${screen}`, { waitUntil: "domcontentloaded", timeout: 180000 });
  const shot = async (name, fullPage = true) => {
    await page.screenshot({ path: path.join(outDir, `${name}-${theme}-${locale}-${vp.name}.png`), fullPage });
    written += 1;
    Object.assign((contrast[theme] ??= {}), await page.evaluate(measureFaintText));
  };
  for (const screen of ["settings", "settings-attention", "settings-updating"]) {
    await open(screen);
    await page.waitForSelector('[data-ui2-control="clear-cache"]:not([disabled])', { timeout: 60000 });
    if (screen === "settings") await shot(screen, false);
    // The shell scrolls inside, so bring the Storage card into view.
    await page.locator('[data-ui2-control="clear-cache"]').evaluate((el) => el.scrollIntoView({ block: "center" }));
    await shot(screen === "settings" ? "settings-storage" : screen, false);
  }
  for (const screen of ["memory", "map"]) {
    await open(screen);
    await page.waitForSelector("[data-ui2-topics-more]", { timeout: 60000 });
    await shot(`${screen}-topics`, false);
    await page.locator("[data-ui2-topics-more]").click();
    await shot(`${screen}-topics-all`, false);
  }
  // Home opens the chat itself.
  await open("chat");
  await page.locator('[data-ui2-section="chats"] button.ui2-list-row').click();
  await page.waitForSelector(".katex", { timeout: 60000 });
  await shot("chat-formulas");
  await open("connections");
  await page.waitForSelector(".ui2-settings-row, .ui2-card", { timeout: 60000 });
  await page.waitForTimeout(300);
  // The hosted card used to be the last one.
  await page.evaluate(() => {
    for (const el of document.querySelectorAll("*")) if (el.scrollHeight > el.clientHeight + 1) el.scrollTop = el.scrollHeight;
  });
  await shot("connections-no-helper", false);
  await open("gate");
  await page.waitForSelector("#security-form", { timeout: 60000 });
  await shot("gate", false);
  await context.close();
}

try {
  for (const theme of ["light", "dark"]) {
    // Three windows at a time.
    const jobs = ["en", "id"].flatMap((locale) => viewports.map((vp) => [locale, vp]));
    for (let i = 0; i < jobs.length; i += 3) await Promise.all(jobs.slice(i, i + 3).map(([locale, vp]) => capture(theme, locale, vp)));
  }
} finally {
  await browser.close();
  await server.close();
}
const low = Object.entries(contrast).flatMap(([theme, rows]) => Object.entries(rows).filter(([, value]) => value < 4.5).map((row) => [theme, ...row]));
console.log(JSON.stringify({ outDir, files: written, contrast, low }, null, 2));
if (low.length > 0) process.exitCode = 1;
