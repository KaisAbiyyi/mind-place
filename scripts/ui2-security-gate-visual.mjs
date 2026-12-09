// Visual evidence for the UI2 security gate (lock screen, first-run setup,
// offline recovery, recovery-code ceremony, lock not confirmed, wrong secret).
// Renders the real gate module with a synthetic invoke; no vault, no secrets.
// Usage: node scripts/ui2-security-gate-visual.mjs
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import assert from "node:assert/strict";
import { chromium } from "@playwright/test";
import { createServer } from "vite";

const rootDir = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const outDir = path.join(rootDir, "docs", "ui", "evidence", "mp-ui2-security-gate");

const HTML = `<!doctype html>
<html lang="en">
<head><meta charset="utf-8" /><meta name="viewport" content="width=device-width,initial-scale=1" /></head>
<body><div id="app"></div>
<script type="module">
  // Same CSS load order as the real main.ts (before unlock).
  import "/src/base.css";
  import "/src/ui2/ui-kit/tokens.css";
  import "/src/ui2/ui-kit/primitives.css";
  import "/src/ui2/security/gate.css";
  import { mountSecurityGate, renderGateLockUnconfirmed } from "/src/security.ts";
  import { createI18nController } from "/src/ui2/i18n/index.ts";
  const params = new URLSearchParams(location.search);
  document.documentElement.dataset.theme = params.get("theme") || "light";
  const i18n = createI18nController({ initialLocale: params.get("locale") || "en" });
  const state = params.get("state") || "unlock";
  const root = document.getElementById("app");
  const base = { configured: true, locked: true, epoch: 0, retry_after_ms: 0 };
  const status = state === "setup" || state === "vault" ? { ...base, configured: false }
    : state === "recovery" ? { ...base, vault_mode: "encrypted" } : base;
  const invoke = async (command) => {
    if (command === "get_security_status") return status;
    if (command === "unlock_security") throw new Error("MP_SECURITY_INVALID_CREDENTIALS");
    if (command === "initialize_security") throw new Error("MP_VAULT_PROVISION_REQUIRED");
    if (command === "begin_vault_setup") return "SYNTH-ETIC0-CODE1-ONLY2-DEMO3-TEST4";
    throw new Error("unexpected " + command);
  };
  if (state === "unconfirmed") {
    renderGateLockUnconfirmed(root, { i18n, onRetry() {} });
  } else {
    await mountSecurityGate({ root, invoke, i18n, onUnlocked() {} });
    if (state === "recovery") document.getElementById("vault-recover-open").click();
    if (state === "wrong" || state === "vault") {
      const secret = "synthetic-secret";
      document.getElementById("security-secret").value = secret;
      document.getElementById("security-secret-confirm").value = secret;
      document.getElementById("security-form").requestSubmit();
    }
  }
  window.__ready = true;
</script></body></html>`;

const entryPlugin = {
  name: "ui2-gate-virtual-entry",
  configureServer(server) {
    server.middlewares.use(async (req, res, next) => {
      if (req.url?.split("?")[0] !== "/__ui2-gate.html") return next();
      const html = await server.transformIndexHtml(req.url, HTML);
      res.statusCode = 200;
      res.setHeader("Content-Type", "text/html; charset=utf-8");
      res.end(html);
    });
  },
};

async function audit(page) {
  return page.evaluate(() => {
    const parse = (c) => {
      const m = /^rgba?\(\s*([\d.]+)\s*,\s*([\d.]+)\s*,\s*([\d.]+)/i.exec(c || "");
      return m ? [Number(m[1]), Number(m[2]), Number(m[3])] : null;
    };
    const lum = (rgb) => {
      const ch = (v) => { const c = v / 255; return c <= 0.03928 ? c / 12.92 : Math.pow((c + 0.055) / 1.055, 2.4); };
      return 0.2126 * ch(rgb[0]) + 0.7152 * ch(rgb[1]) + 0.0722 * ch(rgb[2]);
    };
    const contrast = (el) => {
      if (!el) return null;
      const fg = parse(getComputedStyle(el).color);
      let node = el;
      let bg = null;
      while (node && !bg) {
        const c = getComputedStyle(node).backgroundColor;
        if (c && !/rgba\(0, 0, 0, 0\)|transparent/.test(c)) bg = parse(c);
        node = node.parentElement;
      }
      bg = bg || [255, 255, 255];
      const [a, b] = [lum(fg), lum(bg)].sort((x, y) => y - x);
      return Math.round(((a + 0.05) / (b + 0.05)) * 100) / 100;
    };
    const text = document.body.innerText;
    return {
      overflowPx: Math.max(0, document.documentElement.scrollWidth - window.innerWidth),
      technicalStringVisible: /\b(?:MP|E)_[A-Z0-9_]{3,}\b|sha256:|rev_[0-9a-f]{3,}/.test(text),
      lang: document.documentElement.lang,
      headingContrast: contrast(document.querySelector("h1")),
      leadContrast: contrast(document.querySelector(".ui2-gate-lead")),
      errorContrast: contrast([...document.querySelectorAll(".ui2-gate-error")].find((e) => !e.hidden) || null),
      focused: document.activeElement?.id || document.activeElement?.tagName || null,
    };
  });
}

async function main() {
  fs.mkdirSync(outDir, { recursive: true });
  const server = await createServer({ root: rootDir, server: { host: "127.0.0.1", port: 0 }, plugins: [entryPlugin], logLevel: "silent" });
  await server.listen();
  const url = `http://127.0.0.1:${server.httpServer.address().port}/__ui2-gate.html`;
  // GATE_VISUAL_CHANNEL=msedge|chrome uses an installed browser instead of the Playwright download.
  const browser = await chromium.launch({ headless: true, ...(process.env.GATE_VISUAL_CHANNEL ? { channel: process.env.GATE_VISUAL_CHANNEL } : {}) });
  const matrix = [];
  const viewports = [
    { name: "wide", width: 1280, height: 840 },
    { name: "laptop", width: 1024, height: 768 },
    { name: "narrow", width: 400, height: 760 },
  ];
  const states = ["unlock", "setup", "wrong", "recovery", "vault", "unconfirmed"];
  try {
    for (const state of states) {
      for (const theme of ["light", "dark"]) {
        for (const locale of ["en", "id"]) {
          // Full width matrix for the guided lock screen; laptop for the gap states.
          for (const viewport of state === "unlock" ? viewports : viewports.slice(1, 2)) {
            const ctx = await browser.newContext({ viewport });
            const page = await ctx.newPage();
            const errors = [];
            page.on("pageerror", (error) => errors.push(error.message));
            await page.goto(`${url}?theme=${theme}&locale=${locale}&state=${state}`, { waitUntil: "networkidle" });
            await page.waitForFunction(() => window.__ready === true);
            await page.waitForTimeout(50);
            const result = await audit(page);
            const label = `${state}/${theme}/${locale}/${viewport.name}`;
            assert.deepEqual(errors, [], `browser errors ${label}`);
            assert.equal(result.overflowPx, 0, `horizontal overflow ${label}`);
            assert.equal(result.technicalStringVisible, false, `technical string ${label}`);
            assert.equal(result.lang, locale, `document language ${label}`);
            assert.ok(result.headingContrast >= 4.5, `heading contrast ${label}: ${result.headingContrast}`);
            if (result.leadContrast !== null) assert.ok(result.leadContrast >= 4.5, `lead contrast ${label}: ${result.leadContrast}`);
            if (result.errorContrast !== null) assert.ok(result.errorContrast >= 4.5, `error contrast ${label}: ${result.errorContrast}`);
            const filename = `gate-${state}-${theme}-${locale}-${viewport.name}.png`;
            await page.screenshot({ path: path.join(outDir, filename), fullPage: true });
            matrix.push({ filename, state, theme, locale, viewport: viewport.name, audit: result });
            await ctx.close();
          }
        }
      }
    }
  } finally {
    await browser.close();
    await server.close();
  }
  fs.writeFileSync(path.join(outDir, "audit.json"), `${JSON.stringify({ generatedBy: "scripts/ui2-security-gate-visual.mjs", screenshots: matrix }, null, 2)}\n`);
  console.log(`UI2 security gate visual evidence: ${matrix.length} screenshots, all checks passed -> ${path.relative(rootDir, outDir)}`);
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
