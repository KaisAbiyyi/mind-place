import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";
import { JSDOM } from "jsdom";
import { test } from "node:test";
import { Marked } from "marked";
import { parseChatMarkdown } from "../src/math-markdown.js";
import { renderMessageContent } from "../src/reader.js";

// MP-UI2-12 hard cutover: the classic reader is gone. The transcript
// sanitizer it owned is shared with the UI2 Archive reader and stays covered here.

test("archived Markdown and HTML cannot execute scripts or load remote images", () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  const content = renderMessageContent(dom.window.document, {
    format: "markdown",
    text: `<h2 onclick="alert(1)">Saved answer</h2>
<script>window.compromised = true</script>
<img src="https://tracker.example/pixel.png" alt="remote pixel">
<div style="background-image:url(https://tracker.example/leak)">text</div>
<a href="javascript:alert(2)">unsafe link</a>
<a href="https://example.com/reference">safe reference</a>`,
  });

  assert.match(content.textContent ?? "", /Saved answer/);
  assert.equal(content.querySelector("script"), null);
  assert.equal(content.querySelector("img"), null);
  assert.equal(content.querySelector("[onclick], [style]"), null);
  const unsafe = [...content.querySelectorAll("a")].find((link) => link.textContent === "unsafe link");
  assert.ok(unsafe);
  assert.equal(unsafe.getAttribute("href"), null);
  const safe = [...content.querySelectorAll("a")].find((link) => link.textContent === "safe reference");
  assert.equal(safe?.getAttribute("href"), "https://example.com/reference");
  assert.equal(safe?.getAttribute("rel"), "noopener noreferrer");
});

test("plain transcript text is inserted as text, never parsed as HTML", () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  const content = renderMessageContent(dom.window.document, {
    format: "plain",
    text: "<img src=x onerror=alert(1)> **not bold**\nsecond line",
  });
  assert.equal(content.className, "message-content");
  assert.equal(content.querySelector("img"), null);
  assert.equal(content.querySelector("strong"), null);
  const paragraph = content.querySelector("p");
  assert.equal(paragraph?.className, "message-plain");
  assert.equal(content.textContent, "<img src=x onerror=alert(1)> **not bold**\nsecond line");
});

test("sanitized links keep only http and https destinations", () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  const content = renderMessageContent(dom.window.document, {
    format: "markdown",
    text: "[mail](mailto:owner@example.com) [relative](/local/path) [data](data:text/html,hi) <a href=\"vbscript:x\">vb</a>",
  });
  const href = (label: string) => [...content.querySelectorAll("a")].find(link => link.textContent === label)?.getAttribute("href") ?? null;
  assert.equal(href("mail"), null, "the desktop refuses mailto, so it must not look like a link");
  assert.equal(href("relative"), null);
  assert.equal(href("data"), null);
  assert.equal(href("vb"), null);
  assert.equal(content.querySelector("svg, math, iframe, style, script"), null);
});

function render(text: string) {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  // KaTeX uses the browser globals `document` and `Node`, which Node.js does not have.
  const holder = globalThis as { document?: Document; Node?: typeof Node };
  const before = holder.document;
  const nodeBefore = holder.Node;
  holder.document = dom.window.document;
  holder.Node = dom.window.Node as unknown as typeof Node;
  let content: HTMLElement;
  try {
    content = renderMessageContent(dom.window.document, { format: "markdown", text });
  } finally {
    if (before) holder.document = before; else delete holder.document;
    if (nodeBefore) holder.Node = nodeBefore; else delete holder.Node;
  }
  return { content, formulas: content.querySelectorAll(".katex").length, errors: content.querySelectorAll(".katex-error").length };
}

test("prices and shell variables stay readable text", () => {
  for (const text of [
    "The basic plan is $5 per month and the pro plan is $10",
    "echo $HOME and $PATH",
    "Between $5/$10 and $20-$30.",
    "It went from $5 to 10$ last year.",
    "US$5 now, A$7 later$",
    "Set $HOME/$USER first",
    "Harga Rp50.000 atau $3, lalu $4.",
    "One lonely $ sign",
  ]) {
    const { content, formulas } = render(text);
    assert.equal(formulas, 0, text);
    assert.equal(content.textContent?.trim(), text);
  }
});

test("real formulas are typeset with every supported delimiter", () => {
  for (const [text, count] of [
    ["Energy is $E = mc^2$.", 1],
    ["For $x$ and $n-1$, ($f(x)$), $a_1 + b_1$ and $5$.", 5],
    ["$$\na_1 + b_1\n$$", 1],
    ["$$a^2$$", 1],
    ["Inline \\(x_1 * y_1 * z\\) here", 1],
    ["\\[\nx_1 = 2\n\\]", 1],
    ["Before\n\\[ x^2 \\]\nafter", 1],
    ["It costs $5, but $x^2$ is math.", 1],
    ["$a < b$", 1],
  ] as const) {
    const { formulas, errors, content } = render(text);
    assert.equal(formulas, count, `${text} -> ${content.innerHTML.slice(0, 200)}`);
    assert.equal(errors, 0, text);
  }
});

test("code never becomes a formula and a formula never becomes markup", () => {
  // Escaped ordinary brackets are text, as the capture extension writes them.
  assert.equal(render("\\[x\\]\\(y\\) and \\[^1\\] and \\[a\\_b\\]").formulas, 0);
  assert.equal(render("`$x$ \\(y\\)` and\n\n```sh\necho $x$\n$$a$$\n```").formulas, 0);
  const { content } = render("$x<img src=x onerror=alert(1)>$ $$<script>1</script>$$");
  assert.equal(content.querySelector("img, script"), null);
});

test("a saved chat full of unclosed formulas costs about what Markdown alone costs", () => {
  const plain = new Marked({ gfm: true });
  const took = (run: () => unknown) => {
    const from = performance.now();
    run();
    return performance.now() - from;
  };
  // Without remembering where the closers are, each of these takes seconds.
  for (const [unit, times] of [["\\(", 48_000], ["\\[\n\n", 24_000], ["a$_ ", 24_000]] as const) {
    const text = unit.repeat(times);
    const limit = 1_000 + 4 * took(() => plain.parse(text));
    const spent = took(() => parseChatMarkdown(text));
    assert.ok(spent < limit, `${JSON.stringify(unit)}: ${Math.round(spent)} ms, limit ${Math.round(limit)} ms`);
  }
});

test("a quote read in two passes keeps the formula of the second", () => {
  assert.equal(parseChatMarkdown("> \\[\n\\[x_1- \\]"), "<blockquote>\n<p>[</p>\n<p>\\[x_1- \\]</p>\n</blockquote>\n");
});

/** Every class that some stylesheet of the app gives `position: fixed`. */
function fixedPositionClasses(): string[] {
  const found = new Set<string>();
  const sheets = readdirSync("src", { recursive: true, encoding: "utf8" }).filter((name) => name.endsWith(".css"));
  for (const sheet of sheets) {
    const css = readFileSync(join("src", sheet), "utf8").replace(/\/\*[\s\S]*?\*\//g, "");
    for (const rule of css.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
      if (!/position:\s*fixed/.test(rule[2] ?? "")) continue;
      for (const name of (rule[1] ?? "").matchAll(/\.([\w-]+)/g)) found.add(name[1] ?? "");
    }
  }
  return [...found];
}

test("a saved chat cannot borrow the app's own classes, only a code language", () => {
  const fixed = fixedPositionClasses();
  for (const known of ["ui2-backdrop", "ui2-shell-scrim", "ui2-toast-floating"]) assert.ok(fixed.includes(known), known);
  for (const name of fixed) {
    const { content } = render(`<div class="${name} language-x">cover</div>\n\n<span class="${name}">x</span>`);
    assert.equal(content.querySelector(`.${name}`), null, name);
  }
  const { content, formulas } = render("```c++\nint x;\n```\n\nand $x^2$");
  assert.equal(content.querySelector("code")?.className, "language-c++");
  assert.equal(formulas, 1, "the formula's own classes are added afterwards");
});
