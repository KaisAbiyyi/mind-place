// MP-R1-WP09.5 / MP-ADR-019 D1-D2: per-provider opt-in automatic loaded-DOM saving.
import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { readFile } from 'node:fs/promises';
import { initAutomaticSaving, AUTO_PROVIDERS, AUTO_PROVIDER_ORIGINS } from '../extension/automatic.mjs';

const runtimeId = 'dninfeidggaaioioficnigfpfjkdicjh';
const popupSender = { id: runtimeId, url: `chrome-extension://${runtimeId}/popup.html` };
const pages = {
  chatgpt: { url: 'https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000',
    html: '<title>A - ChatGPT</title><main><div data-message-author-role="user" data-message-id="u1">Question</div><div data-message-author-role="assistant" data-message-id="a1">Answer</div></main>' },
  claude: { url: 'https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000',
    html: '<title>A - Claude</title><main><div data-testid="user-message" data-message-id="u1">Question</div><div data-testid="assistant-message" data-message-id="a1"><p>Answer</p></div></main>' },
  gemini: { url: 'https://gemini.google.com/app/AbCd1234efGh5678',
    html: '<title>A - Gemini</title><main><user-query data-message-id="u1"><div class="query-text">Question</div></user-query><model-response data-response-id="a1"><div class="markdown"><p>Answer</p></div></model-response></main>' },
};
const pause = (ms = 25) => new Promise(resolve => setTimeout(resolve, ms));
async function until(check, message) {
  const deadline = Date.now() + 1500;
  while (!check() && Date.now() < deadline) await pause(10);
  assert.ok(check(), message);
}
function event() { const callbacks = new Set(); return { addListener: fn => callbacks.add(fn), removeListener: fn => callbacks.delete(fn), emit: (...args) => [...callbacks].forEach(fn => fn(...args)) }; }
function dom(provider) {
  const { url, html } = pages[provider];
  const window = new JSDOM(html, { url, runScripts: 'outside-only' }).window;
  window.TextEncoder = TextEncoder;
  window.scrollTo = () => assert.fail('automatic mode must never scroll');
  window.HTMLElement.prototype.scrollTo = () => assert.fail('automatic mode must never scroll');
  return window;
}
const sender = provider => ({ id: runtimeId, url: pages[provider].url, frameId: 0, tab: { id: AUTO_PROVIDERS.indexOf(provider) + 10, url: pages[provider].url, incognito: false } });

async function fixture({ stored: initial = {}, granted = [] } = {}) {
  const stored = { ...initial };
  const granted_ = new Set(granted);
  const saves = [], registrations = [], unregistrations = [], removals = [], stops = [], requests = [];
  const chrome = {
    runtime: { id: runtimeId, getURL: f => `chrome-extension://${runtimeId}/${f}`, onMessage: event(), onStartup: event(), onInstalled: event(),
      sendNativeMessage: async (host, request) => { saves.push(request); return { ok: true, id: 'a'.repeat(64), snapshot_id: 'b'.repeat(64), message_count: request.capture.messages.length, completeness: 'partial', unchanged: false, warnings: [] }; } },
    storage: { local: { get: async () => structuredClone(stored), set: async values => Object.assign(stored, structuredClone(values)) } },
    permissions: {
      contains: async ({ origins }) => origins.every(origin => granted_.has(origin)),
      request: async ({ origins }) => { requests.push(origins); origins.forEach(origin => granted_.add(origin)); return true; },
      remove: async ({ origins }) => { removals.push(origins); origins.forEach(origin => granted_.delete(origin)); return true; },
      onRemoved: event(),
    },
    scripting: {
      registered: new Set(),
      async getRegisteredContentScripts({ ids }) { return ids.filter(id => this.registered.has(id)).map(id => ({ id })); },
      async registerContentScripts(entries) { registrations.push(...entries); entries.forEach(entry => this.registered.add(entry.id)); },
      async unregisterContentScripts({ ids }) { unregistrations.push(...ids); ids.forEach(id => this.registered.delete(id)); },
      executeScript: async ({ target, func, files, args }) => {
        if (files) return [];
        const provider = AUTO_PROVIDERS[target.tabId - 10];
        const window = dom(provider);
        try { return [{ frameId: 0, result: window.eval(`(${func.toString()})(${JSON.stringify(args[0])})`) }]; }
        finally { window.close(); }
      },
    },
    tabs: {
      query: async ({ url }) => AUTO_PROVIDERS.filter(provider => url.some(pattern => pattern === AUTO_PROVIDER_ORIGINS[provider][0]))
        .map(provider => sender(provider).tab),
      get: async id => ({ id, url: pages[AUTO_PROVIDERS[id - 10]].url, incognito: false }),
      sendMessage: async (id, message) => stops.push({ id, message }), onUpdated: event(), onRemoved: event(),
    },
  };
  const controller = initAutomaticSaving(chrome, { saveTimeoutMs: 100, attachmentTimeoutMs: 30 });
  const send = (message, from = popupSender) => new Promise(resolve => { if (controller.onMessage(message, from, resolve) !== true) resolve(undefined); });
  await controller.ready;
  const enable = async provider => {
    await chrome.permissions.request({ origins: [...AUTO_PROVIDER_ORIGINS[provider]] });
    return send({ type: 'set-auto-saving', provider, enabled: true });
  };
  return { chrome, send, enable, stored, saves, registrations, unregistrations, removals, stops, requests, granted: granted_ };
}

test('all three providers are OFF by default and each owns exactly one optional origin', async () => {
  assert.deepEqual([...AUTO_PROVIDERS].sort(), ['chatgpt', 'claude', 'gemini']);
  assert.deepEqual(AUTO_PROVIDER_ORIGINS, { chatgpt: ['https://chatgpt.com/*'], gemini: ['https://gemini.google.com/*'], claude: ['https://claude.ai/*'] });
  const fake = await fixture();
  const state = await fake.send({ type: 'auto-saving-state' });
  assert.deepEqual(state.providers, { chatgpt: false, gemini: false, claude: false });
  assert.deepEqual(fake.stored.automaticSavingProviders, { chatgpt: false, gemini: false, claude: false });
  assert.equal(fake.registrations.length, 0);
  for (const provider of AUTO_PROVIDERS) {
    await fake.send({ type: 'auto-capture', sourceUrl: pages[provider].url }, sender(provider));
  }
  assert.equal(fake.saves.length, 0);
});

test('legacy 1.3.x automaticSavingEnabled migrates to ChatGPT only, never Claude or Gemini', async () => {
  const upgraded = await fixture({ stored: { automaticSavingEnabled: true }, granted: ['https://chatgpt.com/*'] });
  assert.deepEqual((await upgraded.send({ type: 'auto-saving-state' })).providers, { chatgpt: true, gemini: false, claude: false });
  assert.deepEqual(upgraded.registrations.map(entry => entry.id), ['mind-place-loaded-auto-save']);
  assert.deepEqual(upgraded.requests, []);
  // Without the ChatGPT grant the legacy flag is not honoured either.
  const revoked = await fixture({ stored: { automaticSavingEnabled: true } });
  assert.deepEqual(revoked.stored.automaticSavingProviders, { chatgpt: false, gemini: false, claude: false });
  // A request without provider is the 1.3.x shape and is scoped to ChatGPT.
  const legacyShape = await fixture({ granted: ['https://chatgpt.com/*', 'https://claude.ai/*'] });
  assert.equal((await legacyShape.send({ type: 'set-auto-saving', enabled: true })).provider, 'chatgpt');
  assert.deepEqual(legacyShape.stored.automaticSavingProviders, { chatgpt: true, gemini: false, claude: false });
  assert.equal((await legacyShape.send({ type: 'set-auto-saving', provider: 'generic', enabled: true })).enabled, false);
});

test('enabling Claude registers only the Claude observer and leaves ChatGPT and Gemini unpermitted', async () => {
  const fake = await fixture();
  assert.equal((await fake.enable('claude')).enabled, true);
  assert.deepEqual(fake.requests, [['https://claude.ai/*']]);
  assert.deepEqual(fake.registrations.map(({ id, matches, js, allFrames }) => ({ id, matches, js, allFrames })),
    [{ id: 'mind-place-loaded-auto-save-claude', matches: ['https://claude.ai/*'], js: ['auto-observer-claude.js'], allFrames: false }]);
  assert.deepEqual([...fake.granted], ['https://claude.ai/*']);
  await fake.send({ type: 'auto-capture', sourceUrl: pages.claude.url }, sender('claude'));
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, sender('gemini'));
  await fake.send({ type: 'auto-capture', sourceUrl: pages.chatgpt.url }, sender('chatgpt'));
  assert.equal(fake.saves.length, 1);
  assert.equal(fake.saves[0].capture.provider, 'claude');
  assert.equal(fake.saves[0].capture.capture_method, 'automatic-dom');
  assert.equal(fake.saves[0].capture.completeness, 'partial');
  assert.equal((await fake.send({ type: 'auto-page-state' }, sender('claude'))).enabled, true);
  assert.equal((await fake.send({ type: 'auto-page-state' }, sender('gemini'))).enabled, false);
});

test('disabling one provider unregisters, notifies and revokes only that provider', async () => {
  const fake = await fixture();
  await fake.enable('claude');
  await fake.enable('gemini');
  assert.equal((await fake.send({ type: 'set-auto-saving', provider: 'gemini', enabled: false })).enabled, false);
  assert.deepEqual(fake.unregistrations, ['mind-place-loaded-auto-save-gemini']);
  assert.deepEqual(fake.removals, [['https://gemini.google.com/*']]);
  assert.deepEqual(fake.stops.map(({ id, message }) => [id, message.provider]), [[sender('gemini').tab.id, 'gemini']]);
  assert.deepEqual((await fake.send({ type: 'auto-saving-state' })).providers, { chatgpt: false, gemini: false, claude: true });
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, sender('gemini'));
  await fake.send({ type: 'auto-capture', sourceUrl: pages.claude.url }, sender('claude'));
  assert.deepEqual(fake.saves.map(save => save.capture.provider), ['claude']);
});

test('browser revocation of one origin disables only the provider that lost access', async () => {
  const fake = await fixture();
  await fake.enable('claude');
  await fake.enable('gemini');
  fake.granted.delete('https://gemini.google.com/*');
  fake.chrome.permissions.onRemoved.emit({ origins: ['https://gemini.google.com/*'] });
  await until(() => fake.stored.automaticSavingProviders.gemini === false, 'gemini must be disabled after revocation');
  assert.equal(fake.stored.automaticSavingProviders.claude, true);
  assert.ok(fake.chrome.scripting.registered.has('mind-place-loaded-auto-save-claude'));
  assert.equal(fake.chrome.scripting.registered.has('mind-place-loaded-auto-save-gemini'), false);
});

test('concurrent toggles of two providers never overwrite each other (IR P2-1)', async () => {
  const fake = await fixture();
  await fake.chrome.permissions.request({ origins: [...AUTO_PROVIDER_ORIGINS.claude] });
  await fake.chrome.permissions.request({ origins: [...AUTO_PROVIDER_ORIGINS.gemini] });
  // A slow storage read widens the read-modify-write window so an unserialized
  // writer would lose one of the two updates.
  const local = fake.chrome.storage.local;
  const get = local.get;
  local.get = async keys => { const value = await get(keys); await pause(15); return value; };
  const [claude, gemini] = await Promise.all([
    fake.send({ type: 'set-auto-saving', provider: 'claude', enabled: true }),
    fake.send({ type: 'set-auto-saving', provider: 'gemini', enabled: true }),
  ]);
  assert.equal(claude.enabled, true);
  assert.equal(gemini.enabled, true);
  assert.deepEqual(fake.stored.automaticSavingProviders, { chatgpt: false, claude: true, gemini: true });
  await Promise.all([
    fake.send({ type: 'set-auto-saving', provider: 'claude', enabled: false }),
    fake.send({ type: 'set-auto-saving', provider: 'gemini', enabled: false }),
  ]);
  assert.deepEqual(fake.stored.automaticSavingProviders, { chatgpt: false, claude: false, gemini: false });
});

test('Gemini automatic capture is loaded-only, deduplicated and recorded per provider', async () => {
  const fake = await fixture();
  await fake.enable('gemini');
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, sender('gemini'));
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, sender('gemini'));
  assert.equal(fake.saves.length, 1);
  assert.equal(fake.saves[0].capture.capture_method, 'automatic-dom');
  assert.match(fake.stored.automaticSavingStatusByProvider.gemini.message, /Saved automatically/);
  assert.equal(fake.stored.automaticSavingStatusByProvider.claude, undefined);
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, { ...sender('gemini'), frameId: 2 });
  await fake.send({ type: 'auto-capture', sourceUrl: pages.gemini.url }, { ...sender('gemini'), tab: { ...sender('gemini').tab, incognito: true } });
  assert.equal(fake.saves.length, 1);
});

import { claudeAdapter } from '../extension/providers/claude.mjs';
import { geminiAdapter } from '../extension/providers/gemini.mjs';
const adapters = { claude: claudeAdapter, gemini: geminiAdapter };

for (const provider of ['claude', 'gemini']) {
  test(`${provider} automatic read never scrolls, pauses for manual jobs and refuses temporary chat`, () => {
    const window = dom(provider);
    try {
      const read = options => window.eval(`(${adapters[provider].capture.toString()})(${JSON.stringify(options)})`);
      const result = read({ automatic: true, loadHistory: false });
      assert.equal(result.ok, true, result.error);
      assert.equal(result.capture.capture_method, 'automatic-dom');
      assert.match(result.capture.warnings[0], /automatic.*no scrolling/i);
      assert.equal(read({ automatic: true, loadHistory: true }).ok, false);
      window.__mindPlaceManualScroll = { operationId: 'manual' };
      assert.match(read({ automatic: true }).error, /paused/);
      delete window.__mindPlaceManualScroll;
      const marker = window.document.createElement('div');
      marker.setAttribute('role', 'status');
      marker.textContent = 'Temporary chat';
      window.document.body.append(marker);
      assert.equal(read({ automatic: true }).ok, false);
      assert.equal(window.document.documentElement.scrollTop, 0);
    } finally { window.close(); }
  });

  test(`${provider} automatic read refuses DOM owned by another conversation`, () => {
    const window = dom(provider);
    try {
      window.document.querySelector('main').setAttribute('data-conversation-id', 'OtherConversation0');
      const result = window.eval(`(${adapters[provider].capture.toString()})({ automatic: true })`);
      assert.equal(result.ok, false);
      assert.match(result.error, /different conversation/);
    } finally { window.close(); }
  });
}

const observers = {
  claude: { file: 'auto-observer-claude.js', global: '__mindPlaceAutoObserverClaude', answer: '[data-message-id="a1"] p',
    replacement: '<div data-testid="user-message" data-message-id="new-u">New conversation</div>',
    other: 'https://claude.ai/chat/223e4567-e89b-12d3-a456-426614174000' },
  gemini: { file: 'auto-observer-gemini.js', global: '__mindPlaceAutoObserverGemini', answer: '.markdown p',
    replacement: '<user-query data-message-id="new-u"><div class="query-text">New conversation</div></user-query>',
    other: 'https://gemini.google.com/app/ZyXw9876vuTs5432' },
};
async function observerFixture(provider, { enabled = true } = {}) {
  const window = dom(provider);
  const calls = [];
  const scroll = window.HTMLElement.prototype;
  Object.defineProperty(scroll, 'scrollTop', { configurable: true, get: () => 0, set: () => assert.fail('observer must not change scroll offsets') });
  window.eval(await readFile(new URL(`../extension/${observers[provider].file}`, import.meta.url), 'utf8'));
  const storage = event();
  window.chrome = { runtime: { id: runtimeId, onMessage: event(), sendMessage: async message => {
    if (message.type === 'auto-page-state') return { enabled, provider };
    calls.push(message); return { ok: true };
  } }, storage: { onChanged: storage } };
  const controller = window.eval('installAutomaticObserver({ quietMs: 20, maxWaitMs: 65, tickMs: 15 })');
  if (enabled) await until(() => calls.length > 0, 'enabled observer must notify for the initial loaded window');
  else await pause(40);
  return { window, calls, controller, storage };
}

for (const provider of ['claude', 'gemini']) {
  test(`${provider} observer batches loaded changes without scrolling or style edits`, async () => {
    const off = await observerFixture(provider, { enabled: false });
    assert.equal(off.calls.length, 0);
    off.window.close();
    const fake = await observerFixture(provider);
    try {
      assert.equal(fake.calls.length, 1);
      assert.equal(fake.window[observers[provider].global], fake.controller);
      const answer = fake.window.document.querySelector(observers[provider].answer);
      for (const text of ['A', 'An', 'Answer changed']) answer.textContent = text;
      await until(() => fake.calls.length === 2, 'batched loaded changes must be observed');
      fake.window.__mindPlaceManualScroll = { operationId: 'manual' };
      answer.textContent = 'During manual job';
      await pause(60);
      assert.equal(fake.calls.length, 2, 'observer pauses during manual history loading');
      delete fake.window.__mindPlaceManualScroll;
      await until(() => fake.calls.length === 3, 'observer resumes after the manual job');
      assert.deepEqual([...fake.window.document.querySelectorAll('[style]')].map(element => element.tagName), [], 'observer must not edit page styles');
    } finally { fake.window.close(); }
  });

  test(`${provider} observer never saves retained old turns under a new conversation URL`, async () => {
    const fake = await observerFixture(provider);
    try {
      fake.window.history.pushState({}, '', observers[provider].other);
      await pause(60);
      assert.equal(fake.calls.length, 1);
      fake.window.document.querySelector('main').innerHTML = observers[provider].replacement;
      await until(() => fake.calls.length === 2, 'new conversation content must be observed');
      assert.equal(fake.calls[1].sourceUrl, observers[provider].other);
    } finally { fake.window.close(); }
  });

  test(`${provider} observer stops when only its own provider is switched off`, async () => {
    const fake = await observerFixture(provider);
    try {
      const otherProvider = provider === 'claude' ? 'gemini' : 'claude';
      fake.storage.emit({ automaticSavingProviders: { newValue: { [provider]: true, [otherProvider]: false } } }, 'local');
      fake.window.chrome.runtime.onMessage.emit({ type: 'auto-saving-disabled', provider: otherProvider });
      assert.equal(fake.window[observers[provider].global], fake.controller, 'another provider switch must not stop this observer');
      fake.storage.emit({ automaticSavingProviders: { newValue: { [provider]: false } } }, 'local');
      assert.equal(fake.window[observers[provider].global], undefined);
    } finally { fake.window.close(); }
  });
}
