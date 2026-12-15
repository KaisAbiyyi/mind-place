// MP-R1-WP09.5 / MP-ADR-019 D6 (proposal): Claude and Gemini text compatibility.
// The owner's words are verbatim plain text; assistant answers are escaped Markdown so
// literal HTML/Markdown in prose survives the reader's sanitizer, code (including
// Mermaid/HTML/SVG source) is fenced verbatim, and unreadable embeds become placeholders.
import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { test } from "node:test";
import { renderMessageContent } from "../src/reader.js";
// @ts-expect-error -- untyped browser extension module
import { claudeAdapter } from "../extension/providers/claude.mjs";
// @ts-expect-error -- untyped browser extension module
import { geminiAdapter } from "../extension/providers/gemini.mjs";

type Message = { role: string; text: string; format: "plain" | "markdown"; attachments: unknown[] };
const providers = {
  claude: {
    adapter: claudeAdapter,
    url: "https://claude.ai/chat/123e4567-e89b-12d3-a456-426614174000",
    page: (user: string, answer: string) => `<title>T - Claude</title><main>`
      + `<div data-testid="user-message" data-message-id="u1">${user}</div>`
      + `<div data-testid="assistant-message" data-message-id="a1">${answer}</div></main>`,
  },
  gemini: {
    adapter: geminiAdapter,
    url: "https://gemini.google.com/app/AbCd1234efGh5678",
    page: (user: string, answer: string) => `<title>T - Gemini</title><main>`
      + `<user-query data-message-id="u1"><div class="query-text">${user}</div></user-query>`
      + `<model-response data-response-id="a1"><div class="markdown">${answer}</div></model-response></main>`,
  },
} as const;

function capture(provider: keyof typeof providers, user: string, answer: string): Message[] {
  const entry = providers[provider];
  const dom = new JSDOM(entry.page(user, answer), { url: entry.url, runScripts: "outside-only" });
  (dom.window as unknown as { TextEncoder: typeof TextEncoder }).TextEncoder = TextEncoder;
  try {
    // Evaluate exactly as chrome.scripting.executeScript would: the function source alone.
    const result = dom.window.eval(`(${entry.adapter.capture.toString()})({})`) as { ok: boolean; error?: string; capture: { messages: Message[] } };
    assert.equal(result.ok, true, result.error);
    return JSON.parse(JSON.stringify(result.capture.messages)) as Message[];
  } finally { dom.window.close(); }
}

function rendered(message: Pick<Message, "text" | "format">): HTMLElement {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  return renderMessageContent(dom.window.document, message);
}

for (const provider of ["claude", "gemini"] as const) {
  test(`${provider}: the owner's words are stored verbatim as plain text`, () => {
    const [user] = capture(provider, "&lt;div class=\"x\"&gt; **literal** # not a heading<br>second line", "<p>ok</p>");
    assert.equal(user.format, "plain");
    assert.equal(user.text, "<div class=\"x\"> **literal** # not a heading\nsecond line");
    assert.equal(rendered(user).textContent, user.text);
  });

  test(`${provider}: literal HTML and Markdown characters in an answer stay literal after the reader`, () => {
    const [, answer] = capture(provider, "q",
      "<p>Use &lt;div&gt; and &lt;script&gt;alert(1)&lt;/script&gt; with *stars*, _under_, [x](y) and &amp;amp;.</p>"
      + "<p># not a heading</p><p>1. not a list</p>");
    assert.equal(answer.format, "markdown");
    const view = rendered(answer);
    assert.equal(view.querySelector("script,div div,h1,ol,em,a"), null);
    const text = view.textContent ?? "";
    assert.match(text, /Use <div> and <script>alert\(1\)<\/script> with \*stars\*, _under_, \[x\]\(y\) and &amp;\./);
    assert.match(text, /# not a heading/);
    assert.match(text, /1\. not a list/);
  });

  test(`${provider}: code keeps its language and exact source, including Mermaid, HTML and SVG`, () => {
    const mermaid = "graph TD\n  A[Start] --&gt; B{Ok?}\n\n  B --&gt;|yes| C";
    const [, answer] = capture(provider, "q",
      `<div><div class="label">mermaid</div><pre><code class="language-mermaid">${mermaid}</code></pre></div>`
      + `<pre><code class="language-html">&lt;div onclick="x()"&gt;\`\`\`&lt;/div&gt;</code></pre>`
      + `<pre><code class="language-svg">&lt;svg&gt;&lt;circle r="1"/&gt;&lt;/svg&gt;</code></pre>`
      + `<p>Inline <code>&lt;b&gt;</code> code.</p>`);
    assert.match(answer.text, /```mermaid\ngraph TD\n {2}A\[Start\] --> B\{Ok\?\}\n\n {2}B -->\|yes\| C\n```/);
    assert.match(answer.text, /````html\n<div onclick="x\(\)">```<\/div>\n````/);
    assert.match(answer.text, /```svg\n<svg><circle r="1"\/><\/svg>\n```/);
    assert.doesNotMatch(answer.text, /^mermaid$/m, "the code block header label is not prose");
    const view = rendered(answer);
    const blocks = [...view.querySelectorAll("pre code")];
    assert.equal(blocks.length, 3);
    assert.equal(blocks[0].className, "language-mermaid");
    assert.equal(blocks[0].textContent, "graph TD\n  A[Start] --> B{Ok?}\n\n  B -->|yes| C\n");
    assert.equal(blocks[1].textContent, "<div onclick=\"x()\">```</div>\n");
    assert.equal(view.querySelector("svg,[onclick]"), null);
    assert.equal(view.querySelector("p code")?.textContent, "<b>");
  });

  test(`${provider}: a short prose paragraph next to a code block is kept`, () => {
    const [, answer] = capture(provider, "q", "<div><p>Example</p><pre><code>x = 1</code></pre></div>");
    assert.match(answer.text, /^Example\n\n```\nx = 1\n```$/);
  });

  test(`${provider}: rendered diagrams, embeds and canvases become explicit placeholders`, () => {
    const [, answer] = capture(provider, "q",
      "<p>Before</p><div class=\"mermaid\"><svg><text>A</text></svg></div>"
      + "<iframe src=\"https://example.test/embed\"></iframe><canvas></canvas><p>After</p>");
    assert.equal(answer.text, "Before\n\n[Diagram]\n\n[Embedded content]\n\nAfter");
  });

  test(`${provider}: structure survives — headings, ordered/nested lists, quotes, tables, math, links`, () => {
    const [, answer] = capture(provider, "q",
      "<h2>Plan</h2><ol start=\"3\"><li>Three<ul><li>nested <strong>bold</strong></li></ul></li><li>Four</li></ol>"
      + "<blockquote><p>Quoted</p><p>Twice</p></blockquote>"
      + "<table><thead><tr><th>Key</th><th>Value | pipe</th></tr></thead><tbody><tr><td>a</td><td><em>b</em></td></tr></tbody></table>"
      + "<p><span class=\"katex\"><annotation encoding=\"application/x-tex\">x^2</annotation><span aria-hidden=\"true\">x2</span></span>"
      + " and <a href=\"https://example.com/a(b)\">link</a> and <a href=\"javascript:alert(1)\">bad</a></p>");
    assert.match(answer.text, /^## Plan$/m);
    assert.match(answer.text, /^3\. Three\n {3}- nested \*\*bold\*\*\n4\. Four$/m);
    assert.match(answer.text, /^> Quoted\n>\n> Twice$/m);
    assert.match(answer.text, /^\| Key \| Value \\\| pipe \|\n\| --- \| --- \|\n\| a \| \*b\* \|$/m);
    assert.match(answer.text, /\$x\^2\$ and \[link\]\(https:\/\/example\.com\/a%28b%29\) and bad/);
    const view = rendered(answer);
    assert.equal(view.querySelector("h2")?.textContent, "Plan");
    assert.equal(view.querySelector("ol")?.getAttribute("start"), "3");
    assert.equal(view.querySelector("ol li ul li strong")?.textContent, "bold");
    assert.equal(view.querySelectorAll("blockquote p").length, 2);
    assert.equal(view.querySelector("th:nth-child(2)")?.textContent, "Value | pipe");
    assert.equal(view.querySelector("a")?.getAttribute("href"), "https://example.com/a%28b%29");
    assert.equal(view.querySelectorAll("a").length, 1);
  });

  test(`${provider}: pipes and backslashes in table cells never split or leak escapes`, () => {
    const [, answer] = capture(provider, "q",
      "<table><tr><th>Text</th><th>Code</th><th>Plain code</th></tr>"
      + "<tr><td>a \\| b \\ c</td><td><code>x | y</code></td><td><code>z</code></td></tr></table>"
      + "<p>Outside a \\| b</p>");
    const view = rendered(answer);
    const cells = [...view.querySelectorAll("td")].map(cell => cell.textContent);
    assert.deepEqual(cells, ["a \\| b \\ c", "x | y", "z"]);
    assert.equal(view.querySelectorAll("tr")[1].children.length, 3);
    assert.equal(view.querySelector("td:nth-child(3) code")?.textContent, "z");
    assert.equal(view.querySelector("p")?.textContent, "Outside a \\| b");
  });
}

test("claude: artifact cards stay in place as placeholders and the exact old Claude text is unchanged for the owner", () => {
  const [user, answer] = capture("claude", "<p>Make a chart</p>",
    "<p>Here it is:</p><div data-testid=\"artifact-card\" aria-label=\"Sales chart\"><button>Open</button></div><p>Done.</p>"
    + "<div data-testid=\"thinking-block\">private reasoning</div>");
  assert.equal(user.text, "Make a chart");
  assert.equal(answer.text, "Here it is:\n\n[Artifact: Sales chart]\n\nDone.");
  assert.doesNotMatch(JSON.stringify(answer), /private reasoning/);
});
