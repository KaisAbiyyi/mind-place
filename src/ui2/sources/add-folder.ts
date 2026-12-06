import type { Invoke } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2Dialog,
  createUi2Disclosure,
  createUi2Field,
  createUi2Icon,
} from "../ui-kit/index.js";
import { addErrorKey, asRoot, folderName, type DocumentRoot } from "./types.js";

const MAX_PATH_CHARS = 4096;

export interface AddFolderDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  /** Where the dialog's backdrop lives (inside the page, so shell styles apply). */
  host: HTMLElement;
  /** A folder was staged (pending), or picked again; the list should show it. */
  onStaged(root: DocumentRoot): void;
  /** The picked folder is already allowed; nothing to review. */
  onAlready(root: DocumentRoot): void;
  /** The owner approved the folder at Review. Indexing is the page's job. */
  onApproved(root: DocumentRoot): void;
}

export interface AddFolderHandle {
  /** Step 1 (Choose) with nothing picked. */
  openNew(opener?: HTMLElement | null): void;
  /** Step 2 (Review) for a folder already waiting for approval. */
  openReview(root: DocumentRoot, opener?: HTMLElement | null): void;
  isOpen(): boolean;
  rebuild(): void;
  destroy(): void;
}

/**
 * The guide's Add folder dialog: 1 Choose, 2 Review, 3 Indexing.
 * Choosing opens the native window in Rust (`pick_document_source`), or stages
 * a pasted path. Nothing is read until Approve and start. Only the folder's
 * name is ever shown; native error text is replaced by fixed sentences.
 */
export function createAddFolderDialog(deps: AddFolderDeps): AddFolderHandle {
  const { doc, i18n, invoke } = deps;
  let alive = true;
  let step: 1 | 2 = 1;
  let picked: DocumentRoot | null = null;
  let pastedPath = "";
  let pasteOpen = false;
  let busy = false;
  let errorKey: Parameters<typeof i18n.t>[0] | null = null;
  // Answers that arrive after Cancel, a new opening, or destroy() are ignored.
  let token = 0;
  const dialog = makeDialog();

  function makeDialog() {
    const handle = createUi2Dialog(doc, {
      title: i18n.t("dlg.folderT"),
      closeLabel: i18n.t("dlg.cancel"),
      onClose: () => { token += 1; busy = false; },
    });
    handle.dialog.classList.add("ui2-src-dialog");
    handle.dialog.dataset.ui2Dialog = "add-folder";
    deps.host.append(handle.backdrop);
    return handle;
  }

  function steps(current: 1 | 2): HTMLElement {
    const line = doc.createElement("p");
    line.className = "ui2-src-steps";
    for (const n of [1, 2, 3] as const) {
      const label = i18n.t(n === 1 ? "dlg.step1" : n === 2 ? "dlg.step2" : "dlg.step3");
      const el = doc.createElement(n === current ? "strong" : "span");
      el.textContent = label;
      if (n === current) el.setAttribute("aria-current", "step");
      line.append(el);
    }
    return line;
  }

  function pickedItem(root: DocumentRoot): HTMLElement {
    const item = doc.createElement("div");
    item.className = "ui2-src-picked";
    item.dataset.ui2Picked = "folder";
    const name = doc.createElement("span");
    name.textContent = folderName(root.canonical_path) || i18n.t("src.unnamed");
    item.append(createUi2Icon(doc, "folder"), name);
    return item;
  }

  function note(text: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-field-hint";
    p.textContent = text;
    return p;
  }

  function errorBanner(): HTMLElement | null {
    if (!errorKey) return null;
    // One sentence: the title carries it, so the empty second line is dropped.
    const banner = createUi2Banner(doc, { tone: "warn", title: i18n.t(errorKey), message: "" });
    banner.querySelector(".ui2-banner-text")?.remove();
    return banner;
  }

  function paint(): void {
    if (!alive) return;
    const focused = doc.activeElement instanceof doc.defaultView!.HTMLElement && dialog.dialog.contains(doc.activeElement)
      ? doc.activeElement.dataset.ui2Control ?? null
      : null;
    dialog.body.replaceChildren();
    dialog.footer.replaceChildren();
    if (step === 1) paintChoose();
    else paintReview();
    if (focused) dialog.dialog.querySelector<HTMLElement>(`[data-ui2-control="${focused}"]`)?.focus();
  }

  function paintChoose(): void {
    const parts: Node[] = [steps(1)];
    if (picked) {
      const change = createUi2Button(doc, { label: i18n.t("dlg.change"), size: "sm", disabled: busy, onClick: () => void choose() });
      change.dataset.ui2Control = "folder-change";
      const row = doc.createElement("div");
      row.append(change);
      parts.push(pickedItem(picked), row);
    } else {
      const choosePick = createUi2Button(doc, { label: i18n.t("dlg.chooseFolder"), icon: "folder", disabled: busy, onClick: () => void choose() });
      choosePick.classList.add("ui2-src-wide");
      choosePick.dataset.ui2Control = "folder-choose";
      parts.push(choosePick, note(i18n.t("dlg.folderHelp")));
      const field = createUi2Field(doc, {
        label: i18n.t("dlg.pathLabel"),
        value: pastedPath,
        onInput: (value) => {
          pastedPath = value.slice(0, MAX_PATH_CHARS);
          errorKey = null;
          next.disabled = busy || pastedPath.trim().length === 0;
        },
      });
      field.input.maxLength = MAX_PATH_CHARS;
      field.input.autocomplete = "off";
      field.input.spellcheck = false;
      field.input.dataset.ui2Control = "folder-path";
      const paste = createUi2Disclosure(doc, { summaryLabel: i18n.t("dlg.paste"), body: field.element, defaultOpen: pasteOpen });
      paste.dataset.ui2Control = "folder-paste";
      paste.addEventListener("toggle", () => { pasteOpen = paste.open; });
      parts.push(paste);
    }
    const banner = errorBanner();
    if (banner) parts.push(banner);
    dialog.body.append(...parts);

    const cancel = createUi2Button(doc, { label: i18n.t("dlg.cancel"), onClick: () => dialog.close() });
    const next = createUi2Button(doc, {
      label: i18n.t("dlg.continue"),
      variant: "primary",
      disabled: busy || (!picked && pastedPath.trim().length === 0),
      onClick: () => void continueFromChoose(),
    });
    next.dataset.ui2Control = "folder-continue";
    dialog.footer.append(cancel, next);
  }

  function paintReview(): void {
    if (!picked) return;
    const lead = doc.createElement("h3");
    lead.className = "ui2-h3";
    lead.textContent = i18n.t("dlg.reviewT");
    const body = doc.createElement("p");
    body.className = "ui2-src-text";
    body.textContent = i18n.t("dlg.reviewV");
    const parts: Node[] = [steps(2), lead, body, pickedItem(picked), note(i18n.t("dlg.reviewNote"))];
    const banner = errorBanner();
    if (banner) parts.push(banner);
    dialog.body.append(...parts);
    const back = createUi2Button(doc, {
      label: i18n.t("dlg.back"),
      disabled: busy,
      onClick: () => { step = 1; errorKey = null; paint(); focusFirst(); },
    });
    back.dataset.ui2Control = "folder-back";
    const approveButton = createUi2Button(doc, { label: i18n.t("dlg.approve"), variant: "primary", disabled: busy, onClick: () => void approve() });
    approveButton.dataset.ui2Control = "folder-approve";
    dialog.footer.append(back, approveButton);
  }

  function focusFirst(): void {
    dialog.dialog.querySelector<HTMLElement>('[data-ui2-control="folder-approve"], [data-ui2-control="folder-choose"], [data-ui2-control="folder-change"]')?.focus();
  }

  /** Staged folder -> Review, unless it is already allowed. */
  function accept(root: DocumentRoot): void {
    if (root.approval_state === "approved") {
      deps.onAlready(root);
      dialog.close();
      return;
    }
    if (root.approval_state !== "pending") {
      errorKey = "src.err.add";
      paint();
      return;
    }
    picked = root;
    deps.onStaged(root);
  }

  async function choose(): Promise<void> {
    if (busy) return;
    const mine = ++token;
    busy = true;
    errorKey = null;
    paint();
    try {
      const value = await invoke<unknown>("pick_document_source");
      if (!alive || mine !== token) return;
      busy = false;
      // Null: the owner closed the system window. Nothing changes.
      if (value !== null && value !== undefined) {
        const root = asRoot(value);
        if (root) accept(root);
        else errorKey = "src.err.add";
      }
    } catch (error) {
      if (!alive || mine !== token) return;
      busy = false;
      errorKey = addErrorKey(error);
    }
    if (dialog.isOpen()) {
      paint();
      if (picked) dialog.dialog.querySelector<HTMLElement>('[data-ui2-control="folder-continue"]')?.focus();
    }
  }

  async function continueFromChoose(): Promise<void> {
    if (busy) return;
    if (picked) {
      step = 2;
      errorKey = null;
      paint();
      focusFirst();
      return;
    }
    const path = pastedPath.trim();
    if (!path) return;
    const mine = ++token;
    busy = true;
    errorKey = null;
    paint();
    try {
      const root = asRoot(await invoke<unknown>("stage_document_root", { path }));
      if (!alive || mine !== token) return;
      busy = false;
      if (!root) {
        errorKey = "src.err.add";
      } else {
        accept(root);
        if (picked) {
          pastedPath = "";
          step = 2;
        }
      }
    } catch (error) {
      if (!alive || mine !== token) return;
      busy = false;
      errorKey = addErrorKey(error);
    }
    if (dialog.isOpen()) {
      paint();
      if (step === 2) focusFirst();
    }
  }

  async function approve(): Promise<void> {
    if (busy || !picked) return;
    const target = picked;
    const mine = ++token;
    busy = true;
    errorKey = null;
    paint();
    try {
      const root = asRoot(await invoke<unknown>("approve_document_root", { rootId: target.id }));
      if (!alive || mine !== token) return;
      busy = false;
      if (!root || root.approval_state !== "approved") {
        errorKey = "src.err.approve";
        paint();
        return;
      }
      picked = null;
      dialog.close();
      deps.onApproved(root);
    } catch {
      if (!alive || mine !== token) return;
      busy = false;
      errorKey = "src.err.approve";
      paint();
    }
  }

  function reset(): void {
    token += 1;
    busy = false;
    errorKey = null;
    pastedPath = "";
    pasteOpen = false;
  }

  return {
    openNew(opener) {
      if (!alive) return;
      reset();
      step = 1;
      picked = null;
      paint();
      dialog.open(opener);
    },
    openReview(root, opener) {
      if (!alive) return;
      reset();
      step = 2;
      picked = root;
      paint();
      dialog.open(opener);
      focusFirst();
    },
    isOpen: () => dialog.isOpen(),
    rebuild() {
      if (!alive) return;
      const heading = dialog.dialog.querySelector<HTMLElement>(".ui2-dialog-head .ui2-h2");
      if (heading) heading.textContent = i18n.t("dlg.folderT");
      const close = dialog.dialog.querySelector<HTMLButtonElement>(".ui2-dialog-head button");
      if (close) close.setAttribute("aria-label", i18n.t("dlg.cancel"));
      paint();
    },
    destroy() {
      alive = false;
      token += 1;
      picked = null;
      pastedPath = "";
      dialog.destroy();
    },
  };
}
