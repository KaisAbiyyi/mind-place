// MP-R1-WP05A Part B: visual evidence for Connections (B1) and Package Review
// (B2), rendered inside the real UI2 shell (real tokens, primitives, shell CSS)
// with a mocked native layer and synthetic data.
// Output: docs/ui/evidence/mp-r1-wp05a/.
// Usage: node scripts/ui2-wp05a-visual.mjs [outDir]  (CHROMIUM_PATH optional)
// `--held-back` renders only the held-back suggestions states, into
// docs/ui/evidence/curation-held-back/ unless outDir is given.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const heldBackOnly = process.argv.includes("--held-back");
const outArg = process.argv.slice(2).find((arg) => !arg.startsWith("--"));
const outDir = outArg
  ? path.resolve(outArg)
  : path.join(rootDir, "docs", "ui", "evidence", heldBackOnly ? "curation-held-back" : "mp-r1-wp05a");

const PAGE_HTML = `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>WP05A Part B preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <link rel="stylesheet" href="/src/ui2/connections/connections.css" />
  <link rel="stylesheet" href="/src/ui2/constellation/constellation.css" />
  <style>
    /* Preview harness only: expand shell scroll container so fullPage screenshots capture below-the-fold sections. */
    .ui2-shell { height: auto !important; min-height: 100vh; overflow: visible !important; }
    .ui2-shell-main, .ui2-shell-content, .ui2-shell-body { height: auto !important; overflow: visible !important; }
  </style>
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";

    const params = new URLSearchParams(window.location.search);
    document.documentElement.setAttribute("data-theme", params.get("theme") || "light");
    const route = params.get("route") || "/connections";
    const variant = params.get("variant") || "new";

    const hex = (n) => "src:v1:" + n.toString(16).padStart(64, "0");
    const SRC_1 = hex(1);
    const SRC_2 = hex(2);
    const SRC_3 = hex(3);

    const clients = [
      { id: "client:v1:1", display_name: "Claude Code", state: "enabled", policy_revision: 2 },
      { id: "client:v1:2", display_name: "Antigravity", state: "enabled", policy_revision: 1 },
      { id: "client:v1:tunnel", display_name: "Mind Place hosted tunnel (ephemeral read-only)", state: "enabled", policy_revision: 1 },
      { id: "client:v1:old", display_name: "Old experiment", state: "revoked", policy_revision: 4 },
    ];
    const remoteClients = [
      { id: "client:v1:cloud:1", display_name: "Claude web", class: "claude", mode: "confidential", state: "enabled", paused: false, facts: null },
    ];
    const granted = { "client:v1:tunnel": [], "client:v1:cloud:1": [SRC_1] };

    const item = (item_ref, change, kind, title, extra = {}) => ({
      item_ref, change, kind, title, summary: null, rel: null, other_title: null, evidence_count: 2, confidence: 0.9, reasons: [], ...extra,
    });

    let removedSecond = variant === "withheld";
    const isExisting = variant === "existing";
    const isZero = variant === "zero";
    const isConflict = variant === "conflict";
    const isAllForgotten = variant === "all-forgotten";
    const isChatsError = variant === "chats-error";
    const isRefreshError = variant === "refresh-error";
    let reviewCallCount = 0;

    const packageChats = [
      { source_id: SRC_1, provider: "chatgpt", title: "Annual tax deductions checklist", captured_at: "2026-12-01T10:00:00Z" },
      { source_id: SRC_2, provider: "claude", title: "Personal grocery receipts", captured_at: "2026-12-03T14:20:00Z" },
      { source_id: SRC_3, provider: "gemini", title: "Home office invoices 2026", captured_at: "2026-12-05T09:15:00Z" },
    ];

    function buildReview() {
      if (variant === "held-back-all") {
        return {
          generation_id: "gen:held-back-all",
          topic_slug: "sibambo",
          topic_name: "Sibambo",
          asserted_by: "model",
          created_at_ms: 1796650800000,
          total: 2,
          counts: { new: 0, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
          conflict_count: 0,
          exception_total: 0,
          withheld: 2,
          held_back: 2,
          exceptions: [],
          exceptions_truncated: false,
          sample: [],
          can_publish: false,
          staged_by_display_name: "Claude Code",
          topic_is_new: false,
          is_package: false,
          package_members: [],
        };
      }
      if (isAllForgotten) {
        return {
          generation_id: "gen:pkg-all-forgotten",
          topic_slug: "sibambo",
          topic_name: "Sibambo",
          asserted_by: "model",
          created_at_ms: 1796650800000,
          total: 1,
          counts: { new: 0, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
          conflict_count: 0,
          exception_total: 0,
          withheld: 1,
          exceptions: [],
          exceptions_truncated: false,
          sample: [],
          can_publish: true,
          staged_by_display_name: "Claude Code",
          topic_is_new: false,
          is_package: true,
          package_members: [],
        };
      }
      if (isZero) {
        return {
          generation_id: "gen:pkg-zero",
          topic_slug: "garden-plan",
          topic_name: "Garden plan",
          asserted_by: "model",
          created_at_ms: 1796650800000,
          total: 0,
          counts: { new: 0, changed: 0, replaced: 0, removed: 0, linked: 0, unlinked: 0 },
          conflict_count: 0,
          exception_total: 0,
          withheld: 0,
          exceptions: [],
          exceptions_truncated: false,
          sample: [],
          can_publish: true,
          staged_by_display_name: "Claude Code",
          topic_is_new: true,
          is_package: true,
          package_members: [
            { source_id: SRC_1, removed: false },
            { source_id: SRC_3, removed: false },
          ],
        };
      }
      return {
        generation_id: "gen:pkg-demo",
        topic_slug: isExisting ? "sibambo" : "tax-2026",
        topic_name: isExisting ? "Sibambo" : "Tax 2026",
        asserted_by: "model",
        created_at_ms: 1796650800000,
        total: 6,
        counts: { new: removedSecond || variant === "held-back" ? 3 : 5, changed: 0, replaced: 0, removed: 0, linked: 1, unlinked: 0 },
        conflict_count: 0,
        exception_total: 1,
        withheld: removedSecond || variant === "held-back" ? 2 : 0,
        held_back: variant === "held-back" ? 2 : 0,
        exceptions: [
          item("s:1", "new", "question", "Confirm deadline for quarterly filing", { reasons: ["low_confidence"], confidence: 0.35 }),
        ],
        exceptions_truncated: false,
        sample: [
          item("s:2", "new", "fact", "Keep equipment receipts for five years"),
          item("s:3", "linked", null, "Keep equipment receipts for five years", { rel: "about", other_title: "Home office deductions" }),
        ],
        can_publish: true,
        staged_by_display_name: "Claude Code",
        topic_is_new: !isExisting,
        is_package: true,
        package_members: [
          { source_id: SRC_1, removed: false },
          { source_id: SRC_2, removed: removedSecond },
          { source_id: SRC_3, removed: false },
        ],
      };
    }

    const invoke = async (command, args = {}) => {
      switch (command) {
        case "get_local_mcp_status": return { running: true, endpoint: "x" };
        case "list_local_mcp_clients": return clients;
        case "list_local_mcp_client_sources": return granted[args.clientId] || [];
        case "get_hosted_tunnel_status": return { running: false, tunnel_id: null, connection_verified: false };
        case "get_cloud_gateway_status": return { running: false, address: null, waiting: 0, changes: 0 };
        case "check_cloud_gateway_setup": return { ready: true, problem: null, address: "https://example.ts.net" };
        case "list_cloud_clients": return remoteClients;
        case "list_cloud_sign_ins": return [];
        case "get_setup": return { registered_browsers: ["chrome"] };
        case "read_constellation":
          return {
            topics: [{ slug: "sibambo", name: "Sibambo", is_project: true, node_count: 1 }],
            topics_truncated: false,
            nodes: [{ key: "sibambo/decision/rust-port", topic_slug: "sibambo", topic_name: "Sibambo", kind: "decision", title: "Port the BOM engine to Rust", summary: "Chosen over patching.", status: "active", degree: 1 }],
            edges: [],
            truncated: false,
            store_empty: false,
          };
        case "list_staged_generations":
          return [{
            generation_id: isAllForgotten ? "gen:pkg-all-forgotten" : (isZero ? "gen:pkg-zero" : "gen:pkg-demo"),
            topic_slug: (isExisting || isAllForgotten) ? "sibambo" : "tax-2026",
            topic_name: isZero ? "Garden plan" : ((isExisting || isAllForgotten) ? "Sibambo" : "Tax 2026"),
            asserted_by: "model",
            created_at_ms: 1796650800000,
            item_count: isZero ? 0 : (isAllForgotten ? 1 : 6),
            staged_by_display_name: "Claude Code",
            topic_is_new: !(isExisting || isAllForgotten),
          }];
        case "review_staged_generation":
          reviewCallCount += 1;
          if (isRefreshError && reviewCallCount > 1) {
            throw new Error("MP_STATE_BUSY");
          }
          return buildReview();
        case "resolve_staged_package_chats":
          if (isChatsError) {
            throw new Error("MP_PRIVACY_REQUIRES_VAULT");
          }
          return packageChats;
        case "remove_package_member":
          if (args.sourceId === SRC_2) removedSecond = true;
          return { withheld_ops: 2 };
        case "publish_staged_generation":
          if (isConflict) throw new Error("MP_TOPIC_SLUG_CONFLICT:a topic with this name already exists");
          return { items_applied: 4 };
        case "reject_staged_generation":
          return undefined;
        default:
          return undefined;
      }
    };

    const i18n = createI18nController({
      initialLocale: params.get("locale") || "en",
      storage: { getItem: () => null, setItem: () => {} },
    });
    window.location.hash = "#ui2=" + encodeURIComponent(route);
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {},
      i18n,
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
    const wantedTheme = params.get("theme") || "light";
    document.documentElement.setAttribute("data-theme", wantedTheme);
    document.querySelector(".ui2-root")?.setAttribute("data-theme", wantedTheme);
  </script>
</body>
</html>`;

const previewPlugin = {
  name: "wp05a-preview",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if ((req.url || "").split("?")[0] === "/__wp05a.html") {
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
const base = `http://127.0.0.1:${port}/__wp05a.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
});
const written = [];
const shot = async (page, file) => {
  await page.screenshot({ path: path.join(outDir, file), fullPage: true });
  written.push(file);
};

async function openPage(context, query) {
  const page = await context.newPage();
  const problems = [];
  page.on("pageerror", (error) => problems.push(String(error)));
  page.on("console", (message) => {
    if (message.type() === "error" && !message.location().url.endsWith("/favicon.ico")) {
      problems.push(message.text());
    }
  });
  await page.goto(`${base}?${query}`, { waitUntil: "domcontentloaded", timeout: 120000 });
  return { page, problems };
}

try {
  for (const theme of ["light", "dark"]) {
    for (const locale of ["en", "id"]) {
      if (heldBackOnly) {
        for (const vp of viewports) {
          for (const variant of ["held-back", "held-back-all"]) {
            const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme });
            const { page, problems } = await openPage(context, `route=/constellation&variant=${variant}&theme=${theme}&locale=${locale}`);
            await page.getByRole("button", { name: /^(Review|Tinjau)$/ }).click();
            await page.waitForSelector(".ui2-banner-warn", { timeout: 30000 });
            await shot(page, `${variant}-${theme}-${locale}-${vp.name}.png`);
            if (problems.length > 0) throw new Error(`${variant} errors ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
            await context.close();
          }
        }
        continue;
      }
      for (const vp of viewports) {
        // B1: Connections (local apps read all chats; hosted tunnel stays default deny).
        {
          const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme });
          const { page, problems } = await openPage(context, `route=/connections&theme=${theme}&locale=${locale}`);
          await page.waitForSelector(".ui2-conn-app .ui2-tag", { timeout: 60000 });
          await shot(page, `connections-${theme}-${locale}-${vp.name}.png`);
          if (problems.length > 0) throw new Error(`Connections errors ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
          await context.close();
        }
        // B2: Package review (new topic, app name + time, chats with remove, summaries).
        {
          const context = await browser.newContext({ viewport: { width: vp.width, height: vp.height }, colorScheme: theme });
          const { page, problems } = await openPage(context, `route=/constellation&variant=new&theme=${theme}&locale=${locale}`);
          await page.getByRole("button", { name: /^(Review|Tinjau)$/ }).click();
          await page.waitForSelector(".ui2-review-member", { timeout: 30000 });
          await shot(page, `package-review-${theme}-${locale}-${vp.name}.png`);
          if (problems.length > 0) throw new Error(`Package review errors ${theme}/${locale}/${vp.name}: ${problems.join(" | ")}`);
          await context.close();
        }
      }

      // Focused state shots at laptop width for Gaps 3, 4, 5, MP_TOPIC_SLUG_CONFLICT,
      // and the review-finding remediation states (all-forgotten, chats-error, refresh-error).
      for (const variant of ["withheld", "existing", "zero", "conflict", "all-forgotten", "chats-error", "refresh-error"]) {
        const context = await browser.newContext({ viewport: { width: 1024, height: 720 }, colorScheme: theme });
        const { page, problems } = await openPage(context, `route=/constellation&variant=${variant}&theme=${theme}&locale=${locale}`);
        await page.getByRole("button", { name: /^(Review|Tinjau)$/ }).click();
        if (variant === "all-forgotten") {
          await page.waitForSelector('[data-ui2-control="review-chats-heading"]', { timeout: 30000 });
          await page.waitForSelector(".ui2-banner-warn", { timeout: 15000 });
        } else if (variant === "chats-error") {
          await page.waitForSelector(".ui2-banner-danger", { timeout: 30000 });
        } else {
          await page.waitForSelector(".ui2-review-member", { timeout: 30000 });
          if (variant === "conflict") {
            await page.getByRole("button", { name: /^(Publish package|Terbitkan paket)$/ }).click();
            await page.waitForSelector(".ui2-banner-danger", { timeout: 15000 });
          } else if (variant === "refresh-error") {
            const secondRow = page.locator(".ui2-review-member").nth(1);
            await secondRow.locator(".ui2-inline-confirm > button").click();
            await secondRow.locator(".ui2-inline-confirm-box button").last().click();
            await page.waitForSelector(".ui2-banner-warn", { timeout: 15000 });
          }
        }
        await shot(page, `package-${variant}-${theme}-${locale}-laptop.png`);
        if (problems.length > 0) throw new Error(`Package ${variant} errors ${theme}/${locale}: ${problems.join(" | ")}`);
        await context.close();
      }
    }
  }
} finally {
  await browser.close();
  await server.close();
}
console.log(JSON.stringify({ outDir, count: written.length, files: written }, null, 2));
