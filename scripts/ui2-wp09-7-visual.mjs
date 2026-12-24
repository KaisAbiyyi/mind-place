// MP-R1-WP09.7: visual evidence for Constellation named links & aside evidence,
// unified Memory list/detail, improved Chat reader typography, and unlock folder-permission error.
// Real UI2 shell and gate over mocked native calls, synthetic data only.
// Output: docs/ui/evidence/mp-r1-wp09-7/.
// Usage: node scripts/ui2-wp09-7-visual.mjs [outDir]  (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = process.argv[2]
  ? path.resolve(process.argv[2])
  : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp09-7");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>WP09.7 preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/chats/chats.css" />
  <link rel="stylesheet" href="/src/ui2/constellation/constellation.css" />
  <link rel="stylesheet" href="/src/ui2/memory/memory.css" />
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
    document.documentElement.setAttribute("data-theme", theme);
    const screen = params.get("screen") || "constellation";
    const storage = { getItem: () => null, setItem: () => {} };
    const preferences = createUi2Preferences({ storage });
    preferences.set({ theme: theme === "dark" ? "dark" : "light" });
    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage,
    });

    const hex = (n) => n.toString(16).padStart(64, "0");
    const chatId = "src:v1:" + hex(1);

    const topics = [
      { slug: "pour-over", name: "V60 Pour-over", is_project: false, node_count: 3 },
      { slug: "mind-place", name: "Mind Place", is_project: true, node_count: 1 },
    ];
    const graph = {
      topics,
      topics_truncated: false,
      nodes: [
        { key: "pour-over/decision/ratio", topic_slug: "pour-over", topic_name: "V60 Pour-over", kind: "decision", title: "1:16 brew ratio", summary: "15 g coffee to 240 ml water at 93 C.", status: "active", degree: 2 },
        { key: "pour-over/fact/bloom", topic_slug: "pour-over", topic_name: "V60 Pour-over", kind: "fact", title: "45-second bloom", summary: "Start with 45 ml water to degas light roasts.", status: "active", degree: 1 },
        { key: "pour-over/concept/grind", topic_slug: "pour-over", topic_name: "V60 Pour-over", kind: "concept", title: "Medium-fine grind", summary: "Target a 2:45 to 3:00 total drawdown.", status: "superseded", degree: 1 },
        { key: "mind-place/decision/rust", topic_slug: "mind-place", topic_name: "Mind Place", kind: "decision", title: "Keep capture host in Rust", summary: "Predictable memory use and single native binary.", status: "active", degree: 0 },
      ],
      edges: [
        { from_key: "pour-over/decision/ratio", rel: "depends_on", to_key: "pour-over/fact/bloom" },
        { from_key: "pour-over/decision/ratio", rel: "supersedes", to_key: "pour-over/concept/grind" },
      ],
      truncated: false,
      store_empty: false,
    };
    const memoryList = {
      topics,
      topics_truncated: false,
      items: graph.nodes.map((n, i) => ({
        key: n.key,
        topic_slug: n.topic_slug,
        topic_name: n.topic_name,
        kind: n.kind,
        title: n.title,
        summary: n.summary,
        status: n.status,
        confidence: i === 0 ? 0.92 : 0.72,
        updated_at_ms: Date.UTC(2026, 11, 20 - i, 10),
      })),
      total: graph.nodes.length,
      truncated: false,
      store_empty: false,
    };
    const detail = {
      key: "pour-over/decision/ratio",
      topic_slug: "pour-over",
      topic_name: "V60 Pour-over",
      kind: "decision",
      title: "1:16 brew ratio",
      summary: "15 g coffee to 240 ml water at 93 C.",
      body: "Produces a clean cup with light-roast washed beans without over-extracting the tail end.",
      attrs: { dose_grams: 15, water_ml: 240, kettle_temp: "93 C", rinsed_filter: true },
      aliases: ["standard V60 recipe", "15:240 ratio"],
      status: "active",
      confidence: 0.92,
      asserted_by: "model",
      supersedes: { key: "pour-over/concept/grind", title: "Medium-fine grind", status: "superseded" },
      superseded_by: null,
      relations: [
        {
          rel: "depends_on",
          outgoing: true,
          other: { key: "pour-over/fact/bloom", title: "45-second bloom", status: "active" },
          evidence: { source_count: 1, passage_count: 1, quotes: ["For the 15:240 brew, bloom with 45 ml for 45 seconds before the second pour."] },
        },
        {
          rel: "related_to",
          outgoing: false,
          other: { key: "pour-over/concept/grind", title: "Medium-fine grind", status: "superseded" },
          evidence: { source_count: 0, passage_count: 0, quotes: [] },
        },
      ],
      relations_truncated: false,
      revisions: [
        { rev: 2, op: "patch", summary: "Confirmed 93 C water temperature.", recorded_at_ms: Date.UTC(2026, 11, 20, 10), asserted_by: "model", is_current: true },
        { rev: 1, op: "upsert", summary: "Initial 1:16 brew note.", recorded_at_ms: Date.UTC(2026, 11, 18, 9), asserted_by: "model", is_current: false },
      ],
      evidence: { source_count: 2, passage_count: 3, quotes: ["15 g coffee to 240 ml water at 93 C gave the cleanest cup."] },
      updated_at_ms: Date.UTC(2026, 11, 20, 10),
      current_rev: 2,
      model_id: "claude-haiku-5.5",
    };
    const chatsBehind = [
      { id: chatId, provider: "chatgpt", title: "Dialing in light-roast V60", captured_at: "2026-12-20T09:00:00Z", message_count: 6, evidence_kind: "cited" },
    ];
    const summary = {
      id: chatId, conversation_id: "synthetic-v60", provider: "chatgpt", title: "Dialing in light-roast V60",
      source_url: "https://chatgpt.com/c/11111111-2222-4333-8444-555555555555",
      conversation_date: "2026-12-20T09:00:00Z", date_source: "provider-updated",
      captured_at: "2026-12-20T09:05:00Z", message_count: 2, snapshot_count: 1, completeness: "complete", warnings: [],
    };
    const conversation = {
      summary,
      snapshot_id: hex(2),
      capture: {
        schema_version: 1, provider: "chatgpt", conversation_id: summary.conversation_id, source_url: summary.source_url,
        title: summary.title, captured_at: summary.captured_at, capture_method: "manual-dom", completeness: "complete", warnings: [],
        messages: [
          { id: "m1", role: "user", format: "plain", text: "Can you summarise my V60 recipe?\\nKeep each step numbered\\n- include water temp\\n- include bloom timing", attachments: [] },
          {
            id: "m2", role: "assistant", format: "markdown", attachments: [],
            text: [
              "## V60 Brew Plan",
              "",
              "Use a **1:16 ratio** with water at \`93 C\`.",
              "",
              "1. Rinse the paper filter and preheat the dripper.",
              "2. Add 15 g coffee and bloom with 45 ml for 45 seconds.",
              "   - Swirl gently once to wet dry pockets.",
              "3. Pour in two slow pulses to reach 240 ml.",
              "",
              "| Stage | Target | Time |",
              "| --- | --- | --- |",
              "| Bloom | 45 ml | 0:45 |",
              "| First pulse | 150 ml | 1:35 |",
              "| Final pour | 240 ml | 2:50 |",
              "",
              "> If the cup tastes hollow, go two clicks finer on the grinder.",
            ].join("\\n"),
          },
        ],
      },
    };

    const invoke = async (command) => {
      switch (command) {
        case "read_constellation": return graph;
        case "read_constellation_node": return detail;
        case "list_staged_generations": return [];
        case "list_curated_memories": return memoryList;
        case "resolve_curated_node_chats": return chatsBehind;
        case "list_conversations": return [summary];
        case "read_conversation": return conversation;
        case "list_snapshots": return [{ snapshot_id: hex(2), captured_at: summary.captured_at, message_count: 2, completeness: "complete" }];
        case "get_security_status": return { configured: true, locked: true, epoch: 0, retry_after_ms: 0, vault_mode: "encrypted" };
        case "unlock_security": throw new Error("MP_VAULT_IPC_OWNER_DACL_FAILED");
        default: throw new Error("MP_PREVIEW_UNSUPPORTED:" + command);
      }
    };

    const root = document.getElementById("root");
    if (screen === "gate") {
      await mountSecurityGate({ root, invoke, onUnlocked: () => {}, i18n });
      const input = root.querySelector("#security-secret");
      input.value = "synthetic-passphrase";
      root.querySelector("#security-form").dispatchEvent(new Event("submit", { bubbles: true, cancelable: true }));
    } else {
      const target = screen === "memory" ? "/memory" : screen === "chat" ? "/archive" : "/constellation";
      window.location.hash = "#ui2=" + encodeURIComponent(target);
      mountUi2Shell(root, {
        onLock: () => {},
        i18n,
        preferences,
        pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
      });
    }
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "wp09-7-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__wp097.html") {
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
const base = `http://127.0.0.1:${port}/__wp097.html`;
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
        const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme, reducedMotion: "reduce" });
        const page = await context.newPage();
        const shot = async (name, fullPage = true) => {
          const file = `${name}-${theme}-${locale}-${vp.name}.png`;
          await page.screenshot({ path: path.join(outDir, file), fullPage });
          written.push(file);
        };

        // 1. Constellation map + open item aside with named links & link evidence
        await page.goto(`${base}?theme=${theme}&locale=${locale}&screen=constellation`, { waitUntil: "domcontentloaded", timeout: 180000 });
        if (vp.name === "narrow") {
          await page.waitForSelector("button.ui2-list-row", { timeout: 60000 });
          await page.locator("button.ui2-list-row", { hasText: "1:16 brew ratio" }).click();
        } else {
          await page.waitForSelector(".ui2-constellation-node", { timeout: 60000 });
          await page.locator(".ui2-constellation-node", { hasText: "1:16 brew ratio" }).click();
        }
        await page.waitForSelector(".ui2-constellation-rel-evidence", { timeout: 30000 });
        await shot("constellation-aside");

        // 2. Unified Memory list & full Memory detail
        await page.goto(`${base}?theme=${theme}&locale=${locale}&screen=memory`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector("button.ui2-mem-row", { timeout: 60000 });
        await shot("memory-list", false);
        await page.locator("button.ui2-mem-row", { hasText: "1:16 brew ratio" }).click();
        await page.waitForSelector(".ui2-mem-detail .ui2-constellation-rel-evidence", { timeout: 30000 });
        await shot("memory-detail");

        // 3. Chat reader with formatted Markdown & plain multiline user message
        await page.goto(`${base}?theme=${theme}&locale=${locale}&screen=chat`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector("button.ui2-list-row", { timeout: 60000 });
        await page.locator("button.ui2-list-row", { hasText: "Dialing in light-roast V60" }).click();
        await page.waitForSelector(".ui2-chats-content table", { timeout: 30000 });
        await shot("chat-reader");

        // 4. Security gate folder permission error
        await page.goto(`${base}?theme=${theme}&locale=${locale}&screen=gate`, { waitUntil: "domcontentloaded", timeout: 180000 });
        await page.waitForSelector("#security-error:not([hidden])", { timeout: 30000 });
        await shot("gate-folder", false);

        await context.close();
      }
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, files: written.length }, null, 2));
