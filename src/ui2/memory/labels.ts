import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import type { Ui2TagOptions } from "../ui-kit/index.js";

/** Product names are never translated. Unknown providers get a readable capitalized name. */
export function appName(provider: string): string {
  const key = provider.trim().toLowerCase();
  if (key === "chatgpt") return "ChatGPT";
  if (key === "claude") return "Claude";
  if (key === "gemini") return "Gemini";
  return key ? key[0]!.toUpperCase() + key.slice(1) : "";
}

const DISPOSITIONS: Record<string, { tag: Ui2TranslationKey; line: Ui2TranslationKey; tone: Ui2TagOptions["tone"] }> = {
  current_candidate: { tag: "mem.d.current", line: "mem.dl.current", tone: "ok" },
  contested: { tag: "mem.d.contested", line: "mem.dl.contested", tone: "warn" },
  superseded: { tag: "mem.d.superseded", line: "mem.dl.superseded", tone: "muted" },
  non_current: { tag: "mem.d.nonCurrent", line: "mem.dl.nonCurrent", tone: "muted" },
  unverified: { tag: "mem.d.unverified", line: "mem.dl.unverified", tone: "muted" },
  qualified: { tag: "mem.d.qualified", line: "mem.dl.qualified", tone: "muted" },
};
const UNKNOWN_DISPOSITION = { tag: "mem.d.unverified" as Ui2TranslationKey, line: "mem.dl.unknown" as Ui2TranslationKey, tone: "muted" as const };

export function dispositionTag(i18n: Ui2I18nController, disposition: string): Ui2TagOptions {
  const d = DISPOSITIONS[disposition] ?? UNKNOWN_DISPOSITION;
  return { label: i18n.t(d.tag), tone: d.tone };
}

/** Rows carry a tag only when the memory is not the current one. */
export function rowTag(i18n: Ui2I18nController, disposition: string): Ui2TagOptions | null {
  return disposition === "current_candidate" ? null : dispositionTag(i18n, disposition);
}

export function dispositionLine(i18n: Ui2I18nController, disposition: string): string {
  return i18n.t((DISPOSITIONS[disposition] ?? UNKNOWN_DISPOSITION).line);
}

const STATUS_KEYS: Record<string, Ui2TranslationKey> = {
  active: "mem.st.active",
  uncertain: "mem.st.uncertain",
  disputed: "mem.st.disputed",
  superseded: "mem.st.superseded",
  retracted: "mem.st.retracted",
  historical: "mem.st.historical",
};

export function statusWord(i18n: Ui2I18nController, status: string): string {
  const key = STATUS_KEYS[status];
  return key ? i18n.t(key) : i18n.t("mem.st.other");
}

/** What happened at one revision, in plain words. */
export function revisionWhat(i18n: Ui2I18nController, eventType: string, status: string): string {
  if (eventType === "created") return i18n.t("mem.h.created", { state: statusWord(i18n, status) });
  return i18n.t("mem.h.changed", { state: statusWord(i18n, status) });
}

const RELATION_KEYS: Record<string, { out: Ui2TranslationKey; in: Ui2TranslationKey }> = {
  supports: { out: "mem.rel.supports", in: "mem.rel.supportedBy" },
  contradicts: { out: "mem.rel.contradicts", in: "mem.rel.contradictedBy" },
  supersedes: { out: "mem.rel.replaces", in: "mem.rel.replacedBy" },
  refines: { out: "mem.rel.refines", in: "mem.rel.refinedBy" },
};

export function relationWord(i18n: Ui2I18nController, relation: string, direction: "outgoing" | "incoming"): string {
  const keys = RELATION_KEYS[relation];
  if (!keys) return i18n.t("mem.rel.other");
  return i18n.t(direction === "outgoing" ? keys.out : keys.in);
}

const AUTHOR_KEYS: Record<string, Ui2TranslationKey> = {
  user: "mem.by.user",
  model: "mem.byV",
  import: "mem.by.import",
  deterministic: "mem.by.deterministic",
};

export function writtenBy(i18n: Ui2I18nController, assertedBy: string): string {
  return i18n.t(AUTHOR_KEYS[assertedBy] ?? "mem.byV");
}
