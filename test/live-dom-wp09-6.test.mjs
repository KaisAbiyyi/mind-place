// MP-R1-WP09.6 Part A: live Gate L findings, evaluated exactly as chrome.scripting serializes them.
// All page content here is synthetic.
import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { JSDOM } from 'jsdom';
import { claudeAdapter } from '../extension/providers/claude.mjs';
import { geminiAdapter } from '../extension/providers/gemini.mjs';
import { captureMatchesIdentity, resolveCaptureAdapter } from '../extension/providers/index.mjs';

const PNG = 'data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==';
const geminiUrl = 'https://gemini.google.com/app/AbCd1234efGh5678';
const claudeUrl = 'https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000';

function run(adapter, url, markup, options = '{}') {
  const dom = new JSDOM(markup, { url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  dom.window.fetch = () => assert.fail('capture must never fetch');
  try {
    const result = dom.window.eval(`(${adapter.capture.toString()})(${options})`);
    return result && typeof result.then === 'function' ? result : JSON.parse(JSON.stringify(result));
  } finally { if (!options.includes('loadHistory')) dom.window.close(); }
}

// Shape observed in Gate L: speaker labels for screen readers, several answer blocks,
// image cards wrapped in lightbox buttons, and a toolbar in the same turn.
const geminiPage = '<title>Trip ideas - Google Gemini</title><main><div class="conversation-container" id="turn1">'
  + '<user-query><h2 class="cdk-visually-hidden">You said </h2><div class="query-text"><p>Show the harbor</p></div>'
  + '<user-query-file-preview><button class="preview-image-button"><img alt="my sketch" src="' + PNG + '"></button></user-query-file-preview>'
  + '<div class="query-actions"><button>Edit</button></div></user-query>'
  + '<model-response><h2 class="cdk-visually-hidden">Gemini said</h2>'
  + '<div class="avatar-gutter"><bard-avatar><img alt="Gemini" src="' + PNG + '"></bard-avatar></div>'
  + '<message-content><div class="markdown"><p>First part.</p></div></message-content>'
  + '<response-element><single-image><figure><button class="image-button"><img alt="Harbor at dusk" src="https://lh3.googleusercontent.com/synthetic/harbor=w400"></button>'
  + '<figcaption>Synthetic harbor photo</figcaption></figure></single-image></response-element>'
  + '<message-content><div class="markdown"><p>Second part.</p></div></message-content>'
  + '<div class="response-container-footer"><message-actions><button>Share</button><mat-icon>thumb_up</mat-icon><span>Sources and related content</span></message-actions></div>'
  + '<div class="hallucination-disclaimer">Gemini can make mistakes</div>'
  + '</model-response></div></main>';

test('gemini: every authored block is kept in order, hidden speaker labels and toolbars are not', () => {
  const result = run(geminiAdapter, geminiUrl, geminiPage);
  assert.equal(result.ok, true, result.error);
  const [question, answer] = result.capture.messages;
  assert.equal(question.text, 'Show the harbor');
  assert.equal(answer.text, 'First part.\n\n[Image: Harbor at dusk]\n\nSynthetic harbor photo\n\nSecond part.');
  assert.doesNotMatch(JSON.stringify(result.capture), /You said|Gemini said|thumb_up|make mistakes|Sources and related|Share|Edit/);
  assert.equal(result.capture.title, 'Trip ideas');
  const selected = resolveCaptureAdapter(geminiUrl);
  assert.equal(captureMatchesIdentity(selected.adapter, selected.identity, result.capture, false), true);
});

test('gemini: a lightbox image is kept as a non-fetched reference with alt, caption and domain', () => {
  const result = run(geminiAdapter, geminiUrl, geminiPage);
  const [question, answer] = result.capture.messages;
  assert.equal(answer.attachments.length, 1);
  assert.deepEqual(answer.attachments[0], {
    id: 'attachment-1', name: 'Harbor at dusk', mime_type: 'image/unknown',
    source_url: 'https://lh3.googleusercontent.com/synthetic/harbor=w400', source_domain: 'lh3.googleusercontent.com',
    alt: 'Harbor at dusk', caption: 'Synthetic harbor photo',
  });
  assert.equal(question.attachments.length, 1);
  assert.equal(question.attachments[0].data_url, PNG);
  assert.equal(question.attachments[0].source_domain, undefined);
});

test('claude: a lightbox image is kept; avatar and action-bar images are not', () => {
  const result = run(claudeAdapter, claudeUrl, '<title>T - Claude</title><main>'
    + '<div data-testid="user-message">Look</div><div data-testid="assistant-message"><p>Here.</p>'
    + '<button><img alt="Chart" src="https://cdn.example.test/chart.png"></button>'
    + `<div data-testid="action-bar-copy"><img alt="copy" src="${PNG}"></div>`
    + `<span class="user-avatar"><img alt="me" src="${PNG}"></span></div></main>`);
  assert.equal(result.ok, true, result.error);
  const answer = result.capture.messages[1];
  assert.deepEqual(answer.attachments.map(item => item.name), ['Chart']);
  assert.equal(answer.attachments[0].source_domain, 'cdn.example.test');
});

// Shape of the Dec 2026 claude.ai page: the app frame's own <main> comes first and
// holds no transcript; the chat sits in a second, sibling <main>.
const claudeTwoMains = '<title>T - Claude</title>'
  + '<div><main role="presentation" class="dframe-content"><div data-testid="primary-pane"><div class="contents"></div></div></main></div>'
  + '<div><main data-testid="chat-column"><div style="overflow-y:auto"><div data-testid="transcript-list" role="feed">'
  + '<div data-testid="transcript-row"><article><div data-turn-key="t1"><div data-testid="user-message">Question</div></div></article></div>'
  + '<div data-testid="transcript-row"><article><div data-testid="assistant-message" data-turn-key="t2"><p>Answer</p></div></article></div>'
  + '</div></div></main></div>';

test('claude: the chat is read from the <main> that holds it, not the first one', () => {
  const result = run(claudeAdapter, claudeUrl, claudeTwoMains);
  assert.equal(result.ok, true, result.error);
  assert.deepEqual(result.capture.messages.map(item => [item.role, item.text]), [['user', 'Question'], ['assistant', 'Answer']]);
});

// Inside one Dec 2026 answer: a screen-reader heading, a tool/thinking status row,
// the reply itself, and the message toolbar.
test('claude: the status row and toolbar inside an answer are not stored as the answer', () => {
  const result = run(claudeAdapter, claudeUrl, '<title>T - Claude</title><main data-testid="chat-column">'
    + '<div data-testid="user-message">Question</div>'
    + '<div data-testid="assistant-message" data-turn-key="t2"><h3 class="sr-only">Claude responded</h3><div>'
    + '<div data-testid="TurnStatus"><div role="group"><span class="cds-row-label">Searched the web</span>'
    + '<span class="cds-row-subject">private reasoning summary</span><button><span aria-hidden="true">v</span></button></div>'
    + `<img alt="result" src="${PNG}"><span role="status" class="sr-only">Done</span></div>`
    + '<div data-reply-words><div class="standard-markdown"><p>Answer.</p><ul><li>One</li></ul></div></div></div>'
    + '<div><div data-testid="message-actions" role="toolbar"><button data-testid="action-bar-copy">Copy</button>'
    + '<time datetime="2026-12-16T10:00:00Z"><span aria-hidden="true">5 PM</span><span class="sr-only">December 16</span></time>'
    + '</div></div></div></main>');
  assert.equal(result.ok, true, result.error);
  const answer = result.capture.messages[1];
  assert.equal(answer.text, 'Answer.\n\n- One');
  assert.deepEqual(answer.attachments, []);
  assert.equal(answer.authored_at, '2026-12-16T10:00:00.000Z');
});

test('claude: automatic saving watches the <main> that holds the chat', async () => {
  const observerSource = readFileSync(new URL('../extension/auto-observer-claude.js', import.meta.url), 'utf8');
  const dom = new JSDOM(claudeTwoMains, { url: claudeUrl, runScripts: 'outside-only' });
  const sent = [];
  dom.window.chrome = {
    runtime: {
      id: 'synthetic',
      sendMessage: message => { sent.push(message.type); return Promise.resolve({ enabled: true }); },
      onMessage: { addListener() {}, removeListener() {} },
    },
    storage: { onChanged: { addListener() {}, removeListener() {} } },
  };
  try {
    dom.window.eval(observerSource.replace('if (globalThis.chrome?.runtime) installAutomaticObserver();',
      'installAutomaticObserver({ quietMs: 20, maxWaitMs: 60, tickMs: 10 });'));
    await new Promise(resolve => setTimeout(resolve, 150));
    assert.ok(sent.includes('auto-capture'), sent.join(','));
    dom.window.__mindPlaceAutoObserverClaude.stop();
  } finally { dom.window.close(); }
});

test('claude and gemini: no recognizable turn is reported as such, not as a loading scroll area', async () => {
  for (const [adapter, url, provider] of [[claudeAdapter, claudeUrl, 'Claude'], [geminiAdapter, geminiUrl, 'Gemini']]) {
    const loading = await run(adapter, url, '<title>T</title><main><div class="new-layout">text</div></main>',
      '{loadHistory:true,maxDurationMs:200,pollIntervalMs:10}');
    assert.equal(loading.ok, false);
    assert.ok(loading.error.includes(`No recognizable ${provider} messages were found`), loading.error);
    assert.match(loading.error, /page structure may have changed/);
    assert.doesNotMatch(loading.error, /scroll area/);
  }
});
