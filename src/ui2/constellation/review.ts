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
import { authorLabel, changeLabel, itemCount, kindLabel, providerLabel, reasonLabel, relLabel, summaryCount } from "./labels.js";
import type {
  ReviewChange,
  ReviewItem,
  StagedPackageChat,
  StagedPackageMember,
  StagedReview,
  StagedSummary,
} from "./types.js";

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
const PACKAGE_CHAT_PAGE_SIZE = 25;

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

function asPackageMembers(data: StagedReview): StagedPackageMember[] {
  if (!Array.isArray(data.package_members)) return [];
  return data.package_members.filter(
    (entry): entry is StagedPackageMember =>
      !!entry && typeof entry.source_id === "string" && typeof entry.removed === "boolean",
  );
}

function asPackageChats(value: unknown): Map<string, StagedPackageChat> {
  const map = new Map<string, StagedPackageChat>();
  if (!Array.isArray(value)) return map;
  for (const entry of value) {
    const candidate = entry as Partial<StagedPackageChat> | null | undefined;
    if (
      candidate &&
      typeof candidate.source_id === "string" &&
      typeof candidate.provider === "string" &&
      typeof candidate.title === "string" &&
      typeof candidate.captured_at === "string"
    ) {
      map.set(candidate.source_id, candidate as StagedPackageChat);
    }
  }
  return map;
}

function isPackageReview(data: StagedReview): boolean {
  return data.is_package === true;
}

function isSlugConflictError(error: unknown): boolean {
  const text = error instanceof Error ? error.message : String(error ?? "");
  return /\bMP_TOPIC_SLUG_CONFLICT\b/.test(text);
}

/**
 * Review by exception and draft package review (MP-R1-WP07, MP-R1-WP05A Part B).
 * For draft packages, shows which app staged it and when, whether the topic is
 * new or existing, the chats proposed in the package (resolved to human titles
 * via the owner-only command, never raw IDs) with inline two-step removal, and
 * how many summaries are withheld. Publish applies the package; Discard is an
 * inline two-step. Nothing is changed by opening this view.
 */
export function createReviewView(deps: ReviewDeps, pending: readonly StagedSummary[]): ReviewView {
  const { doc, i18n, invoke } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack";
  let alive = true;
  let selected: string | null = pending.length === 1 ? (pending[0]?.generation_id ?? null) : null;
  let review: StagedReview | null = null;
  let packageChats = new Map<string, StagedPackageChat>();
  let visibleMembers = PACKAGE_CHAT_PAGE_SIZE;
  let busy = false;
  let failed = false;
  let chatsLoading = false;
  let chatsFailed = false;
  let refreshStale = false;
  let decisionError: "slug_conflict" | "generic" | null = null;
  let memberError: "remove" | null = null;
  let loading = false;
  let loadToken = 0;
  const toast = createUi2Toast(doc);
  let toastTimer: ReturnType<typeof setTimeout> | undefined;

  function say(message: string): void {
    toast.show(message);
    if (toastTimer) clearTimeout(toastTimer);
    toastTimer = setTimeout(() => toast.hide(), 2400);
  }

  async function fetchPackageChats(generationId: string, token: number): Promise<void> {
    try {
      const resolved = await invoke<unknown>("resolve_staged_package_chats", { generationId });
      if (!alive || token !== loadToken) return;
      if (!Array.isArray(resolved)) {
        packageChats = new Map();
        chatsFailed = true;
      } else {
        packageChats = asPackageChats(resolved);
        chatsFailed = false;
      }
    } catch {
      if (!alive || token !== loadToken) return;
      packageChats = new Map();
      chatsFailed = true;
    }
  }

  async function load(generationId: string): Promise<void> {
    const token = ++loadToken;
    loading = true;
    failed = false;
    chatsLoading = false;
    chatsFailed = false;
    refreshStale = false;
    decisionError = null;
    memberError = null;
    review = null;
    packageChats = new Map();
    visibleMembers = PACKAGE_CHAT_PAGE_SIZE;
    render();
    try {
      const value = await invoke<unknown>("review_staged_generation", { generationId });
      if (!alive || token !== loadToken) return;
      const parsed = isReview(value) ? value : null;
      if (parsed === null) {
        failed = true;
      } else {
        review = parsed;
        const members = asPackageMembers(parsed);
        if (isPackageReview(parsed) && members.length > 0) {
          await fetchPackageChats(generationId, token);
          if (!alive || token !== loadToken) return;
        }
      }
    } catch {
      if (!alive || token !== loadToken) return;
      failed = true;
    }
    loading = false;
    render();
  }

  async function retryPackageChats(): Promise<void> {
    if (!review || busy || chatsLoading) return;
    const generationId = review.generation_id;
    const token = loadToken;
    chatsLoading = true;
    chatsFailed = false;
    render();
    await fetchPackageChats(generationId, token);
    if (!alive || token !== loadToken) return;
    chatsLoading = false;
    render();
    root.querySelector<HTMLElement>('[data-ui2-control="review-chats-heading"]')?.focus();
  }

  function markMemberRemovedLocally(sourceId: string): void {
    if (!review || !Array.isArray(review.package_members)) return;
    review = {
      ...review,
      package_members: review.package_members.map((member) =>
        member.source_id === sourceId ? { ...member, removed: true } : member,
      ),
    };
  }

  async function refreshReview(generationId: string, token: number): Promise<boolean> {
    try {
      const refreshed = await invoke<unknown>("review_staged_generation", { generationId });
      if (!alive || token !== loadToken) return false;
      if (!isReview(refreshed)) return false;
      review = refreshed;
      if (asPackageMembers(refreshed).length === 0) {
        chatsFailed = false;
        packageChats = new Map();
      }
      return true;
    } catch {
      return false;
    }
  }

  async function removeMember(sourceId: string): Promise<void> {
    if (!review || busy || refreshStale) return;
    const generationId = review.generation_id;
    const token = loadToken;
    busy = true;
    memberError = null;
    decisionError = null;
    render();
    try {
      await invoke("remove_package_member", { generationId, sourceId });
    } catch {
      if (!alive || token !== loadToken) return;
      busy = false;
      memberError = "remove";
      render();
      root.querySelector<HTMLElement>('[data-ui2-control="review-chats-heading"]')?.focus();
      return;
    }
    if (!alive || token !== loadToken) return;
    markMemberRemovedLocally(sourceId);
    const refreshed = await refreshReview(generationId, token);
    if (!alive || token !== loadToken) return;
    busy = false;
    if (refreshed) {
      refreshStale = false;
      render();
      root.querySelector<HTMLElement>('[data-ui2-control="review-chats-heading"]')?.focus();
      say(i18n.t("constellation.review.memberRemovedToast"));
    } else {
      refreshStale = true;
      render();
      root.querySelector<HTMLElement>('[data-ui2-control="review-chats-heading"]')?.focus();
    }
  }

  async function retryRefresh(): Promise<void> {
    if (!review || busy) return;
    const generationId = review.generation_id;
    const token = loadToken;
    busy = true;
    decisionError = null;
    render();
    const refreshed = await refreshReview(generationId, token);
    if (!alive || token !== loadToken) return;
    busy = false;
    refreshStale = !refreshed;
    render();
    root.querySelector<HTMLElement>('[data-ui2-control="review-chats-heading"]')?.focus();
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

  function memberRow(member: StagedPackageMember): HTMLElement {
    const chat = packageChats.get(member.source_id);
    const title = chat?.title.trim() || i18n.t("constellation.review.untitledChat");
    const meta = chat
      ? i18n.t("constellation.review.chatMeta", {
          app: providerLabel(i18n, chat.provider),
          date: i18n.formatDate(chat.captured_at, "medium"),
        })
      : undefined;
    if (member.removed) {
      const row = createUi2ListRow(doc, {
        title,
        ...(meta ? { meta } : {}),
        tag: { label: i18n.t("constellation.review.memberRemoved"), tone: "warn" as const },
      });
      row.classList.add("ui2-review-member");
      return row;
    }
    const remove = createUi2InlineConfirm(doc, {
      triggerLabel: i18n.t("constellation.review.memberRemove"),
      question: i18n.t("constellation.review.memberRemoveQuestion"),
      confirmLabel: i18n.t("constellation.review.memberRemove"),
      cancelLabel: i18n.t("action.cancel"),
      onConfirm: () => void removeMember(member.source_id),
    });
    remove.trigger.disabled = busy || refreshStale;
    const row = createUi2ListRow(doc, {
      title,
      ...(meta ? { meta } : {}),
      trailing: remove.element,
    });
    row.classList.add("ui2-review-member");
    return row;
  }

  async function decide(kind: "publish" | "reject"): Promise<void> {
    if (!review || busy) return;
    const isPkg = isPackageReview(review);
    if (kind === "publish" && (!review.can_publish || (isPkg && (chatsLoading || chatsFailed || refreshStale)))) return;
    const token = loadToken;
    busy = true;
    decisionError = null;
    memberError = null;
    render();
    try {
      await invoke(kind === "publish" ? "publish_staged_generation" : "reject_staged_generation", {
        generationId: review.generation_id,
      });
      if (!alive || token !== loadToken) return;
      busy = false;
      say(
        i18n.t(
          kind === "publish"
            ? isPkg
              ? "constellation.review.published"
              : "constellation.review.accepted"
            : "constellation.review.discarded",
        ),
      );
      deps.onDone(kind === "publish");
    } catch (error) {
      if (!alive || token !== loadToken) return;
      busy = false;
      decisionError = kind === "publish" && isSlugConflictError(error) ? "slug_conflict" : "generic";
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
      root.append(createUi2Card(doc, { title: i18n.t("constellation.review.pick") }).element);
      const rows = pending.map((entry) => {
        const appName = entry.staged_by_display_name?.trim();
        const meta = appName
          ? i18n.t("constellation.review.suggestionMetaApp", {
              app: appName,
              count: itemCount(i18n, entry.item_count),
              date: i18n.formatDate(entry.created_at_ms, "datetime"),
            })
          : i18n.t("constellation.review.suggestionMeta", {
              count: itemCount(i18n, entry.item_count),
              date: i18n.formatDate(entry.created_at_ms, "medium"),
            });
        const tag =
          entry.topic_is_new === true
            ? { label: i18n.t("constellation.review.topicNew"), tone: "ok" as const }
            : entry.topic_is_new === false
              ? { label: i18n.t("constellation.review.topicExisting") }
              : undefined;
        return createUi2ListRow(doc, {
          title: entry.topic_name,
          meta,
          ...(tag ? { tag } : {}),
          onClick: () => {
            selected = entry.generation_id;
            void load(entry.generation_id);
          },
        });
      });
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
    const members = asPackageMembers(data);
    const isPkg = isPackageReview(data);
    const stagedBy = data.staged_by_display_name?.trim() || null;

    if (isPkg || stagedBy || typeof data.topic_is_new === "boolean") {
      const metaHeader = doc.createElement("div");
      metaHeader.className = "ui2-stack-sm";
      const topicRow = doc.createElement("div");
      topicRow.className = "ui2-row-flex";
      const topicHeading = doc.createElement("h3");
      topicHeading.className = "ui2-h3";
      topicHeading.textContent = data.topic_name;
      topicRow.append(topicHeading);
      if (typeof data.topic_is_new === "boolean") {
        topicRow.append(
          createUi2Tag(doc, {
            label: i18n.t(data.topic_is_new ? "constellation.review.topicNew" : "constellation.review.topicExisting"),
            ...(data.topic_is_new ? { tone: "ok" as const } : {}),
          }),
        );
      }
      const about = doc.createElement("p");
      about.className = "ui2-field-hint";
      about.textContent = stagedBy
        ? i18n.t("constellation.review.stagedBy", {
            app: stagedBy,
            date: i18n.formatDate(data.created_at_ms, "datetime"),
          })
        : `${i18n.t("constellation.review.about", {
            topic: data.topic_name,
            date: i18n.formatDate(data.created_at_ms, "datetime"),
          })}. ${authorLabel(i18n.t, data.asserted_by)}.`;
      metaHeader.append(topicRow, about);
      root.append(metaHeader);
    } else {
      const about = doc.createElement("p");
      about.className = "ui2-field-hint";
      about.textContent = `${i18n.t("constellation.review.about", {
        topic: data.topic_name,
        date: i18n.formatDate(data.created_at_ms, "medium"),
      })}. ${authorLabel(i18n.t, data.asserted_by)}.`;
      root.append(about);
    }

    if (isPkg) {
      const chatsCard = createUi2Card(doc, {
        title: i18n.t(
          data.topic_is_new
            ? "constellation.review.packageChatsTitle"
            : "constellation.review.packageChatsTitleExisting",
        ),
        subtitle: i18n.t(
          data.topic_is_new
            ? "constellation.review.packageChatsHintNew"
            : "constellation.review.packageChatsHintExisting",
        ),
      });
      const chatsHeading = chatsCard.element.querySelector<HTMLElement>("h3");
      if (chatsHeading) {
        chatsHeading.tabIndex = -1;
        chatsHeading.dataset.ui2Control = "review-chats-heading";
      }
      if (memberError === "remove") {
        chatsCard.body.append(
          createUi2Banner(doc, {
            tone: "danger",
            title: i18n.t("state.error"),
            message: i18n.t("constellation.review.memberRemoveError"),
          }),
        );
      } else if (refreshStale) {
        const staleBanner = createUi2Banner(doc, {
          tone: "warn",
          title: i18n.t("constellation.review.memberRefreshErrorTitle"),
          message: i18n.t("constellation.review.memberRefreshErrorBody"),
          actionLabel: i18n.t("action.retry"),
          onAction: () => void retryRefresh(),
        });
        const retryBtn = staleBanner.querySelector<HTMLButtonElement>("button");
        if (retryBtn) retryBtn.disabled = busy;
        chatsCard.body.append(staleBanner);
      }
      if (members.length === 0) {
        const empty = doc.createElement("p");
        empty.className = "ui2-field-hint";
        empty.textContent = i18n.t("constellation.review.packageChatsEmpty");
        chatsCard.body.append(empty);
      } else if (chatsLoading) {
        chatsCard.body.append(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      } else if (chatsFailed) {
        const chatsErrorBanner = createUi2Banner(doc, {
          tone: "danger",
          title: i18n.t("constellation.review.packageChatsErrorTitle"),
          message: i18n.t("constellation.review.packageChatsErrorBody"),
          actionLabel: i18n.t("action.retry"),
          onAction: () => void retryPackageChats(),
        });
        const retryBtn = chatsErrorBanner.querySelector<HTMLButtonElement>("button");
        if (retryBtn) retryBtn.disabled = busy || chatsLoading;
        chatsCard.body.append(chatsErrorBanner);
      } else {
        chatsCard.body.append(createUi2ListCard(doc, members.slice(0, visibleMembers).map(memberRow)));
        if (members.length > visibleMembers) {
          chatsCard.body.append(
            createUi2Button(doc, {
              label: i18n.t("constellation.review.packageChatsMore"),
              variant: "secondary",
              size: "sm",
              onClick: () => {
                visibleMembers += PACKAGE_CHAT_PAGE_SIZE;
                render();
              },
            }),
          );
        }
      }
      root.append(chatsCard.element);
    }

    if (isPkg && data.total === 0) {
      const emptySummaries = createUi2Card(doc, {
        title: i18n.t("constellation.review.packageNoSummariesTitle"),
      });
      const note = doc.createElement("p");
      note.className = "ui2-field-hint";
      note.textContent = i18n.t("constellation.review.packageNoSummariesBody");
      emptySummaries.body.append(note);
      root.append(emptySummaries.element);
    } else {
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
      if (stats.childElementCount > 0) root.append(stats);

      const visibleSummaryCount = Math.max(0, data.total - (data.withheld ?? 0));
      if (!isPkg || visibleSummaryCount > 0 || data.exceptions.length > 0) {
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
            more.textContent = i18n.t("constellation.review.attentionMore", {
              count: i18n.formatNumber(data.exceptions.length),
            });
            attention.body.append(more);
          }
        }
        root.append(attention.element);
      }

      if (data.sample.length > 0) {
        const sample = createUi2Card(doc, {
          title: i18n.t("constellation.review.sample"),
          subtitle: i18n.t("constellation.review.sampleHint"),
        });
        sample.body.append(createUi2ListCard(doc, data.sample.map(itemRow)));
        root.append(sample.element);
      }
    }

    const heldBack = data.held_back ?? 0;
    const citesForgotten = (data.withheld ?? 0) - heldBack;
    if (citesForgotten > 0) {
      if (isPkg) {
        root.append(
          createUi2Banner(doc, {
            tone: "warn",
            title: i18n.t("constellation.review.packageWithheldTitle", {
              count: summaryCount(i18n, citesForgotten),
            }),
            message: i18n.t("constellation.review.packageWithheldBody"),
          }),
        );
      } else {
        root.append(
          createUi2Banner(doc, {
            tone: "warn",
            title: i18n.t("constellation.review.withheldTitle"),
            message: i18n.t("constellation.review.withheld"),
          }),
        );
      }
    }

    // Says that something was left out, never what it touched. A legacy draft
    // that is blocked anyway only needs the banner above.
    if (heldBack > 0 && (isPkg || citesForgotten === 0)) {
      const nothingLeft = !isPkg && data.total === heldBack;
      root.append(
        createUi2Banner(doc, {
          tone: "warn",
          title: i18n.t(
            nothingLeft ? "constellation.review.heldBackAllTitle" : "constellation.review.heldBackTitle",
          ),
          message: nothingLeft
            ? i18n.t("constellation.review.heldBackAll")
            : i18n.t("constellation.review.heldBack", { count: i18n.formatNumber(heldBack) }),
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

    if (decisionError === "slug_conflict") {
      root.append(
        createUi2Banner(doc, {
          tone: "danger",
          title: i18n.t("constellation.review.slugConflictTitle"),
          message: i18n.t("constellation.review.slugConflictBody"),
        }),
      );
    } else if (decisionError === "generic") {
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
        label: i18n.t(isPkg ? "constellation.review.publish" : "constellation.review.accept"),
        variant: "primary",
        disabled: busy || !data.can_publish || (isPkg && (chatsLoading || chatsFailed || refreshStale)),
        onClick: () => void decide("publish"),
      }),
    );
    const discard = createUi2InlineConfirm(doc, {
      triggerLabel: i18n.t("constellation.review.discard"),
      question: i18n.t(isPkg ? "constellation.review.discardPackageQuestion" : "constellation.review.discardQuestion"),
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
      loadToken += 1;
      if (toastTimer) clearTimeout(toastTimer);
      root.replaceChildren();
      root.remove();
    },
  };
}
