import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import { createUi2Banner, createUi2Button, createUi2Dialog, createUi2Field } from "../ui-kit/index.js";
import { createFolderChoice } from "./folder-choice.js";
import { asMigrationReceipt, migrationError, migrationStamp, type MigrationReceipt } from "./migration.js";
import { isFullPath, joinBackupPath } from "./types.js";

const MAX_SECRET_CHARS = 256;

export interface MigrationDialogDeps {
  doc: Document;
  i18n: Ui2I18nController;
  /** Epoch-fenced native call from the shell. */
  invoke: Invoke;
  /** Where the dialog's backdrop lives (inside the page, so shell styles apply). */
  host: HTMLElement;
  now: () => Date;
  /**
   * The upgrade finished. `name` is the backup file's name and `folder` is the
   * folder exactly as the owner chose or typed it; no other path is ever shown.
   */
  onDone(result: { receipt: MigrationReceipt; name: string; folder: string }): void;
  /**
   * The upgrade stopped after the dialog was closed. `recheck` means the page
   * must ask again, because the outcome is not known to be "unchanged".
   */
  onFailedClosed(key: Ui2TranslationKey, recheck: boolean): void;
  /** The upgrade stopped while the dialog is still showing the sentence. */
  onFailed?(recheck: boolean): void;
}

export interface MigrationDialogHandle {
  open(opener?: HTMLElement | null): void;
  /** Close without finishing (for example when the status turns out to be current). */
  close(): void;
  isOpen(): boolean;
  isBusy(): boolean;
  rebuild(): void;
  destroy(): void;
}

type Step = 1 | 2 | 3;

/**
 * MP-R1-WP03-F1: upgrade the encrypted saved data with a backup the owner
 * chooses. 1 Choose (backup folder), 2 Review (and confirm with the password),
 * 3 Upgrading. Same dialog pattern as the online backup. Nothing is written
 * before Review is approved.
 *
 * Secret discipline (same as the locked gate): the password is read once from
 * its field, the field is cleared before any `await`, and the value is never
 * stored, logged or put in a URL. A repaint, Back, close or destroy also
 * empties the field.
 */
export function createMigrationDialog(deps: MigrationDialogDeps): MigrationDialogHandle {
  const { doc, i18n, invoke } = deps;
  let alive = true;
  let step: Step = 1;
  let stamp = migrationStamp(deps.now());
  let errorKey: Ui2TranslationKey | null = null;
  let secretInput: HTMLInputElement | null = null;
  const fileName = () => i18n.t("set.mig.fileName", { date: stamp });

  const folder = createFolderChoice({
    doc,
    i18n,
    invoke,
    id: "migration",
    hint: () => i18n.t("set.mig.folderHint", { name: fileName() }),
    onTyped: () => {
      const next = dialog.footer.querySelector<HTMLButtonElement>('[data-ui2-control="migration-next"]');
      if (next) next.disabled = !folder.ready();
      if (errorKey) { errorKey = null; dialog.body.querySelector("[data-ui2-error]")?.remove(); }
    },
    onPainted: (error) => {
      errorKey = error;
      if (dialog.isOpen() && step === 1) paint();
    },
    onPicked: () => focus("migration-next"),
  });

  const dialog = createUi2Dialog(doc, {
    title: i18n.t("set.mig.title"),
    closeLabel: i18n.t("action.close"),
    // Any way of closing (Close, Escape, backdrop, Cancel) empties the password field.
    onClose: () => { clearSecret(); folder.cancel(); },
  });
  dialog.dialog.classList.add("ui2-set-dialog");
  dialog.dialog.dataset.ui2Dialog = "migration";
  deps.host.append(dialog.backdrop);

  function clearSecret(): void {
    if (secretInput) secretInput.value = "";
  }

  function steps(): HTMLElement {
    const line = doc.createElement("p");
    line.className = "ui2-set-steps";
    for (const n of [1, 2, 3] as const) {
      const el = doc.createElement(n === step ? "strong" : "span");
      el.textContent = i18n.t(n === 1 ? "set.mig.step1" : n === 2 ? "set.mig.step2" : "set.mig.step3");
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
    banner.dataset.ui2Error = "migration";
    return banner;
  }

  function control<T extends HTMLElement>(element: T, id: string): T {
    element.dataset.ui2Control = id;
    return element;
  }

  function focus(id: string): void {
    dialog.dialog.querySelector<HTMLElement>(`[data-ui2-control="${id}"]`)?.focus();
  }

  function toChoose(): void {
    clearSecret();
    step = 1;
    errorKey = null;
    stamp = migrationStamp(deps.now());
  }

  function paint(): void {
    if (!alive) return;
    const active = doc.activeElement as HTMLElement | null;
    const focused = active && dialog.dialog.contains(active) ? active.dataset.ui2Control ?? null : null;
    clearSecret();
    secretInput = null;
    const title = dialog.dialog.querySelector(".ui2-dialog-title, h2");
    if (title) title.textContent = i18n.t("set.mig.title");
    dialog.body.replaceChildren();
    dialog.footer.replaceChildren();
    const banner = errorBanner();
    if (step === 1) {
      dialog.body.append(steps(), ...folder.nodes(), ...(banner ? [banner] : []));
      const cancel = control(createUi2Button(doc, { label: i18n.t("action.cancel"), variant: "ghost", onClick: () => dialog.close() }), "migration-cancel");
      const next = control(createUi2Button(doc, {
        label: i18n.t("set.bk.next"),
        variant: "primary",
        disabled: !folder.ready(),
        onClick: () => {
          if (!isFullPath(folder.path())) { errorKey = "set.mig.errPath"; toFolder(); return; }
          errorKey = null;
          step = 2;
          paint();
          focus("migration-secret");
        },
      }), "migration-next");
      dialog.footer.append(cancel, next);
    } else if (step === 2) {
      const field = createUi2Field(doc, {
        label: i18n.t("gate.field.secret"),
        type: "password",
        hint: i18n.t("set.mig.secretHint"),
      });
      field.input.autocomplete = "off";
      field.input.spellcheck = false;
      field.input.maxLength = MAX_SECRET_CHARS;
      control(field.input, "migration-secret");
      secretInput = field.input;
      field.input.addEventListener("input", () => {
        if (errorKey) { errorKey = null; dialog.body.querySelector("[data-ui2-error]")?.remove(); }
      });
      field.input.addEventListener("keydown", (event) => {
        if (event.key === "Enter") { event.preventDefault(); void run(); }
      });
      dialog.body.append(
        steps(),
        note(i18n.t("set.mig.reviewWhat", { name: fileName() })),
        note(i18n.t("set.mig.reviewKept")),
        field.element,
        ...(banner ? [banner] : []),
      );
      const back = control(createUi2Button(doc, { label: i18n.t("action.back"), variant: "ghost", onClick: () => { toChoose(); toFolder(); } }), "migration-back");
      const start = control(createUi2Button(doc, { label: i18n.t("set.mig.start"), variant: "primary", onClick: () => void run() }), "migration-start");
      dialog.footer.append(back, start);
    } else {
      const working = note(i18n.t("set.mig.working"));
      working.setAttribute("role", "status");
      dialog.body.append(steps(), working);
      const close = control(createUi2Button(doc, { label: i18n.t("action.close"), variant: "ghost", onClick: () => dialog.close() }), "migration-close");
      dialog.footer.append(close);
    }
    if (focused) focus(focused);
  }

  /** Paint Choose with focus where the folder was chosen or typed. */
  function toFolder(): void {
    const target = folder.focusId();
    paint();
    focus(target);
  }

  async function run(): Promise<void> {
    if (step !== 2 || !secretInput) return;
    // Read once, clear at once: no await runs while the secret sits in the DOM.
    const secret = secretInput.value;
    secretInput.value = "";
    if (secret.length === 0) {
      errorKey = "set.mig.errSecret";
      paint();
      focus("migration-secret");
      return;
    }
    const name = fileName();
    const chosen = folder.path();
    const destination = joinBackupPath(chosen, name);
    step = 3;
    errorKey = null;
    paint();
    focus("migration-close");
    try {
      const receipt = asMigrationReceipt(await invoke<unknown>("migrate_vault_state_with_backup", { destination, secret }));
      if (!alive) return;
      // A reply we cannot read is not shown as success: the page asks again.
      if (!receipt) throw new Error("MP_UI_MIGRATION_REPLY_UNREADABLE");
      step = 1;
      folder.clear();
      errorKey = null;
      stamp = migrationStamp(deps.now());
      if (dialog.isOpen()) dialog.close();
      // Only a trailing separator is tidied; the rest is exactly what the owner chose.
      deps.onDone({ receipt, name, folder: chosen.length > 3 ? chosen.replace(/[\\/]+$/, "") : chosen });
    } catch (error) {
      if (!alive) return;
      const mapped = migrationError(error);
      if (mapped.step === "folder") { toChoose(); step = 1; }
      else step = 2;
      errorKey = mapped.key;
      if (dialog.isOpen()) {
        if (step === 1) toFolder();
        else { paint(); focus("migration-secret"); }
        deps.onFailed?.(mapped.recheck);
      } else {
        deps.onFailedClosed(mapped.key, mapped.recheck);
      }
    }
  }

  return {
    open(opener) {
      if (!alive) return;
      if (step !== 3) toChoose();
      const start = step === 3 ? "migration-close" : folder.focusId();
      paint();
      dialog.open(opener ?? null);
      focus(start);
    },
    close() {
      if (!alive) return;
      if (step !== 3) { clearSecret(); step = 1; errorKey = null; }
      if (dialog.isOpen()) dialog.close();
    },
    isOpen: () => dialog.isOpen(),
    isBusy: () => step === 3,
    rebuild: () => { if (dialog.isOpen()) paint(); },
    destroy() {
      alive = false;
      folder.cancel();
      clearSecret();
      secretInput = null;
      dialog.destroy();
      dialog.backdrop.remove();
    },
  };
}
