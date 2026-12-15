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
  return { dom, controller, toggle, status, requests, enabled };
}

test('popup shows three independent automatic toggles, all OFF, and opening requests no access', async () => {
  const fake = await fixture();
  try {
    await fake.controller.whenIdle();
    assert.deepEqual(fake.requests, []);
    for (const provider of Object.keys(ORIGINS)) {
      assert.equal(fake.toggle(provider).checked, false, provider);
      assert.equal(fake.status(provider), 'OFF');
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
    assert.match(fake.status('gemini'), /Gemini access was not granted/);
    assert.equal(fake.status('claude'), 'OFF');
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});

test('activation errors display the actual Chrome permission error and restore the OFF toggle', async () => {
  const fake = await fixture(new Error('Permission request rejected: user gesture required'));
  try {
    await fake.controller.whenIdle(); fake.toggle('chatgpt').click(); await fake.controller.whenIdle();
    assert.equal(fake.toggle('chatgpt').checked, false);
    assert.match(fake.status('chatgpt'), /user gesture required/);
  } finally { fake.controller.destroy(); fake.dom.window.close(); }
});
