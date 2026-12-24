import type { ConversationSummary } from "../../contracts.js";
import type { ClipboardWriter, Invoke } from "../../reader.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import { createUi2Button } from "../ui-kit/index.js";
import { createArchiveList } from "./archive-list.js";
import { createChatReader, type ChatReaderHandle } from "./chat-reader.js";
import { displayTitle } from "./display-text.js";
import { createImportDialog } from "./import-dialog.js";

/**
 * Calls the listener after a browser capture was saved, and returns how to stop.
 * The signal carries no chat content; the page simply reads its list again.
 */
export type ArchiveUpdates = (listener: () => void) => () => void;

export interface ArchivePageDeps extends Ui2PageContext {
  invoke: Invoke;
  clipboard?: ClipboardWriter;
  archiveUpdates?: ArchiveUpdates;
}

/** Where the "set up saving" action goes when the archive is empty. */
const CONNECTIONS_PATH = "/connections";

/**
 * MP-UI2-06: the Archive destination. A list of everything saved or imported,
 * and a reader that looks like a chat app. Metadata sits behind Info.
 *
 * Import opens a three-step dialog over the native picker and import commands
 * (see import-dialog.ts). All calls go through the shell's epoch-fenced invoke.
 */
export function createArchivePage(deps: ArchivePageDeps): Ui2PageHandle {
  const { doc, i18n, invoke, clipboard } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack";

  // List view
  const listView = doc.createElement("div");
  listView.className = "ui2-stack";
  const head = doc.createElement("div");
  head.className = "ui2-chats-head";
  const lead = doc.createElement("p");
  lead.className = "ui2-lead";
  let importButton: HTMLButtonElement | undefined;

  const list = createArchiveList({
    doc,
    i18n,
    onOpen: (summary) => openChat(summary),
    onRetry: () => { void loadList(); },
    ...(deps.navigate ? { onSetup: () => deps.navigate?.(CONNECTIONS_PATH) } : {}),
  });
  listView.append(head, list.element);

  let listVersion = 0;
  let loaded = false;
  let refreshing = false;

  function paintHead(): void {
    lead.textContent = i18n.t("arch.lead");
    importButton = createUi2Button(doc, {
      label: i18n.t("action.import"),
      variant: "primary",
      icon: "plus",
      onClick: () => importDialog.open(importButton ?? null),
    });
    importButton.setAttribute("aria-haspopup", "dialog");
    const refresh = createUi2Button(doc, {
      label: i18n.t("arch.refresh"),
      onClick: () => { void refreshFromButton(refresh); },
    });
    const actions = doc.createElement("div");
    actions.className = "ui2-row-flex";
    actions.append(refresh, importButton);
    head.replaceChildren(lead, actions);
  }
  let alive = true;
  const importDialog = createImportDialog({
    doc,
    host: root,
    i18n,
    invoke,
    onImported: () => { if (alive) void reloadList(false); },
  });
  paintHead();
  root.append(listView);

  let reader: ChatReaderHandle | undefined;
  let openedId: string | null = null;

  /** The chat chosen in Search or on Home, opened once the list is known. */
  let toOpen = deps.open?.kind === "chat" ? deps.open.id : null;

  async function loadList(): Promise<void> {
    loaded = false;
    list.setLoading();
    await reloadList(true);
  }

  /**
   * Read the list again without a skeleton. When `reportFailure` is false a
   * failed read leaves the list that is already on screen.
   */
  async function reloadList(reportFailure: boolean): Promise<void> {
    const version = ++listVersion;
    try {
      const result = await invoke<ConversationSummary[]>("list_conversations", {});
      if (!alive || version !== listVersion) return;
      list.setSummaries(result, loaded);
      loaded = true;
      const wanted = toOpen === null ? undefined : result.find((item) => item.id === toOpen);
      toOpen = null;
      if (wanted) openChat(wanted);
    } catch {
      if (!alive || version !== listVersion) return;
      if (reportFailure || !loaded) {
        loaded = false;
        list.setError();
      }
    }
  }

  // The button keeps focus: it is marked busy, never disabled.
  async function refreshFromButton(button: HTMLButtonElement): Promise<void> {
    if (refreshing) return;
    refreshing = true;
    button.setAttribute("aria-busy", "true");
    await reloadList(true);
    refreshing = false;
    button.removeAttribute("aria-busy");
  }

  function closeChat(): void {
    if (!reader) return;
    const restore = openedId;
    reader.destroy();
    reader = undefined;
    openedId = null;
    listView.hidden = false;
    deps.setDetail?.(null);
    if (restore) list.focusRow(restore);
  }

  function openChat(summary: ConversationSummary): void {
    if (reader) return;
    openedId = summary.id;
    listView.hidden = true;
    reader = createChatReader({
      doc, i18n, invoke, clipboard, summary,
      onBack: closeChat,
      onTitle: (title) => deps.setDetail?.({ title: displayTitle(title, summary.provider), onBack: closeChat }),
    });
    root.append(reader.element);
    deps.setDetail?.({ title: displayTitle(summary.title, summary.provider) || i18n.t("arch.untitled"), onBack: closeChat });
    reader.focusTitle();
  }

  const unsubscribe = i18n.subscribe(() => {
    paintHead();
    importDialog.rebuild();
    list.rebuild();
    reader?.rebuild();
  });

  const stopUpdates = deps.archiveUpdates?.(() => { if (alive) void reloadList(false); });

  void loadList();

  return {
    element: root,
    destroy() {
      alive = false;
      listVersion += 1;
      unsubscribe();
      stopUpdates?.();
      importDialog.destroy();
      reader?.destroy();
      reader = undefined;
      list.destroy();
      root.replaceChildren();
      root.remove();
    },
  };
}
