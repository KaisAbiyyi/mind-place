// Visual smoke of the real UI2 Settings page inside the production app shell at
// multiple viewports (Edge on Windows). Since the MP-UI2-12 hard cutover UI2 is
// the only interface; this keeps the native "Visual Settings scroll and footer
// regression" step checking scroll reachability and the sticky top bar.
// This uses a synthetic native invoke surface, never an owner's archive or browser profile.
import assert from 'node:assert/strict';
import { chromium, expect } from '@playwright/test';
import { createLogger, createServer } from 'vite';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { resolve, join } from 'node:path';

const viewports = [[1180, 820], [1180, 600], [800, 520], [590, 410], [390, 700], [360, 520]];
const outputRoot = resolve(process.env.MP_SETTINGS_EVIDENCE_DIR || 'outputs/settings-render');
await mkdir(outputRoot, { recursive: true });
const output = await mkdtemp(join(outputRoot, 'run-'));
// Each invocation keeps its own cache and evidence; never erase another run's
// Vite state or turn an unrelated scan/launch failure into a product PASS.
const cacheDir = await mkdtemp(join(output, 'vite-cache-'));
const serverLog = [];
const logger = createLogger('info');
for (const level of ['info', 'warn', 'error']) {
  const original = logger[level].bind(logger);
  logger[level] = (message, options) => {
    serverLog.push({ level, message: String(message) });
    original(message, options);
  };
}
const vite = await createServer({ cacheDir, optimizeDeps: { force: true }, server: { host: '127.0.0.1', port: 14476, strictPort: true }, customLogger: logger });
let browser, context, failure;
let stage = 'server';
const errors = [], consoleErrors = [], requestFailures = [], results = [];
try {
  await vite.listen();
  stage = 'browser-launch';
  // Use the installed Edge, without opening or taking over the user's browser profile.
  browser = await chromium.launch({ headless: true, timeout: 15000, executablePath: process.platform === 'win32'
    ? 'C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe'
    : process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH });
  context = await browser.newContext();
  await context.tracing.start({ screenshots: true, snapshots: true, sources: true });
  const page = await context.newPage();
  page.on('pageerror', (error) => errors.push(error.message));
  page.on('console', (message) => { if (message.type() === 'error') consoleErrors.push(message.text()); });
  page.on('requestfailed', (request) => requestFailures.push({ url: request.url(), error: request.failure()?.errorText }));
  for (const [width, height] of viewports) {
    console.log(`Checking Settings at ${width}x${height}`);
    await page.setViewportSize({ width, height });
    stage = `navigation-${width}x${height}`;
    await page.goto('http://127.0.0.1:14476/');
    stage = `settings-${width}x${height}`;
    await page.waitForTimeout(100);
    await page.evaluate(async () => {
      // index.html already loaded main.ts and its CSS; replace its (non-Tauri)
      // fail-closed screen with the real application on a synthetic invoke.
      const { mountApplication } = await import('/src/app.ts');
      document.body.innerHTML = '<div id="app"></div>';
      const root = document.querySelector('#app');
      const invoke = async (command) => {
        if (command === 'get_security_status') return { configured: true, locked: false, epoch: 1, retry_after_ms: 0, vault_mode: 'legacy' };
        if (command === 'list_conversations' || command === 'list_document_roots' || command === 'list_local_mcp_clients' || command === 'list_memory_inspection') return [];
        if (command === 'refresh_archive_index') return {};
        if (command === 'get_local_mcp_status') return { running: false, endpoint: '' };
        if (command === 'get_cloud_gateway_status') return { running: false, waiting: false };
        if (command === 'get_setup') return {
          archive_path: 'D:\MindPlace\archive', extension_path: 'D:\extension', host_path: 'D:\native-host.exe',
          extension_id: 'synthetic-extension', native_host_name: 'host', platform: 'Windows',
          registered_browsers: [], legacy_available: false,
        };
        // Anything else fails like an unavailable native command; pages must handle it.
        throw new Error('MP_SYNTHETIC_UNAVAILABLE:' + command);
      };
      await mountApplication({ root, invoke, clipboard: { writeText: async () => {} } });
    });
    await expect(page.locator('.ui2-shell')).toBeVisible();
    // Route straight to Settings; the narrow layouts hide the sidebar behind a menu.
    await page.evaluate(() => { location.hash = '#/settings'; });
    await expect(page.locator('#ui2-main .ui2-h1').first()).toBeVisible();
    const result = await page.evaluate(() => {
      const column = document.querySelector('.ui2-shell-main-column');
      const main = document.querySelector('#ui2-main');
      const topbar = document.querySelector('.ui2-shell-topbar');
      const lock = document.querySelector('[data-ui2-control="lock"]');
      for (let i = 0; i < 25; i++) {
        const p = document.createElement('p');
        p.textContent = `Long overflow qualification paragraph ${i}: ${'Settings controls must remain reachable. '.repeat(9)}`;
        main.append(p);
      }
      const last = document.createElement('button');
      last.type = 'button';
      last.dataset.qualification = 'last-control';
      last.textContent = 'Qualification end';
      main.append(last);
      column.scrollTop = column.scrollHeight;
      const tr = topbar.getBoundingClientRect();
      const lr = last.getBoundingClientRect();
      const lockRect = lock.getBoundingClientRect();
      return {
        settingsOpen: location.hash === '#/settings',
        topbarVisible: tr.top >= -1 && tr.bottom <= innerHeight + 1,
        lockVisible: lockRect.width > 0 && lockRect.top >= -1 && lockRect.bottom <= innerHeight + 1,
        scrollable: column.scrollHeight > column.clientHeight && column.scrollTop > 0,
        noHorizontalOverflow: document.documentElement.scrollWidth <= innerWidth + 1 && column.scrollWidth <= column.clientWidth + 1,
        lastControlBelowTopbar: lr.top >= tr.bottom - 1 && lr.bottom <= innerHeight + 1,
      };
    });
    // A DOM node alone is not reachability: a normal Playwright click must reach the last control.
    await page.locator('[data-qualification="last-control"]').click();
    await expect(page.locator('[data-qualification="last-control"]')).toBeFocused();
    results.push({ viewport: `${width}x${height}`, ...result });
    assert.ok(Object.values(result).every(Boolean), `Settings visual regression at ${width}x${height}: ${JSON.stringify(result)}`);
  }
  assert.deepEqual(errors, [], `Uncaught browser errors: ${errors.join('; ')}`);
  stage = 'passed';
  console.log(JSON.stringify({ passed: results.length, results }, null, 2));
} catch (error) {
  failure = String(error.stack || error);
  throw error;
} finally {
  const cleanupErrors = [];
  for (const [name, cleanup] of [
    ['trace', () => context?.tracing.stop({ path: join(output, 'trace.zip') })],
    ['browser', () => browser?.close()],
    ['server', () => vite.close()],
  ]) {
    try { await cleanup(); } catch (error) { cleanupErrors.push({ name, error: String(error.stack || error) }); }
  }
  await writeFile(join(output, 'evidence.json'), JSON.stringify({ stage, failure, node: process.version, platform: process.platform, cacheDir, results, errors, consoleErrors, requestFailures, serverLog, cleanupErrors }, null, 2));
  console.log(`Settings evidence: ${output}`);
  if (!failure && cleanupErrors.length) throw new Error('Settings harness cleanup failed; see evidence.json');
}
