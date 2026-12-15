// MP-R1-WP09.5 / MP-ADR-019 D3-D4: Claude and Gemini safe attachments and bounded
// manual history scrolling, evaluated exactly as chrome.scripting serializes them.
import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { claudeAdapter } from '../extension/providers/claude.mjs';
import { geminiAdapter } from '../extension/providers/gemini.mjs';
import { captureMatchesIdentity, resolveCaptureAdapter } from '../extension/providers/index.mjs';

const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
const WEBP = 'data:image/webp;base64,UklGRhoAAABXRUJQVlA4TA0AAAAvAAAAEAcQERGIiP4HAA==';
const providers = {
  claude: {
    adapter: claudeAdapter,
    url: 'https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000',
    other: 'https://claude.ai/chat/223e4567-e89b-12d3-a456-426614174000',
    turn: (role, body, id) => `<div data-testid="${role}-message"${id ? ` data-message-id="${id}"` : ''}>${body}</div>`,
    shell: turns => `<title>T - Claude</title><main>${turns}</main>`,
    scrollShell: '<title>Long - Claude</title><main><section id="scroller" style="overflow-y:auto"><div id="turns"></div></section></main>',
    thinking: body => `<div data-testid="thinking-block">${body}</div>`,
    fileChip: name => `<div data-testid="file-thumbnail" aria-label="${name}"><span>${name}</span></div>`,
    artifactChip: name => `<div data-testid="artifact-preview" aria-label="${name}"><button>Open</button></div>`,
  },
  gemini: {
    adapter: geminiAdapter,
    url: 'https://gemini.google.com/app/AbCd1234efGh5678',
    other: 'https://gemini.google.com/app/ZyXw9876vuTs5432',
    turn: (role, body, id) => role === 'user'
      ? `<user-query${id ? ` data-message-id="${id}"` : ''}><div class="query-text">${body}</div></user-query>`
      : `<model-response${id ? ` data-response-id="${id}"` : ''}><div class="markdown">${body}</div></model-response>`,
    shell: turns => `<title>T - Gemini</title><main>${turns}</main>`,
    scrollShell: '<title>Long - Gemini</title><main><infinite-scroller id="scroller"><div id="turns"></div></infinite-scroller></main>',
    thinking: body => `<div class="model-thoughts">${body}</div>`,
    fileChip: name => `<div data-test-id="uploaded-file" title="${name}"><span>${name}</span></div>`,
    artifactChip: name => `<immersive-entry-chip aria-label="${name}"><button>Open</button></immersive-entry-chip>`,
  },
};

function oneShot(provider, turns) {
  const entry = providers[provider];
  const dom = new JSDOM(entry.shell(turns), { url: entry.url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  dom.window.fetch = () => assert.fail('capture must never fetch');
  try {
    const result = dom.window.eval(`(${entry.adapter.capture.toString()})({})`);
    return JSON.parse(JSON.stringify(result));
  } finally { dom.window.close(); }
}

for (const provider of ['claude', 'gemini']) {
  const entry = providers[provider];

  test(`${provider}: safe inline raster is copied; SVG, malformed and oversized data stay honest references`, () => {
    const huge = 'data:image/png;base64,' + 'A'.repeat(Math.ceil(9 * 1024 * 1024 * 4 / 3));
    const result = oneShot(provider, entry.turn('user', 'Pictures', 'u1') + entry.turn('assistant',
      `<p>See</p><img alt="png" src="${PNG}"><img alt="webp" src="${WEBP}">`
      + '<img alt="svg" src="data:image/svg+xml;base64,PHN2Zy8+"><img alt="html" src="data:text/html;base64,PGI+">'
      + '<img alt="bad" src="data:image/png;base64,@@@="><img alt="huge" src="' + huge + '">'
      + '<img alt="remote" src="https://cdn.example.test/a.png"><img alt="blob" src="blob:https://x/1">'
      + `<img alt="long" src="https://cdn.example.test/${'x'.repeat(1100)}.png">`, 'a1'));
    assert.equal(result.ok, true, result.error);
    const [png, webp, svg, html, bad, big, remote, blob, long] = result.capture.messages[1].attachments;
    assert.equal(png.data_url, PNG); assert.equal(png.mime_type, 'image/png');
    assert.equal(webp.data_url, WEBP); assert.equal(webp.mime_type, 'image/webp');
    for (const refused of [svg, html, bad, big, blob, long]) {
      assert.equal(refused.data_url, undefined, refused.name);
      assert.equal(refused.source_url, undefined, refused.name);
      assert.ok(refused.unavailable_reason, refused.name);
    }
    assert.match(svg.unavailable_reason, /not supported/);
    assert.match(bad.unavailable_reason, /malformed/);
    assert.match(big.unavailable_reason, /size limit/);
    assert.match(blob.unavailable_reason, /transient/);
    assert.equal(remote.source_url, 'https://cdn.example.test/a.png');
    assert.ok(result.capture.messages.every(message => message.attachments.every(attachment => !('asset_path' in attachment))));
    assert.match(result.capture.warnings.join(' '), /references only/);
    assert.match(result.capture.warnings.join(' '), /unavailable reason/);
    const selected = resolveCaptureAdapter(entry.url);
    assert.equal(captureMatchesIdentity(selected.adapter, selected.identity, result.capture, false), true);
  });

  test(`${provider}: per-message and total attachment caps are enforced with warnings`, () => {
    const images = count => Array.from({ length: count }, (_, index) => `<img alt="i${index}" src="https://cdn.example.test/${index}.png">`).join('');
    const turns = Array.from({ length: 9 }, (_, index) => entry.turn(index % 2 ? 'assistant' : 'user', `Turn ${index}${images(20)}`, `m${index}`)).join('');
    const result = oneShot(provider, turns);
    assert.equal(result.ok, true, result.error);
    const counts = result.capture.messages.map(message => message.attachments.length);
    assert.ok(counts.every(count => count <= 16));
    assert.equal(counts.reduce((sum, count) => sum + count, 0), 120);
    assert.match(result.capture.warnings.join(' '), /attachment count limit/);
    assert.match(result.capture.warnings.join(' '), /first 120/);
  });

  test(`${provider}: inline media is capped at 16 MiB across a capture`, () => {
    const six = 'data:image/png;base64,' + Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(6 * 1024 * 1024 - 8)]).toString('base64');
    const result = oneShot(provider, entry.turn('user', 'q', 'u1') + entry.turn('assistant', `<img alt="a" src="${six}"><img alt="b" src="${six}"><img alt="c" src="${six}">`, 'a1'));
    assert.equal(result.ok, true, result.error);
    const [a, b, c] = result.capture.messages[1].attachments;
    assert.ok(a.data_url && b.data_url);
    assert.equal(c.data_url, undefined);
    assert.match(c.unavailable_reason, /size limit/);
  });

  test(`${provider}: avatars, UI icons and reasoning images are not attachments; file and artifact chips are honest metadata`, () => {
    const result = oneShot(provider, entry.turn('user', `${entry.fileChip('report.pdf')}Please read`, 'u1')
      + entry.turn('assistant', `<button><img alt="avatar" src="${PNG}"></button><img aria-hidden="true" src="${PNG}"><img width="16" alt="icon" src="${PNG}">`
        + entry.thinking(`<img alt="thought" src="${PNG}">secret`) + `<p>Answer</p>${entry.artifactChip('Sales chart')}`, 'a1'));
    assert.equal(result.ok, true, result.error);
    const [user, answer] = result.capture.messages;
    assert.equal(user.text, 'Please read');
    assert.deepEqual(user.attachments, [{ id: 'attachment-1', name: 'report.pdf', mime_type: 'application/pdf',
      unavailable_reason: user.attachments[0].unavailable_reason }]);
    assert.match(user.attachments[0].unavailable_reason, /not exposed as a safe readable file URL/);
    assert.equal(answer.attachments.length, 1);
    assert.equal(answer.attachments[0].name, 'Sales chart');
    assert.ok(answer.attachments[0].unavailable_reason);
    assert.equal(answer.text, 'Answer\n\n[Artifact: Sales chart]');
    assert.doesNotMatch(JSON.stringify(result), /secret|avatar|thought/);
  });
}

// IR P2-3 / P2-4 (MP-R1-WP09.5 re-review fixes).
for (const provider of ['claude', 'gemini']) {
  const entry = providers[provider];
  const chipWith = (name, inner) => entry.fileChip(name).replace('</div>', `${inner}</div>`);

  test(`${provider}: a small file-type icon inside a file card is not taken as the attachment image`, () => {
    const result = oneShot(provider, entry.turn('user',
      `${chipWith('report.pdf', `<img width="16" height="16" alt="pdf" src="${PNG}">`)}`
      + `${chipWith('notes.pdf', `<span aria-hidden="true"><img alt="doc" src="${PNG}"></span>`)}`
      + `${chipWith('photo.png', `<img alt="thumb" src="${PNG}">`)}Please read`, 'u1')
      + entry.turn('assistant', '<p>Answer</p>', 'a1'));
    assert.equal(result.ok, true, result.error);
    const [pdf, notes, photo] = result.capture.messages[0].attachments;
    for (const document of [pdf, notes]) {
      assert.equal(document.data_url, undefined, document.name);
      assert.match(document.unavailable_reason, /not exposed as a safe readable file URL/, document.name);
    }
    assert.equal(photo.data_url, PNG);
  });

  test(`${provider}: an empty inline image payload is one unavailable attachment, not a failed capture`, () => {
    const result = oneShot(provider, entry.turn('user', 'q', 'u1')
      + entry.turn('assistant', `<p>See</p><img alt="empty" src="data:image/png;base64,"><img alt="ok" src="${PNG}">`, 'a1'));
    assert.equal(result.ok, true, result.error);
    const [empty, ok] = result.capture.messages[1].attachments;
    assert.equal(empty.data_url, undefined);
    assert.match(empty.unavailable_reason, /malformed/);
    assert.equal(ok.data_url, PNG);
  });
}

test('chatgpt: an empty inline image payload is one unavailable attachment, not a failed capture', async () => {
  const { chatGptAdapter } = await import('../extension/providers/chatgpt.mjs');
  const dom = new JSDOM(`<title>E - ChatGPT</title><main><div data-message-author-role="user" data-message-id="u1">Picture</div><div data-message-author-role="assistant" data-message-id="a1">Here<img alt="empty" src="data:image/png;base64,"></div></main>`,
    { url: 'https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000', runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  try {
    const result = dom.window.eval(`(${chatGptAdapter.capture.toString()})({})`);
    assert.equal(result.ok, true, result.error);
    const [empty] = result.capture.messages[1].attachments;
    assert.equal(empty.data_url, undefined);
    assert.match(empty.unavailable_reason, /malformed/);
  } finally { dom.window.close(); }
});

// ---- Bounded manual history scrolling ------------------------------------------------
const options = { loadHistory: true, operationId: 'scroll-test', pollIntervalMs: 10, settleMs: 60, maxDurationMs: 4000 };

// A scroll container that renders a three-turn window. With `prepend`, older history is
// only loaded when the top is reached: scrollHeight grows and scrollTop jumps down.
function virtualPage(provider, { count = 12, ids = true, delayMs = 20, onScroll, prepend = false, media = false } = {}) {
  const entry = providers[provider];
  const dom = new JSDOM(entry.scrollShell, { url: entry.url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  let network = 0;
  dom.window.fetch = () => { network += 1; throw new Error('capture must not fetch provider data'); };
  let loadedFrom = prepend ? count - 6 : 0;
  let position = (count - loadedFrom - 3) * 100;
  let moves = 0;
  const scroller = dom.window.document.querySelector('#scroller');
  const turns = dom.window.document.querySelector('#turns');
  const render = () => {
    const start = loadedFrom + Math.min(count - loadedFrom - 3, Math.max(0, Math.floor(position / 100)));
    turns.innerHTML = Array.from({ length: 3 }, (_, offset) => {
      const index = start + offset;
      const images = media ? Array.from({ length: 16 }, (_, image) => `<img alt="m${index}-${image}" src="https://cdn.example.test/${index}-${image}.png">`).join('') : '';
      return entry.turn(index % 2 ? 'assistant' : 'user', `Turn ${index}${images}`, ids ? `m${index}` : null);
    }).join('');
    [...turns.children].forEach((element, offset) => {
      const index = start + offset - loadedFrom;
      element.getBoundingClientRect = () => ({ top: index * 100 - position, bottom: index * 100 - position + 100, height: 100, width: 500 });
    });
  };
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 300, height: 300, width: 500 });
  Object.defineProperties(scroller, {
    clientHeight: { get: () => 300 },
    scrollHeight: { get: () => (count - loadedFrom) * 100 },
    scrollTop: { get: () => position, set: value => {
      position = Math.max(0, Math.min((count - loadedFrom - 3) * 100, value));
      moves += 1;
      onScroll?.({ dom, moves });
      if (prepend && position === 0 && loadedFrom > 0) {
        dom.window.setTimeout(() => {
          const added = Math.min(4, loadedFrom);
          loadedFrom -= added;
          position += added * 100;
          render();
        }, delayMs * 2);
      }
      dom.window.setTimeout(render, delayMs);
    } },
  });
  scroller.scrollTo = ({ top }) => { scroller.scrollTop = top; };
  render();
  const initialTop = position;
  const run = (overrides = {}) => dom.window.eval(`(${entry.adapter.capture.toString()})(${JSON.stringify({ ...options, ...overrides })})`);
  return { dom, scroller, run, initialTop, get moves() { return moves; }, get network() { return network; }, get position() { return position; } };
}
const texts = result => JSON.parse(JSON.stringify(result.capture.messages.map(message => message.text.replace(/\n.*/s, ''))));

for (const provider of ['claude', 'gemini']) {
  test(`${provider}: manual scrolling accumulates every window in order and restores the offset`, async () => {
    const page = virtualPage(provider);
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(texts(result), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
      assert.equal(result.capture.capture_method, 'manual-dom');
      assert.equal(result.capture.completeness, 'partial');
      assert.match(result.capture.warnings[0], /Manual scrolling collected/);
      assert.equal(page.scroller.scrollTop, page.initialTop);
      assert.equal(page.network, 0);
      assert.equal(page.dom.window.__mindPlaceManualScroll, undefined);
      assert.ok(page.moves > 5);
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: turns without provider IDs keep stable non-positional identities across windows`, async () => {
    const page = virtualPage(provider, { ids: false });
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(texts(result), Array.from({ length: 12 }, (_, index) => `Turn ${index}`));
      assert.equal(new Set(result.capture.messages.map(message => message.id)).size, 12);
      assert.ok(result.capture.messages.every(message => /fp-[0-9a-f]{8}$/.test(message.id)));
      assert.match(result.capture.warnings.join(' '), /fingerprint/);
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: history that prepends at the top (scrollHeight grows, scrollTop jumps) is still swept`, async () => {
    const page = virtualPage(provider, { prepend: true, count: 14 });
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.deepEqual(texts(result), Array.from({ length: 14 }, (_, index) => `Turn ${index}`));
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: Stop & save keeps collected history; Cancel sends nothing; both restore the offset`, async () => {
    const stopped = virtualPage(provider, { onScroll: ({ dom, moves }) => { if (moves === 2) dom.window.document.querySelector('[data-mind-place-stop]')?.click(); } });
    try {
      const result = await stopped.run();
      assert.equal(result.ok, true, result.error);
      assert.ok(result.capture.messages.length >= 3);
      assert.match(result.capture.warnings.join(' '), /stopped by the user/);
      assert.equal(stopped.scroller.scrollTop, stopped.initialTop);
    } finally { stopped.dom.window.close(); }
    const cancelled = virtualPage(provider, { onScroll: ({ dom, moves }) => { if (moves === 1) dom.window.document.querySelector('[data-mind-place-cancel]')?.click(); } });
    try {
      const result = await cancelled.run();
      assert.equal(result.ok, false);
      assert.match(result.error, /cancel/i);
      assert.equal(result.capture, undefined);
      assert.equal(cancelled.scroller.scrollTop, cancelled.initialTop);
      assert.equal(cancelled.dom.window.document.querySelector('[data-mind-place-capture]'), null);
    } finally { cancelled.dom.window.close(); }
  });

  test(`${provider}: the popup control and finish hooks drive the same page job`, async () => {
    const page = virtualPage(provider, { onScroll: ({ dom, moves }) => {
      if (moves === 3) dom.window.eval(`(${providers[provider].adapter.control.toString()})('scroll-test', 'stop')`);
    } });
    try {
      const result = await page.run();
      assert.equal(result.ok, true, result.error);
      assert.match(result.capture.warnings.join(' '), /stopped by the user/);
      page.dom.window.eval(`(${providers[provider].adapter.finish.toString()})('scroll-test', 'Saved locally.')`);
      const panel = page.dom.window.document.querySelector('[data-mind-place-capture="scroll-test"]');
      assert.equal(panel.querySelector('[role="status"]').textContent, 'Saved locally.');
      assert.equal(page.dom.window.eval(`(${providers[provider].adapter.control.toString()})('other', 'stop')`), false);
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: navigation or private mode during loading aborts without a payload`, async () => {
    const navigated = virtualPage(provider, { onScroll: ({ dom, moves }) => { if (moves === 2) dom.window.history.pushState({}, '', providers[provider].other); } });
    try {
      const result = await navigated.run();
      assert.equal(result.ok, false);
      assert.match(result.error, /changed|navigat/i);
    } finally { navigated.dom.window.close(); }
    const privateMode = virtualPage(provider, { onScroll: ({ dom, moves }) => {
      if (moves === 2) dom.window.document.body.insertAdjacentHTML('beforeend', '<div role="status">Temporary chat</div>');
    } });
    try {
      const result = await privateMode.run();
      assert.equal(result.ok, false);
      assert.match(result.error, /private|temporary/i);
    } finally { privateMode.dom.window.close(); }
  });

  test(`${provider}: the time budget ends loading with an explicit warning`, async () => {
    const page = virtualPage(provider, { count: 40, delayMs: 30 });
    try {
      const result = await page.run({ maxDurationMs: 400 });
      assert.equal(result.ok, true, result.error);
      assert.ok(result.capture.messages.length < 40);
      assert.match(result.capture.warnings.join(' '), /time budget/);
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: attachment references are capped across collected windows`, async () => {
    const page = virtualPage(provider, { media: true });
    try {
      // 16 images per turn make each read heavy; give the job room so the cap,
      // not the time budget, is what ends collection on a loaded CI machine.
      const result = await page.run({ maxDurationMs: 30000 });
      assert.equal(result.ok, true, result.error);
      assert.equal(result.capture.messages.reduce((sum, message) => sum + message.attachments.length, 0), 120);
      assert.match(result.capture.warnings.join(' '), /first 120 collected attachments/);
    } finally { page.dom.window.close(); }
  });

  test(`${provider}: a second manual job and automatic reads are refused while one is running`, async () => {
    const page = virtualPage(provider);
    try {
      const first = page.run();
      assert.equal(page.run().constructor.name, 'Promise');
      assert.match((await page.run()).error, /already loading/);
      assert.match(page.dom.window.eval(`(${providers[provider].adapter.capture.toString()})({ automatic: true })`).error, /paused/);
      assert.equal((await first).ok, true);
    } finally { page.dom.window.close(); }
  });
}

// Pre-existing defect found during WP09.5: the grouped base64 pattern overflowed V8's
// stack for inline images above ~3 MiB, failing the whole ChatGPT capture.
test('chatgpt: a 6 MiB inline image no longer aborts the capture', async () => {
  const { chatGptAdapter } = await import('../extension/providers/chatgpt.mjs');
  const six = 'data:image/png;base64,' + Buffer.concat([Buffer.from('89504e470d0a1a0a', 'hex'), Buffer.alloc(6 * 1024 * 1024 - 8)]).toString('base64');
  const dom = new JSDOM(`<title>Big - ChatGPT</title><main><div data-message-author-role="user" data-message-id="u1">Picture</div><div data-message-author-role="assistant" data-message-id="a1">Here<img alt="big" src="${six}"></div></main>`,
    { url: 'https://chatgpt.com/c/123e4567-e89b-12d3-a456-426614174000', runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  try {
    const result = dom.window.eval(`(${chatGptAdapter.capture.toString()})({})`);
    assert.equal(result.ok, true, result.error);
    assert.equal(result.capture.messages[1].attachments[0].data_url.length, six.length);
  } finally { dom.window.close(); }
});
