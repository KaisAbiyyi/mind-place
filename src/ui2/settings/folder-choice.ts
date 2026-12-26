import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import { folderName } from "../sources/types.js";
import { createUi2Button, createUi2Disclosure, createUi2Field, createUi2Icon } from "../ui-kit/index.js";

const MAX_PATH_CHARS = 4096;

export interface FolderChoiceDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  /** Prefix of the `data-ui2-control` names: `<id>-choose`, `<id>-change`, `<id>-folder`. */
  id: string;
  /** What Mind Place will create in the folder. */
  hint(): string;
  /** The typed path changed; the dialog keeps its fields. */
  onTyped(): void;
  /** Repaint the dialog. `error` is null when there is nothing to say. */
  onPainted(error: Ui2TranslationKey | null): void;
  /** Move focus after the system window closed: to Next when a folder was picked. */
  onPicked(): void;
}

export interface FolderChoice {
  /** The chosen or typed path, trimmed. Never shown back except in the field it was typed in. */
  path(): string;
  /** A folder can be used now: something is chosen and no system window is open. */
  ready(): boolean;
  nodes(): HTMLElement[];
  /** The control to focus on this step; opens the typed-path section when it holds the entry. */
  focusId(): string;
  /** Ignore a system window that is still open. */
  cancel(): void;
  clear(): void;
}

/**
 * The folder part of a backup's Choose step: the system folder window first and
 * a pasted path as the fallback, like Add folder in Sources. The folder is for
 * this backup only; choosing it gives Mind Place no access to anything in it.
 */
export function createFolderChoice(deps: FolderChoiceDeps): FolderChoice {
  const { doc, i18n, invoke, id } = deps;
  let value = "";
  let picked = false;
  let busy = false;
  let pasteOpen = false;
  let token = 0;

  function note(text: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-field-hint";
    p.textContent = text;
    return p;
  }

  async function choose(): Promise<void> {
    if (busy) return;
    const mine = ++token;
    busy = true;
    deps.onPainted(null);
    let error: Ui2TranslationKey | null = null;
    let chosen = false;
    try {
      const answer = await invoke<unknown>("pick_backup_folder");
      if (mine !== token) return;
      // Null: the person closed the system window. Nothing changes.
      if (typeof answer === "string" && answer.length > 0) {
        value = answer;
        picked = true;
        chosen = true;
      } else if (answer !== null && answer !== undefined) error = "set.bk.errPick";
    } catch (cause) {
      if (mine !== token) return;
      const reason = cause instanceof Error ? cause.message : String(cause ?? "");
      error = /PICKER_BUSY/.test(reason) ? "src.err.busy" : /LOCKED|SESSION_EXPIRED/.test(reason) ? "set.bk.errLocked" : "set.bk.errPick";
    }
    busy = false;
    deps.onPainted(error);
    if (chosen) deps.onPicked();
  }

  function nodes(): HTMLElement[] {
    const label = doc.createElement("div");
    label.className = "ui2-field-label";
    label.textContent = i18n.t("set.bk.folder");
    const button = createUi2Button(doc, {
      label: i18n.t(picked ? "dlg.change" : "dlg.chooseFolder"),
      ...(picked ? { size: "sm" as const } : { icon: "folder" as const }),
      onClick: () => void choose(),
    });
    // Stays focusable while the system window is open, so focus is not lost.
    button.setAttribute("aria-disabled", String(busy));
    button.dataset.ui2Control = `${id}-${picked ? "change" : "choose"}`;
    const help = note(busy ? i18n.t("set.bk.picking") : i18n.t("set.bk.pickHelp"));
    help.setAttribute("role", "status");

    if (picked) {
      const item = doc.createElement("div");
      item.className = "ui2-set-picked";
      item.dataset.ui2Picked = "folder";
      const name = doc.createElement("span");
      name.textContent = folderName(value) || i18n.t("src.unnamed");
      item.append(createUi2Icon(doc, "folder"), name);
      const row = doc.createElement("div");
      row.append(button);
      return [label, item, row, note(deps.hint()), ...(busy ? [help] : [])];
    }

    button.classList.add("ui2-set-wide");
    const field = createUi2Field(doc, {
      label: i18n.t("dlg.pathLabel"),
      value,
      onInput: (typed) => { value = typed.slice(0, MAX_PATH_CHARS); deps.onTyped(); },
    });
    field.input.maxLength = MAX_PATH_CHARS;
    field.input.autocomplete = "off";
    field.input.spellcheck = false;
    field.input.dataset.ui2Control = `${id}-folder`;
    const paste = createUi2Disclosure(doc, { summaryLabel: i18n.t("dlg.paste"), body: field.element, defaultOpen: pasteOpen });
    paste.dataset.ui2Control = `${id}-paste`;
    paste.addEventListener("toggle", () => { pasteOpen = paste.open; });
    return [label, button, help, note(deps.hint()), paste];
  }

  return {
    path: () => value.trim(),
    ready: () => !busy && value.trim().length > 0,
    nodes,
    focusId() {
      if (picked) return `${id}-change`;
      if (!value.trim()) return `${id}-choose`;
      pasteOpen = true;
      return `${id}-folder`;
    },
    cancel() { token += 1; busy = false; },
    clear() { token += 1; busy = false; value = ""; picked = false; pasteOpen = false; },
  };
}
