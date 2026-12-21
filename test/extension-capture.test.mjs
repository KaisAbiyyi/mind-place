import test from 'node:test';
import assert from 'node:assert/strict';
import { JSDOM } from 'jsdom';
import { captureConversation, parseChatGptConversationUrl } from '../extension/capture.mjs';

const conversationId = '123e4567-e89b-12d3-a456-426614174000';
const directUrl = `https://chatgpt.com/c/${conversationId}`;
const projectUrl = `https://chatgpt.com/g/project_workspace/c/${conversationId}`;

function runCapture(html, url = directUrl) {
  const dom = new JSDOM(html, { url, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  let remoteRequests = 0;
  dom.window.fetch = () => { remoteRequests += 1; throw new Error('remote access is forbidden in capture tests'); };
  const result = dom.window.eval(`(${captureConversation.toString()})()`);
  return { dom, result, get remoteRequests() { return remoteRequests; } };
}

test('accepts only the exact ChatGPT conversation routes in direct and project form', () => {
  assert.deepEqual(parseChatGptConversationUrl(directUrl), {
    conversationId,
    sourceUrl: directUrl,
  });
  assert.deepEqual(parseChatGptConversationUrl(projectUrl), {
    conversationId,
    sourceUrl: projectUrl,
  });
  for (const url of [
    'https://chatgpt.com/',
    'https://chatgpt.com/share/123',
    `https://chatgpt.com/c/${conversationId}/extra`,
    `https://evilchatgpt.com/c/${conversationId}`,
    `http://chatgpt.com/c/${conversationId}`,
    `https://chatgpt.com:444/c/${conversationId}`,
    `https://person@chatgpt.com/c/${conversationId}`,
    'https://chatgpt.com/c/not-a-uuid',
  ]) {
    assert.equal(parseChatGptConversationUrl(url), null, url);
  }
});

test('captures only rendered user and assistant messages with Markdown semantics and partial provenance', () => {
  const { result } = runCapture(`
    <title>Example conversation - ChatGPT</title>
    <main>
      <div data-message-author-role="user" data-message-id="user-identity-1">
        <p>Please inspect this <a href="https://example.test/docs">guide</a>.</p>
      </div>
      <div data-message-author-role="assistant" data-message-id="assistant-identity-1">
        <p>Here is code:</p>
        <pre><code class="language-js">const answer = 42;\nconsole.log(answer);</code></pre>
        <p>Inline <code>const id = 1;</code> and <code>tick \`mark\`</code>.</p>
        <p>Math: <span class="katex"><annotation encoding="application/x-tex">x^2 + y^2</annotation></span></p>
        <p><strong>Rendered answer</strong></p>
      </div>
    </main>`);

  assert.equal(result.ok, true);
  const capture = result.capture;
  assert.equal(capture.schema_version, 1);
  assert.equal(capture.provider, 'chatgpt');
  assert.equal(capture.conversation_id, conversationId);
  assert.equal(capture.source_url, directUrl);
  assert.equal(capture.capture_method, 'manual-dom');
  assert.equal(capture.completeness, 'partial');
  assert.ok(capture.warnings.some((warning) => /currently rendered|loaded in the page/i.test(warning)));
  assert.equal(capture.messages.length, 2);
  assert.equal(capture.messages[0].id, 'user-identity-1');
  assert.equal(capture.messages[0].role, 'user');
  assert.equal(capture.messages[0].format, 'markdown');
  assert.match(capture.messages[0].text, /\[guide\]\(https:\/\/example\.test\/docs\)/);
  assert.equal(capture.messages[1].id, 'assistant-identity-1');
  assert.match(capture.messages[1].text, /```js[\s\S]*const answer = 42;[\s\S]*```/);
  assert.match(capture.messages[1].text, /`const id = 1;`/);
  assert.match(capture.messages[1].text, /`` tick `mark` ``/);
  assert.match(capture.messages[1].text, /\$x\^2 \+ y\^2\$/);
  assert.match(capture.messages[1].text, /\*\*Rendered answer\*\*/);
});

test('keeps headings, numbered and nested lists, tables and quotes of an answer, and the line breaks of a question', () => {
  const { result } = runCapture(`
    <title>Formatting - ChatGPT</title>
    <main>
      <div data-message-author-role="user" data-message-id="user-1"><div class="whitespace-pre-wrap">First line\n# not a heading\n* literal *</div></div>
      <div data-message-author-role="assistant" data-message-id="assistant-1"><div class="markdown">
        <h2>Plan</h2>
        <p>Pick <strong>one</strong> of 2 * 3.</p>
        <ol start="3"><li><p>Grind</p><ul><li>Fine</li><li>Coarse</li></ul></li><li>Pour</li></ol>
        <table><thead><tr><th>Step</th><th>Water</th></tr></thead><tbody><tr><td>Bloom</td><td>40 | 50 g</td></tr></tbody></table>
        <blockquote><p>Slow is smooth.</p></blockquote>
        <hr>
        <pre><code class="language-sh">echo one\n\n\n\necho two</code></pre>
      </div></div>
    </main>`);
  assert.equal(result.ok, true, result.error);
  const [question, answer] = result.capture.messages;
  assert.equal(question.format, 'plain');
  assert.equal(question.text, 'First line\n# not a heading\n* literal *');
  assert.equal(answer.text, [
    '## Plan', '', 'Pick **one** of 2 \\* 3.', '',
    '3. Grind', '   - Fine', '   - Coarse', '4. Pour', '',
    '| Step | Water |', '| --- | --- |', '| Bloom | 40 \\| 50 g |', '',
    '> Slow is smooth.', '', '---', '',
    '```sh', 'echo one', '', '', '', 'echo two', '```',
  ].join('\n'));
});

test('retains image references without fetching remote media and inlines only small safe image data', () => {
  const { result, remoteRequests } = runCapture(`
    <main><div data-message-author-role="assistant">
      <p>See the picture.</p>
      <img src="https://files.example.test/image.png?token=short" alt="reference image">
      <img src="data:image/png;base64,iVBORw0KGgo=" alt="small inline image">
      <img src="data:image/svg+xml;base64,PHN2Zy8+" alt="unsafe inline image">
      <img src="data:image/png;base64,not-base64!" alt="malformed inline image">
      <a download="plan.pdf" href="https://files.example.test/plan.pdf">plan.pdf</a>
    </div></main>`);

  assert.equal(result.ok, true);
  const attachments = result.capture.messages[0].attachments;
  assert.equal(attachments.length, 5);
  assert.equal(attachments[0].source_url, 'https://files.example.test/image.png?token=short');
  assert.equal(Object.hasOwn(attachments[0], 'data_url'), false);
  assert.equal(attachments[1].mime_type, 'image/png');
  assert.equal(attachments[1].data_url, 'data:image/png;base64,iVBORw0KGgo=');
  assert.equal(attachments[2].data_url, undefined);
  assert.match(attachments[2].unavailable_reason, /not supported|unsafe/i);
  assert.equal(attachments[3].data_url, undefined);
  assert.match(attachments[3].unavailable_reason, /malformed/i);
  assert.equal(attachments[4].name, 'plan.pdf');
  assert.equal(attachments[4].mime_type, 'application/pdf');
  assert.equal(attachments[4].source_url, 'https://files.example.test/plan.pdf');
  assert.equal(remoteRequests, 0);
});

test('keeps unsupported AVIF as an unavailable reference while retaining conversation text', () => {
  const { result } = runCapture(`
    <main><div data-message-author-role="assistant">
      <p>The answer remains available.</p>
      <img src="data:image/avif;base64,AAAA" alt="AVIF attachment">
    </div></main>`);

  assert.equal(result.ok, true);
  const message = result.capture.messages[0];
  assert.match(message.text, /^The answer remains available\./);
  assert.equal(message.attachments[0].mime_type, 'image/avif');
  assert.match(message.attachments[0].unavailable_reason, /not supported/i);
  assert.equal(Object.hasOwn(message.attachments[0], 'data_url'), false);
  assert.equal(Object.hasOwn(message.attachments[0], 'source_url'), false);
  assert.ok(result.capture.warnings.some((warning) => /could not be copied/i.test(warning)));
});

test('fallback message identities remain stable when more earlier messages are rendered', () => {
  const { result: first } = runCapture(`
    <main><div data-message-author-role="assistant">The same answer</div></main>`);
  const { result: second } = runCapture(`
    <main>
      <div data-message-author-role="user">An earlier question</div>
      <div data-message-author-role="assistant">The same answer</div>
    </main>`);

  assert.equal(first.ok, true);
  assert.equal(second.ok, true);
  assert.equal(first.capture.messages[0].id, second.capture.messages[1].id);
});

test('rejects non-conversation and active Temporary Chat pages before producing a capture', () => {
  const page = '<main><div data-message-author-role="user">Hello</div></main>';
  const ordinary = runCapture(page, 'https://chatgpt.com/');
  assert.equal(ordinary.result.ok, false);
  assert.match(ordinary.result.error, /conversation/i);

  const temporary = runCapture(`
    <header><button aria-label="Temporary Chat" aria-pressed="true">Temporary Chat</button></header>
    ${page}`);
  assert.equal(temporary.result.ok, false);
  assert.match(temporary.result.error, /temporary/i);

  const urlMarkedTemporary = runCapture(page, `${directUrl}?temporary-chat=true`);
  assert.equal(urlMarkedTemporary.result.ok, false);
  assert.match(urlMarkedTemporary.result.error, /temporary/i);
});

test('does not treat a hidden inactive Temporary Chat option as an active private chat', () => {
  const { result } = runCapture(`
    <header>
      <button hidden aria-hidden="true">Turn on Temporary Chat</button>
      <div role="menu" hidden><div role="menuitem">Temporary Chat</div></div>
      <button>Turn on Temporary Chat</button>
    </header>
    <main><div data-message-author-role="user">Visible conversation</div></main>`);

  assert.equal(result.ok, true);
  assert.equal(result.capture.messages[0].text, 'Visible conversation');
});

test('retains an 80 KB rendered answer in full rather than silently truncating it', () => {
  const longText = 'x'.repeat(80_000);
  const { result } = runCapture(`<main><div data-message-author-role="assistant">${longText}</div></main>`);

  assert.equal(result.ok, true);
  assert.equal(result.capture.messages[0].text, longText);
});

test('fails clearly when one rendered message exceeds the 4 MiB cap', () => {
  const oversizedText = 'x'.repeat(4 * 1024 * 1024 + 1);
  const { result } = runCapture(`<main><div data-message-author-role="assistant">${oversizedText}</div></main>`);

  assert.equal(result.ok, false);
  assert.match(result.error, /4\s*MiB|4\s*MB|4\s*megabyte/i);
  assert.match(result.error, /nothing was saved/i);
});

test('fails clearly instead of silently dropping messages past the 10,000 message cap', () => {
  const messages = Array.from({ length: 10_001 }, (_, index) =>
    `<div data-message-author-role="user" data-message-id="u-${index}">Question ${index}</div>`).join('');
  const { result } = runCapture(`<main>${messages}</main>`);

  assert.equal(result.ok, false);
  assert.match(result.error, /10,000 rendered messages/i);
  assert.match(result.error, /nothing was saved/i);
});

test('fails clearly when complete rendered text exceeds the whole-capture JSON cap', () => {
  const largeAnswer = 'x'.repeat(4 * 1024 * 1024);
  const messages = Array.from({ length: 8 }, (_, index) =>
    `<div data-message-author-role="assistant" data-message-id="a-${index}">${largeAnswer}</div>`).join('');
  const { result } = runCapture(`<main>${messages}</main>`);

  assert.equal(result.ok, false);
  assert.match(result.error, /31 MiB .* limit/i);
  assert.match(result.error, /nothing was saved/i);
});

test('block elements inside ChatGPT table cells stay on a single valid GFM table row', () => {
  const { result } = runCapture(`
    <title>Table blocks - ChatGPT</title>
    <main>
      <div data-message-author-role="assistant" data-message-id="table-blocks-1"><div class="markdown">
        <table>
          <thead><tr><th>Item</th><th>Notes</th></tr></thead>
          <tbody>
            <tr>
              <td><ul><li>Alpha</li><li>Beta</li></ul></td>
              <td><blockquote><p>Quoted A</p><p>Quoted B</p></blockquote><hr><ol start="2"><li>Step two</li><li>Step three</li></ol></td>
            </tr>
            <tr>
              <td><table><tr><td>Inner 1</td><td>Inner 2</td></tr><tr><td>Inner 3</td><td>a | b</td></tr></table></td>
              <td><h3>Subhead</h3><p>Final cell</p></td>
            </tr>
          </tbody>
        </table>
      </div></div>
    </main>`);

  assert.equal(result.ok, true, result.error);
  const lines = result.capture.messages[0].text.split('\n');
  assert.equal(lines.length, 4, `expected 4 GFM table lines, got:\n${result.capture.messages[0].text}`);
  for (const line of lines) {
    assert.match(line, /^\| .* \|$/);
    // Unescaped pipes must equal exactly 3 (2 columns: leading, middle, trailing).
    const unescapedPipes = line.replace(/\\\|/g, '').match(/\|/g) ?? [];
    assert.equal(unescapedPipes.length, 3, `broken column count in row: ${line}`);
  }
  assert.match(lines[2], /Alpha; Beta/);
  assert.match(lines[2], /Quoted A Quoted B/);
  assert.match(lines[2], /2\. Step two; 3\. Step three/);
  assert.match(lines[3], /Inner 1, Inner 2; Inner 3, a \\\| b/);
  assert.match(lines[3], /Subhead Final cell/);
});

test('literal sentinel-like control sequences in prose and code are preserved verbatim without corruption or blowup', () => {
  // Set NUL characters through DOM textContent (HTML5 parsing strips literal U+0000 in markup).
  const dom = new JSDOM(`
    <title>Sentinels - ChatGPT</title>
    <main>
      <div data-message-author-role="assistant" data-message-id="sentinel-1"><div class="markdown">
        <p id="prose"></p>
        <pre><code id="code"></code></pre>
      </div></div>
    </main>`, { url: directUrl, runScripts: 'outside-only' });
  dom.window.TextEncoder = TextEncoder;
  dom.window.document.getElementById('prose').textContent = 'First \u0000B0\u0000\u0000B0\u0000 and \u0000B9999\u0000 and \u0000MPB:0\u0000MPB.';
  dom.window.document.getElementById('code').textContent = '\u0000B0\u0000\u0000B0\u0000 \u0000MPB:0\u0000MPB';
  const result = dom.window.eval(`(${captureConversation.toString()})()`);

  assert.equal(result.ok, true, result.error);
  const text = result.capture.messages[0].text;
  assert.doesNotMatch(text, /undefined/);
  assert.ok(text.includes('\u0000B0\u0000\u0000B0\u0000'));
  assert.ok(text.includes('\u0000B9999\u0000'));
  assert.ok(text.includes('\u0000MPB:0\u0000MPB'));
});
