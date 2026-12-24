import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Disclosure,
  createUi2ListCard,
  createUi2ListRow,
  createUi2Tag,
  createUi2TechnicalDetails,
  type Ui2TagOptions,
} from "../ui-kit/index.js";
import { renderEvidenceChats } from "../memory/evidence-chats.js";
import type { EvidenceChat } from "../memory/types.js";
import { authorLabel, kindLabel, relLabel, revisionLabel, statusLabel } from "./labels.js";
import { isScalarAttrValue, type CuratedAttrValue, type NodeDetail, type NodeLink, type NodeRelation } from "./types.js";

export interface CuratedDetailRenderDeps {
  doc: Document;
  i18n: Ui2I18nController;
  detail: NodeDetail;
  chats: readonly EvidenceChat[];
  headingTag: "h3" | "h4";
  onOpen(key: string): void;
}

/** Plain confidence tag; raw decimal scores stay inside Technical details. */
export function confidenceTag(i18n: Ui2I18nController, confidence?: number | null): Ui2TagOptions | null {
  if (typeof confidence !== "number" || !Number.isFinite(confidence)) return null;
  if (confidence >= 0.8) return { label: i18n.t("constellation.aside.confidence.high"), tone: "ok" };
  if (confidence >= 0.5) return { label: i18n.t("constellation.aside.confidence.medium"), tone: "muted" };
  return { label: i18n.t("constellation.aside.confidence.low"), tone: "warn" };
}

function formatAttrName(key: string): string {
  const words = key.replace(/[_-]+/g, " ").trim();
  return words ? words[0]!.toUpperCase() + words.slice(1) : key;
}

function formatAttrValue(i18n: Ui2I18nController, value: CuratedAttrValue): string {
  if (typeof value === "boolean") {
    return i18n.t(value ? "constellation.aside.bool.yes" : "constellation.aside.bool.no");
  }
  if (typeof value === "number") return i18n.formatNumber(value);
  return typeof value === "string" ? value : "";
}

function note(doc: Document, text: string, className = "ui2-field-hint"): HTMLParagraphElement {
  const p = doc.createElement("p");
  p.className = className;
  p.textContent = text;
  return p;
}

function sectionHeading(doc: Document, tag: "h3" | "h4", text: string): HTMLElement {
  const h = doc.createElement(tag);
  h.className = "ui2-h3";
  h.textContent = text;
  return h;
}

function linkRow(doc: Document, i18n: Ui2I18nController, link: NodeLink, label: string, onOpen: (key: string) => void): HTMLElement {
  return createUi2ListRow(doc, {
    title: link.title,
    meta: label,
    ...(link.status !== "active" ? { tag: { label: statusLabel(i18n.t, link.status) ?? "", tone: "muted" as const } } : {}),
    onClick: () => onOpen(link.key),
  });
}

function relationBlock(doc: Document, i18n: Ui2I18nController, relation: NodeRelation, onOpen: (key: string) => void): HTMLElement {
  const wrap = doc.createElement("div");
  wrap.className = "ui2-constellation-rel-item";
  const directionLabel = i18n.t(relation.outgoing ? "constellation.aside.relOut" : "constellation.aside.relIn", {
    rel: relLabel(i18n.t, relation.rel, relation.outgoing),
  });
  wrap.append(linkRow(doc, i18n, relation.other, directionLabel, onOpen));

  const evidenceBox = doc.createElement("div");
  evidenceBox.className = "ui2-constellation-rel-evidence";
  const ev = relation.evidence;
  const quotes = Array.isArray(ev?.quotes) ? ev.quotes.filter((q) => typeof q === "string" && q.trim().length > 0) : [];
  const sourceCount = typeof ev?.source_count === "number" ? ev.source_count : 0;
  const passageCount = typeof ev?.passage_count === "number" ? ev.passage_count : 0;

  if (quotes.length > 0) {
    if (sourceCount > 0) {
      evidenceBox.append(note(doc, i18n.t("constellation.aside.relEvidence", { chats: i18n.tPlural("count.chats", sourceCount) })));
    }
    for (const quote of quotes) {
      const block = doc.createElement("blockquote");
      block.className = "ui2-constellation-quote";
      block.textContent = quote;
      evidenceBox.append(block);
    }
  } else if (passageCount > 0) {
    evidenceBox.append(
      note(doc, i18n.t("constellation.aside.relNoQuote", { chats: i18n.tPlural("count.chats", Math.max(1, sourceCount)) })),
    );
  } else {
    evidenceBox.append(note(doc, i18n.t("constellation.aside.relNoEvidence")));
  }
  wrap.append(evidenceBox);
  return wrap;
}

/** Tags row for one curated item: kind, optional status, optional confidence in plain words. */
export function renderCuratedTags(doc: Document, i18n: Ui2I18nController, detail: NodeDetail): HTMLDivElement {
  const row = doc.createElement("div");
  row.className = "ui2-row-flex";
  row.append(createUi2Tag(doc, { label: kindLabel(i18n.t, detail.kind) }));
  const state = statusLabel(i18n.t, detail.status);
  if (state) row.append(createUi2Tag(doc, { label: state, tone: "muted" }));
  const conf = confidenceTag(i18n, detail.confidence);
  if (conf) row.append(createUi2Tag(doc, conf));
  return row;
}

/**
 * Shared body sections for a curated node (used by both the Constellation item
 * aside and the full Memory detail view so both read the same curated store).
 */
export function renderCuratedDetailSections(deps: CuratedDetailRenderDeps): Node[] {
  const { doc, i18n, detail, chats, headingTag, onOpen } = deps;
  const children: Node[] = [note(doc, detail.summary, "ui2-constellation-summary")];
  if (detail.body) children.push(note(doc, detail.body, "ui2-constellation-summary"));

  const facts = doc.createElement("div");
  facts.className = "ui2-stack-sm";
  facts.append(note(doc, i18n.t("constellation.aside.inTopic", { topic: detail.topic_name })));
  facts.append(note(doc, i18n.t("constellation.aside.basedOn", { chats: i18n.tPlural("count.chats", detail.evidence.source_count) })));
  facts.append(note(doc, i18n.t("constellation.aside.updated", { date: i18n.formatDate(detail.updated_at_ms, "medium") })));
  facts.append(note(doc, `${authorLabel(i18n.t, detail.asserted_by)}. ${i18n.t("constellation.aside.translationNote")}`));
  if (Array.isArray(detail.aliases) && detail.aliases.length > 0) {
    facts.append(note(doc, i18n.t("constellation.aside.aliases", { aliases: detail.aliases.join(", ") })));
  }
  children.push(facts);

  const attrEntries = detail.attrs
    ? Object.entries(detail.attrs).filter((entry): entry is [string, CuratedAttrValue] => isScalarAttrValue(entry[1]))
    : [];
  if (attrEntries.length > 0) {
    const attrsSection = doc.createElement("section");
    attrsSection.className = "ui2-stack-sm";
    attrsSection.dataset.ui2Section = "details";
    attrsSection.append(sectionHeading(doc, headingTag, i18n.t("constellation.aside.details")));
    const dl = doc.createElement("dl");
    dl.className = "ui2-constellation-attrs";
    for (const [attrKey, attrVal] of attrEntries) {
      const row = doc.createElement("div");
      row.className = "ui2-constellation-attr";
      const dt = doc.createElement("dt");
      dt.textContent = formatAttrName(attrKey);
      const dd = doc.createElement("dd");
      dd.textContent = formatAttrValue(i18n, attrVal);
      row.append(dt, dd);
      dl.append(row);
    }
    attrsSection.append(dl);
    children.push(attrsSection);
  }

  // MP-UI2-05: never a guess. Nothing found, a failure or a non-vault archive leaves it out.
  const evidence = renderEvidenceChats(doc, i18n, chats, headingTag);
  if (evidence) children.push(evidence);

  if (detail.superseded_by || detail.supersedes) {
    const rows: HTMLElement[] = [];
    if (detail.superseded_by) rows.push(linkRow(doc, i18n, detail.superseded_by, relLabel(i18n.t, "supersedes", false), onOpen));
    if (detail.supersedes) rows.push(linkRow(doc, i18n, detail.supersedes, relLabel(i18n.t, "supersedes", true), onOpen));
    children.push(createUi2ListCard(doc, rows));
  }

  if (detail.relations.length > 0) {
    const section = doc.createElement("section");
    section.className = "ui2-stack-sm";
    section.dataset.ui2Section = "related";
    section.append(
      sectionHeading(doc, headingTag, i18n.t("constellation.aside.related")),
      createUi2ListCard(
        doc,
        detail.relations.map((relation) => relationBlock(doc, i18n, relation, onOpen)),
      ),
    );
    if (detail.relations_truncated) section.append(note(doc, i18n.t("constellation.aside.relatedMore")));
    children.push(section);
  }

  if (detail.evidence.quotes.length > 0) {
    const list = doc.createElement("div");
    list.className = "ui2-stack-sm";
    for (const quote of detail.evidence.quotes) {
      const block = doc.createElement("blockquote");
      block.className = "ui2-constellation-quote";
      block.textContent = quote;
      list.append(block);
    }
    children.push(sectionHeading(doc, headingTag, i18n.t("constellation.aside.quotes")), list);
  }

  if (detail.revisions.length > 1) {
    const history = doc.createElement("div");
    history.className = "ui2-stack-sm";
    for (const revision of detail.revisions) {
      history.append(
        note(
          doc,
          i18n.t("constellation.rev.line", {
            date: i18n.formatDate(revision.recorded_at_ms, "medium"),
            what: revisionLabel(i18n.t, revision.op),
          }),
        ),
      );
    }
    children.push(createUi2Disclosure(doc, { summaryLabel: i18n.t("constellation.aside.history"), body: history }));
  }

  const techEntries = [
    { label: i18n.t("constellation.tech.reference"), value: detail.key },
    { label: i18n.t("constellation.tech.revision"), value: String(detail.current_rev) },
    ...(detail.model_id ? [{ label: i18n.t("constellation.tech.model"), value: detail.model_id }] : []),
    ...(typeof detail.confidence === "number" && Number.isFinite(detail.confidence)
      ? [{ label: i18n.t("constellation.tech.confidence"), value: `${Math.round(detail.confidence * 100)}%` }]
      : []),
  ];
  children.push(
    createUi2TechnicalDetails(doc, {
      summaryLabel: i18n.t("constellation.tech.summary"),
      entries: techEntries,
    }),
  );

  return children;
}
