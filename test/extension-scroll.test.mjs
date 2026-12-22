import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { captureConversation } from '../extension/capture.mjs';
import { claudeAdapter } from '../extension/providers/claude.mjs';
import { geminiAdapter } from '../extension/providers/gemini.mjs';

const url = 'https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000';
const options = { loadHistory: true, operationId: 'scroll-test', pollIntervalMs: 10, settleMs: 60, maxDurationMs: 3000 };

// Models a scroll container that replaces its DOM window after asynchronous loading.
function virtualPage({ count = 12, delayMs = 20, onScroll, missingIds = false, missingTurnIds = false, startPosition, media = false, shellLayout = false, mixedRole = false, layoutDelayMs = 0, logicalClock = false } = {}) {
  const dom = new JSDOM('<title>Long history - ChatGPT</title><main><section id="scroller" style="overflow-y:auto"><div id="turns"></div></section></main>', { url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  if (logicalClock) {
    // Isolate deadline behavior from jsdom's synchronous CSS cost. Real pacing
    // remains checked by the nine-second test and the Chromium/native fixture.
    let now = 0;
    const schedule = dom.window.setTimeout.bind(dom.window);
    Object.defineProperty(dom.window.performance, 'now', { value: () => now });
    dom.window.setTimeout = (callback, delay = 0, ...args) => {
      const due = now + delay;
      return schedule(() => { now = Math.max(now, due); callback(...args); }, delay);
    };
  }
  let position = startPosition ?? (count - 3) * 100;
  let moves = 0;
  let networkRequests = 0;
  const scroller = dom.window.document.querySelector('#scroller');
  const mountedAt = performance.now();
  if (shellLayout) {
    dom.window.document.querySelector('main').setAttribute('data-app-shell-main-surface', '');
    scroller.setAttribute('data-thread-find-target', 'conversation');
  }
  const turns = dom.window.document.querySelector('#turns');
  const render = () => {
    const start = Math.min(count - 3, Math.max(0, Math.floor(position / 100)));
    turns.innerHTML = Array.from({ length: 3 }, (_, offset) => {
      const index = start + offset;
      const images = media ? Array.from({ length: 5 }, (_, image) => `<img alt="image ${image}" src="https://example.test/${index}-${image}.png">`).join('') : '';
      if (shellLayout) {
        const role = index % 2 ? 'assistant' : 'user';
        const explicit = `data-message-author-role="${role}"`;
        return `<div data-turn-key="native-turn-${index}"><div data-content-search-unit-key="fallback-turn-${start}:${index % 3}:${role}" ${mixedRole === 'unit' ? explicit : ''}><div ${mixedRole === 'nested' ? explicit : ''} ${index % 2 ? 'data-markdown-text-style="assistant-message"' : 'data-user-message-bubble'}>${missingIds ? 'Repeated text' : `Turn ${index}`}</div></div></div>`;
      }
      return `<article ${missingTurnIds ? '' : `data-testid="conversation-turn-${index}"`}><div data-message-author-role="${index % 2 ? 'assistant' : 'user'}" ${missingIds ? '' : `data-message-id="message-${index}"`}>${missingIds ? 'Repeated text' : `Turn ${index}`}${images}</div></article>`;
    }).join('');
    for (const element of turns.querySelectorAll('[data-message-author-role],[data-content-search-unit-key]')) {
      const index = Number(element.closest('[data-turn-key]')?.getAttribute('data-turn-key').match(/\d+$/)?.[0]
        ?? element.closest('article')?.getAttribute('data-testid')?.match(/\d+$/)?.[0] ?? 0);
      element.getBoundingClientRect = () => ({ top: index * 100 - position, bottom: index * 100 - position + 100, height: 100, width: 500 });
    }
  };
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300, height: 300, width: 500 });
  Object.defineProperties(scroller, {
    clientHeight: { get: () => performance.now() - mountedAt >= layoutDelayMs ? 300 : 0 },
    scrollHeight: { get: () => count * 100 },
    scrollTop: { get: () => position, set: (value) => {
      position = Math.max(0, Math.min((count - 3) * 100, value));
      moves += 1;
      onScroll?.({ dom, scroller, moves });
      dom.window.setTimeout(render, delayMs);
    } },
  });
  scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
  dom.window.fetch = () => { networkRequests += 1; throw new Error('capture must not fetch provider data'); };
  render();
  const run = (overrides = {}) => dom.window.eval(`(${captureConversation.toString()})(${JSON.stringify({ ...options, ...overrides })})`);
  return { dom, scroller, turns, run, get moves() { return moves; }, get networkRequests() { return networkRequests; } };
}

test('manual scrolling accumulates virtualized older and newer turns in chronological order', async () => {
  const page = virtualPage();
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
    assert.equal(new Set(result.capture.messages.map((message) => message.id)).size, 12);
    assert.equal(result.capture.completeness, 'partial');
    assert.match(result.capture.warnings.join(' '), /scroll/i);
    assert.equal(page.scroller.scrollTop, 900);
    assert.equal(page.networkRequests, 0);
    assert.ok(page.moves > 5);
  } finally { page.dom.window.close(); }
});

test('scrolling preserves distinct repeated messages with stable conversation turn identities', async () => {
  const page = virtualPage({ missingIds: true });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 12);
    assert.equal(new Set(result.capture.messages.map((message) => message.id)).size, 12);
  } finally { page.dom.window.close(); }
});

test('Stop and save returns collected partial history and restores the scroll position', async () => {
  const page = virtualPage({ onScroll: ({ dom, moves }) => {
    if (moves === 2) dom.window.document.querySelector('[data-mind-place-stop]')?.click();
  } });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.ok(result.capture.messages.length >= 3);
    assert.match(result.capture.warnings.join(' '), /stopped|stop.*save/i);
    assert.equal(page.scroller.scrollTop, 900);
  } finally { page.dom.window.close(); }
});

test('Cancel discards the pending capture and restores the scroll position', async () => {
  const page = virtualPage({ onScroll: ({ dom, moves }) => {
    if (moves === 1) dom.window.document.querySelector('[data-mind-place-cancel]')?.click();
  } });
  try {
    const result = await page.run();
    assert.equal(result.ok, false);
    assert.match(result.error, /cancel/i);
    assert.equal(page.scroller.scrollTop, 900);
  } finally { page.dom.window.close(); }
});

test('navigation during loading aborts before returning any archive payload', async () => {
  const page = virtualPage({ onScroll: ({ dom, moves }) => {
    if (moves === 1) dom.reconfigure({ url: url.replace('123e4567', '223e4567') });
  } });
  try {
    const result = await page.run();
    assert.equal(result.ok, false);
    assert.match(result.error, /changed|navigat/i);
    assert.equal(result.capture, undefined);
    assert.equal(page.moves, 1, 'must not restore/scroll a different conversation');
  } finally { page.dom.window.close(); }
});

test('time budget stops loading with an explicit partial warning instead of running indefinitely', async () => {
  const page = virtualPage({ count: 200 });
  try {
    const result = await page.run({ maxDurationMs: 80 });
    assert.equal(result.ok, true, result.error);
    assert.ok(result.capture.messages.length < 200);
    assert.match(result.capture.warnings.join(' '), /time|budget|limit/i);
    assert.equal(page.scroller.scrollTop, 19700);
  } finally { page.dom.window.close(); }
});

test('ordinary quick capture never scrolls the page', () => {
  const page = virtualPage();
  try {
    const result = page.dom.window.eval(`(${captureConversation.toString()})()`);
    assert.equal(result.ok, true);
    assert.equal(result.capture.messages.length, 3);
    assert.equal(page.moves, 0);
  } finally { page.dom.window.close(); }
});

test('a newly opened conversation waits for its native scroll container to mount', async () => {
  const page = virtualPage({ shellLayout: true });
  const parent = page.scroller.parentElement;
  page.scroller.remove();
  page.dom.window.setTimeout(() => parent.append(page.scroller), 90);
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 12);
    assert.ok(page.moves > 3);
  } finally { page.dom.window.close(); }
});

test('an initially zero-height conversation waits for layout instead of locking onto document scrolling', async () => {
  const page = virtualPage({ shellLayout: true, layoutDelayMs: 90 });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 12);
    assert.ok(page.moves > 3);
  } finally { page.dom.window.close(); }
});

test('Stop and save during layout readiness keeps the currently readable messages without scrolling', async () => {
  const page = virtualPage({ shellLayout: true, layoutDelayMs: 500 });
  page.dom.window.setTimeout(() => page.dom.window.document.querySelector('[data-mind-place-stop]')?.click(), 50);
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 3);
    assert.equal(result.capture.completeness, 'partial');
    assert.match(result.capture.warnings.join(' '), /stopped.*scroll area|scroll area.*stopped/i);
    assert.equal(page.moves, 0);
  } finally { page.dom.window.close(); }
});

test('initial ChatGPT scroll restoration settles before the upward history sweep starts', async () => {
  const page = virtualPage({ count: 24, shellLayout: true, startPosition: 600, onScroll: ({ dom, scroller, moves }) => {
    if (moves === 1) dom.window.setTimeout(() => { scroller.scrollTop = 600; }, 400);
  } });
  try {
    const result = await page.run({ pollIntervalMs: undefined, settleMs: undefined, maxDurationMs: 8000 });
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 24 }, (_, index) => `Turn ${index}`));
    assert.equal(page.scroller.scrollTop, 600);
  } finally { page.dom.window.close(); }
});

test('app-shell history uses its actual nested scroll container and retains virtualized turns', async () => {
  const page = virtualPage({ shellLayout: true });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
    assert.equal(new Set(result.capture.messages.map((message) => message.id)).size, 12);
    assert.equal(page.scroller.scrollTop, 900);
    assert.ok(page.moves > 5);
  } finally { page.dom.window.close(); }
});

test('scroll capture goes to the newest boundary first, then sweeps upward once', async () => {
  const targets = [];
  const page = virtualPage({ count: 24, startPosition: 1000, onScroll: ({ scroller }) => targets.push(scroller.scrollTop) });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(targets[0], 2100, 'the first move must load the newest boundary');
    const sweep = targets.slice(0, -1); // The final move restores the original reading position.
    assert.ok(sweep.every((top, index) => index === 0 || top <= sweep[index - 1]), 'the fixed-height sweep must move only upward after the bottom jump');
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 24 }, (_, index) => `Turn ${index}`));
    assert.equal(page.scroller.scrollTop, 1000);
  } finally { page.dom.window.close(); }
});

test('production scroll pacing collects a long virtualized fixture within a short bounded budget', async () => {
  const page = virtualPage({ count: 90, shellLayout: true });
  try {
    const result = await page.run({ pollIntervalMs: undefined, settleMs: undefined, maxDurationMs: 12000 });
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 90, 'default pacing should finish this delayed fixture before the twelve-second budget, two of them spent waiting at the top');
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 90 }, (_, index) => `Turn ${index}`));
    assert.doesNotMatch(result.capture.warnings.join(' '), /time budget was reached/);
    assert.equal(page.networkRequests, 0);
  } finally { page.dom.window.close(); }
});

for (const [label, delay, spinner] of [['without any loading mark', 900, false], ['while a spinner is visible', 3200, true]]) {
  test(`older messages that arrive late at the top are waited for and collected ${label}`, async () => {
    const dom = new JSDOM('<title>Late history - ChatGPT</title><main><section id="scroller" style="overflow-y:auto"><div id="turns"></div></section></main>', { url, runScripts: 'outside-only' });
    dom.window.TextEncoder = TextEncoder;
    const turn = (index) => `<article data-testid="conversation-turn-${index}"><div data-message-author-role="${index % 2 ? 'assistant' : 'user'}" data-message-id="message-${index}">Turn ${index}</div></article>`;
    const range = (from, to) => Array.from({ length: to - from }, (_, offset) => turn(from + offset)).join('');
    const scroller = dom.window.document.querySelector('#scroller');
    const turns = dom.window.document.querySelector('#turns');
    turns.innerHTML = range(6, 12);
    let position = 300;
    let requested = false;
    Object.defineProperties(scroller, {
      clientHeight: { get: () => 300 },
      scrollHeight: { get: () => turns.children.length * 100 },
      scrollTop: { get: () => position, set: (value) => {
        position = Math.max(0, Math.min(turns.children.length * 100 - 300, value));
        if (position > 1 || requested) return;
        requested = true;
        if (spinner) {
          turns.insertAdjacentHTML('beforebegin', '<div class="animate-spin"></div>');
          dom.window.document.querySelector('.animate-spin').getClientRects = () => [{}];
        }
        dom.window.setTimeout(() => {
          dom.window.document.querySelector('.animate-spin')?.remove();
          turns.insertAdjacentHTML('afterbegin', range(0, 6));
          position += 600;
        }, delay);
      } },
    });
    scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
    try {
      const result = await dom.window.eval(`(${captureConversation.toString()})(${JSON.stringify({ ...options, pollIntervalMs: 20, settleMs: undefined, maxDurationMs: 15000 })})`);
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
    } finally { dom.window.close(); }
  });
}

test('fast pacing waits for a delayed virtualized DOM window even without a loading indicator', async () => {
  const page = virtualPage({ count: 12, shellLayout: true, delayMs: 220 });
  try {
    const result = await page.run({ pollIntervalMs: undefined, settleMs: undefined, maxDurationMs: 5000 });
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
    assert.equal(page.scroller.scrollTop, 900);
  } finally { page.dom.window.close(); }
});

for (const startPosition of [600, 850]) {
  test(`a delayed bottom jump from ${startPosition} retains the newest messages before sweeping upward`, async () => {
    const page = virtualPage({ count: 12, shellLayout: true, delayMs: 400, startPosition });
    try {
      const result = await page.run({ pollIntervalMs: undefined, settleMs: undefined, maxDurationMs: 7000 });
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
      assert.doesNotMatch(result.capture.warnings.join(' '), /lagged behind/);
      assert.equal(page.scroller.scrollTop, startPosition);
    } finally { page.dom.window.close(); }
  });
}

for (const mixedRole of ['unit', 'nested']) {
  test(`mixed ${mixedRole} role attributes preserve repeated virtualized messages without provider IDs`, async () => {
    const page = virtualPage({ shellLayout: true, mixedRole, missingIds: true });
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.equal(result.capture.messages.length, 12);
      assert.equal(new Set(result.capture.messages.map((message) => message.id)).size, 12);
      assert.deepEqual(Array.from(result.capture.messages, (message) => message.id), Array.from({ length: 12 }, (_, index) => `native-turn-native-turn-${index}-${index % 3}-${index % 2 ? 'assistant' : 'user'}`));
      assert.equal(page.scroller.scrollTop, 900);
    } finally { page.dom.window.close(); }
  });
}

test('waits for a visible history loader before deciding that the oldest boundary is stable', async () => {
  const page = virtualPage({ count: 8 });
  let loaded = false;
  let requested = false;
  const originalScroll = page.scroller.scrollTo;
  page.scroller.scrollTo = ({ top }) => {
    originalScroll({ top });
    if (top !== 0 || loaded || requested) return;
    requested = true;
    const loader = page.dom.window.document.createElement('div');
    loader.setAttribute('role', 'progressbar');
    page.dom.window.document.querySelector('main').append(loader);
    page.dom.window.setTimeout(() => {
      loaded = true;
      loader.remove();
      const older = page.dom.window.document.createElement('div');
      older.dataset.messageAuthorRole = 'user';
      older.dataset.messageId = 'older-lazy-message';
      older.textContent = 'Older history loaded after the short quiet interval';
      page.turns.prepend(older);
    }, 130);
  };
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.ok(result.capture.messages.some((message) => message.id === 'older-lazy-message'));
  } finally { page.dom.window.close(); }
});

test('Temporary Chat becoming active during scrolling discards every collected message', async () => {
  const page = virtualPage({ onScroll: ({ dom, moves }) => {
    if (moves !== 1) return;
    const marker = dom.window.document.createElement('button');
    marker.setAttribute('aria-label', 'Temporary Chat');
    marker.setAttribute('aria-pressed', 'true');
    dom.window.document.body.append(marker);
  } });
  try {
    const result = await page.run();
    assert.equal(result.ok, false);
    assert.match(result.error, /temporary/i);
    assert.equal(result.capture, undefined);
  } finally { page.dom.window.close(); }
});

test('a capture started at the top loads the newest boundary before its simulated 100ms deadline', async () => {
  const targets = [];
  const page = virtualPage({ count: 200, startPosition: 0, logicalClock: true, onScroll: ({ scroller }) => targets.push(scroller.scrollTop) });
  try {
    const result = await page.run({ maxDurationMs: 100 });
    assert.equal(result.ok, true, result.error);
    assert.equal(targets[0], 19700);
    assert.ok(result.capture.messages.some((message) => message.id === 'message-199'));
    assert.match(result.capture.warnings.join(' '), /time budget/i);
  } finally { page.dom.window.close(); }
});

test('a capture started in the middle collects both older and newer turns without losing their order', async () => {
  const page = virtualPage({ count: 24, startPosition: 1000 });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.id), Array.from({ length: 24 }, (_, index) => `message-${index}`));
    assert.equal(page.scroller.scrollTop, 1000);
  } finally { page.dom.window.close(); }
});

test('the attachment reference budget applies across all collected windows without cutting message text', async () => {
  const page = virtualPage({ count: 30, media: true });
  try {
    const result = await page.run({ maxDurationMs: 6000 });
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages.length, 30);
    assert.equal(result.capture.messages.reduce((total, message) => total + message.attachments.length, 0), 120);
    assert.match(result.capture.warnings.join(' '), /120.*collected|collected.*120/i);
  } finally { page.dom.window.close(); }
});

test('unidentifiable repeated virtualized turns keep an explicit identity and ordering limitation', async () => {
  const page = virtualPage({ missingIds: true, missingTurnIds: true });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.completeness, 'partial');
    assert.match(result.capture.warnings.join(' '), /lack stable.*repeated identical turns.*order cannot be verified/i);
  } finally { page.dom.window.close(); }
});

test('aborts immediately when SPA navigation happens during top-of-thread spinner wait', async () => {
  const dom = new JSDOM('<title>Nav abort - ChatGPT</title><main><section id="scroller" style="overflow-y:auto"><div id="turns"></div></section></main>', { url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  const scroller = dom.window.document.querySelector('#scroller');
  const turns = dom.window.document.querySelector('#turns');
  turns.innerHTML = Array.from({ length: 6 }, (_, index) =>
    `<article data-testid="conversation-turn-${index}"><div data-message-author-role="${index % 2 ? 'assistant' : 'user'}" data-message-id="message-${index}">Turn ${index}</div></article>`).join('');
  let position = 300;
  let navigated = false;
  Object.defineProperties(scroller, {
    clientHeight: { get: () => 300 },
    scrollHeight: { get: () => turns.children.length * 100 },
    scrollTop: { get: () => position, set: (value) => {
      position = Math.max(0, Math.min(turns.children.length * 100 - 300, value));
      if (position > 1 || navigated) return;
      navigated = true;
      turns.insertAdjacentHTML('beforebegin', '<div class="animate-spin"></div>');
      dom.window.document.querySelector('.animate-spin').getClientRects = () => [{}];
      dom.window.setTimeout(() => {
        dom.window.history.pushState({}, '', '/c/223e4567-e89b-12d3-a456-426614174000');
      }, 60);
    } },
  });
  scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
  const started = performance.now();
  try {
    const result = await dom.window.eval(`(${captureConversation.toString()})(${JSON.stringify({ ...options, pollIntervalMs: 20, settleMs: 100, maxDurationMs: 15000 })})`);
    assert.equal(result.ok, false);
    assert.match(result.error, /changed|navigated/i);
    assert.ok(performance.now() - started < 2000, 'navigation aborted without waiting out the spinner timeout');
  } finally { dom.window.close(); }
});

for (const spec of [
  {
    name: 'Claude',
    adapter: claudeAdapter,
    url: 'https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000',
    html: '<title>Late history - Claude</title><main><section id="scroller" style="overflow-y:auto"><div id="turns"></div></section></main>',
    turn: (index) => (index % 2
      ? `<div data-testid="assistant-message" data-message-id="claude-a-${index}">Turn ${index}</div>`
      : `<div data-testid="user-message" data-message-id="claude-u-${index}">Turn ${index}</div>`),
  },
  {
    name: 'Gemini',
    adapter: geminiAdapter,
    url: 'https://gemini.google.com/app/abcdef1234567890',
    html: '<title>Late history - Gemini</title><main><infinite-scroller id="scroller" style="overflow-y:auto"><div id="turns"></div></infinite-scroller></main>',
    turn: (index) => (index % 2
      ? `<model-response data-response-id="gem-a-${index}"><div class="markdown">Turn ${index}</div></model-response>`
      : `<user-query data-message-id="gem-u-${index}"><div class="query-text">Turn ${index}</div></user-query>`),
  },
]) {
  test(`${spec.name} waits for late older history at the top without a loading mark`, async () => {
    const dom = new JSDOM(spec.html, { url: spec.url, runScripts: 'outside-only' });
    dom.window.TextEncoder = TextEncoder;
    const range = (from, to) => Array.from({ length: to - from }, (_, offset) => spec.turn(from + offset)).join('');
    const scroller = dom.window.document.querySelector('#scroller');
    const turns = dom.window.document.querySelector('#turns');
    turns.innerHTML = range(4, 8);
    let position = 200;
    let requested = false;
    Object.defineProperties(scroller, {
      clientHeight: { get: () => 200 },
      scrollHeight: { get: () => turns.children.length * 100 },
      scrollTop: { get: () => position, set: (value) => {
        position = Math.max(0, Math.min(turns.children.length * 100 - 200, value));
        if (position > 1 || requested) return;
        requested = true;
        dom.window.setTimeout(() => {
          turns.insertAdjacentHTML('afterbegin', range(0, 4));
          position += 400;
        }, 120);
      } },
    });
    scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
    try {
      const result = await dom.window.eval(`(${spec.adapter.capture.toString()})(${JSON.stringify({ loadHistory: true, operationId: `top-${spec.name}`, pollIntervalMs: 15, settleMs: 70, maxDurationMs: 5000 })})`);
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), Array.from({ length: 8 }, (_, index) => `Turn ${index}`));
    } finally { dom.window.close(); }
  });
}

// MP-R1-WP09.7.1: a loading mark that never goes away, or a page that never stops
// changing, must not hold a manual save. These pages run on a simulated clock, so the
// real limits (3 s per step, 20 s at the top, 3 minutes per job) are used unchanged. The
// page is read every 200 ms instead of 40 only to keep jsdom fast.
const LIMIT_WARNING = /waiting limit was reached.*older messages.*may be missing/;
const STABLE_REASON = /oldest scroll boundary stayed stable/;
const plainProviders = [
  {
    name: 'ChatGPT', capture: captureConversation, url, scrollerTag: 'section',
    turn: (index) => `<article data-testid="conversation-turn-${index}"><div data-message-author-role="${index % 2 ? 'assistant' : 'user'}" data-message-id="message-${index}">Turn ${index}</div></article>`,
    body: (window, index) => window.document.querySelector(`[data-message-id="message-${index}"]`),
  },
  {
    name: 'Claude', capture: claudeAdapter.capture, url: 'https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000', scrollerTag: 'section',
    turn: (index) => `<div data-testid="${index % 2 ? 'assistant' : 'user'}-message" data-message-id="message-${index}">Turn ${index}</div>`,
    body: (window, index) => window.document.querySelector(`[data-message-id="message-${index}"]`),
  },
  {
    name: 'Gemini', capture: geminiAdapter.capture, url: 'https://gemini.google.com/app/abcdef1234567890', scrollerTag: 'infinite-scroller',
    turn: (index) => (index % 2
      ? `<model-response data-response-id="message-${index}"><div class="markdown">Turn ${index}</div></model-response>`
      : `<user-query data-message-id="message-${index}"><div class="query-text">Turn ${index}</div></user-query>`),
    body: (window, index) => window.document.querySelector(`[data-response-id="message-${index}"] .markdown,[data-message-id="message-${index}"] .query-text`),
  },
];

/** A page with `count` turns of 100 px, the first `unloaded` of them fetched only at the top. */
function simulatedPage(provider, { count = 12, unloaded = 0, loadMs = 0, extraHeight = () => 0, onMove, onTop, onRead } = {}) {
  const tag = provider.scrollerTag;
  const dom = new JSDOM(`<title>Synthetic chat</title><main><${tag} id="scroller" style="overflow-y:auto"><div id="turns"></div></${tag}></main>`, { url: provider.url, runScripts: 'outside-only' });
  const { window } = dom;
  window.TextEncoder = TextEncoder;
  let now = 0;
  let serial = 0;
  const queue = [];
  Object.defineProperty(window.performance, 'now', { value: () => now });
  window.setTimeout = (callback, delay = 0) => {
    queue.push({ due: now + delay, serial: serial += 1, callback });
    setImmediate(() => {
      queue.sort((a, b) => a.due - b.due || a.serial - b.serial);
      const next = queue.shift();
      now = Math.max(now, next.due);
      next.callback();
    });
    return serial;
  };
  const scroller = window.document.querySelector('#scroller');
  const turns = window.document.querySelector('#turns');
  const range = (from, to) => Array.from({ length: to - from }, (_, offset) => provider.turn(from + offset)).join('');
  turns.innerHTML = range(unloaded, count);
  const height = () => turns.children.length * 100 + extraHeight(now);
  const start = turns.children.length * 100 - 300;
  let position = start;
  let requested = false;
  const targets = [];
  const page = { dom, window, scroller, turns, targets, start, get now() { return now; }, addMark(parent, attributes = {}) {
    const mark = window.document.createElement('div');
    mark.setAttribute('role', 'progressbar');
    for (const [name, value] of Object.entries(attributes)) mark.setAttribute(name, value);
    parent.append(mark);
    return mark;
  } };
  Object.defineProperties(scroller, {
    clientHeight: { get: () => 300 },
    scrollHeight: { get: () => { onRead?.(page); return height(); } },
    scrollTop: { get: () => position, set: (value) => {
      position = Math.max(0, Math.min(height() - 300, value));
      targets.push(position);
      onMove?.(page);
      if (position > 1 || requested) return;
      requested = true;
      onTop?.(page);
      if (unloaded) window.setTimeout(() => {
        turns.insertAdjacentHTML('afterbegin', range(0, unloaded));
        position += unloaded * 100;
      }, loadMs);
    } },
  });
  scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
  page.run = async () => {
    const result = await window.eval(`(${provider.capture.toString()})(${JSON.stringify({ loadHistory: true, operationId: 'limits', pollIntervalMs: 200 })})`);
    page.finishedAt = now;
    return result;
  };
  return page;
}

const turnTexts = (count) => Array.from({ length: count }, (_, index) => `Turn ${index}`);
const assertReachedFirstMessage = (page, result, count, withinMs) => {
  assert.equal(result.ok, true, result.error);
  assert.deepEqual(Array.from(result.capture.messages, (message) => message.text.replace(/ \.+$/, '')), turnTexts(count));
  assert.ok(page.targets.includes(0), 'the first message must be scrolled into view');
  assert.ok(page.finishedAt < withinMs, `finished after ${page.finishedAt} simulated ms, expected less than ${withinMs}`);
  assert.equal(result.capture.completeness, 'partial');
  assert.doesNotMatch(result.capture.warnings.join(' '), /time budget/);
  assert.equal(page.scroller.scrollTop, page.start, 'the reading position must be restored');
};

for (const provider of plainProviders) {
  for (const [place, parentOf] of [['in main', (page) => page.scroller.parentElement], ['inside the scroll area', (page) => page.scroller]]) {
    test(`${provider.name}: a loading mark ${place} that was there from the start is ignored`, async () => {
      const page = simulatedPage(provider);
      page.addMark(parentOf(page));
      try {
        const result = await page.run();
        assertReachedFirstMessage(page, result, 12, 10_000);
        assert.doesNotMatch(result.capture.warnings.join(' '), LIMIT_WARNING);
      } finally { page.dom.window.close(); }
    });

    test(`${provider.name}: a loading mark ${place} that appears later and never goes away only slows the job down`, async () => {
      const page = simulatedPage(provider, { count: 90, onMove: ({ targets }) => { if (targets.length === 1) page.addMark(parentOf(page)); } });
      try {
        const result = await page.run();
        assertReachedFirstMessage(page, result, 90, 90_000);
        assert.match(result.capture.warnings.join(' '), LIMIT_WARNING);
        assert.doesNotMatch(result.capture.warnings.join(' '), STABLE_REASON);
      } finally { page.dom.window.close(); }
    });
  }

  test(`${provider.name}: text that changes on every read does not stop a long chat from reaching its first message`, async () => {
    let reads = 0;
    const page = simulatedPage(provider, { count: 90, onRead: ({ window }) => {
      reads += 1;
      provider.body(window, 89).textContent = `Turn 89 ${'.'.repeat(1 + reads % 7)}`;
    } });
    try {
      const result = await page.run();
      assertReachedFirstMessage(page, result, 90, 90_000);
      assert.match(result.capture.warnings.join(' '), LIMIT_WARNING);
    } finally { page.dom.window.close(); }
  });

  test(`${provider.name}: a page height that never stops growing ends at the limits, not at the time budget`, async () => {
    const page = simulatedPage(provider, { extraHeight: (now) => Math.floor(now / 20) });
    try {
      const result = await page.run();
      assertReachedFirstMessage(page, result, 12, 60_000);
      assert.match(result.capture.warnings.join(' '), LIMIT_WARNING);
      assert.doesNotMatch(result.capture.warnings.join(' '), STABLE_REASON);
    } finally { page.dom.window.close(); }
  });

  test(`${provider.name}: a loading mark that starts at the top and never goes away ends after the top limit`, async () => {
    const page = simulatedPage(provider, { onTop: () => page.addMark(page.scroller) });
    try {
      const result = await page.run();
      assertReachedFirstMessage(page, result, 12, 30_000);
      assert.ok(page.finishedAt >= 20_000, 'slow history still gets the full wait at the top');
      assert.match(result.capture.warnings.join(' '), LIMIT_WARNING);
    } finally { page.dom.window.close(); }
  });

  test(`${provider.name}: loading marks with no size or full transparency do not count`, async () => {
    const page = simulatedPage(provider, { onMove: ({ targets, window }) => {
      if (targets.length !== 1) return;
      // jsdom has no layout; give the page and the first mark boxes like a browser would.
      window.document.documentElement.getClientRects = () => [{}];
      const clear = page.addMark(page.scroller, { style: 'opacity:0' });
      clear.getBoundingClientRect = () => ({ width: 40, height: 40 });
      page.addMark(page.scroller).getBoundingClientRect = () => ({ width: 0, height: 0 });
    } });
    try {
      const result = await page.run();
      assertReachedFirstMessage(page, result, 12, 10_000);
      assert.doesNotMatch(result.capture.warnings.join(' '), LIMIT_WARNING);
    } finally { page.dom.window.close(); }
  });

  // A guard: it also passes without the limits, and must keep passing with them.
  test(`${provider.name}: guard: older messages behind a ten-second loading mark at the top are still collected`, async () => {
    let mark;
    const page = simulatedPage(provider, { unloaded: 6, loadMs: 10_000, onTop: () => {
      mark = page.addMark(page.scroller);
      page.window.setTimeout(() => mark.remove(), 10_000);
    } });
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), turnTexts(12));
      assert.doesNotMatch(result.capture.warnings.join(' '), LIMIT_WARNING);
    } finally { page.dom.window.close(); }
  });

  test(`${provider.name}: Cancel and Stop & save still work while a loading mark is stuck`, async () => {
    for (const control of ['cancel', 'stop']) {
      const page = simulatedPage(provider, { count: 90, onMove: ({ targets, window }) => {
        if (targets.length === 1) page.addMark(page.scroller);
        if (targets.length === 4) window.document.querySelector(`[data-mind-place-${control}]`).click();
      } });
      try {
        const result = await page.run();
        assert.equal(page.scroller.scrollTop, page.start);
        if (control === 'cancel') {
          assert.equal(result.ok, false);
          assert.match(result.error, /cancel/i);
        } else {
          assert.equal(result.ok, true, result.error);
          assert.ok(page.finishedAt < 20_000, 'Stop & save must end the job at once');
          assert.match(result.capture.warnings.join(' '), /stopped by the user/);
        }
      } finally { page.dom.window.close(); }
    }
  });
}

test('Gemini: an infinite-scroller that cannot scroll leaves scrolling to the parent that can', async () => {
  const gemini = plainProviders[2];
  const page = simulatedPage({ ...gemini, scrollerTag: 'section' }, { unloaded: 6, loadMs: 120 });
  const inert = page.window.document.createElement('infinite-scroller');
  inert.style.overflowY = 'auto';
  let inertMoves = 0;
  Object.defineProperties(inert, {
    clientHeight: { get: () => 900 },
    scrollHeight: { get: () => 900 },
    scrollTop: { get: () => 0, set: () => { inertMoves += 1; } },
  });
  inert.scrollTo = () => { inertMoves += 1; };
  page.scroller.append(inert);
  inert.append(page.turns);
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), turnTexts(12));
    assert.ok(page.targets.includes(0));
    assert.equal(inertMoves, 0);
  } finally { page.dom.window.close(); }
});

test('Gemini: guard: a short chat where nothing can scroll is still saved', async () => {
  const page = simulatedPage(plainProviders[2], { count: 3 });
  try {
    const result = await page.run();
    assert.equal(result.ok, true, result.error);
    assert.deepEqual(Array.from(result.capture.messages, (message) => message.text), turnTexts(3));
    assert.ok(page.finishedAt < 10_000);
  } finally { page.dom.window.close(); }
});
