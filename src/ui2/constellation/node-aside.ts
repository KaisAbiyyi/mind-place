import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Aside,
  createUi2Button,
  type Ui2AsideHandle,
} from "../ui-kit/index.js";
import type { EvidenceChat } from "../memory/types.js";
import { renderCuratedDetailSections, renderCuratedTags } from "./item-sections.js";
import type { GraphNode, NodeDetail } from "./types.js";

export interface NodeAsideDeps {
  doc: Document;
  i18n: Ui2I18nController;
  /** Open another item (a related or replacing one) in the same aside. */
  onOpen(key: string): void;
  onClose(): void;
}

export interface NodeAside {
  readonly aside: Ui2AsideHandle;
  showLoading(node: GraphNode): void;
  /** `chats` are the archive chats behind the item; the section is left out when empty. */
  showDetail(detail: NodeDetail, chats?: readonly EvidenceChat[]): void;
  showGone(): void;
  showError(retry: () => void): void;
  destroy(): void;
}

/** The aside for one item: summary, where it came from, what replaced it, related items and link evidence. */
export function createNodeAside(deps: NodeAsideDeps): NodeAside {
  const { doc, i18n } = deps;
  let paint: () => void = () => undefined;

  const aside = createUi2Aside(doc, {
    title: i18n.t("constellation.aside.title"),
    closeLabel: i18n.t("action.close"),
    onClose: () => deps.onClose(),
  });
  aside.element.classList.add("ui2-constellation-aside");

  function setBody(...children: Array<Node>): void {
    aside.body.replaceChildren(...children);
  }

  function note(text: string, className = "ui2-field-hint"): HTMLElement {
    const p = doc.createElement("p");
    p.className = className;
    p.textContent = text;
    return p;
  }

  function render(detail: NodeDetail, chats: readonly EvidenceChat[]): void {
    const title = doc.createElement("h4");
    title.className = "ui2-h3 ui2-constellation-aside-title";
    title.textContent = detail.title;
    setBody(
      title,
      renderCuratedTags(doc, i18n, detail),
      ...renderCuratedDetailSections({
        doc,
        i18n,
        detail,
        chats,
        headingTag: "h4",
        onOpen: (key) => deps.onOpen(key),
      }),
    );
  }

  return {
    aside,
    showLoading(node) {
      paint = () => showLoadingNow(node);
      showLoadingNow(node);
    },
    showDetail(detail, chats = []) {
      paint = () => render(detail, chats);
      render(detail, chats);
    },
    showGone() {
      paint = () => setBody(note(i18n.t("constellation.aside.gone")));
      paint();
    },
    showError(retry) {
      paint = () =>
        setBody(
          note(i18n.t("state.error"), "ui2-lead"),
          note(i18n.t("state.errorHint")),
          createUi2Button(doc, { label: i18n.t("action.retry"), variant: "secondary", onClick: retry }),
        );
      paint();
    },
    destroy() {
      aside.element.remove();
    },
  };

  function showLoadingNow(node: GraphNode): void {
    const title = doc.createElement("h4");
    title.className = "ui2-h3 ui2-constellation-aside-title";
    title.textContent = node.title;
    setBody(title, note(node.summary, "ui2-constellation-summary"), note(i18n.t("constellation.aside.loading")));
  }
}
