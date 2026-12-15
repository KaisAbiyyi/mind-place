import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { resolveCaptureAdapter, captureAdapterForPage, captureMatchesIdentity } from '../extension/providers/index.mjs';

const id = '123e4567-e89b-12d3-a456-426614174000';
const source = 'https://claude.ai/chat/' + id;
const html = '<title>Example thread - Claude</title><main>'
  + '<div data-testid="user-message" data-message-id="u1"><p>Question</p></div>'
  + '<div data-testid="assistant-message" data-message-id="a1" data-branch-id="b2" data-regeneration-index="2" data-model="claude-test">'
  + '<p>Reply <strong>one</strong></p><button>Copy</button><div data-testid="thinking">hidden reasoning</div></div></main>';

test('Claude registry recognizes only exact saved routes and official origin', () => {
  const selected = resolveCaptureAdapter(source);
  assert.equal(selected.adapter.id, 'claude');
  assert.equal(selected.identity.conversationId, id);
  // MP-ADR-019: bounded manual history and opt-in loaded-only automatic saving.
  assert.equal(selected.adapter.capabilities.manualHistory, true);
  assert.equal(selected.adapter.capabilities.automaticLoadedDom, true);
  assert.deepEqual(selected.adapter.automatic.origins, ['https://claude.ai/*']);
  assert.equal(captureAdapterForPage('https://claude.ai/').id, 'claude');
  assert.equal(resolveCaptureAdapter('https://claude.ai/project/' + id + '/chat/' + id).identity.conversationId, id);
  for (const url of [
    source + '/other', source + '?temporary=1', source + '#fragment',
    source.replace('claude.ai','claude.ai.evil.test'), source.replace('https:','http:'),
    source.replace('claude.ai','alice@claude.ai'), source.replace('claude.ai','claude.ai:8888'),
    'https://claude.ai/project/nope/chat/' + id, 'https://claude.ai/', 'https://claude.ai/chat/not-uuid',
  ]) assert.equal(resolveCaptureAdapter(url), null, url);
});

test('self-contained Claude reader preserves explicit observed model/branch metadata', () => {
  const { adapter, identity } = resolveCaptureAdapter(source);
  const dom = new JSDOM(html, { url: source, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  dom.window.fetch = () => assert.fail('provider network must not be accessed');
  dom.window.scrollTo = () => assert.fail('history must not be scrolled');
  try {
    const read = options => dom.window.eval('(' + adapter.capture.toString() + ')(' + JSON.stringify(options) + ')');
    const result = read({});
    assert.equal(result.ok, true, result.error);
    assert.equal(captureMatchesIdentity(adapter, identity, result.capture, false), true);
    assert.equal(result.capture.capture_method, 'manual-dom');
    assert.equal(result.capture.completeness, 'partial');
    assert.equal(result.capture.messages.length, 2);
    assert.equal(result.capture.messages[0].id, 'claude:user:u1');
    assert.equal(result.capture.messages[1].id, 'claude:assistant:a1:branch-b2:regen-2');
    assert.equal(result.capture.messages[1].model, 'claude-test');
    assert.equal(result.capture.messages[0].format, 'plain');
    assert.equal(result.capture.messages[1].format, 'markdown');
    assert.equal(result.capture.messages[1].text, 'Reply **one**');
    assert.ok(!JSON.stringify(result).includes('hidden reasoning'));
    const automatic = read({ automatic:true });
    assert.equal(automatic.ok, true, automatic.error);
    assert.equal(automatic.capture.capture_method, 'automatic-dom');
    assert.equal(captureMatchesIdentity(adapter, identity, automatic.capture, true), true);
    assert.equal(read({ automatic:true, loadHistory:true }).ok, false);
    const privateTag = dom.window.document.createElement('button');
    privateTag.setAttribute('aria-pressed','true');
    privateTag.setAttribute('aria-label','Temporary Chat');
    dom.window.document.body.append(privateTag);
    assert.equal(read({}).ok, false);
  } finally { dom.window.close(); }
});

test('Claude refuses ambiguous messages and never invents absent provider metadata', () => {
  const { adapter } = resolveCaptureAdapter(source);
  const dom = new JSDOM('<title>Partial - Claude</title><main><div data-testid="user-message">Text</div></main>', { url: source, runScripts:'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  try {
    const result = dom.window.eval('(' + adapter.capture.toString() + ')()');
    assert.equal(result.ok, true);
    assert.match(result.capture.warnings.join(' '), /fingerprint/);
    assert.equal(result.capture.messages[0].model, undefined);
    assert.equal(result.capture.messages[0].authored_at, undefined);
    assert.match(result.capture.messages[0].id, /^claude:user:fp-[0-9a-f]{8}$/);
    // Identical unlabeled turns are disambiguated, never positional.
    dom.window.document.querySelector('main').innerHTML = '<div data-testid="user-message">Same</div><div data-testid="user-message">Same</div>';
    const twice = dom.window.eval('(' + adapter.capture.toString() + ')()').capture.messages.map(m => m.id);
    assert.equal(twice[1], twice[0] + '-2');
    dom.window.document.querySelector('main').innerHTML = '<div data-testid="assistant-message" data-message-id="same">One</div>'
      + '<div data-testid="assistant-message" data-message-id="same">Two</div>';
    assert.equal(dom.window.eval('(' + adapter.capture.toString() + ')()').ok, false);
  } finally { dom.window.close(); }
});

test('Claude drops volatile assistant UI time, preserving unchanged capture and real edits', () => {
  const { adapter } = resolveCaptureAdapter(source);
  const dom = new JSDOM('<title>Clock - Claude</title><main><div data-testid="user-message">Question</div><div data-testid="assistant-message"><p>Stable answer</p><span data-testid="relative-time">10 minutes ago</span></div></main>', { url: source, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  try {
    const read = () => dom.window.eval('(' + adapter.capture.toString() + ')()');
    const first = read();
    assert.equal(first.capture.messages[1].text, 'Stable answer');
    dom.window.document.querySelector('[data-testid="relative-time"]').textContent = '2 hours ago';
    const same = read();
    assert.deepEqual(same.capture.messages, first.capture.messages);
    // Unlabelled relative clock fallback observed in an actual owner Claude capture.
    dom.window.document.querySelector('[data-testid="assistant-message"]').innerHTML = '<p>Stable answer</p><span>2 hours ago</span>';
    assert.deepEqual(read().capture.messages, first.capture.messages);
    dom.window.document.querySelector('[data-testid="assistant-message"]').innerHTML = '<p>Changed answer</p><span>2 hours ago</span>';
    assert.equal(read().capture.messages[1].text, 'Changed answer');
    dom.window.document.querySelector('[data-testid="assistant-message"]').innerHTML = '<p>Something happened 2 hours ago</p>';
    assert.equal(read().capture.messages[1].text, 'Something happened 2 hours ago');
  } finally { dom.window.close(); }
});
