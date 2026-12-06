import type { Invoke } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2Disclosure,
  createUi2EmptyState,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
  createUi2Tag,
  createUi2TechnicalDetails,
} from "../ui-kit/index.js";
import { loadEvidenceChats, renderEvidenceChats } from "./evidence-chats.js";
import { dispositionLine, dispositionTag, relationWord, revisionWhat, statusWord, writtenBy } from "./labels.js";
import { asMemoryDetail, type EvidenceChat, type MemoryDetail } from "./types.js";

/** At most this many related memories are fetched when they are not in the loaded list. */
const MAX_RELATED_FETCH = 8;

export interface MemoryDetailDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  claimId: string;
  /** Statements already loaded on the list, so related rows need no extra call. */
  known: ReadonlyMap<string, string>;
  onBack(): void;
  /** Open another memory (a related one) in place. */
  onOpen(claimId: string): void;
  /** The memory's statement, once known, for the shell breadcrumb. */
  onTitle?(title: string): void;
}

export interface MemoryDetailHandle {
  readonly element: HTMLElement;
  rebuild(): void;
  focusTitle(): void;
  destroy(): void;
}

/**
 * One memory in full: what it says, how sure Mind Place is, the chats behind it,
 * related memories, who wrote it, and its history and as-of state inside a
 * collapsed Advanced. IDs only ever appear inside Technical details.
 */
export function createMemoryDetail(deps: MemoryDetailDeps): MemoryDetailHandle {
  const { doc, i18n, invoke, claimId } = deps;
  const root = doc.createElement("article");
  root.className = "ui2-mem-detail";

  let alive = true;
  let state: "loading" | "ready" | "gone" | "error" = "loading";
  let detail: MemoryDetail | null = null;
  let chats: EvidenceChat[] = [];
  const related = new Map<string, string>();
  let asOfRevision: number | null = null;
  let advancedOpen = false;
  let token = 0;
  // Focus asked for before the memory loaded moves to its title once it is shown.
  let pendingFocus = false;

  function note(text: string, className = "ui2-field-hint"): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = className;
    p.textContent = text;
    return p;
  }

  function heading(text: string, tag: "h3" | "h4" = "h3"): HTMLElement {
    const h = doc.createElement(tag);
    h.className = "ui2-h3";
    h.textContent = text;
    return h;
  }

  function backButton(): HTMLButtonElement {
    const back = createUi2Button(doc, { label: i18n.t("mem.back"), variant: "ghost", size: "sm", icon: "back", onClick: () => deps.onBack() });
    back.dataset.ui2Control = "memory-back";
    return back;
  }

  async function load(): Promise<void> {
    const mine = ++token;
    state = "loading";
    paint();
    const evidence = loadEvidenceChats(invoke, { kind: "memory", claimId });
    try {
      const value = await invoke<unknown>("get_memory_inspection", { claimId });
      if (!alive || mine !== token) return;
      const parsed = asMemoryDetail(value, claimId);
      if (parsed === "gone") state = "gone";
      else if (parsed === null) state = "error";
      else {
        detail = parsed;
        state = "ready";
        deps.onTitle?.(parsed.ranked.claim.statement);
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
    await loadRelated(detail, mine);
    if (!alive || mine !== token) return;
    paint();
  }

  async function loadRelated(current: MemoryDetail, mine: number): Promise<void> {
    const missing: string[] = [];
    for (const relation of current.relations) {
      const statement = deps.known.get(relation.other_claim_id);
      if (statement) related.set(relation.other_claim_id, statement);
      else if (!missing.includes(relation.other_claim_id)) missing.push(relation.other_claim_id);
    }
    await Promise.all(missing.slice(0, MAX_RELATED_FETCH).map(async (id) => {
      try {
        const value = await invoke<unknown>("get_memory_inspection", { claimId: id });
        if (!alive || mine !== token) return;
        const parsed = asMemoryDetail(value, id);
        // A related memory that is not visible is simply not shown.
        if (parsed && parsed !== "gone") related.set(id, parsed.ranked.claim.statement);
      } catch {
        // Not shown.
      }
    }));
  }

  function historyBlock(current: MemoryDetail): HTMLElement {
    const wrap = doc.createElement("div");
    wrap.className = "ui2-stack-sm";
    wrap.append(heading(i18n.t("mem.history"), "h4"));
    if (current.history.length === 0) {
      wrap.append(note(i18n.t("mem.historyNone")));
      return wrap;
    }
    const newestFirst = [...current.history].sort((a, b) => b.revision - a.revision);
    const rows = newestFirst.map((revision) => {
      const row = createUi2ListRow(doc, {
        title: revisionWhat(i18n, revision.event_type, revision.status),
        meta: i18n.formatDate(revision.recorded_at_ms, "medium"),
        onClick: () => {
          asOfRevision = revision.revision;
          advancedOpen = true;
          paint();
          root.querySelector<HTMLElement>(`[data-ui2-revision="${revision.revision}"]`)?.focus();
        },
      });
      row.dataset.ui2Revision = String(revision.revision);
      row.setAttribute("aria-pressed", String(asOfRevision === revision.revision));
      return row;
    });
    wrap.append(createUi2ListCard(doc, rows));
    const chosen = current.history.find((h) => h.revision === asOfRevision);
    if (chosen) {
      const panel = doc.createElement("div");
      panel.className = "ui2-mem-asof";
      panel.dataset.ui2Control = "memory-as-of";
      panel.append(
        heading(i18n.t("mem.asOf", { date: i18n.formatDate(chosen.recorded_at_ms, "medium") }), "h4"),
        note(i18n.t("mem.asOfState", { state: statusWord(i18n, chosen.status) }), "ui2-mem-text"),
      );
      if (chosen.reason) panel.append(note(i18n.t("mem.asOfReason", { reason: chosen.reason }), "ui2-mem-text"));
      panel.append(note(i18n.t("mem.asOfNote")));
      wrap.append(panel);
    } else {
      wrap.append(note(i18n.t("mem.asOfHint")));
    }
    return wrap;
  }

  function renderReady(current: MemoryDetail): Node[] {
    const claim = current.ranked.claim;
    const head = doc.createElement("div");
    head.className = "ui2-stack-sm";
    const tagRow = doc.createElement("div");
    tagRow.className = "ui2-row-flex";
    tagRow.append(createUi2Tag(doc, dispositionTag(i18n, current.ranked.disposition)));
    const title = doc.createElement("h2");
    title.className = "ui2-h2 ui2-mem-title";
    title.tabIndex = -1;
    title.dataset.ui2Control = "memory-title";
    title.textContent = claim.statement;
    head.append(
      tagRow,
      title,
      note(dispositionLine(i18n, current.ranked.disposition), "ui2-lead"),
      note(i18n.t("mem.updated", { date: i18n.formatDate(claim.recorded_at_ms, "medium") })),
    );

    const out: Node[] = [backButton(), head];
    const evidence = renderEvidenceChats(doc, i18n, chats);
    if (evidence) out.push(evidence);

    const relatedRows = current.relations
      .filter((r) => related.has(r.other_claim_id))
      .map((r) => createUi2ListRow(doc, {
        title: related.get(r.other_claim_id)!,
        meta: relationWord(i18n, r.relation, r.direction),
        onClick: () => deps.onOpen(r.other_claim_id),
      }));
    if (relatedRows.length > 0) {
      const section = doc.createElement("section");
      section.className = "ui2-stack-sm";
      section.dataset.ui2Section = "related";
      section.append(heading(i18n.t("mem.related")), createUi2ListCard(doc, relatedRows));
      out.push(section);
    }

    const by = doc.createElement("section");
    by.className = "ui2-stack-sm";
    by.append(heading(i18n.t("mem.by")), note(writtenBy(i18n, claim.asserted_by), "ui2-mem-text"));
    out.push(by);

    const advanced = createUi2Disclosure(doc, {
      summaryLabel: i18n.t("mem.advanced"),
      body: historyBlock(current),
      defaultOpen: advancedOpen,
    });
    advanced.dataset.ui2Control = "memory-advanced";
    advanced.addEventListener("toggle", () => { advancedOpen = advanced.open; });
    out.push(advanced);

    out.push(createUi2TechnicalDetails(doc, {
      summaryLabel: i18n.t("mem.tech"),
      entries: [
        { label: i18n.t("mem.tech.reference"), value: claim.id },
        { label: i18n.t("mem.tech.revision"), value: String(claim.revision) },
        ...(claim.epistemic_origin ? [{ label: i18n.t("mem.tech.origin"), value: claim.epistemic_origin }] : []),
      ],
    }));

    const suggest = createUi2Button(doc, { label: i18n.t("mem.suggest"), disabled: true });
    const suggestRow = doc.createElement("div");
    suggestRow.append(suggest);
    out.push(suggestRow);
    return out;
  }

  function paint(): void {
    if (!alive) return;
    // A repaint (late chats, related memories, language) keeps focus on the same control.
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
      related.clear();
      root.replaceChildren();
      root.remove();
    },
  };
}
