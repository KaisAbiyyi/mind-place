import createDOMPurify from "dompurify";
import renderMathInElement from "katex/contrib/auto-render";
import type { Message } from "./contracts.js";
import { parseChatMarkdown } from "./math-markdown.js";

/**
 * Shared helpers for the UI2 interface. Since the MP-UI2-12 hard cutover the
 * classic reader is gone; this module keeps only the native call/clipboard
 * contracts and the transcript sanitizer that UI2 pages reuse.
 */
export type Invoke = <T>(command: string, args?: Record<string, unknown>) => Promise<T>;

export interface ClipboardWriter {
  writeText(value: string): Promise<void>;
}

/** Render transcript text as inert, sanitized DOM. Attachments are handled separately via get_asset. */
export function renderMessageContent(document: Document, message: Pick<Message, "text" | "format">): HTMLElement {
  const content = document.createElement("div");
  content.className = "message-content";

  if (message.format === "plain") {
    const paragraph = document.createElement("p");
    paragraph.className = "message-plain";
    paragraph.textContent = message.text;
    content.append(paragraph);
    return content;
  }

  const html = parseChatMarkdown(message.text);
  const browserWindow = document.defaultView;
  if (!browserWindow) throw new Error("Transcript rendering requires a browser document.");
  const purifier = createDOMPurify(browserWindow);
  const safeHtml = purifier.sanitize(html, {
    ALLOWED_TAGS: [
      "a", "blockquote", "br", "code", "del", "div", "em", "h1", "h2", "h3", "h4", "h5", "h6",
      "hr", "li", "ol", "p", "pre", "strong", "sub", "sup", "table", "tbody", "td", "th", "thead",
      "tr", "ul", "span",
    ],
    ALLOWED_ATTR: ["class", "colspan", "href", "rowspan", "start", "title"],
    FORBID_ATTR: ["style"],
    FORBID_TAGS: ["audio", "embed", "iframe", "link", "math", "object", "picture", "script", "source", "style", "svg", "track", "video"],
  });

  const template = document.createElement("template");
  template.innerHTML = safeHtml;
  content.append(template.content.cloneNode(true));

  // A saved chat may carry any class name, also one of this app's own (a fixed
  // backdrop would cover the window). Only the code language is kept. This runs
  // before formulas are typeset, which add their own classes afterwards.
  for (const element of content.querySelectorAll("[class]")) {
    const kept = [...element.classList].filter((name) => /^language-[\w+#.-]+$/.test(name));
    if (kept.length > 0) element.className = kept.join(" ");
    else element.removeAttribute("class");
  }

  for (const link of content.querySelectorAll<HTMLAnchorElement>("a[href]")) {
    const rawHref = link.getAttribute("href") ?? "";
    let parsed: URL | undefined;
    try {
      parsed = new URL(rawHref);
    } catch {
      // Relative and malformed destinations do not have a useful archive target.
    }
    // The desktop opens only http and https links, in the default browser. Any
    // other address would be a link that does nothing, so it stays plain text.
    if (!parsed || (parsed.protocol !== "http:" && parsed.protocol !== "https:")) {
      link.removeAttribute("href");
      continue;
    }
    link.href = parsed.href;
    link.target = "_blank";
    link.rel = "noopener noreferrer";
  }

  try {
    renderMathInElement(content, {
      delimiters: [
        { left: "$$", right: "$$", display: true },
        { left: "\\[", right: "\\]", display: true },
        // No single `$`: math-markdown.ts already turned real `$…$` formulas into this form.
        { left: "\\(", right: "\\)", display: false },
      ],
      throwOnError: false,
      strict: "ignore",
    });
  } catch {
    // Keep the original sanitized text if a malformed formula cannot be typeset.
  }

  return content;
}
