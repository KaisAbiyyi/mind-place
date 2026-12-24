import { Marked, type TokenizerAndRendererExtension } from "marked";

/**
 * Formulas in saved chats. The Markdown parser must not touch what is inside a
 * formula (`_`, `*` and `\(` have their own meaning there), and money or shell
 * text must stay text: "$5 per month … $10" and "$HOME and $PATH" are not math.
 *
 * `$$…$$` is always a formula. `\[…\]` and `\(…\)` are formulas only with a
 * formula sign inside, because a saved answer escapes ordinary brackets the same
 * way: `\[x\]\(y\)` is the text "[x](y)". A single `$…$` is a formula only when it
 * cannot be read as anything else (see `readInlineDollar`). Every match
 * is handed on with the unambiguous delimiters, so the typesetting step never
 * has to look at a single `$` again.
 */

const escapeHtml = (text: string): string =>
  text.replace(/&/g, "&amp;").replace(/</g, "&lt;").replace(/>/g, "&gt;").replace(/"/g, "&quot;");

const WORD = /[\p{L}\p{N}]/u;

/** A LaTeX command, or an unescaped `^` or `_` after a symbol. */
const FORMULA_SIGN = /\\[A-Za-z]|[\p{L}\p{N})}\]]\s*[\^_]/u;

/** False for escaped ordinary brackets; true for `$$…$$` and real formulas. */
function isFormula(raw: string): boolean {
  return raw.startsWith("$") || FORMULA_SIGN.test(raw.slice(2, -2));
}

/** Words separated by spaces with no formula sign are prose: "5 to 10". */
function readsAsProse(body: string): boolean {
  return /(?:^|\s)\p{L}{2,}(?:\s|$)/u.test(body) && !/[\\^_=]/.test(body);
}

/** `$…$` at the start of `src`, or null when it is money, a variable or prose. */
export function readInlineDollar(src: string): { raw: string; body: string } | null {
  const match = /^\$([^\s$](?:[^$\n]*[^\s$\\])?)\$/.exec(src);
  if (!match) return null;
  const [raw, body] = match as unknown as [string, string];
  const next = src.slice(raw.length, raw.length + 2);
  // "$5/$10" and "$HOME/$PATH": the second `$` opens something else.
  if (next.startsWith("$") || WORD.test(String.fromCodePoint(next.codePointAt(0) ?? 32))) return null;
  if (body === "\\" || readsAsProse(body)) return null;
  return { raw, body };
}

/** Where the next formula may begin; a `$` glued to a word ("US$5") never opens one. */
function nextFormula(src: string): number | undefined {
  const opener = /\$|\\[([]/g;
  for (let match = opener.exec(src); match; match = opener.exec(src)) {
    const before = match.index > 0 ? src.slice(Math.max(0, match.index - 2), match.index) : "";
    const glued = before !== "" && (/[\\$]$/.test(before) || WORD.test([...before].at(-1) ?? ""));
    if (match[0] !== "$" || !glued) return match.index;
  }
  return undefined;
}

interface FormulaToken { type: string; raw: string; html: string }

const render = (token: unknown): string => (token as FormulaToken).html;

const formulaBlock: TokenizerAndRendererExtension = {
  name: "formulaBlock",
  level: "block",
  tokenizer(src) {
    const match = /^ {0,3}(\$\$(?:(?!\$\$)[\s\S])+\$\$|\\\[(?:(?!\\\])[\s\S])+\\\])[ \t]*(?:\n+|$)/.exec(src);
    if (!match || !isFormula(match[1] ?? "")) return undefined;
    return { type: "formulaBlock", raw: match[0], html: `<p>${escapeHtml(match[1] ?? "")}</p>\n` };
  },
  renderer: render,
};

const formulaInline: TokenizerAndRendererExtension = {
  name: "formulaInline",
  level: "inline",
  start: nextFormula,
  tokenizer(src) {
    const long = /^(?:\$\$(?:(?!\$\$)[\s\S])+\$\$|\\\[(?:(?!\\\])[\s\S])+\\\]|\\\((?:(?!\\\))[\s\S])+\\\))/.exec(src);
    if (long && isFormula(long[0])) return { type: "formulaInline", raw: long[0], html: escapeHtml(long[0]) };
    const inline = readInlineDollar(src);
    if (!inline) return undefined;
    return { type: "formulaInline", raw: inline.raw, html: escapeHtml(`\\(${inline.body}\\)`) };
  },
  renderer: render,
};

const parser = new Marked({ gfm: true, extensions: [formulaBlock, formulaInline] });

/** Markdown to (unsanitized) HTML; the caller sanitizes it before use. */
export function parseChatMarkdown(text: string): string {
  const html = parser.parse(text, { async: false });
  return typeof html === "string" ? html : "";
}
