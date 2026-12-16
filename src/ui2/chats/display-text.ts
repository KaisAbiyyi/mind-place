import type { Message } from "../../contracts.js";

/**
 * Display-layer only. Stored captures are raw evidence and are never changed.
 * A provider's own page wraps an answer in labels the person never wrote:
 * a leading "Claude responded:" and a trailing "just now" clock. They are not
 * part of the conversation, so the reader does not show them.
 *
 * Deliberately narrow so real words are never removed:
 * - only assistant messages are touched, never the owner's own words (the one
 *   exception is Gemini's own "You said" heading, below);
 * - the leading label must be the conversation's own provider label at the
 *   very start of the message;
 * - a clock is removed only when it is the whole last line;
 * - if nothing would be left, the original text is kept.
 */
const LEADING_LABEL: Readonly<Record<string, RegExp>> = {
  claude: /^\s*Claude responded[ \t]*:[ \t]*\n?/,
  chatgpt: /^\s*ChatGPT said[ \t]*:[ \t]*\n?/,
  gemini: /^\s*Gemini said[ \t]*:[ \t]*\n?/,
};

/**
 * Gemini's page puts a screen-reader heading above each turn. Copies saved
 * before extension 1.4.1 kept it as a line of its own, so it is hidden only
 * when it stands alone on the first line.
 */
const GEMINI_SPEAKER_LINE: Readonly<Partial<Record<Message["role"], RegExp>>> = {
  user: /^\s*You said[ \t]*\n+/,
  assistant: /^\s*Gemini said[ \t]*\n+/,
};

/** A saved browser-tab suffix is not part of the chat's name. */
export function displayTitle(title: string, provider: string): string {
  if (!provider.toLowerCase().startsWith("gemini")) return title;
  return title.replace(/\s*[-\u2013\u2014]\s*Google Gemini\s*$/, "") || title;
}

const TRAILING_CLOCK =
  /\n[ \t]*(?:just now|(?:a|an|\d+)[ \t]+(?:seconds?|minutes?|hours?|days?|weeks?|months?|years?)[ \t]+ago)[ \t]*$/i;

export function displayMessageText(message: Pick<Message, "role" | "text">, provider: string): string {
  let text = message.text;
  const key = provider.toLowerCase();
  if (key.startsWith("gemini")) {
    const speaker = GEMINI_SPEAKER_LINE[message.role];
    const stripped = speaker ? text.replace(speaker, "") : text;
    if (stripped.trim()) text = stripped;
  }
  if (message.role !== "assistant") return text;
  const label = Object.keys(LEADING_LABEL).find((name) => key.startsWith(name));
  if (label) {
    const stripped = text.replace(LEADING_LABEL[label]!, "");
    if (stripped.trim()) text = stripped;
  }
  const withoutClock = text.trimEnd().replace(TRAILING_CLOCK, "");
  if (withoutClock.trim()) text = withoutClock;
  return text;
}
