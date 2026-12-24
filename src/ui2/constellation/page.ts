import type { Invoke } from "../../reader.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import { ui2HashForPath } from "../shell/routes.js";
import {
  createUi2Banner,
  createUi2Card,
  createUi2EmptyState,
  createUi2Field,
  createUi2LoadingSkeleton,
  createUi2Segmented,
} from "../ui-kit/index.js";
import { createListView, createMapView, type GraphView } from "./graph-view.js";
import { loadEvidenceChats } from "../memory/evidence-chats.js";
import type { EvidenceChat } from "../memory/types.js";
import { createTopicChips } from "./topic-chips.js";
import { createNodeAside, type NodeAside } from "./node-aside.js";
import { createReviewView, type ReviewView } from "./review.js";
import { asGraph, asNodeDetail, type ConstellationGraph, type GraphNode, type NodeDetail, type StagedSummary } from "./types.js";

export interface ConstellationPageDeps extends Ui2PageContext {
  invoke: Invoke;
  /** Test seam; the real page waits this long after typing before asking again. */
  findDelayMs?: number;
}

type ViewMode = "map" | "list";

function asStaged(value: unknown): StagedSummary[] {
  return Array.isArray(value)
    ? value.filter((entry): entry is StagedSummary => !!entry && typeof entry.generation_id === "string")
    : [];
}

/**
 * MP-R1-WP07 (absorbs MP-UI2-07): the Constellation destination. A map of the
 * accepted curated memory, a plain list of the same items, an aside for one
 * item, and the review-by-exception view for suggestions an AI app staged.
 * Everything shown is derived text with provenance; nothing here edits raw chats.
 */
export function createConstellationPage(deps: ConstellationPageDeps): Ui2PageHandle {
  const { doc, i18n, invoke } = deps;
  const findDelay = deps.findDelayMs ?? 250;
  const root = doc.createElement("div");
  root.className = "ui2-stack";

  let alive = true;
  let loading = true;
  let failed = false;
  let graph: ConstellationGraph | null = null;
  let staged: StagedSummary[] = [];
  let topic: string | null = null;
  let allTopics = false;
  /** The item chosen in Search, opened once the map is known. */
  let toOpen = deps.open?.kind === "map" ? deps.open.id : null;
  let find = "";
  // A phone-sized window cannot read a map: start from the list there (Map stays one tap away).
  let viewMode: ViewMode = doc.defaultView?.matchMedia?.("(max-width: 780px)").matches ? "list" : "map";
  let selectedKey: string | null = null;
  let detail: NodeDetail | null = null;
  let detailChats: EvidenceChat[] = [];
  let detailState: "idle" | "loading" | "gone" | "error" = "idle";
  let reviewing: ReviewView | null = null;
  let aside: NodeAside | null = null;
  let activeView: GraphView | null = null;
  let loadToken = 0;
  let nodeToken = 0;
  let findTimer: ReturnType<typeof setTimeout> | undefined;
  let focusFind = false;
  let layoutEl: HTMLElement | null = null;

  async function loadGraph(): Promise<void> {
    const token = ++loadToken;
    loading = true;
    failed = false;
    render();
    try {
      const value = await invoke<unknown>("read_constellation", {
        topic,
        find: find.trim() === "" ? null : find.trim(),
      });
      if (!alive || token !== loadToken) return;
      graph = asGraph(value);
      failed = graph === null;
    } catch {
      if (!alive || token !== loadToken) return;
      graph = null;
      failed = true;
    }
    loading = false;
    if (selectedKey && !graph?.nodes.some((n) => n.key === selectedKey)) closeSelection();
    render();
    const wanted = toOpen;
    toOpen = null;
    // An item outside the part of the map that is drawn still opens beside it.
    if (wanted && graph && graph.nodes.length > 0) void openNode(wanted);
  }

  async function loadStaged(): Promise<void> {
    try {
      const value = await invoke<unknown>("list_staged_generations");
      if (!alive) return;
      staged = asStaged(value);
    } catch {
      if (!alive) return;
      // Review is optional: the map must still work when this list is unavailable.
      staged = [];
    }
    render();
  }

  function closeSelection(): void {
    selectedKey = null;
    detail = null;
    detailChats = [];
    detailState = "idle";
    nodeToken++;
    activeView?.select(null);
  }

  async function openNode(key: string, opener?: HTMLElement): Promise<void> {
    selectedKey = key;
    const token = ++nodeToken;
    const known = graph?.nodes.find((n) => n.key === key);
    detail = null;
    detailChats = [];
    detailState = "loading";
    activeView?.select(key);
    ensureAside();
    if (aside && layoutEl && !aside.aside.element.isConnected) layoutEl.append(aside.aside.element);
    if (known) aside?.showLoading(known);
    aside?.aside.open(opener ?? null);
    const chats = loadEvidenceChats(invoke, { kind: "node", nodeKey: key });
    try {
      const value = await invoke<unknown>("read_constellation_node", { key });
      if (!alive || token !== nodeToken) return;
      const parsed = asNodeDetail(value, key);
      if (parsed === "gone") {
        detail = null;
        detailState = "gone";
      } else if (parsed === null) {
        detail = null;
        detailState = "error";
      } else {
        detail = parsed;
        detailState = "idle";
      }
    } catch {
      if (!alive || token !== nodeToken) return;
      detailState = "error";
    }
    paintAside(key);
    if (detailState !== "idle" || !detail) return;
    const found = await chats;
    if (!alive || token !== nodeToken || found.length === 0) return;
    detailChats = found;
    paintAside(key);
  }

  function paintAside(key: string): void {
    if (!aside) return;
    if (detailState === "gone") aside.showGone();
    else if (detailState === "error") aside.showError(() => void openNode(key));
    else if (detail) aside.showDetail(detail, detailChats);
  }

  function paintCurrent(): void {
    if (!aside || !selectedKey) return;
    const known = graph?.nodes.find((n) => n.key === selectedKey);
    if (detailState === "loading") {
      if (known) aside.showLoading(known);
    } else {
      paintAside(selectedKey);
    }
  }

  function ensureAside(): NodeAside {
    if (aside) return aside;
    aside = createNodeAside({
      doc,
      i18n,
      onOpen: (key) => void openNode(key),
      onClose: () => {
        closeSelection();
      },
    });
    return aside;
  }

  function onSelect(node: GraphNode, opener: HTMLElement): void {
    void openNode(node.key, opener);
  }

  function showReview(): void {
    if (staged.length === 0) return;
    reviewing?.destroy();
    reviewing = createReviewView(
      {
        doc,
        i18n,
        invoke,
        onDone: (changed) => {
          reviewing?.destroy();
          reviewing = null;
          if (changed) {
            closeSelection();
            aside?.destroy();
            aside = null;
            void loadGraph();
          } else {
            render();
          }
          void loadStaged();
        },
      },
      staged,
    );
    render();
    root.querySelector<HTMLElement>('[data-ui2-control="review-title"]')?.focus();
  }

  function render(): void {
    if (!alive) return;
    const prior = doc.activeElement as HTMLElement | null;
    root.replaceChildren();
    layoutEl = null;

    if (reviewing) {
      root.append(reviewing.element);
      return;
    }

    const lead = doc.createElement("p");
    lead.className = "ui2-lead";
    lead.textContent = i18n.t("constellation.lead");
    root.append(lead);

    if (staged.length > 0) {
      root.append(
        createUi2Banner(doc, {
          tone: "warn",
          title: i18n.t("constellation.review.bannerTitle"),
          message: i18n.t("constellation.review.bannerBody"),
          actionLabel: i18n.t("constellation.review.bannerAction"),
          onAction: showReview,
        }),
      );
    }

    if (loading && !graph) {
      root.append(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      return;
    }
    if (failed || !graph) {
      root.append(
        createUi2EmptyState(doc, {
          icon: "info",
          title: i18n.t("state.error"),
          body: i18n.t("state.errorHint"),
          actionLabel: i18n.t("action.retry"),
          onAction: () => void loadGraph(),
        }),
      );
      return;
    }
    const data = graph;

    if (data.store_empty) {
      root.append(
        createUi2EmptyState(doc, {
          icon: "map",
          title: i18n.t("constellation.empty.title"),
          body: i18n.t("constellation.empty.body"),
          actionLabel: i18n.t("constellation.empty.action"),
          onAction: () => {
            const win = doc.defaultView;
            if (win) win.location.hash = ui2HashForPath("/connections");
          },
        }),
      );
      return;
    }

    const controls = createUi2Card(doc);
    const field = createUi2Field(doc, {
      label: i18n.t("constellation.find.label"),
      placeholder: i18n.t("constellation.find.placeholder"),
      type: "search",
      value: find,
      onInput: (value) => {
        find = value;
        topic = null;
        if (findTimer) clearTimeout(findTimer);
        findTimer = setTimeout(() => {
          focusFind = true;
          void loadGraph();
        }, findDelay);
      },
    });
    field.input.autocomplete = "off";
    field.input.spellcheck = false;
    field.input.maxLength = 64;
    controls.body.append(field.element);
    if (data.topics.length > 1) {
      controls.body.append(
        createTopicChips({
          doc,
          i18n,
          topics: data.topics,
          active: topic,
          expanded: allTopics,
          onPick: (slug) => {
            topic = slug;
            find = "";
            void loadGraph();
          },
          onExpand: (expanded) => {
            allTopics = expanded;
            render();
            root.querySelector<HTMLElement>("[data-ui2-topics-more]")?.focus();
          },
        }),
      );
    }
    controls.body.append(
      createUi2Segmented<ViewMode>(doc, {
        ariaLabel: i18n.t("constellation.view.label"),
        options: [
          { value: "map", label: i18n.t("constellation.view.map") },
          { value: "list", label: i18n.t("constellation.view.list") },
        ],
        value: viewMode,
        onChange: (value) => {
          viewMode = value;
          render();
        },
      }),
    );
    root.append(controls.element);

    if (data.nodes.length === 0) {
      root.append(
        createUi2EmptyState(doc, {
          icon: "search",
          title: i18n.t("constellation.noMatch.title", { text: find.trim() }),
          body: i18n.t("constellation.noMatch.body"),
        }),
      );
    } else {
      const layout = doc.createElement("div");
      layout.className = "ui2-constellation-layout";
      const main = createUi2Card(doc);
      main.element.classList.add("ui2-constellation-card");
      activeView = (viewMode === "map" ? createMapView : createListView)(data, { doc, i18n, onSelect });
      main.body.append(activeView.element);
      if (viewMode === "map") {
        const legend = doc.createElement("p");
        legend.className = "ui2-field-hint";
        legend.textContent = i18n.t("constellation.legend");
        main.body.append(legend);
      }
      if (data.truncated) {
        const more = doc.createElement("p");
        more.className = "ui2-field-hint";
        more.textContent = i18n.t("constellation.truncated");
        main.body.append(more);
      }
      layout.append(main.element);
      layoutEl = layout;
      aside?.destroy();
      aside = null;
      if (selectedKey) {
        // A repaint (language change, view switch, new data) rebuilds the aside around the same item.
        const rebuilt = ensureAside();
        paintCurrent();
        layout.append(rebuilt.aside.element);
        rebuilt.aside.open(null);
        if (prior && prior.isConnected) prior.focus();
        activeView.select(selectedKey);
      }
      root.append(layout);
    }

    if (focusFind && !loading) {
      focusFind = false;
      const input = root.querySelector<HTMLInputElement>("input.ui2-input");
      if (input) {
        input.focus();
        input.setSelectionRange(input.value.length, input.value.length);
      }
    }
  }

  const unsubscribe = i18n.subscribe(() => {
    // Repaint text in place; the open item and the review view keep their state.
    aside?.destroy();
    aside = null;
    if (reviewing) reviewing.rebuild();
    render();
  });

  render();
  void loadGraph();
  void loadStaged();

  return {
    element: root,
    destroy() {
      alive = false;
      unsubscribe();
      if (findTimer) clearTimeout(findTimer);
      reviewing?.destroy();
      aside?.destroy();
      root.replaceChildren();
      root.remove();
    },
  };
}
