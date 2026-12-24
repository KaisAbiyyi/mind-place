import assert from "node:assert/strict";
import { JSDOM } from "jsdom";
import { test } from "node:test";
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

test("sanitized links keep only http, https and mailto destinations", () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>", { url: "https://archive.test/" });
  const content = renderMessageContent(dom.window.document, {
    format: "markdown",
    text: "[mail](mailto:owner@example.com) [relative](/local/path) [data](data:text/html,hi) <a href=\"vbscript:x\">vb</a>",
  });
  const href = (label: string) => [...content.querySelectorAll("a")].find(link => link.textContent === label)?.getAttribute("href") ?? null;
  assert.equal(href("mail"), "mailto:owner@example.com");
  assert.equal(href("relative"), null);
  assert.equal(href("data"), null);
  assert.equal(href("vb"), null);
  const mail = [...content.querySelectorAll("a")].find(link => link.textContent === "mail");
  assert.equal(mail?.getAttribute("target"), null, "mailto links do not open a new window");
  assert.equal(content.querySelector("svg, math, iframe, style, script"), null);
});
