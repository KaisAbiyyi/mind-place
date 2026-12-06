import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import { createUi2Banner, createUi2Button, createUi2Dialog, createUi2Field } from "../ui-kit/index.js";
import { backupErrorKey, backupStamp, isFullPath, joinBackupPath } from "./types.js";

const MAX_PATH_CHARS = 4096;

export interface BackupDialogDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  /** Where the dialog's backdrop lives (inside the page, so shell styles apply). */
  host: HTMLElement;
  now: () => Date;
  /** The backup finished; `name` is the new folder's name, never its path. */
  onSaved(name: string): void;
  /** The backup failed after the dialog was closed; the page shows the sentence. */
  onFailedClosed(key: Ui2TranslationKey): void;
}

export interface BackupDialogHandle {
  open(opener?: HTMLElement | null): void;
  isOpen(): boolean;
  isBusy(): boolean;
  rebuild(): void;
  destroy(): void;
}

/**
 * MP-9E online backup: 1 Choose, 2 Review, 3 Backing up. Nothing is written
 * before Review. The backup always goes into a new folder; the path is never
 * shown back, and native error text is replaced by fixed sentences.
 */
export function createBackupDialog(deps: BackupDialogDeps): BackupDialogHandle {
  const { doc, i18n, invoke } = deps;
  let alive = true;
  let step: 1 | 2 | 3 = 1;
  let parent = "";
  let stamp = backupStamp(deps.now());
  let errorKey: Ui2TranslationKey | null = null;
  const name = () => i18n.t("set.bk.folderName", { date: stamp });

  const dialog = createUi2Dialog(doc, {
    title: i18n.t("set.bk.title"),
    closeLabel: i18n.t("action.close"),
  });
  dialog.dialog.classList.add("ui2-set-dialog");
  dialog.dialog.dataset.ui2Dialog = "backup";
  deps.host.append(dialog.backdrop);

  function steps(): HTMLElement {
    const line = doc.createElement("p");
    line.className = "ui2-set-steps";
    for (const n of [1, 2, 3] as const) {
      const el = doc.createElement(n === step ? "strong" : "span");
      el.textContent = i18n.t(n === 1 ? "set.bk.step1" : n === 2 ? "set.bk.step2" : "set.bk.step3");
      if (n === step) el.setAttribute("aria-current", "step");
      line.append(el);
    }
    return line;
  }

  function note(text: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-set-note";
    p.textContent = text;
    return p;
  }

  function errorBanner(): HTMLElement | null {
    if (!errorKey) return null;
    const banner = createUi2Banner(doc, { tone: "warn", title: i18n.t(errorKey), message: "" });
    banner.querySelector(".ui2-banner-text")?.remove();
    banner.dataset.ui2Error = "backup";
    return banner;
  }

  function control<T extends HTMLElement>(element: T, id: string): T {
    element.dataset.ui2Control = id;
    return element;
  }

  function paint(): void {
    if (!alive) return;
    const active = doc.activeElement as HTMLElement | null;
    const focused = active && dialog.dialog.contains(active) ? active.dataset.ui2Control ?? null : null;
    const title = dialog.dialog.querySelector(".ui2-dialog-title, h2");
    if (title) title.textContent = i18n.t("set.bk.title");
    dialog.body.replaceChildren();
    dialog.footer.replaceChildren();
    const banner = errorBanner();
    if (step === 1) {
      const field = createUi2Field(doc, {
        label: i18n.t("set.bk.folder"),
        value: parent,
        hint: i18n.t("set.bk.folderHint", { name: name() }),
        onInput: (value) => {
          parent = value.slice(0, MAX_PATH_CHARS);
          next.disabled = parent.trim().length === 0;
          if (errorKey) { errorKey = null; dialog.body.querySelector("[data-ui2-error]")?.remove(); }
        },
      });
      field.input.maxLength = MAX_PATH_CHARS;
      field.input.autocomplete = "off";
      field.input.spellcheck = false;
      control(field.input, "backup-folder");
      dialog.body.append(steps(), field.element, ...(banner ? [banner] : []));
      const cancel = control(createUi2Button(doc, { label: i18n.t("action.cancel"), variant: "ghost", onClick: () => dialog.close() }), "backup-cancel");
      const next = control(createUi2Button(doc, {
        label: i18n.t("set.bk.next"),
        variant: "primary",
        disabled: parent.trim().length === 0,
        onClick: () => {
          if (!isFullPath(parent.trim())) { errorKey = "set.bk.errPath"; paint(); focus("backup-folder"); return; }
          errorKey = null;
          step = 2;
          paint();
          focus("backup-start");
        },
      }), "backup-next");
      dialog.footer.append(cancel, next);
    } else if (step === 2) {
      dialog.body.append(
        steps(),
        note(i18n.t("set.bk.reviewNew", { name: name() })),
        note(i18n.t("set.bk.reviewSources")),
        note(i18n.t("set.bk.reviewCode")),
        ...(banner ? [banner] : []),
      );
      const back = control(createUi2Button(doc, { label: i18n.t("action.back"), variant: "ghost", onClick: () => { step = 1; errorKey = null; paint(); focus("backup-folder"); } }), "backup-back");
      const start = control(createUi2Button(doc, { label: i18n.t("set.bk.start"), variant: "primary", onClick: () => void run() }), "backup-start");
      dialog.footer.append(back, start);
    } else {
      const working = note(i18n.t("set.bk.working"));
      working.setAttribute("role", "status");
      dialog.body.append(steps(), working);
      const close = control(createUi2Button(doc, { label: i18n.t("action.close"), variant: "ghost", onClick: () => dialog.close() }), "backup-close");
      dialog.footer.append(close);
    }
    if (focused) focus(focused);
  }

  function focus(id: string): void {
    dialog.dialog.querySelector<HTMLElement>(`[data-ui2-control="${id}"]`)?.focus();
  }

  async function run(): Promise<void> {
    if (step !== 2) return;
    const folder = name();
    const destination = joinBackupPath(parent, folder);
    // The backup's generation tag comes from the clock; it is never asked for.
    const generation = Math.max(1, Math.floor(deps.now().getTime() / 1000));
    step = 3;
    paint();
    focus("backup-close");
    try {
      await invoke("create_vault_online_backup", { destination, generation });
      if (!alive) return;
      step = 1;
      parent = "";
      errorKey = null;
      if (dialog.isOpen()) dialog.close();
      deps.onSaved(folder);
    } catch (error) {
      if (!alive) return;
      const key = backupErrorKey(error);
      step = key === "set.bk.errPath" ? 1 : 2;
      errorKey = key;
      if (dialog.isOpen()) { paint(); focus(step === 1 ? "backup-folder" : "backup-start"); }
      else deps.onFailedClosed(key);
    }
  }

  return {
    open(opener) {
      if (!alive) return;
      if (step !== 3) {
        step = 1;
        errorKey = null;
        stamp = backupStamp(deps.now());
      }
      paint();
      dialog.open(opener ?? null);
      focus(step === 3 ? "backup-close" : "backup-folder");
    },
    isOpen: () => dialog.isOpen(),
    isBusy: () => step === 3,
    rebuild: () => { if (dialog.isOpen()) paint(); },
    destroy() {
      alive = false;
      dialog.destroy();
      dialog.backdrop.remove();
    },
  };
}
