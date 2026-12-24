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

const SIGNS = new RegExp(FORMULA_SIGN.source, "gu");

/**
 * Where the next closer or formula sign is, remembered per token list. Without
 * this, a saved answer with thousands of unclosed `\\(` rescans the rest of the
 * text at each one and freezes the window. One lexing pass cuts one text from
 * the front into one token list, so an answer (kept as a distance from the end)
 * stays true for the rest of that pass. `parseChatMarkdown` forgets it when a
 * new pass reuses a list.
 */
type Found = Map<string, number | undefined>;
const memory = new WeakMap<object, Found>();

/** `search(src)`, reusing the last answer of this pass. */
function next(tokens: object, kind: string, src: string, search: (src: string) => number): number {
  let found = memory.get(tokens);
  if (!found) memory.set(tokens, (found = new Map()));
  if (found.has(kind)) {
    const fromEnd = found.get(kind);
    if (fromEnd === undefined) return -1;
    if (src.length - fromEnd >= 2) return src.length - fromEnd;
  }
  const at = search(src);
  found.set(kind, at < 0 ? undefined : src.length - at);
  return at;
}

const OPENERS = /\$|\\[([]/g;

/** The first place from `from` where a formula may begin; a `$` glued to a word ("US$5") never opens one. */
function firstOpener(src: string, from: number): number {
  OPENERS.lastIndex = from;
  for (let match = OPENERS.exec(src); match; match = OPENERS.exec(src)) {
    const before = match.index > 0 ? src.slice(Math.max(0, match.index - 2), match.index) : "";
    const glued = before !== "" && (/[\\$]$/.test(before) || WORD.test([...before].at(-1) ?? ""));
    if (match[0] !== "$" || !glued) return match.index;
  }
  return -1;
}

/** The inline pass now running; `start` gets no token list to remember things by. */
let inlinePass: object = {};

function nextFormula(src: string): number | undefined {
  // The first two places have less text before them than they had a moment ago.
  const head = firstOpener(src.slice(0, 3), 0);
  const at = head >= 0 ? head : next(inlinePass, "opener", src, (text) => firstOpener(text, 2));
  return at < 0 ? undefined : at;
}

const CLOSERS: Record<string, string> = { $$: "$$", "\\[": "\\]", "\\(": "\\)" };

/**
 * Length of the formula that `src` starts with, or 0. `$$…$$` is always one;
 * `\[…\]` and `\(…\)` only with a formula sign, not as escaped ordinary brackets.
 */
function delimited(tokens: object, src: string, opener: string): number {
  const closer = CLOSERS[opener] ?? "";
  const at = next(tokens, closer, src, (text) => text.indexOf(closer, 2));
  if (at <= 2) return 0;
  if (opener !== "$$") {
    const sign = next(tokens, "sign", src, (text) => {
      SIGNS.lastIndex = 2;
      return SIGNS.exec(text)?.index ?? -1;
    });
    if (sign < 0 || sign >= at) return 0;
  }
  return at + 2;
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

interface FormulaToken { type: string; raw: string; html: string }

const render = (token: unknown): string => (token as FormulaToken).html;

const formulaBlock: TokenizerAndRendererExtension = {
  name: "formulaBlock",
  level: "block",
  tokenizer(src, tokens) {
    const start = /^ {0,3}(\$\$|\\\[)/.exec(src);
    if (!start) return undefined;
    const [lead, opener] = start as unknown as [string, string];
    const from = lead.length - opener.length;
    const length = delimited(tokens, src.slice(from), opener);
    if (!length) return undefined;
    // The formula must end its line.
    const end = /[ \t]*(?:\n+|$)/y;
    end.lastIndex = from + length;
    if (!end.test(src)) return undefined;
    const formula = src.slice(from, from + length);
    return { type: "formulaBlock", raw: src.slice(0, end.lastIndex), html: `<p>${escapeHtml(formula)}</p>\n` };
  },
  renderer: render,
};

const formulaInline: TokenizerAndRendererExtension = {
  name: "formulaInline",
  level: "inline",
  start: nextFormula,
  tokenizer(src, tokens) {
    const opener = /^(?:\$\$|\\[([])/.exec(src)?.[0];
    const length = opener ? delimited(tokens, src, opener) : 0;
    if (length) {
      const raw = src.slice(0, length);
      return { type: "formulaInline", raw, html: escapeHtml(raw) };
    }
    const inline = readInlineDollar(src);
    if (!inline) return undefined;
    return { type: "formulaInline", raw: inline.raw, html: escapeHtml(`\\(${inline.body}\\)`) };
  },
  renderer: render,
};

const parser = new Marked({ gfm: true, extensions: [formulaBlock, formulaInline] });

/** Markdown to (unsanitized) HTML; the caller sanitizes it before use. */
export function parseChatMarkdown(text: string): string {
  const lexer = new parser.Lexer(parser.defaults);
  // A quote runs several passes over one token list, each on another text.
  const blockTokens = lexer.blockTokens.bind(lexer);
  lexer.blockTokens = ((src: string, tokens: never[], lastParagraphClipped?: boolean) => {
    if (tokens) memory.delete(tokens);
    return blockTokens(src, tokens, lastParagraphClipped);
  }) as typeof lexer.blockTokens;
  const inlineTokens = lexer.inlineTokens.bind(lexer);
  lexer.inlineTokens = ((src: string, tokens?: never[]) => {
    const outer = inlinePass;
    inlinePass = {};
    try {
      return inlineTokens(src, tokens);
    } finally {
      inlinePass = outer;
    }
  }) as typeof lexer.inlineTokens;
  return parser.parser(lexer.lex(text));
}
