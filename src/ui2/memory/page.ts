import type { Invoke } from "../../reader.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import {
  createUi2Banner,
  createUi2EmptyState,
  createUi2Field,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
} from "../ui-kit/index.js";
import { createMemoryDetail, type MemoryDetailHandle } from "./detail.js";
import { rowTag } from "./labels.js";
import { asMemoryList, type RankedMemory } from "./types.js";

/** Matches the shell's optional detail hook (PR #215); used only when the shell provides it. */
export interface MemoryPageDetail {
  title: string;
  onBack: () => void;
}

export interface MemoryPageDeps extends Ui2PageContext {
  /** The shell's epoch-fenced invoke. */
  invoke: Invoke;
  setDetail?: (detail: MemoryPageDetail | null) => void;
  navigate?: (path: string) => void;
  /** Delay before a typed search is sent (tests use 0). */
  findDelayMs?: number;
}

const ARCHIVE_PATH = "/archive";
const MAX_FIND_CHARS = 128;

/**
 * MP-UI2-05: the Memory destination. What Mind Place remembers, in plain words,
 * view only. A list of visible memories with Find, and one memory in full inside
 * the page. Replaces the classic memory inspector and name lenses.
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
  const results = doc.createElement("div");
  results.className = "ui2-stack-sm";
  results.setAttribute("aria-live", "polite");
  listView.append(lead, findSlot, results);
  root.append(listView);

  let alive = true;
  let state: "loading" | "ready" | "error" = "loading";
  let items: RankedMemory[] = [];
  let query = "";
  let listToken = 0;
  let findTimer: ReturnType<typeof setTimeout> | undefined;
  let detail: MemoryDetailHandle | null = null;
  let openedId: string | null = null;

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
      const value = await invoke<unknown>("list_memory_inspection", { query: query.trim() });
      if (!alive || mine !== listToken) return;
      const parsed = asMemoryList(value);
      if (parsed === null) {
        state = "error";
      } else {
        items = parsed;
        state = "ready";
      }
    } catch {
      if (!alive || mine !== listToken) return;
      state = "error";
    }
    paintList();
  }

  function paintList(): void {
    if (state === "loading") {
      results.replaceChildren(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      return;
    }
    if (state === "error") {
      results.replaceChildren(createUi2Banner(doc, {
        tone: "warn", title: i18n.t("state.error"), message: i18n.t("mem.errorBody"),
        actionLabel: i18n.t("action.retry"), onAction: () => void loadList(),
      }));
      return;
    }
    if (items.length === 0) {
      results.replaceChildren(query.trim()
        ? createUi2EmptyState(doc, { icon: "search", title: i18n.t("mem.noMatch"), body: i18n.t("mem.noMatchBody") })
        : createUi2EmptyState(doc, {
          icon: "memory", title: i18n.t("mem.empty"), body: i18n.t("mem.emptySub"),
          ...(deps.navigate ? { actionLabel: i18n.t("mem.emptyGo"), onAction: () => deps.navigate?.(ARCHIVE_PATH) } : {}),
        }));
      return;
    }
    const rows = items.map((item) => {
      const tag = rowTag(i18n, item.disposition);
      const row = createUi2ListRow(doc, {
        title: item.claim.statement,
        meta: i18n.t("mem.updated", { date: i18n.formatDate(item.claim.recorded_at_ms, "medium") }),
        ...(tag ? { tag } : {}),
        onClick: () => openMemory(item.claim.id),
      });
      row.classList.add("ui2-mem-row");
      // Keyed by position in this list, never by the memory's ID.
      row.dataset.ui2MemoryRow = String(items.indexOf(item));
      return row;
    });
    const status = doc.createElement("p");
    status.className = "ui2-field-hint";
    status.textContent = i18n.tPlural("count.memories", items.length);
    results.replaceChildren(status, createUi2ListCard(doc, rows));
  }

  function knownStatements(): Map<string, string> {
    return new Map(items.map((i) => [i.claim.id, i.claim.statement]));
  }

  function closeMemory(): void {
    if (!detail) return;
    const restore = openedId;
    detail.destroy();
    detail = null;
    openedId = null;
    listView.hidden = false;
    deps.setDetail?.(null);
    const index = items.findIndex((i) => i.claim.id === restore);
    if (index >= 0) results.querySelector<HTMLElement>(`[data-ui2-memory-row="${index}"]`)?.focus();
  }

  function openMemory(claimId: string): void {
    detail?.destroy();
    openedId = claimId;
    listView.hidden = true;
    detail = createMemoryDetail({
      doc, i18n, invoke, claimId,
      known: knownStatements(),
      onBack: closeMemory,
      onOpen: (id) => openMemory(id),
      onTitle: (title) => deps.setDetail?.({ title, onBack: closeMemory }),
    });
    root.append(detail.element);
    deps.setDetail?.({ title: i18n.t("nav.memory"), onBack: closeMemory });
    detail.focusTitle();
  }

  paintHead();
  const unsubscribe = i18n.subscribe(() => {
    paintHead();
    paintList();
    detail?.rebuild();
  });
  void loadList();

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
      items = [];
      query = "";
      root.replaceChildren();
      root.remove();
    },
  };
}
