import type { Invoke } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import { createUi2ListCard, createUi2ListRow } from "../ui-kit/index.js";
import { appName } from "./labels.js";
import { asEvidenceChats, type EvidenceChat } from "./types.js";

/**
 * "Chats behind this": the archive chats a memory (G2) or a Constellation item
 * (node resolver) rests on. Shared by Memory detail and the Constellation aside.
 *
 * Never guesses: an empty answer, a failure, or a non-vault archive all mean the
 * section is not shown at all. The archive ID is never put on screen.
 */
export type EvidenceTarget = { kind: "memory"; claimId: string } | { kind: "node"; nodeKey: string };

export async function loadEvidenceChats(invoke: Invoke, target: EvidenceTarget): Promise<EvidenceChat[]> {
  try {
    const value = target.kind === "memory"
      ? await invoke<unknown>("resolve_memory_evidence_chats", { claimId: target.claimId })
      : await invoke<unknown>("resolve_curated_node_chats", { nodeKey: target.nodeKey });
    return asEvidenceChats(value);
  } catch {
    return [];
  }
}

function chatMeta(i18n: Ui2I18nController, chat: EvidenceChat): string {
  const parts = [appName(chat.provider)];
  const date = i18n.formatDate(chat.captured_at, "medium");
  if (date) parts.push(i18n.t("mem.chat.saved", { date }));
  const rule = new Intl.PluralRules(i18n.getLocale() === "id" ? "id-ID" : "en-US").select(chat.message_count);
  parts.push(i18n.t(rule === "one" ? "mem.msgs.one" : "mem.msgs.other", { n: i18n.formatNumber(chat.message_count) }));
  return parts.join(" · ");
}

/** The section, or null when there is nothing to show. */
export function renderEvidenceChats(
  doc: Document,
  i18n: Ui2I18nController,
  chats: readonly EvidenceChat[],
  headingTag: "h3" | "h4" = "h3",
): HTMLElement | null {
  if (chats.length === 0) return null;
  const section = doc.createElement("section");
  section.className = "ui2-stack-sm";
  section.dataset.ui2Evidence = "chats";
  const head = doc.createElement("div");
  head.className = "ui2-mem-section-head";
  const heading = doc.createElement(headingTag);
  heading.className = "ui2-h3";
  heading.textContent = i18n.t("mem.behind");
  const count = doc.createElement("span");
  count.className = "ui2-list-row-meta";
  count.textContent = i18n.tPlural("count.chats", chats.length);
  head.append(heading, count);
  section.append(
    head,
    createUi2ListCard(doc, chats.map((chat) => createUi2ListRow(doc, {
      title: chat.title.trim() || i18n.t("mem.chat.untitled"),
      meta: chatMeta(i18n, chat),
      icon: "chat",
    }))),
  );
  return section;
}
