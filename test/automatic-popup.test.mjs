import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { readFile } from 'node:fs/promises';
import { initPopup } from '../extension/popup.mjs';

const ORIGINS = { chatgpt: 'https://chatgpt.com/*', claude: 'https://claude.ai/*', gemini: 'https://gemini.google.com/*' };

async function fixture(grant = true) {
  const dom = new JSDOM(await readFile(new URL('../extension/popup.html', import.meta.url), 'utf8'), { url: 'chrome-extension://test/popup.html' });
  const requests = [];
  const enabled = { chatgpt: false, claude: false, gemini: false };
  let eventType = '';
  for (const type of ['click', 'change']) dom.window.document.addEventListener(type, () => { eventType = type; }, true);
  const chromeApi = {
    runtime: { sendMessage: async message => {
      if (message.type === 'set-auto-saving') {
        assert.ok(message.provider in enabled, 'every toggle names its provider');
        enabled[message.provider] = message.enabled;
        return { provider: message.provider, enabled: message.enabled };
      }
      if (message.type === 'auto-saving-state') return { providers: { ...enabled }, statusByProvider: {} };
      return { job: null };
    } },
    permissions: { request: async value => {
      requests.push(value.origins);
      assert.equal(eventType, 'click', 'origin permission must be requested directly in the click gesture');
      if (grant instanceof Error) throw grant;
      return grant;
    } },
  };
  const controller = initPopup({ chromeApi, documentRef: dom.window.document });
  const toggle = provider => dom.window.document.querySelector(`#auto-save-${provider}`);
  const status = provider => dom.window.document.querySelector(`#auto-status-${provider}`).textContent;
  const detail = provider => dom.window.document.querySelector(`#auto-detail-${provider}`).textContent;
  return { dom, controller, toggle, status, detail, requests, enabled };
}

test('popup shows three independent automatic toggles, all OFF, and opening requests no access', async () => {
  const fake = await fixture();
  try {
    await fake.controller.whenIdle();
    assert.deepEqual(fake.requests, []);
    for (const provider of Object.keys(ORIGINS)) {
      assert.equal(fake.toggle(provider).checked, false, provider);
      assert.equal(fake.status(provider), 'Off');
    }
    assert.match(fake.dom.window.document.body.textContent, /never scrolls/);
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});

test('each toggle requests only its own origin and leaves the other providers untouched', async () => {
  const fake = await fixture();
  try {
    await fake.controller.whenIdle();
    fake.toggle('claude').click();
    await fake.controller.whenIdle();
    assert.deepEqual(fake.requests, [[ORIGINS.claude]]);
    assert.deepEqual(fake.enabled, { chatgpt: false, claude: true, gemini: false });
    fake.toggle('gemini').click();
    await fake.controller.whenIdle();
    assert.deepEqual(fake.requests, [[ORIGINS.claude], [ORIGINS.gemini]]);
    fake.toggle('claude').click();
    await fake.controller.whenIdle();
    assert.equal(fake.requests.length, 2, 'turning off requests nothing');
    assert.deepEqual(fake.enabled, { chatgpt: false, claude: false, gemini: true });
    assert.equal(fake.toggle('gemini').checked, true);
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});

test('declined permission keeps that provider off', async () => {
  const fake = await fixture(false);
  try {
    await fake.controller.whenIdle(); fake.toggle('gemini').click(); await fake.controller.whenIdle();
    assert.equal(fake.enabled.gemini, false); assert.equal(fake.toggle('gemini').checked, false);
    assert.equal(fake.status('gemini'), 'Off');
    assert.match(fake.detail('gemini'), /Gemini access was not granted/);
    assert.equal(fake.status('claude'), 'Off');
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});

test('activation errors display the actual Chrome permission error and restore the OFF toggle', async () => {
  const fake = await fixture(new Error('Permission request rejected: user gesture required'));
  try {
    await fake.controller.whenIdle(); fake.toggle('chatgpt').click(); await fake.controller.whenIdle();
    assert.equal(fake.toggle('chatgpt').checked, false);
    assert.match(fake.detail('chatgpt'), /user gesture required/);
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});

test('a provider row shows a short tag, and the reason only when there is one', async () => {
  const { readFile: read } = await import('node:fs/promises');
  const dom = new JSDOM(await read(new URL('../extension/popup.html', import.meta.url), 'utf8'), { url: 'chrome-extension://test/popup.html' });
  const chromeApi = { runtime: { sendMessage: async message => (message.type === 'auto-saving-state'
    ? { providers: { chatgpt: true, claude: true, gemini: true }, statusByProvider: {
      chatgpt: { state: 'saved', messageCount: 8 }, claude: { state: 'locked' }, gemini: { state: 'error', message: 'Synthetic failure.' } } }
    : { job: null }) } };
  const controller = initPopup({ chromeApi, documentRef: dom.window.document });
  try {
    await controller.whenIdle();
    const text = id => dom.window.document.querySelector(id).textContent;
    assert.equal(text('#auto-status-chatgpt'), 'Saved 8');
    assert.equal(dom.window.document.querySelector('#auto-detail-chatgpt').hidden, true);
    assert.equal(text('#auto-status-claude'), 'Locked');
    assert.match(text('#auto-detail-claude'), /locked or closed/);
    assert.equal(text('#auto-status-gemini'), 'Needs attention');
    assert.equal(text('#auto-detail-gemini'), 'Synthetic failure.');
    for (const provider of ['chatgpt', 'claude', 'gemini']) {
      assert.equal(dom.window.document.querySelector(`#auto-save-${provider}`).getAttribute('role'), 'switch');
    }
  } finally { controller.destroy(); dom.window.close(); }
});

test('popup speaks Indonesian when the browser does', async () => {
  const dom = new JSDOM(await readFile(new URL('../extension/popup.html', import.meta.url), 'utf8'), { url: 'chrome-extension://test/popup.html' });
  const chromeApi = { i18n: { getUILanguage: () => 'id-ID' }, runtime: { sendMessage: async () => ({ job: null }) } };
  const controller = initPopup({ chromeApi, documentRef: dom.window.document });
  try {
    await controller.whenIdle();
    assert.equal(dom.window.document.querySelector('#save').textContent, 'Simpan percakapan ini');
    assert.equal(dom.window.document.documentElement.lang, 'id');
  } finally { controller.destroy(); dom.window.close(); }
});

test('extension catalogs match, and popup colours come from the UI2 token file', async () => {
  const { CATALOG } = await import('../extension/i18n.mjs');
  const singular = key => key.endsWith('.one');
  assert.deepEqual(Object.keys(CATALOG.id).filter(key => !singular(key)).sort(), Object.keys(CATALOG.en).filter(key => !singular(key)).sort());
  const html = await readFile(new URL('../extension/popup.html', import.meta.url), 'utf8');
  for (const [, key] of html.matchAll(/data-i18n="([^"]+)"/g)) assert.ok(CATALOG.en[key], key);
  const colours = source => new Set(source.match(/#[0-9a-f]{6}\b/gi)?.map(value => value.toLowerCase()) ?? []);
  const tokens = colours(await readFile(new URL('../src/ui2/ui-kit/tokens.css', import.meta.url), 'utf8'));
  for (const colour of colours(await readFile(new URL('../extension/popup.css', import.meta.url), 'utf8'))) assert.ok(tokens.has(colour), colour);
  const manifest = JSON.parse(await readFile(new URL('../extension/manifest.json', import.meta.url), 'utf8'));
  assert.ok(html.includes(`>${manifest.version}<`), 'the version badge follows the manifest');
});
