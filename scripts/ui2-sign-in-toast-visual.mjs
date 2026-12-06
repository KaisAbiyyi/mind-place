// Evidence for the shell's floating sign-in toast and the fixed sidebar
// (MP-R1-WP08 gate L feedback). Synthetic data only: one fake waiting sign-in.
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.join(rootDir, "docs", "ui", "evidence", "mp-ui2", "sign-in-toast");

const HTML = `<!doctype html>
<html lang="en" data-theme="light" data-density="comfortable">
<head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" />
<style>html,body{margin:0;height:100%}</style></head>
<body><div id="app" style="height:100%"></div>
<script type="module">
  import { createI18nController } from "/src/ui2/i18n/index.ts";
  import { mountUi2Shell, ensureUi2Styles } from "/src/ui2/shell/entry.ts";
  await ensureUi2Styles();
  const params = new URLSearchParams(location.search);
  document.documentElement.dataset.theme = params.get("theme") || "light";
  const i18n = createI18nController({ initialLocale: params.get("locale") || "en" });
  const invoke = async (command) => {
    if (command === "get_cloud_gateway_status") return { running: true, address: null, waiting: 1, changes: 1 };
    if (command === "list_cloud_sign_ins") return [{ id: "synthetic", client_name: "Work Gemini" }];
    throw new Error("unexpected " + command);
  };
  location.hash = "#ui2=%2Fmemory";
  window.__shell = mountUi2Shell(document.getElementById("app"), { i18n, onLock() {}, watchSignIns: invoke });
  // Tall page content, so scrolling can be checked.
  const main = document.querySelector(".ui2-shell-view");
  for (let i = 0; i < 40; i += 1) {
    const p = document.createElement("p");
    p.className = "ui2-lead";
    p.textContent = "Line " + (i + 1);
    main.append(p);
  }
</script></body></html>`;

const entryPlugin = {
  name: "ui2-sign-in-toast-virtual-entry",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if (req.url?.split("?")[0] !== "/__ui2-toast.html") return next();
      const html = await server.transformIndexHtml(req.url, HTML);
      res.statusCode = 200;
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      res.end(html);
    });
  },
};

async function main() {
  fs.mkdirSync(outDir, { recursive: true });
  const server = await createServer({ root: rootDir, server: { host: "127.0.0.1", port: 0 }, plugins: [entryPlugin], logLevel: "silent" });
  await server.listen();
  const url = `http://127.0.0.1:${server.httpServer.address().port}/__ui2-toast.html`;
  // UI2_PW_CHANNEL=msedge (or chrome) uses an installed browser instead of the Playwright download.
  const browser = await chromium.launch({ headless: true, ...(process.env.UI2_PW_CHANNEL ? { channel: process.env.UI2_PW_CHANNEL } : {}) });
  const results = [];
  try {
    const viewports = [
      { name: "wide", width: 1280, height: 840 },
      { name: "laptop", width: 1024, height: 768 },
      { name: "narrow", width: 760, height: 768 },
    ];
    for (const theme of ["light", "dark"]) {
      for (const locale of ["en", "id"]) {
        for (const viewport of viewports) {
          const ctx = await browser.newContext({ viewport });
          const page = await ctx.newPage();
          const errors = [];
          page.on("pageerror", (error) => errors.push(error.message));
          await page.goto(`${url}?theme=${theme}&locale=${locale}`, { waitUntil: "networkidle" });
          await page.waitForSelector('[data-ui2-toast="sign-in"]:not([hidden])');
          // Scroll the page content as far as it goes.
          await page.evaluate(() => {
            const column = document.querySelector(".ui2-shell-main-column");
            column.scrollTop = column.scrollHeight;
            window.scrollTo(0, document.body.scrollHeight);
          });
          const audit = await page.evaluate(() => {
            const rect = (selector) => document.querySelector(selector)?.getBoundingClientRect();
            const toast = rect('[data-ui2-toast="sign-in"]');
            const sidebar = rect(".ui2-shell-sidebar");
            const topbar = rect(".ui2-shell-topbar");
            const column = document.querySelector(".ui2-shell-main-column");
            return {
              documentScrolls: document.scrollingElement.scrollHeight > window.innerHeight + 1,
              columnScrolled: column.scrollTop > 0,
              sidebarTop: sidebar ? Math.round(sidebar.top) : null,
              topbarTop: Math.round(topbar.top),
              toastInView: toast.top >= 0 && toast.bottom <= window.innerHeight && toast.left >= 0 && toast.right <= window.innerWidth,
              toastText: document.querySelector('[data-ui2-toast="sign-in"]').textContent,
              toastBorder: getComputedStyle(document.querySelector('[data-ui2-toast="sign-in"]')).borderTopWidth,
              overflowPx: Math.max(0, document.documentElement.scrollWidth - window.innerWidth),
            };
          });
          const tag = `${theme}/${locale}/${viewport.name}`;
          assert.deepEqual(errors, [], `browser errors ${tag}`);
          assert.equal(audit.documentScrolls, false, `only the content column scrolls ${tag}`);
          assert.equal(audit.columnScrolled, true, `content column scrolled ${tag}`);
          if (viewport.name !== "narrow") assert.equal(audit.sidebarTop, 0, `sidebar stays put ${tag}`);
          assert.equal(audit.topbarTop, 0, `top bar stays put ${tag}`);
          assert.equal(audit.toastInView, true, `toast visible without scrolling back ${tag}`);
          assert.equal(audit.overflowPx, 0, `horizontal overflow ${tag}`);
          assert.equal(audit.toastText, locale === "id" ? "Work Gemini menunggu izinmu · Tinjau" : "Work Gemini is waiting for you to allow it · Review");
          assert.equal(audit.toastBorder, "0px", `no native button border ${tag}`);
          const filename = `toast-${theme}-${locale}-${viewport.name}.png`;
          await page.screenshot({ path: path.join(outDir, filename) });
          results.push({ filename, theme, locale, viewport: viewport.name, audit });
          if (theme === "light" && locale === "en" && viewport.name === "wide") {
            await page.locator('[data-ui2-toast="sign-in"]').click();
            assert.equal(await page.evaluate(() => location.hash), "#ui2=%2Fconnections", "toast opens Connections");
            assert.equal(await page.locator('[data-ui2-toast="sign-in"]').isHidden(), true, "toast hides on Connections");
          }
          await ctx.close();
        }
      }
    }
  } finally {
    await browser.close();
    await server.close();
  }
  fs.writeFileSync(path.join(outDir, "audit.json"), JSON.stringify(results, null, 2) + "\n");
  console.log(`UI2 sign-in toast visual PASS (${results.length} screenshots) -> ${path.relative(rootDir, outDir)}`);
}

main().catch((error) => {
  console.error(error);
  process.exitCode = 1;
});
