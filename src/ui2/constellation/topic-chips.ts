import type { Ui2I18nController } from "../i18n/index.js";
import { createUi2Chip, createUi2ChipGroup } from "../ui-kit/index.js";
import type { GraphTopic } from "./types.js";

/** Shown before "More topics". */
const SHORT_LIST = 8;

export interface TopicChipsOptions {
  doc: Document;
  i18n: Ui2I18nController;
  topics: readonly GraphTopic[];
  /** Slug of the chosen topic, or null for all. */
  active: string | null;
  expanded: boolean;
  onPick(slug: string | null): void;
  onExpand(expanded: boolean): void;
}

/**
 * The topic filter of Memory and the map (MP-R1-WP09.8, U10): catalog filter
 * chips. The first topics are shown, and a last chip shows or hides the rest, so
 * every topic can be reached. The chosen topic is always visible.
 */
export function createTopicChips(options: TopicChipsOptions): HTMLDivElement {
  const { doc, i18n, topics, active, expanded } = options;
  const shown = topics.filter((topic, index) => expanded || index < SHORT_LIST || topic.slug === active);
  const group = createUi2ChipGroup(doc, {
    ariaLabel: i18n.t("mem.topics.label"),
    activeId: active ?? "",
    items: [
      { id: "", label: i18n.t("mem.topics.all") },
      ...shown.map((topic) => ({ id: topic.slug, label: topic.name })),
    ],
    onChange: (id) => options.onPick(id === "" ? null : id),
  });
  if (topics.length > SHORT_LIST) {
    const more = createUi2Chip(doc, {
      id: "more",
      label: expanded ? i18n.t("mem.topics.fewer") : i18n.t("mem.topics.more", { n: i18n.formatNumber(topics.length - shown.length) }),
      onClick: () => options.onExpand(!expanded),
    });
    // It opens the rest of the list; it is not a filter that can be on.
    more.removeAttribute("aria-pressed");
    delete more.dataset.ui2Chip;
    more.dataset.ui2TopicsMore = "";
    more.setAttribute("aria-expanded", String(expanded));
    if (expanded || topics.length > shown.length) group.append(more);
  }
  return group;
}
