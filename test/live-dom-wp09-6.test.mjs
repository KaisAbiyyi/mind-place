// MP-R1-WP09.6 Part A: live Gate L findings, evaluated exactly as chrome.scripting serializes them.
// All page content here is synthetic.
import test from 'node:test';
import assert from 'node:assert/strict';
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
