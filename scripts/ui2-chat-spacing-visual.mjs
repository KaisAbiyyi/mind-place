// MP-R1-WP09.7.1: checks the space between blocks in the chat reader, and takes the
// before and after screenshots. Real UI2 shell and styles in a real browser; mocked
// native calls and invented text only.
// Usage: node scripts/ui2-chat-spacing-visual.mjs [outDir] [--before=<old chats.css>]
//   (CHROMIUM_PATH or UI2_PW_CHANNEL=msedge optional)
// The current styles must pass every spacing check. The old styles given with --before
// are measured and photographed as "before", and must fail, or the check proves nothing.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const args = process.argv.slice(2);
const beforeCss = args.find((arg) => arg.startsWith("--before="))?.slice("--before=".length);
const outArg = args.find((arg) => !arg.startsWith("--"));
const outDir = outArg ? path.resolve(outArg) : path.join(rootDir, "docs", "ui", "evidence", "mp-r1-wp09-7-1");

const ANSWER = [
  "A balcony garden works best when you start small. Pick a few easy plants first.",
  "Watch how the light moves for a day. Most herbs want about six hours of it.",
  "## What to plant",
  "These three forgive most mistakes:",
  "- Mint, in its own pot\n- Chives\n- Basil\n  - Keep it warm\n  - Pinch the tops\n- Parsley",
  "Water in the morning, in this order:",
  "1. Check the soil with a finger.\n2. Water slowly.\n3. Empty the saucer.",
  "A simple note to keep by the door:",
  "```text\nMon  water\nThu  water, turn pots\n```",
  "> Yellow leaves usually mean too much water, not too little.",
  "### When it gets cold",
  "Move the pots inside before the first frost.",
  "| Plant | Light |\n| --- | --- |\n| Mint | Half shade |\n| Basil | Full sun |",
  "That is enough for the first season.",
].join("\n\n");
const QUESTION = "How do I start a balcony garden?\nI only have:\n- two pots\n- a sunny corner";

const pageHtml = (css) => `<!DOCTYPE html>
<html lang="en" data-theme="light" data-density="comfortable">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width, initial-scale=1.0" />
  <title>Chat spacing preview</title>
  <link rel="stylesheet" href="/src/ui2/ui-kit/tokens.css" />
  <link rel="stylesheet" href="/src/ui2/ui-kit/primitives.css" />
  <link rel="stylesheet" href="/src/ui2/shell/shell.css" />
  <style>${css}</style>
</head>
<body>
  <div id="root"></div>
  <script type="module">
    import { createI18nController } from "/src/ui2/i18n/index.ts";
    import { createUi2Preferences } from "/src/ui2/shell/preferences.ts";
    import { mountUi2Shell } from "/src/ui2/shell/shell.ts";
    import { createUi2Pages } from "/src/ui2/shell/pages.ts";
    const params = new URLSearchParams(window.location.search);
    const storage = { getItem: () => null, setItem: () => {} };
    const preferences = createUi2Preferences({ storage });
    preferences.set({ theme: params.get("theme") });
    const summary = {
      id: "src:v1:" + "1".padStart(64, "0"), conversation_id: "synthetic-garden", provider: "chatgpt", title: "Balcony garden basics",
      source_url: "https://chatgpt.com/c/11111111-2222-4333-8444-555555555555", conversation_date: "2026-12-20T09:00:00Z",
      date_source: "provider-updated", captured_at: "2026-12-20T09:05:00Z", message_count: 2, snapshot_count: 1, completeness: "complete", warnings: [],
    };
    const snapshot = "2".padStart(64, "0");
    const invoke = async (command) => {
      switch (command) {
        case "list_conversations": return [summary];
        case "list_snapshots": return [{ snapshot_id: snapshot, captured_at: summary.captured_at, message_count: 2, completeness: "complete" }];
        case "read_conversation": return { summary, snapshot_id: snapshot, capture: {
          schema_version: 1, provider: "chatgpt", conversation_id: summary.conversation_id, source_url: summary.source_url, title: summary.title,
          captured_at: summary.captured_at, capture_method: "manual-dom", completeness: "complete", warnings: [],
          messages: [
            { id: "m1", role: "user", format: "plain", text: ${JSON.stringify(QUESTION)}, attachments: [] },
            { id: "m2", role: "assistant", format: "markdown", text: ${JSON.stringify(ANSWER)}, attachments: [] },
          ],
        } };
        default: throw new Error("MP_PREVIEW_UNSUPPORTED:" + command);
      }
    };
    window.location.hash = "#ui2=" + encodeURIComponent("/archive");
    mountUi2Shell(document.getElementById("root"), {
      onLock: () => {}, preferences,
      i18n: createI18nController({ initialLocale: params.get("locale"), storage }),
      pages: createUi2Pages({ invoke, clipboard: { writeText: async () => {} } }),
    });
  </script>
</body>
</html>`;

const styles = { after: fs.readFileSync(path.join(rootDir, "src/ui2/chats/chats.css"), "utf8") };
if (beforeCss) styles.before = fs.readFileSync(path.resolve(beforeCss), "utf8");

/** Runs in the page: real distances between the boxes the browser laid out. */
function measure() {
  const token = (name) => parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name));
  const answer = document.querySelector(".ui2-chats-ai .ui2-chats-content");
  const bubble = document.querySelector(".ui2-chats-user");
  const box = (element) => element.getBoundingClientRect();
  const gap = (above, below) => Math.round((box(below).top - box(above).bottom) * 100) / 100;
  const blocks = [...answer.children];
  const at = (selector, nth = 0) => answer.querySelectorAll(`:scope > ${selector}`)[nth];
  const rows = [];
  const add = (name, actual, expected) => rows.push({ name, actual, expected, ok: Math.abs(actual - expected) < 0.6 });
  add("two paragraphs", gap(blocks[0], blocks[1]), token("--s3"));
  for (const [name, element] of [["bulleted list", at("ul")], ["numbered list", at("ol")], ["code", at("pre")], ["quote", at("blockquote")], ["table", at("table")]]) {
    add(`above the ${name}`, gap(element.previousElementSibling, element), token("--s3"));
  }
  add("below the bulleted list", gap(at("ul"), at("ul").nextElementSibling), token("--s3"));
  add("below the table", gap(at("table"), at("table").nextElementSibling), token("--s3"));
  for (const heading of [at("h2"), at("h3")]) {
    add(`above ${heading.localName}`, gap(heading.previousElementSibling, heading), token("--s4"));
    add(`below ${heading.localName}`, gap(heading, heading.nextElementSibling), token("--s2"));
  }
  const items = [...at("ul").children];
  add("between list items", gap(items[0], items[1]), token("--s1"));
  const nested = items[2].querySelector("ul");
  const line = document.createRange();
  line.selectNodeContents(items[2].firstChild);
  const lineHeight = parseFloat(getComputedStyle(items[2]).lineHeight);
  add("between an item and its nested list", Math.round((box(nested).top - box(items[2]).top - lineHeight) * 100) / 100, token("--s1"));
  add("between nested items", gap(nested.children[0], nested.children[1]), token("--s1"));
  add("above the first block", Math.round((box(blocks[0]).top - box(answer).top) * 100) / 100, 0);
  add("below the last block", Math.round((box(answer).bottom - box(blocks.at(-1)).bottom) * 100) / 100, 0);
  const plain = bubble.querySelector(".message-plain");
  const style = getComputedStyle(bubble);
  add("bubble, below the text", Math.round((box(bubble).bottom - parseFloat(style.paddingBottom) - box(plain).bottom) * 100) / 100, 0);
  add("bubble, lines kept as typed", Math.round(box(plain).height / parseFloat(getComputedStyle(plain).lineHeight)), 4);
  return rows;
}

fs.mkdirSync(outDir, { recursive: true });
const server = await createServer({
  root: rootDir,
  plugins: [{
    name: "chat-spacing-preview",
    configureServer(vite) {
      vite.middlewares.use(async (req, res, next) => {
        const url = new URL(req.url || "/", "http://127.0.0.1");
        if (url.pathname !== "/__chat-spacing.html") return next();
        res.setHeader("Content-Type", "text/html; charset=utf-8");
        res.end(await vite.transformIndexHtml(req.url, pageHtml(styles[url.searchParams.get("styles")])));
      });
    },
  }],
  server: { host: "127.0.0.1", port: 0, strictPort: false, watch: null, hmr: false },
  optimizeDeps: { entries: [], noDiscovery: true },
  logLevel: "error",
});
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}/__chat-spacing.html`;
const browser = await chromium.launch({
  headless: true,
  ...(process.env.CHROMIUM_PATH ? { executablePath: process.env.CHROMIUM_PATH } : {}),
  ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}),
});
const failures = [];
const report = {};
let written = 0;
try {
  for (const label of Object.keys(styles)) {
    for (const theme of ["light", "dark"]) {
      for (const locale of label === "before" ? ["en"] : ["en", "id"]) {
        // Tall windows: the shell scrolls inside itself, so a normal height would cut the sample off.
        for (const [size, width, height] of [["wide", 1440, 1240], ["laptop", 1024, 1240], ["narrow", 390, 1400]]) {
          if (label === "before" && size === "laptop") continue;
          const context = await browser.newContext({ viewport: { width, height }, colorScheme: theme, reducedMotion: "reduce" });
          const page = await context.newPage();
          await page.goto(`${base}?styles=${label}&theme=${theme}&locale=${locale}`, { waitUntil: "domcontentloaded", timeout: 60000 });
          await page.locator("button.ui2-list-row", { hasText: "Balcony garden basics" }).click();
          await page.waitForSelector(".ui2-chats-content table");
          await page.evaluate(() => document.fonts.ready);
          const rows = await page.evaluate(measure);
          report[label] ??= rows;
          for (const row of rows) if (!row.ok) failures.push({ label, theme, locale, size, ...row });
          await page.screenshot({ path: path.join(outDir, `chat-spacing-${label}-${theme}-${locale}-${size}.png`), fullPage: true });
          written += 1;
          await context.close();
        }
      }
    }
  }
} finally {
  await browser.close();
  await server.close();
}
for (const [label, rows] of Object.entries(report)) {
  console.log(`${label} (light, en, wide)`);
  for (const row of rows) console.log(`  ${row.ok ? "ok  " : "FAIL"} ${row.name}: ${row.actual} px, expected ${row.expected} px`);
}
const broken = failures.filter((row) => row.label === "after");
for (const row of broken) console.error(`FAIL ${row.theme}/${row.locale}/${row.size} ${row.name}: ${row.actual} px, expected ${row.expected} px`);
if (broken.length > 0) process.exitCode = 1;
if (beforeCss && !failures.some((row) => row.label === "before" && row.name === "two paragraphs")) {
  console.error("FAIL the old styles pass the paragraph check, so the check proves nothing");
  process.exitCode = 1;
}
console.log(JSON.stringify({ outDir, screenshots: written }));
