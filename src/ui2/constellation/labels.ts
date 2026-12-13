import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import type { Assertion, CuratedKind, CuratedRel, CuratedStatus, ReviewChange, ReviewReason } from "./types.js";

type Translate = Ui2I18nController["t"];

export function kindLabel(t: Translate, kind: CuratedKind): string {
  return t(`constellation.kind.${kind}` as Ui2TranslationKey);
}

export function relLabel(t: Translate, rel: CuratedRel, outgoing: boolean): string {
  return t(`constellation.rel.${rel}.${outgoing ? "out" : "in"}` as Ui2TranslationKey);
}

export function statusLabel(t: Translate, status: CuratedStatus): string | null {
  if (status === "superseded") return t("constellation.status.superseded");
  if (status === "retired") return t("constellation.status.retired");
  return null;
}

export function authorLabel(t: Translate, by: Assertion): string {
  return t(`constellation.aside.by.${by}` as Ui2TranslationKey);
}

export function changeLabel(t: Translate, change: ReviewChange): string {
  return t(`constellation.review.change.${change}` as Ui2TranslationKey);
}

export function reasonLabel(t: Translate, reason: ReviewReason): string {
  return t(`constellation.review.reason.${reason}` as Ui2TranslationKey);
}

export function revisionLabel(t: Translate, op: string): string {
  const key = `constellation.rev.${op}` as Ui2TranslationKey;
  try {
    return t(key);
  } catch {
    return t("constellation.rev.patch");
  }
}

/** Plural for review item counts (the shared plural list is closed to other pages). */
export function itemCount(i18n: Ui2I18nController, count: number): string {
  const tag = i18n.getLocale() === "id" ? "id-ID" : "en-US";
  const form = new Intl.PluralRules(tag).select(count) === "one" ? "one" : "other";
  return i18n.t(`constellation.review.items.${form}` as Ui2TranslationKey, { count: i18n.formatNumber(count) });
}

/** Plural for withheld summary counts in draft package review. */
export function summaryCount(i18n: Ui2I18nController, count: number): string {
  const tag = i18n.getLocale() === "id" ? "id-ID" : "en-US";
  const form = new Intl.PluralRules(tag).select(count) === "one" ? "one" : "other";
  return i18n.t(`constellation.review.summaries.${form}` as Ui2TranslationKey, { count: i18n.formatNumber(count) });
}

/** Plain provider display name for package chat rows. */
export function providerLabel(i18n: Ui2I18nController, provider: string): string {
  if (provider === "chatgpt") return i18n.t("prov.chatgpt");
  if (provider === "claude") return i18n.t("prov.claude");
  if (provider === "gemini") return i18n.t("prov.gemini");
  return i18n.t("prov.other");
}
