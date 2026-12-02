import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2Card,
  createUi2InlineConfirm,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
  createUi2StatCard,
  createUi2Tag,
  createUi2Toast,
} from "../ui-kit/index.js";
import { authorLabel, changeLabel, itemCount, kindLabel, reasonLabel, relLabel } from "./labels.js";
import type { ReviewChange, ReviewItem, StagedReview, StagedSummary } from "./types.js";

export interface ReviewDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  /** Back to the map; `changed` is true when the decision altered the accepted store. */
  onDone(changed: boolean): void;
}

export interface ReviewView {
  readonly element: HTMLElement;
  rebuild(): void;
  destroy(): void;
}

const CHANGE_ORDER: readonly ReviewChange[] = ["new", "changed", "replaced", "removed", "linked", "unlinked"];

function isReview(value: unknown): value is StagedReview {
  const candidate = value as Partial<StagedReview> | null | undefined;
  return (
    !!candidate &&
    typeof candidate.generation_id === "string" &&
    Array.isArray(candidate.exceptions) &&
    Array.isArray(candidate.sample) &&
    typeof candidate.counts === "object" &&
    candidate.counts !== null &&
    typeof candidate.can_publish === "boolean"
  );
}

/**
 * Review by exception. Only what needs a decision is listed in full; the rest
 * is a count and a small random sample. Accept applies the whole suggestion;
 * Discard is an inline two-step. Nothing is changed by opening this view.
 */
export function createReviewView(deps: ReviewDeps, pending: readonly StagedSummary[]): ReviewView {
  const { doc, i18n, invoke } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack";
  let alive = true;
  let selected: string | null = pending.length === 1 ? (pending[0]?.generation_id ?? null) : null;
  let review: StagedReview | null = null;
  let busy = false;
  let failed = false;
  let decisionFailed = false;
  let loading = false;
  const toast = createUi2Toast(doc);
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  function say(message: string): void {
    toast.show(message);
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toast.hide(), 2400);
  }

  async function load(generationId: string): Promise<void> {
    loading = true;
    failed = false;
    review = null;
    render();
    try {
      const value = await invoke<unknown>("review_staged_generation", { generationId });
      if (!alive) return;
      review = isReview(value) ? value : null;
      failed = review === null;
    } catch {
      if (!alive) return;
      failed = true;
    }
    loading = false;
    render();
  }

  function itemRow(item: ReviewItem): HTMLElement {
    const isLink = item.change === "linked" || item.change === "unlinked";
    const parts: string[] = [];
    if (isLink && item.rel && item.other_title) {
      parts.push(i18n.t("constellation.review.link", { rel: relLabel(i18n.t, item.rel, true), other: item.other_title }));
    } else if (item.kind) {
      parts.push(kindLabel(i18n.t, item.kind));
    }
    parts.push(changeLabel(i18n.t, item.change));
    if (item.reasons.length > 0) parts.push(item.reasons.map((reason) => reasonLabel(i18n.t, reason)).join(". "));
    if (item.evidence_count > 0) parts.push(i18n.t("constellation.review.cites", { count: i18n.formatNumber(item.evidence_count) }));
    return createUi2ListRow(doc, {
      title: item.title,
      meta: parts.join(" · "),
      ...(item.reasons.includes("conflict") || item.reasons.includes("risky")
        ? { tag: { label: changeLabel(i18n.t, item.change), tone: "warn" as const } }
        : {}),
    });
  }

  async function decide(kind: "publish" | "reject"): Promise<void> {
    if (!review || busy) return;
    busy = true;
    decisionFailed = false;
    render();
    try {
      await invoke(kind === "publish" ? "publish_staged_generation" : "reject_staged_generation", {
        generationId: review.generation_id,
      });
      if (!alive) return;
      busy = false;
      say(i18n.t(kind === "publish" ? "constellation.review.accepted" : "constellation.review.discarded"));
      deps.onDone(kind === "publish");
    } catch {
      if (!alive) return;
      busy = false;
      decisionFailed = true;
      render();
    }
  }

  function render(): void {
    if (!alive) return;
    root.replaceChildren();

    const head = doc.createElement("div");
    head.className = "ui2-row-flex";
    head.append(
      createUi2Button(doc, {
        label: i18n.t("action.back"),
        variant: "ghost",
        icon: "back",
        onClick: () => deps.onDone(false),
      }),
    );
    const lead = doc.createElement("p");
    lead.className = "ui2-lead";
    lead.textContent = i18n.t("constellation.review.lead");
    const title = doc.createElement("h2");
    title.className = "ui2-h2";
    title.textContent = i18n.t("constellation.review.title");
    title.tabIndex = -1;
    title.dataset.ui2Control = "review-title";
    root.append(head, title, lead);

    if (selected === null) {
      root.append(
        createUi2Card(doc, { title: i18n.t("constellation.review.pick") }).element,
      );
      const rows = pending.map((entry) =>
        createUi2ListRow(doc, {
          title: entry.topic_name,
          meta: i18n.t("constellation.review.suggestionMeta", {
            count: itemCount(i18n, entry.item_count),
            date: i18n.formatDate(entry.created_at_ms, "medium"),
          }),
          onClick: () => {
            selected = entry.generation_id;
            void load(entry.generation_id);
          },
        }),
      );
      root.append(createUi2ListCard(doc, rows));
      return;
    }

    if (loading) {
      root.append(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      return;
    }
    if (failed || !review) {
      root.append(
        createUi2Banner(doc, {
          tone: "danger",
          title: i18n.t("state.error"),
          message: i18n.t("state.errorHint"),
          actionLabel: i18n.t("action.retry"),
          onAction: () => {
            if (selected) void load(selected);
          },
        }),
      );
      return;
    }

    const data = review;
    const about = doc.createElement("p");
    about.className = "ui2-field-hint";
    about.textContent = `${i18n.t("constellation.review.about", {
      topic: data.topic_name,
      date: i18n.formatDate(data.created_at_ms, "medium"),
    })}. ${authorLabel(i18n.t, data.asserted_by)}.`;
    root.append(about);

    const stats = doc.createElement("div");
    stats.className = "ui2-stat-grid";
    for (const change of CHANGE_ORDER) {
      const count = data.counts[change] ?? 0;
      if (count === 0) continue;
      stats.append(
        createUi2StatCard(doc, {
          value: i18n.formatNumber(count),
          label: i18n.t(`constellation.review.stat.${change}` as Ui2TranslationKey),
        }),
      );
    }
    root.append(stats);

    const attention = createUi2Card(doc, { title: i18n.t("constellation.review.attention") });
    if (data.exceptions.length === 0) {
      const none = doc.createElement("p");
      none.className = "ui2-field-hint";
      none.textContent = i18n.t("constellation.review.attentionNone");
      attention.body.append(none);
    } else {
      attention.body.append(createUi2ListCard(doc, data.exceptions.map(itemRow)));
      if (data.exceptions_truncated) {
        const more = doc.createElement("p");
        more.className = "ui2-field-hint";
        more.textContent = i18n.t("constellation.review.attentionMore", { count: i18n.formatNumber(data.exceptions.length) });
        attention.body.append(more);
      }
    }
    root.append(attention.element);

    if (data.sample.length > 0) {
      const sample = createUi2Card(doc, {
        title: i18n.t("constellation.review.sample"),
        subtitle: i18n.t("constellation.review.sampleHint"),
      });
      sample.body.append(createUi2ListCard(doc, data.sample.map(itemRow)));
      root.append(sample.element);
    }

    if ((data.withheld ?? 0) > 0) {
      root.append(
        createUi2Banner(doc, {
          tone: "warn",
          title: i18n.t("constellation.review.withheldTitle"),
          message: i18n.t("constellation.review.withheld"),
        }),
      );
    }

    if (!data.can_publish && data.conflict_count > 0) {
      root.append(
        createUi2Banner(doc, {
          tone: "warn",
          title: i18n.t("constellation.review.reason.conflict"),
          message: i18n.t("constellation.review.blocked"),
        }),
      );
    }

    if (decisionFailed) {
      root.append(
        createUi2Banner(doc, {
          tone: "danger",
          title: i18n.t("state.error"),
          message: i18n.t("constellation.review.error"),
        }),
      );
    }

    const actions = doc.createElement("div");
    actions.className = "ui2-row-flex";
    actions.append(
      createUi2Button(doc, {
        label: i18n.t("constellation.review.accept"),
        variant: "primary",
        disabled: busy || !data.can_publish,
        onClick: () => void decide("publish"),
      }),
    );
    const discard = createUi2InlineConfirm(doc, {
      triggerLabel: i18n.t("constellation.review.discard"),
      question: i18n.t("constellation.review.discardQuestion"),
      confirmLabel: i18n.t("constellation.review.discard"),
      cancelLabel: i18n.t("action.cancel"),
      onConfirm: () => void decide("reject"),
    });
    discard.trigger.disabled = busy;
    actions.append(discard.element);
    root.append(actions, toast.element);
  }

  if (selected) void load(selected);
  else render();

  return {
    element: root,
    rebuild: render,
    destroy() {
      alive = false;
      if (toastTimer) clearTimeout(toastTimer);
      root.replaceChildren();
      root.remove();
    },
  };
}

