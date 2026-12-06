import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Aside,
  createUi2Button,
  createUi2Disclosure,
  createUi2ListCard,
  createUi2ListRow,
  createUi2Tag,
  createUi2TechnicalDetails,
  type Ui2AsideHandle,
} from "../ui-kit/index.js";
import { renderEvidenceChats } from "../memory/evidence-chats.js";
import type { EvidenceChat } from "../memory/types.js";
import { authorLabel, kindLabel, relLabel, revisionLabel, statusLabel } from "./labels.js";
import type { GraphNode, NodeDetail, NodeLink } from "./types.js";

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

/** The aside for one item: summary, where it came from, what replaced it, related items. */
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

  function linkRow(link: NodeLink, label: string): HTMLElement {
    return createUi2ListRow(doc, {
      title: link.title,
      meta: label,
      ...(link.status !== "active" ? { tag: { label: statusLabel(i18n.t, link.status) ?? "", tone: "muted" as const } } : {}),
      onClick: () => deps.onOpen(link.key),
    });
  }

  function render(detail: NodeDetail, chats: readonly EvidenceChat[]): void {
    const title = doc.createElement("h4");
    title.className = "ui2-h3 ui2-constellation-aside-title";
    title.textContent = detail.title;

    const meta = doc.createElement("div");
    meta.className = "ui2-row-flex";
    meta.append(createUi2Tag(doc, { label: kindLabel(i18n.t, detail.kind) }));
    const state = statusLabel(i18n.t, detail.status);
    if (state) meta.append(createUi2Tag(doc, { label: state, tone: "muted" }));

    const children: Node[] = [title, meta, note(detail.summary, "ui2-constellation-summary")];
    if (detail.body) children.push(note(detail.body, "ui2-constellation-summary"));

    const facts = doc.createElement("div");
    facts.className = "ui2-stack-sm";
    facts.append(note(i18n.t("constellation.aside.inTopic", { topic: detail.topic_name })));
    facts.append(note(i18n.t("constellation.aside.basedOn", { chats: i18n.tPlural("count.chats", detail.evidence.source_count) })));
    facts.append(note(i18n.t("constellation.aside.updated", { date: i18n.formatDate(detail.updated_at_ms, "medium") })));
    facts.append(note(`${authorLabel(i18n.t, detail.asserted_by)}. ${i18n.t("constellation.aside.translationNote")}`));
    children.push(facts);

    // MP-UI2-05: never a guess. Nothing found, a failure or a non-vault archive leaves it out.
    const evidence = renderEvidenceChats(doc, i18n, chats, "h4");
    if (evidence) children.push(evidence);

    if (detail.superseded_by || detail.supersedes) {
      const rows: HTMLElement[] = [];
      if (detail.superseded_by) rows.push(linkRow(detail.superseded_by, relLabel(i18n.t, "supersedes", false)));
      if (detail.supersedes) rows.push(linkRow(detail.supersedes, relLabel(i18n.t, "supersedes", true)));
      children.push(createUi2ListCard(doc, rows));
    }

    if (detail.relations.length > 0) {
      const heading = doc.createElement("h4");
      heading.className = "ui2-h3";
      heading.textContent = i18n.t("constellation.aside.related");
      children.push(
        heading,
        createUi2ListCard(
          doc,
          detail.relations.map((relation) => linkRow(relation.other, relLabel(i18n.t, relation.rel, relation.outgoing))),
        ),
      );
      if (detail.relations_truncated) children.push(note(i18n.t("constellation.aside.relatedMore")));
    }

    if (detail.evidence.quotes.length > 0) {
      const heading = doc.createElement("h4");
      heading.className = "ui2-h3";
      heading.textContent = i18n.t("constellation.aside.quotes");
      const list = doc.createElement("div");
      list.className = "ui2-stack-sm";
      for (const quote of detail.evidence.quotes) {
        const block = doc.createElement("blockquote");
        block.className = "ui2-constellation-quote";
        block.textContent = quote;
        list.append(block);
      }
      children.push(heading, list);
    }

    if (detail.revisions.length > 1) {
      const history = doc.createElement("div");
      history.className = "ui2-stack-sm";
      for (const revision of detail.revisions) {
        history.append(
          note(
            i18n.t("constellation.rev.line", {
              date: i18n.formatDate(revision.recorded_at_ms, "medium"),
              what: revisionLabel(i18n.t, revision.op),
            }),
          ),
        );
      }
      children.push(createUi2Disclosure(doc, { summaryLabel: i18n.t("constellation.aside.history"), body: history }));
    }

    children.push(
      createUi2TechnicalDetails(doc, {
        summaryLabel: i18n.t("constellation.tech.summary"),
        entries: [
          { label: i18n.t("constellation.tech.reference"), value: detail.key },
          { label: i18n.t("constellation.tech.revision"), value: String(detail.current_rev) },
          ...(detail.model_id ? [{ label: i18n.t("constellation.tech.model"), value: detail.model_id }] : []),
        ],
      }),
    );
    setBody(...children);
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
