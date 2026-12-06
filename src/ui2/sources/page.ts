import type { Invoke } from "../../reader.js";
import type { Ui2TranslationKey } from "../i18n/index.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2EmptyState,
  createUi2InlineConfirm,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
  type Ui2TagOptions,
} from "../ui-kit/index.js";
import { createAddFolderDialog } from "./add-folder.js";
import { asIndexReport, asRootList, folderName, type DocumentRoot, type IndexReport } from "./types.js";

export interface SourcesPageDeps extends Ui2PageContext {
  /** The shell's epoch-fenced invoke. */
  invoke: Invoke;
}

type Busy = "approving" | "indexing" | "pausing" | "removing";

/** What this page knows about a folder beyond the registry. Session only. */
interface FolderState {
  busy: Busy | null;
  report: IndexReport | null;
  paused: boolean;
}

/**
 * MP-UI2-08: the Sources destination. Folders Mind Place may read, added
 * through the native picker (G3) with Stage -> Approve -> Index, index status
 * per folder, Pause / Resume, and inline two-step Remove access.
 *
 * Only a folder's own name is ever on screen. Paths, folder IDs, namespaces
 * and native error text stay out of the DOM.
 */
export function createSourcesPage(deps: SourcesPageDeps): Ui2PageHandle {
  const { doc, i18n, invoke } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack ui2-src";

  const head = doc.createElement("div");
  head.className = "ui2-src-head";
  const lead = doc.createElement("p");
  lead.className = "ui2-lead";
  const actions = doc.createElement("div");
  actions.className = "ui2-row-flex";
  head.append(lead, actions);

  const live = doc.createElement("p");
  live.className = "ui2-field-hint";
  live.setAttribute("role", "status");
  live.setAttribute("aria-live", "polite");
  live.dataset.ui2Status = "sources";

  const banner = doc.createElement("div");
  const body = doc.createElement("div");
  body.className = "ui2-stack";
  root.append(head, live, banner, body);

  let alive = true;
  let state: "loading" | "ready" | "error" = "loading";
  let folders: DocumentRoot[] = [];
  const known = new Map<string, FolderState>();
  let listToken = 0;
  let notice: { key: Ui2TranslationKey; name?: string } | null = null;
  let problem: Ui2TranslationKey | null = null;
  let addButton: HTMLButtonElement | null = null;

  const dialog = createAddFolderDialog({
    doc, i18n, invoke, host: root,
    onStaged: () => void loadList(),
    onAlready: (folder) => {
      say("src.already", folder);
      void loadList();
      addButton?.focus();
    },
    onApproved: (folder) => {
      say("src.approved", folder);
      void loadList().then(() => {
        if (alive) void indexFolder(folder.id);
      });
    },
  });

  function nameOf(folder: DocumentRoot): string {
    return folderName(folder.canonical_path) || i18n.t("src.unnamed");
  }

  function say(key: Ui2TranslationKey, folder?: DocumentRoot): void {
    notice = folder ? { key, name: nameOf(folder) } : { key };
    paintLive();
  }

  function paintLive(): void {
    live.textContent = notice ? i18n.t(notice.key, notice.name ? { name: notice.name } : undefined) : "";
  }

  function stateOf(id: string): FolderState {
    let current = known.get(id);
    if (!current) {
      current = { busy: null, report: null, paused: false };
      known.set(id, current);
    }
    return current;
  }

  function plural(base: "src.ready" | "src.st.skipped", n: number): string {
    const rule = new Intl.PluralRules(i18n.getLocale() === "id" ? "id-ID" : "en-US").select(n);
    const key = `${base}.${rule === "one" ? "one" : "other"}` as Ui2TranslationKey;
    return i18n.t(key, { n: i18n.formatNumber(n) });
  }

  // ---- data -------------------------------------------------------------

  async function loadList(): Promise<void> {
    const mine = ++listToken;
    try {
      const value = await invoke<unknown>("list_document_roots");
      if (!alive || mine !== listToken) return;
      const parsed = asRootList(value);
      if (parsed === null) {
        state = "error";
      } else {
        // Removal is permanent; removed folders are not listed.
        folders = parsed.filter((f) => f.approval_state !== "revoked");
        for (const id of [...known.keys()]) {
          if (!folders.some((f) => f.id === id && f.approval_state === "approved")) known.delete(id);
        }
        state = "ready";
      }
    } catch {
      if (!alive || mine !== listToken) return;
      state = "error";
    }
    paint();
  }

  async function run(id: string, busy: Busy, work: () => Promise<void>, failure: Ui2TranslationKey): Promise<void> {
    const current = stateOf(id);
    if (current.busy) return;
    current.busy = busy;
    problem = null;
    paint();
    try {
      await work();
    } catch {
      if (!alive) return;
      problem = failure;
    }
    if (!alive) return;
    const after = known.get(id);
    if (after) after.busy = null;
    paint();
  }

  function indexFolder(id: string): Promise<void> {
    return run(id, "indexing", async () => {
      const report = asIndexReport(await invoke<unknown>("refresh_document_root_index", { rootId: id }));
      if (!alive) return;
      if (!report) throw new Error("malformed");
      const current = stateOf(id);
      current.report = report;
      current.paused = false;
    }, "src.err.index");
  }

  function pauseFolder(id: string): Promise<void> {
    return run(id, "pausing", async () => {
      await invoke<unknown>("pause_document_root_refresh", { rootId: id });
      if (!alive) return;
      stateOf(id).paused = true;
    }, "src.err.pause");
  }

  function removeFolder(folder: DocumentRoot): Promise<void> {
    return run(folder.id, "removing", async () => {
      await invoke<unknown>("revoke_document_root", { rootId: folder.id });
      if (!alive) return;
      known.delete(folder.id);
      folders = folders.filter((f) => f.id !== folder.id);
      say("src.removed");
      void loadList();
      addButton?.focus();
    }, "src.err.remove");
  }

  // ---- view -------------------------------------------------------------

  function paintHead(): void {
    lead.textContent = i18n.t("src.sub");
    const files = createUi2Button(doc, { label: i18n.t("src.addFilesLater"), icon: "file", disabled: true });
    addButton = createUi2Button(doc, {
      label: i18n.t("src.addFolder"),
      variant: "primary",
      icon: "plus",
      onClick: () => dialog.openNew(addButton),
    });
    addButton.dataset.ui2Control = "sources-add";
    const hadFocus = actions.contains(doc.activeElement);
    actions.replaceChildren(files, addButton);
    if (hadFocus) addButton.focus();
  }

  function tagFor(folder: DocumentRoot, current: FolderState | undefined): Ui2TagOptions {
    if (folder.approval_state === "pending") return { label: i18n.t("src.tag.pending"), tone: "warn" };
    if (current?.busy === "indexing") return { label: i18n.t("src.tag.indexing") };
    if (current?.paused) return { label: i18n.t("src.tag.paused"), tone: "muted" };
    if (current?.report) return { label: plural("src.ready", current.report.indexedFiles), tone: "ok" };
    return { label: i18n.t("src.tag.allowed") };
  }

  function metaFor(folder: DocumentRoot, current: FolderState | undefined): string {
    if (folder.approval_state === "pending") return i18n.t("src.st.pending");
    if (current?.busy === "indexing") return i18n.t("src.st.indexing");
    const report = current?.report;
    if (!report) return i18n.t("src.st.unknown");
    const first = current.paused ? i18n.t("src.st.paused") : report.autoRefresh ? i18n.t("src.st.watching") : i18n.t("src.st.manual");
    return report.skippedFiles > 0 ? `${first} ${plural("src.st.skipped", report.skippedFiles)}` : first;
  }

  function rowActions(folder: DocumentRoot, index: number, current: FolderState | undefined): HTMLElement {
    const wrap = doc.createElement("div");
    wrap.className = "ui2-row-flex";
    const busy = current?.busy ?? null;
    const control = (button: HTMLButtonElement, name: string) => {
      button.dataset.ui2Control = `folder-${index}-${name}`;
      return button;
    };
    if (folder.approval_state === "pending") {
      wrap.append(control(createUi2Button(doc, {
        label: i18n.t("src.act.approve"), variant: "primary", size: "sm", disabled: busy !== null,
        onClick: (event) => dialog.openReview(folder, event.currentTarget as HTMLElement),
      }), "approve"));
    } else if (busy !== "indexing") {
      const report = current?.report ?? null;
      if (!report) {
        wrap.append(control(createUi2Button(doc, {
          label: i18n.t("src.act.index"), size: "sm", disabled: busy !== null, onClick: () => void indexFolder(folder.id),
        }), "index"));
      } else if (current?.paused) {
        wrap.append(control(createUi2Button(doc, {
          label: i18n.t("src.act.resume"), size: "sm", disabled: busy !== null, onClick: () => void indexFolder(folder.id),
        }), "resume"));
      } else if (report.autoRefresh) {
        wrap.append(control(createUi2Button(doc, {
          label: i18n.t("src.act.pause"), size: "sm", disabled: busy !== null, onClick: () => void pauseFolder(folder.id),
        }), "pause"));
      } else {
        wrap.append(control(createUi2Button(doc, {
          label: i18n.t("src.act.reindex"), size: "sm", disabled: busy !== null, onClick: () => void indexFolder(folder.id),
        }), "reindex"));
      }
    }
    const remove = createUi2InlineConfirm(doc, {
      triggerLabel: i18n.t("src.remove"),
      question: i18n.t("src.removeAsk", { name: nameOf(folder) }),
      confirmLabel: i18n.t("src.remove"),
      cancelLabel: i18n.t("src.cancel"),
      onConfirm: () => void removeFolder(folder),
    });
    control(remove.trigger, "remove");
    remove.trigger.disabled = busy !== null;
    wrap.append(remove.element);
    return wrap;
  }

  function sorted(): DocumentRoot[] {
    return [...folders].sort((a, b) => {
      const pa = a.approval_state === "pending" ? 0 : 1;
      const pb = b.approval_state === "pending" ? 0 : 1;
      return pa - pb || nameOf(a).localeCompare(nameOf(b), i18n.getLocale());
    });
  }

  function paint(): void {
    if (!alive) return;
    const focused = doc.activeElement instanceof doc.defaultView!.HTMLElement && body.contains(doc.activeElement)
      ? doc.activeElement.dataset.ui2Control ?? null
      : null;
    paintLive();
    banner.replaceChildren();
    if (problem && state === "ready") {
      const warn = createUi2Banner(doc, { tone: "warn", title: i18n.t(problem), message: "" });
      warn.querySelector(".ui2-banner-text")?.remove();
      banner.append(warn);
    }
    if (state === "loading") {
      body.replaceChildren(createUi2LoadingSkeleton(doc, i18n.t("state.loading"), i18n));
      return;
    }
    if (state === "error") {
      body.replaceChildren(createUi2Banner(doc, {
        tone: "warn", title: i18n.t("state.error"), message: i18n.t("src.err.load"),
        actionLabel: i18n.t("action.retry"), onAction: () => { state = "loading"; paint(); void loadList(); },
      }));
      return;
    }
    if (folders.length === 0) {
      body.replaceChildren(createUi2EmptyState(doc, {
        icon: "folder", title: i18n.t("src.empty"), body: i18n.t("src.emptySub"),
        actionLabel: i18n.t("src.addFolder"), onAction: () => dialog.openNew(addButton),
      }));
      return;
    }
    const rows = sorted().map((folder, index) => {
      const current = known.get(folder.id);
      const row = createUi2ListRow(doc, {
        title: nameOf(folder),
        meta: metaFor(folder, current),
        icon: "folder",
        tag: tagFor(folder, current),
        trailing: rowActions(folder, index, current),
      });
      row.classList.add("ui2-src-row");
      // Keyed by position on screen, never by the folder's ID.
      row.dataset.ui2Folder = String(index);
      return row;
    });
    const section = doc.createElement("section");
    section.className = "ui2-stack-sm";
    const heading = doc.createElement("h3");
    heading.className = "ui2-h3";
    heading.textContent = i18n.t("src.folders");
    const footnote = doc.createElement("p");
    footnote.className = "ui2-field-hint";
    footnote.textContent = i18n.t("src.note");
    section.append(heading, createUi2ListCard(doc, rows), footnote);
    body.replaceChildren(section);
    if (focused) body.querySelector<HTMLElement>(`[data-ui2-control="${focused}"]`)?.focus();
  }

  paintHead();
  paint();
  const unsubscribe = i18n.subscribe(() => {
    paintHead();
    paint();
    dialog.rebuild();
  });
  void loadList();

  return {
    element: root,
    destroy() {
      alive = false;
      listToken += 1;
      unsubscribe();
      dialog.destroy();
      folders = [];
      known.clear();
      notice = null;
      addButton = null;
      root.replaceChildren();
      root.remove();
    },
  };
}
