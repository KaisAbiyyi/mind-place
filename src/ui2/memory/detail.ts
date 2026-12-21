import type { Invoke } from "../../reader.js";
import { renderCuratedDetailSections, renderCuratedTags } from "../constellation/item-sections.js";
import { asNodeDetail, type NodeDetail } from "../constellation/types.js";
import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2EmptyState,
  createUi2LoadingSkeleton,
} from "../ui-kit/index.js";
import { loadEvidenceChats } from "./evidence-chats.js";
import type { EvidenceChat } from "./types.js";

export interface MemoryDetailDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  nodeKey: string;
  onBack(): void;
  /** Open another memory (a related or replacing one) in place. */
  onOpen(nodeKey: string): void;
  /** The item's title, once known, for the shell breadcrumb. */
  onTitle?(title: string): void;
}

export interface MemoryDetailHandle {
  readonly element: HTMLElement;
  rebuild(): void;
  focusTitle(): void;
  destroy(): void;
}

/**
 * One curated memory in full: summary, details, chats behind it, related items
 * with link evidence, quotes, earlier versions, and collapsed Technical details.
 * Reads the exact same curated node record as Constellation.
 */
export function createMemoryDetail(deps: MemoryDetailDeps): MemoryDetailHandle {
  const { doc, i18n, invoke, nodeKey } = deps;
  const root = doc.createElement("article");
  root.className = "ui2-mem-detail";

  let alive = true;
  let state: "loading" | "ready" | "gone" | "error" = "loading";
  let detail: NodeDetail | null = null;
  let chats: EvidenceChat[] = [];
  let token = 0;
  // Focus asked for before the memory loaded moves to its title once it is shown.
  let pendingFocus = false;

  function backButton(): HTMLButtonElement {
    const back = createUi2Button(doc, { label: i18n.t("mem.back"), variant: "ghost", size: "sm", icon: "back", onClick: () => deps.onBack() });
    back.dataset.ui2Control = "memory-back";
    return back;
  }

  async function load(): Promise<void> {
    const mine = ++token;
    state = "loading";
    paint();
    const evidence = loadEvidenceChats(invoke, { kind: "node", nodeKey });
    try {
      const value = await invoke<unknown>("read_constellation_node", { key: nodeKey });
      if (!alive || mine !== token) return;
      const parsed = asNodeDetail(value, nodeKey);
      if (parsed === "gone") state = "gone";
      else if (parsed === null) state = "error";
      else {
        detail = parsed;
        state = "ready";
        deps.onTitle?.(parsed.title);
      }
    } catch {
      if (!alive || mine !== token) return;
      state = "error";
    }
    paint();
    if (pendingFocus) {
      pendingFocus = false;
      focusNow();
    }
    if (state !== "ready" || !detail) return;
    chats = await evidence;
    if (!alive || mine !== token) return;
    paint();
  }

  function renderReady(current: NodeDetail): Node[] {
    const head = doc.createElement("div");
    head.className = "ui2-stack-sm";
    const title = doc.createElement("h2");
    title.className = "ui2-h2 ui2-mem-title";
    title.tabIndex = -1;
    title.dataset.ui2Control = "memory-title";
    title.textContent = current.title;
    head.append(renderCuratedTags(doc, i18n, current), title);

    const out: Node[] = [
      backButton(),
      head,
      ...renderCuratedDetailSections({
        doc,
        i18n,
        detail: current,
        chats,
        headingTag: "h3",
        onOpen: (key) => deps.onOpen(key),
      }),
    ];

    const suggest = createUi2Button(doc, { label: i18n.t("mem.suggest"), disabled: true });
    const suggestRow = doc.createElement("div");
    suggestRow.append(suggest);
    out.push(suggestRow);
    return out;
  }

  function paint(): void {
    if (!alive) return;
    const focused = doc.activeElement instanceof doc.defaultView!.HTMLElement && root.contains(doc.activeElement)
      ? doc.activeElement.dataset.ui2Control ?? null
      : null;
    paintNow();
    if (focused) root.querySelector<HTMLElement>(`[data-ui2-control="${focused}"]`)?.focus();
  }

  function paintNow(): void {
    if (state === "loading") {
      root.replaceChildren(backButton(), createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
    } else if (state === "gone") {
      root.replaceChildren(backButton(), createUi2EmptyState(doc, {
        icon: "memory", title: i18n.t("mem.goneTitle"), body: i18n.t("mem.goneBody"),
      }));
    } else if (state === "error") {
      root.replaceChildren(backButton(), createUi2Banner(doc, {
        tone: "warn", title: i18n.t("state.error"), message: i18n.t("mem.errorBody"),
        actionLabel: i18n.t("action.retry"), onAction: () => void load(),
      }));
    } else if (detail) {
      root.replaceChildren(...renderReady(detail));
    }
  }

  function focusNow(): void {
    (root.querySelector<HTMLElement>('[data-ui2-control="memory-title"]')
      ?? root.querySelector<HTMLElement>('[data-ui2-control="memory-back"]'))?.focus();
  }

  void load();

  return {
    element: root,
    rebuild: paint,
    focusTitle() {
      if (state === "loading") pendingFocus = true;
      focusNow();
    },
    destroy() {
      alive = false;
      token += 1;
      detail = null;
      chats = [];
      root.replaceChildren();
      root.remove();
    },
  };
}
