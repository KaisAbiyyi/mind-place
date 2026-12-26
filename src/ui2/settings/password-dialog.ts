import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import { addStrengthHint, isLongEnough, SECRET_MAX } from "../security/password.js";
import { createUi2Banner, createUi2Button, createUi2Dialog, createUi2Field } from "../ui-kit/index.js";

export interface PasswordDialogDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  host: HTMLElement;
  onChanged(): void;
  /** The change failed after the dialog was closed; the page shows the sentence. */
  onFailedClosed(key: Ui2TranslationKey): void;
}

export interface PasswordDialogHandle {
  open(opener?: HTMLElement | null): void;
  isOpen(): boolean;
  destroy(): void;
}

const ERRORS: ReadonlyArray<readonly [RegExp, Ui2TranslationKey]> = [
  [/\bMP_SECURITY_INVALID_CREDENTIALS\b/, "set.pw.errCurrent"],
  [/\bMP_SECURITY_RATE_LIMITED\b/, "gate.err.wait"],
  [/\bMP_SECURITY_WEAK_SECRET\b/, "gate.err.weak"],
  [/\bMP_SECURITY_CHANGE_PENDING\b/, "set.pw.pending"],
];

/** Change the password. Entries are cleared from the fields before any await. */
export function createPasswordDialog(deps: PasswordDialogDeps): PasswordDialogHandle {
  const { doc, i18n, invoke } = deps;
  let alive = true;
  let busy = false;
  let errorKey: Ui2TranslationKey | null = null;

  const dialog = createUi2Dialog(doc, {
    title: i18n.t("set.pw.title"),
    closeLabel: i18n.t("action.close"),
    onClose: () => { errorKey = null; dialog.body.replaceChildren(); },
  });
  dialog.dialog.classList.add("ui2-set-dialog");
  dialog.dialog.dataset.ui2Dialog = "password";
  deps.host.append(dialog.backdrop);

  function secretInput(id: string, label: Ui2TranslationKey, autocomplete: string) {
    const field = createUi2Field(doc, { label: i18n.t(label), type: "password" });
    field.input.type = "password";
    field.input.autocomplete = autocomplete as AutoFill;
    field.input.spellcheck = false;
    field.input.maxLength = SECRET_MAX;
    field.input.dataset.ui2Control = id;
    return field;
  }

  function paint(): void {
    if (!alive) return;
    const title = dialog.dialog.querySelector("h2");
    if (title) title.textContent = i18n.t("set.pw.title");
    dialog.body.replaceChildren();
    dialog.footer.replaceChildren();

    const current = secretInput("password-current", "set.pw.current", "current-password");
    const next = secretInput("password-new", "set.pw.new", "new-password");
    addStrengthHint(doc, i18n, next.element, next.input);
    const again = secretInput("password-again", "set.pw.again", "new-password");
    const lead = doc.createElement("p");
    lead.className = "ui2-set-note";
    lead.textContent = i18n.t("set.pw.lead");

    const banner = createUi2Banner(doc, { tone: "warn", title: "", message: "" });
    banner.querySelector(".ui2-banner-text")?.remove();
    banner.dataset.ui2Error = "password";
    banner.setAttribute("role", "alert");
    const showError = (key: Ui2TranslationKey | null) => {
      errorKey = key;
      const heading = banner.querySelector(".ui2-banner-title") ?? banner;
      heading.textContent = key ? i18n.t(key) : "";
      banner.hidden = !key;
    };
    showError(errorKey);
    dialog.body.append(lead, current.element, next.element, again.element, banner);

    const cancel = createUi2Button(doc, { label: i18n.t("action.cancel"), variant: "ghost", onClick: () => dialog.close() });
    cancel.dataset.ui2Control = "password-cancel";
    const save = createUi2Button(doc, {
      label: i18n.t(busy ? "set.pw.saving" : "set.pw.save"),
      variant: "primary",
      disabled: busy,
      onClick: () => void run(),
    });
    save.dataset.ui2Control = "password-save";
    dialog.footer.append(cancel, save);

    async function run(): Promise<void> {
      if (busy) return;
      const currentPassword = current.input.value;
      const newPassword = next.input.value;
      const repeated = again.input.value;
      if (!currentPassword) { showError("set.pw.needCurrent"); current.input.focus(); return; }
      if (!newPassword) { showError("gate.err.needNew"); next.input.focus(); return; }
      if (!repeated) { showError("gate.err.needAgain"); again.input.focus(); return; }
      if (!isLongEnough(newPassword)) { showError("gate.err.weak"); next.input.focus(); return; }
      if (newPassword !== repeated) { showError("gate.err.mismatch"); again.input.focus(); return; }
      current.input.value = "";
      next.input.value = "";
      again.input.value = "";
      errorKey = null;
      busy = true;
      paint();
      try {
        await invoke("change_password", { currentPassword, newPassword });
        busy = false;
        if (!alive) return;
        if (dialog.isOpen()) dialog.close();
        deps.onChanged();
      } catch (error) {
        busy = false;
        if (!alive) return;
        const reason = error instanceof Error ? error.message : String(error);
        const key = ERRORS.find(([pattern]) => pattern.test(reason))?.[1] ?? "set.pw.failed";
        if (dialog.isOpen()) { errorKey = key; paint(); dialog.body.querySelector<HTMLInputElement>('[data-ui2-control="password-current"]')?.focus(); }
        else deps.onFailedClosed(key);
      }
    }
    for (const field of [current, next, again]) {
      field.input.addEventListener("keydown", (event) => {
        if (event.key === "Enter") { event.preventDefault(); void run(); }
      });
    }
  }

  return {
    open(opener) {
      if (!alive) return;
      errorKey = null;
      paint();
      dialog.open(opener ?? null);
      dialog.body.querySelector<HTMLInputElement>('[data-ui2-control="password-current"]')?.focus();
    },
    isOpen: () => dialog.isOpen(),
    destroy() {
      alive = false;
      dialog.body.replaceChildren();
      dialog.destroy();
      dialog.backdrop.remove();
    },
  };
}
