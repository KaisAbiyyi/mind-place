import type { Invoke } from "../../reader.js";
import { kindLabel, statusLabel } from "../constellation/labels.js";
import { asCuratedMemoryList, type CuratedMemoryItem, type CuratedMemoryList } from "../constellation/types.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import {
  createUi2Banner,
  createUi2EmptyState,
  createUi2Field,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
} from "../ui-kit/index.js";
import { createTopicChips } from "../constellation/topic-chips.js";
import { createMemoryDetail, type MemoryDetailHandle } from "./detail.js";

/** Matches the shell's optional detail hook (PR #215); used only when the shell provides it. */
export interface MemoryPageDetail {
  title: string;
  onBack: () => void;
}

export interface MemoryPageDeps extends Ui2PageContext {
  /** The shell's epoch-fenced invoke. */
  invoke: Invoke;
  setDetail?: (detail: MemoryPageDetail | null) => void;
  /** Delay before a typed search is sent (tests use 0). */
  findDelayMs?: number;
}

const CONNECTIONS_PATH = "/connections";
const MAX_FIND_CHARS = 128;
const MAX_SUMMARY_CHARS = 140;

function clipSummary(text: string): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > MAX_SUMMARY_CHARS ? `${flat.slice(0, MAX_SUMMARY_CHARS - 1).trimEnd()}…` : flat;
}

/**
 * MP-UI2-05 + MP-R1-WP09.7 (D1): the Memory destination. The readable list view
 * of the same curated memory shown on Constellation. One source, two views:
 * a list of visible curated items with Find and topic chips, and one item in
 * full inside the page.
 */
export function createMemoryPage(deps: MemoryPageDeps): Ui2PageHandle {
  const { doc, i18n, invoke } = deps;
  const findDelay = deps.findDelayMs ?? 250;
  const root = doc.createElement("div");
  root.className = "ui2-stack ui2-mem";

  const listView = doc.createElement("div");
  listView.className = "ui2-stack";
  const lead = doc.createElement("p");
  lead.className = "ui2-lead";
  const findSlot = doc.createElement("div");
  findSlot.className = "ui2-mem-find";
  const topicsSlot = doc.createElement("div");
  const results = doc.createElement("div");
  results.className = "ui2-stack-sm";
  results.setAttribute("aria-live", "polite");
  listView.append(lead, findSlot, topicsSlot, results);
  root.append(listView);

  let alive = true;
  let state: "loading" | "ready" | "error" = "loading";
  let listData: CuratedMemoryList | null = null;
  let topic: string | null = null;
  let allTopics = false;
  let query = "";
  let listToken = 0;
  let findTimer: ReturnType<typeof setTimeout> | undefined;
  let detail: MemoryDetailHandle | null = null;
  let openedKey: string | null = null;

  function paintHead(): void {
    lead.textContent = i18n.t("mem.sub");
    const hadFocus = findSlot.contains(doc.activeElement);
    const field = createUi2Field(doc, {
      label: i18n.t("mem.find"),
      type: "search",
      value: query,
      placeholder: i18n.t("mem.findPlaceholder"),
      onInput: (value) => onFind(value),
    });
    field.input.maxLength = MAX_FIND_CHARS;
    field.input.autocomplete = "off";
    field.input.dataset.ui2Control = "memory-find";
    findSlot.replaceChildren(field.element);
    if (hadFocus) field.input.focus();
  }

  function paintTopics(): void {
    if (!listData || listData.store_empty || listData.topics.length <= 1) {
      topicsSlot.replaceChildren();
      return;
    }
    topicsSlot.replaceChildren(
      createTopicChips({
        doc,
        i18n,
        topics: listData.topics,
        active: topic,
        expanded: allTopics,
        onPick: (slug) => {
          topic = slug;
          void loadList();
        },
        onExpand: (expanded) => {
          allTopics = expanded;
          paintTopics();
          topicsSlot.querySelector<HTMLElement>("[data-ui2-topics-more]")?.focus();
        },
      }),
    );
  }

  function onFind(value: string): void {
    query = value.slice(0, MAX_FIND_CHARS);
    if (findTimer !== undefined) clearTimeout(findTimer);
    findTimer = setTimeout(() => {
      findTimer = undefined;
      void loadList();
    }, findDelay);
  }

  async function loadList(): Promise<void> {
    const mine = ++listToken;
    state = "loading";
    paintList();
    try {
      const trimmed = query.trim();
      const value = await invoke<unknown>("list_curated_memories", {
        topic,
        query: trimmed === "" ? null : trimmed,
      });
      if (!alive || mine !== listToken) return;
      const parsed = asCuratedMemoryList(value);
      if (parsed === null) {
        state = "error";
      } else {
        listData = parsed;
        state = "ready";
      }
    } catch {
      if (!alive || mine !== listToken) return;
      state = "error";
    }
    paintTopics();
    paintList();
  }

  function rowMeta(item: CuratedMemoryItem): string {
    const summary = clipSummary(item.summary);
    const kind = kindLabel(i18n.t, item.kind);
    return summary
      ? i18n.t("mem.rowMeta", { kind, topic: item.topic_name, summary })
      : i18n.t("mem.rowMetaShort", { kind, topic: item.topic_name });
  }

  function paintList(): void {
    if (state === "loading") {
      results.replaceChildren(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      return;
    }
    if (state === "error" || !listData) {
      results.replaceChildren(createUi2Banner(doc, {
        tone: "warn", title: i18n.t("state.error"), message: i18n.t("mem.errorBody"),
        actionLabel: i18n.t("action.retry"), onAction: () => void loadList(),
      }));
      return;
    }
    if (listData.store_empty) {
      results.replaceChildren(createUi2EmptyState(doc, {
        icon: "memory", title: i18n.t("mem.empty"), body: i18n.t("mem.emptySub"),
        ...(deps.navigate ? { actionLabel: i18n.t("mem.emptyGo"), onAction: () => deps.navigate?.(CONNECTIONS_PATH) } : {}),
      }));
      return;
    }
    const items = listData.items;
    if (items.length === 0) {
      results.replaceChildren(
        createUi2EmptyState(doc, { icon: "search", title: i18n.t("mem.noMatch"), body: i18n.t("mem.noMatchBody") }),
      );
      return;
    }
    const rows = items.map((item, index) => {
      const stateText = statusLabel(i18n.t, item.status);
      const row = createUi2ListRow(doc, {
        title: item.title,
        meta: rowMeta(item),
        ...(stateText ? { tag: { label: stateText, tone: "muted" as const } } : {}),
        onClick: () => openMemory(item.key),
      });
      row.classList.add("ui2-mem-row");
      // Keyed by position in this list, never by the curated key.
      row.dataset.ui2MemoryRow = String(index);
      return row;
    });
    const status = doc.createElement("p");
    status.className = "ui2-field-hint";
    status.textContent = i18n.tPlural("count.memories", listData.total);
    const nodes: Node[] = [status, createUi2ListCard(doc, rows)];
    if (listData.truncated) {
      const more = doc.createElement("p");
      more.className = "ui2-field-hint";
      more.textContent = i18n.t("mem.truncated");
      nodes.push(more);
    }
    results.replaceChildren(...nodes);
  }

  function closeMemory(): void {
    if (!detail) return;
    const restore = openedKey;
    detail.destroy();
    detail = null;
    openedKey = null;
    listView.hidden = false;
    deps.setDetail?.(null);
    const index = listData?.items.findIndex((i) => i.key === restore) ?? -1;
    if (index >= 0) results.querySelector<HTMLElement>(`[data-ui2-memory-row="${index}"]`)?.focus();
  }

  function openMemory(nodeKey: string): void {
    detail?.destroy();
    openedKey = nodeKey;
    listView.hidden = true;
    detail = createMemoryDetail({
      doc, i18n, invoke, nodeKey,
      onBack: closeMemory,
      onOpen: (key) => openMemory(key),
      onTitle: (title) => deps.setDetail?.({ title, onBack: closeMemory }),
    });
    root.append(detail.element);
    deps.setDetail?.({ title: i18n.t("nav.memory"), onBack: closeMemory });
    detail.focusTitle();
  }

  paintHead();
  const unsubscribe = i18n.subscribe(() => {
    paintHead();
    paintTopics();
    paintList();
    detail?.rebuild();
  });
  void loadList();
  // Opened after the shell has put this page in place, so its title can take focus.
  const wanted = deps.open?.kind === "memory" ? deps.open.id : null;
  if (wanted) queueMicrotask(() => { if (alive && !detail) openMemory(wanted); });

  return {
    element: root,
    destroy() {
      alive = false;
      listToken += 1;
      if (findTimer !== undefined) clearTimeout(findTimer);
      findTimer = undefined;
      unsubscribe();
      detail?.destroy();
      detail = null;
      listData = null;
      topic = null;
      query = "";
      root.replaceChildren();
      root.remove();
    },
  };
}
