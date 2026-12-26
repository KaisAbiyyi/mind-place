import type { Invoke } from "../../reader.js";
import { createI18nController, type Ui2I18nController, type Ui2TranslationKey } from "../i18n/index.js";
import { createUi2Preferences } from "../shell/preferences.js";
import { addStrengthHint, isLongEnough, NEW_SECRET_MIN, SECRET_MAX } from "./password.js";

/**
 * MP-UI2 security gate (lock screen, first-run setup, offline recovery).
 *
 * Security behaviour carried over unchanged from the classic gate:
 * - Mind Place starts locked; the shell mounts only through `onUnlocked`.
 * - Secrets (PIN/password, recovery code) are cleared from their inputs before
 *   any await, and never written to storage, URLs or logs. An entry the gate
 *   refuses itself (empty, short, not repeated) is sent nowhere and stays.
 * - The recovery code is only ever inserted with textContent.
 * - A reload while unlocked revokes the orphaned native session (Lock
 *   confirmed) before an unlock form is shown, and an unlock that races a
 *   still-live session is retried exactly once after a confirmed Lock.
 * - Backend error codes are mapped to plain words; no code reaches the view.
 */

export interface SecurityStatus {
  configured: boolean;
  locked: boolean;
  epoch: number;
  retry_after_ms: number;
  vault_mode?: "legacy" | "encrypted";
}

export interface SecurityGateOptions {
  root: HTMLElement;
  invoke: Invoke;
  onUnlocked(): void;
  /** Tests pass a controller; production reads the saved language. */
  i18n?: Ui2I18nController;
}

/** Backend reasons the gate understands; anything else is the generic message. */
const ERROR_WORDS: ReadonlyArray<readonly [RegExp, Ui2TranslationKey]> = [
  [/\bMP_SECURITY_RATE_LIMITED\b/, "gate.err.wait"],
  [/\bMP_SECURITY_INVALID_CREDENTIALS\b/, "gate.err.wrong"],
  [/\bMP_SECURITY_WEAK_SECRET\b/, "gate.err.weak"],
  [/\bMP_SECURITY_ALREADY_CONFIGURED\b/, "gate.err.alreadySet"],
  [/\bMP_SECURITY_(?:INVALID_CONFIG|UNSUPPORTED_SCHEMA)\b/, "gate.err.badState"],
  [/\bMP_SECURITY_CRYPTO\b/, "gate.err.cannotOpen"],
  [/\bMP_SECURITY_VAULT_DOWNGRADE\b/, "gate.err.oldFile"],
  [/\bMP_SECURITY_CHANGE_PENDING\b/, "gate.err.changePending"],
  [/\bMP_VAULT_IPC_OWNER_DACL_FAILED\b/, "gate.err.folderPerms"],
];
const VAULT_SETUP_NEEDED = /\bMP_VAULT_(?:PROVISION_REQUIRED|NOT_READY|INCOMPLETE_FIRST_RUN)\b/;
const SESSION_ALREADY_PRESENT = /\bMP_VAULT_IPC_SESSION_ALREADY_PRESENT\b/;

function reasonOf(value: unknown): string {
  return value instanceof Error ? value.message : String(value ?? "");
}

export function securityErrorKey(value: unknown): Ui2TranslationKey {
  const reason = reasonOf(value);
  return ERROR_WORDS.find(([rx]) => rx.test(reason))?.[1] ?? "gate.err.generic";
}

function safeStorage(doc: Document): Storage | undefined {
  try {
    return doc.defaultView?.localStorage;
  } catch {
    return undefined;
  }
}

/**
 * The gate shows the owner's saved language and theme (device-only display
 * choices, no secret). The UI2 shell attaches the same preferences again.
 */
function gateI18n(doc: Document, provided?: Ui2I18nController): Ui2I18nController {
  const storage = safeStorage(doc);
  if (!provided) {
    try {
      createUi2Preferences({ storage }).attach(doc.documentElement);
    } catch {
      // Appearance is cosmetic; the gate still works with the system theme.
    }
  }
  const i18n = provided ?? createI18nController({ storage });
  const locale = i18n.getLocale();
  doc.documentElement.lang = locale === "id" ? "id" : "en";
  return i18n;
}

function el<K extends keyof HTMLElementTagNameMap>(doc: Document, tag: K, className?: string): HTMLElementTagNameMap[K] {
  const node = doc.createElement(tag);
  if (className) node.className = className;
  return node;
}

interface SecretField {
  wrap: HTMLDivElement;
  input: HTMLInputElement;
}

function secretField(doc: Document, id: string, label: string, autocomplete: string, hint?: string): SecretField {
  const wrap = el(doc, "div", "ui2-field");
  const labelEl = el(doc, "label", "ui2-field-label");
  labelEl.htmlFor = id;
  labelEl.textContent = label;
  const input = el(doc, "input", "ui2-input");
  input.id = id;
  input.type = "password";
  input.autocomplete = autocomplete as AutoFill;
  input.spellcheck = false;
  wrap.append(labelEl, input);
  if (hint) {
    const hintEl = el(doc, "p", "ui2-field-hint");
    hintEl.id = `${id}-hint`;
    hintEl.textContent = hint;
    input.setAttribute("aria-describedby", hintEl.id);
    wrap.append(hintEl);
  }
  return { wrap, input };
}

/**
 * What stops a new password from being sent, and the field to go to: an empty
 * field first, then the length, then a repeat that differs. The typed text is
 * kept; the field is selected so that typing replaces it.
 */
function newPasswordProblem(password: HTMLInputElement, again: HTMLInputElement): { key: Ui2TranslationKey; input: HTMLInputElement } | null {
  if (!password.value) return { key: "gate.err.needNew", input: password };
  if (!again.value) return { key: "gate.err.needAgain", input: again };
  if (!isLongEnough(password.value)) return { key: "gate.err.weak", input: password };
  if (password.value !== again.value) return { key: "gate.err.mismatch", input: again };
  return null;
}

/** Live error line: announced assertively, hidden while empty. */
function errorLine(doc: Document, id: string): { node: HTMLParagraphElement; set(text: string): void } {
  const node = el(doc, "p", "ui2-field-error ui2-gate-error");
  node.id = id;
  node.setAttribute("role", "alert");
  node.setAttribute("aria-live", "assertive");
  node.hidden = true;
  return {
    node,
    set(text: string) {
      node.textContent = text;
      node.hidden = text.length === 0;
    },
  };
}

function button(doc: Document, id: string | null, label: string, variant: "primary" | "ghost" | "secondary", type: "submit" | "button"): HTMLButtonElement {
  const btn = el(doc, "button", "ui2-btn ui2-gate-wide");
  if (variant === "primary") btn.classList.add("ui2-btn-primary");
  if (variant === "ghost") btn.classList.add("ui2-btn-ghost");
  btn.type = type;
  if (id) btn.id = id;
  btn.textContent = label;
  return btn;
}

interface GateFrame {
  main: HTMLElement;
  card: HTMLElement;
  title: HTMLHeadingElement;
  lead: HTMLParagraphElement;
}

/** Centered card with the brand mark (wireframe-v1 lock screen). */
function gateFrame(doc: Document, i18n: Ui2I18nController, titleId: string): GateFrame {
  const main = el(doc, "main", "ui2-root ui2-gate");
  main.setAttribute("aria-labelledby", titleId);
  const card = el(doc, "section", "ui2-card ui2-gate-card");
  const head = el(doc, "div", "ui2-gate-head");
  const mark = el(doc, "span", "ui2-gate-mark");
  mark.setAttribute("aria-hidden", "true");
  mark.textContent = "m";
  const brand = el(doc, "span", "ui2-visually-hidden");
  brand.textContent = i18n.t("app.name");
  const title = el(doc, "h1", "ui2-h2 ui2-gate-title");
  title.id = titleId;
  const lead = el(doc, "p", "ui2-lead ui2-gate-lead");
  head.append(mark, brand, title, lead);
  card.append(head);
  main.append(card);
  return { main, card, title, lead };
}

function messageScreen(root: HTMLElement, i18n: Ui2I18nController, titleKey: Ui2TranslationKey, bodyKey: Ui2TranslationKey, role: "alert" | "status"): GateFrame {
  const doc = root.ownerDocument;
  const frame = gateFrame(doc, i18n, "security-title");
  frame.title.textContent = i18n.t(titleKey);
  frame.lead.textContent = i18n.t(bodyKey);
  frame.lead.setAttribute("role", role);
  root.replaceChildren(frame.main);
  return frame;
}

/** Shown while Lock is being confirmed natively. */
export function renderGateLocking(root: HTMLElement, provided?: Ui2I18nController): void {
  const i18n = gateI18n(root.ownerDocument, provided);
  const status = el(root.ownerDocument, "p", "ui2-gate-status");
  status.setAttribute("role", "status");
  status.textContent = i18n.t("gate.locking");
  const main = el(root.ownerDocument, "main", "ui2-root ui2-gate");
  main.append(status);
  root.replaceChildren(main);
}

/**
 * Hiding the shell is not proof of a native Lock: no unlock form is offered
 * until Lock is confirmed. With `onRetry` the person can try locking again.
 */
export function renderGateLockUnconfirmed(root: HTMLElement, options: { onRetry?: () => void; i18n?: Ui2I18nController } = {}): void {
  const i18n = gateI18n(root.ownerDocument, options.i18n);
  const frame = messageScreen(root, i18n, "gate.lockUnconfirmed.title",
    options.onRetry ? "gate.lockUnconfirmed.retryBody" : "gate.lockUnconfirmed.body", "alert");
  if (options.onRetry) {
    const retry = button(root.ownerDocument, null, i18n.t("gate.lockUnconfirmed.retry"), "primary", "button");
    retry.dataset.action = "retry-lock";
    retry.addEventListener("click", () => options.onRetry?.());
    frame.card.append(retry);
    retry.focus();
  }
}

/** Fail-closed startup: the gate itself could not load. */
export function renderGateStartupFailure(root: HTMLElement, provided?: Ui2I18nController): void {
  let i18n: Ui2I18nController;
  try {
    i18n = gateI18n(root.ownerDocument, provided);
  } catch {
    i18n = createI18nController({ initialLocale: "en" });
  }
  messageScreen(root, i18n, "gate.startup.title", "gate.startup.body", "alert");
}

/**
 * Revoke a native owner session the WebView no longer owns (for example after
 * a reload while unlocked). Resolves only once the backend confirms Lock, so
 * the gate never offers an unlock form over a still-live vault session.
 */
async function confirmNativeLock(invoke: Invoke): Promise<SecurityStatus> {
  const result = await invoke<SecurityStatus>("lock_security");
  if (!result || result.locked !== true) throw new Error("MP_UI_LOCK_UNCONFIRMED");
  return result;
}

/**
 * The recovery code is only ever inserted with textContent. Do not persist it,
 * auto-copy it, print it, interpolate it into HTML, or unlock the reader.
 */
async function presentVaultRecovery(root: HTMLElement, invoke: Invoke, code: string, onUnlocked: () => void, i18n: Ui2I18nController): Promise<void> {
  const doc = root.ownerDocument;
  const frame = gateFrame(doc, i18n, "vault-title");
  frame.title.textContent = i18n.t("gate.vault.title");
  frame.lead.textContent = i18n.t("gate.vault.sub");

  const codeLabel = el(doc, "p", "ui2-field-label");
  codeLabel.id = "vault-code-label";
  codeLabel.textContent = i18n.t("gate.vault.codeLabel");
  const display = el(doc, "pre", "ui2-gate-code");
  display.id = "vault-code";
  display.setAttribute("aria-labelledby", codeLabel.id);
  display.textContent = code;

  const form = el(doc, "form", "ui2-stack ui2-gate-form");
  form.id = "vault-confirm-form";
  form.autocomplete = "off";
  form.noValidate = true;
  const entered = secretField(doc, "vault-confirm-code", i18n.t("gate.vault.confirm"), "off");
  entered.input.required = true;
  const check = el(doc, "label", "ui2-gate-check");
  const saved = el(doc, "input");
  saved.id = "vault-saved";
  saved.type = "checkbox";
  saved.required = true;
  const checkText = el(doc, "span");
  checkText.textContent = i18n.t("gate.vault.saved");
  check.append(saved, checkText);
  const error = errorLine(doc, "vault-error");
  const submit = button(doc, "vault-confirm", i18n.t("gate.vault.action"), "primary", "submit");
  form.append(entered.wrap, check, error.node, submit);
  const codeGroup = el(doc, "div", "ui2-field");
  codeGroup.append(codeLabel, display);
  frame.card.append(codeGroup, form);
  root.replaceChildren(frame.main);

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    const confirmation = entered.input.value;
    entered.input.value = "";
    if (!saved.checked) {
      error.set(i18n.t("gate.vault.errSaved"));
      saved.focus();
      return;
    }
    error.set("");
    submit.disabled = true;
    form.setAttribute("aria-busy", "true");
    try {
      await invoke("confirm_vault_setup", { code: confirmation });
      // Provisioning finishes locked. Require the explicit encrypted unlock
      // flow before the reader or any privileged adapter becomes available.
      await mountSecurityGate({ root, invoke, onUnlocked, i18n });
    } catch {
      error.set(i18n.t("gate.vault.errConfirm"));
      submit.disabled = false;
      form.setAttribute("aria-busy", "false");
      entered.input.focus();
    }
  });
  entered.input.focus();
}

/**
 * Offline recovery: a forgotten password, or an archive moved from another
 * computer. The code sets a new password, then that password unlocks. Owner
 * local; never sent to MCP, the extension, logs, storage or a URL.
 */
function mountRecoveryPanel(frame: GateFrame, invoke: Invoke, root: HTMLElement, onUnlocked: () => void, i18n: Ui2I18nController, mainForm: HTMLFormElement): void {
  const doc = root.ownerDocument;
  const panel = el(doc, "section", "ui2-stack ui2-gate-recovery");
  panel.setAttribute("aria-label", i18n.t("gate.recover.label"));
  const open = button(doc, "vault-recover-open", i18n.t("gate.recover.open"), "ghost", "button");
  const form = el(doc, "form", "ui2-stack ui2-gate-form");
  form.id = "vault-recover-form";
  form.autocomplete = "off";
  form.noValidate = true;
  form.hidden = true;
  const lead = el(doc, "p", "ui2-field-hint");
  lead.textContent = i18n.t("gate.recover.lead");
  const recoveryCode = secretField(doc, "vault-recover-code", i18n.t("gate.recover.code"), "off");
  const password = secretField(doc, "vault-recover-password", i18n.t("gate.recover.newSecret"), "new-password", i18n.t("gate.setup.hint"));
  const again = secretField(doc, "vault-recover-password-again", i18n.t("gate.field.confirm"), "new-password");
  const repaintStrength = addStrengthHint(doc, i18n, password.wrap, password.input);
  for (const field of [recoveryCode, password, again]) {
    field.input.required = true;
    field.input.maxLength = SECRET_MAX;
  }
  const error = errorLine(doc, "vault-recover-error");
  const submit = button(doc, null, i18n.t("gate.recover.action"), "primary", "submit");
  const cancel = button(doc, "vault-recover-cancel", i18n.t("gate.recover.cancel"), "ghost", "button");
  form.append(lead, recoveryCode.wrap, password.wrap, again.wrap, error.node, submit, cancel);
  panel.append(open, form);
  frame.card.append(panel);

  const clear = () => {
    password.input.value = "";
    again.input.value = "";
    recoveryCode.input.value = "";
    repaintStrength();
  };
  const close = () => {
    clear();
    error.set("");
    form.hidden = true;
    mainForm.hidden = false;
    open.hidden = false;
    open.focus();
  };
  open.addEventListener("click", () => {
    form.hidden = false;
    mainForm.hidden = true;
    open.hidden = true;
    recoveryCode.input.focus();
  });
  cancel.addEventListener("click", close);
  form.addEventListener("keydown", (event) => {
    if (event.key === "Escape" && !submit.disabled) {
      event.preventDefault();
      close();
    }
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    const newPassword = password.input.value;
    const code = recoveryCode.input.value.trim();
    const problem = !code ? { key: "gate.err.needCode", input: recoveryCode.input } as const
      : newPasswordProblem(password.input, again.input);
    if (problem) {
      // Nothing was sent, so nothing typed is thrown away.
      error.set(i18n.t(problem.key));
      problem.input.focus();
      problem.input.select();
      return;
    }
    clear();
    error.set("");
    submit.disabled = true;
    cancel.disabled = true;
    form.setAttribute("aria-busy", "true");
    let changed = false;
    try {
      await invoke("reset_password_with_recovery", { code, newPassword });
      changed = true;
      const next = await invoke<SecurityStatus>("unlock_security", { secret: newPassword });
      if (next.locked) throw new Error("MP_LOCKED");
      root.replaceChildren();
      onUnlocked();
    } catch (cause) {
      const reason = reasonOf(cause);
      error.set(i18n.t(changed ? "gate.recover.changedLocked"
        : /\b(?:MP_SECURITY_INVALID_CREDENTIALS|MP_VAULT_RECOVERY_CODE)\b/.test(reason) ? "gate.recover.err"
          : securityErrorKey(cause)));
      submit.disabled = false;
      cancel.disabled = false;
      form.setAttribute("aria-busy", "false");
      recoveryCode.input.focus();
    }
  });
}

export async function mountSecurityGate({ root, invoke, onUnlocked, i18n: provided }: SecurityGateOptions): Promise<void> {
  const doc = root.ownerDocument;
  const i18n = gateI18n(doc, provided);
  let status = await invoke<SecurityStatus>("get_security_status");
  if (status.configured && !status.locked) {
    if (status.vault_mode !== "encrypted") {
      onUnlocked();
      return;
    }
    // A verifier being unlocked does not imply the vault runtime is ready.
    // On a remount, show the existing in-memory recovery code again rather
    // than opening the reader or generating a replacement key.
    try {
      const pendingCode = await invoke<string>("resume_vault_setup");
      await presentVaultRecovery(root, invoke, pendingCode, onUnlocked, i18n);
      return;
    } catch {
      // The owner must re-enter the password to resume provisioning.
    }
    // MP-UI2-12: a WebView reload (Ctrl+R) while unlocked leaves the native
    // vault session running. Unlocking over it fails even for the correct
    // secret, so revoke that orphaned session first and present a truly
    // locked gate.
    try {
      const lockedStatus = await confirmNativeLock(invoke);
      status = { ...status, ...lockedStatus, vault_mode: status.vault_mode };
    } catch {
      renderGateLockUnconfirmed(root, { i18n });
      return;
    }
  }

  const firstRun = !status.configured;
  const frame = gateFrame(doc, i18n, "security-title");
  frame.title.textContent = i18n.t(firstRun ? "gate.setup.title" : "gate.unlock.title");
  frame.lead.id = "security-description";
  frame.lead.textContent = i18n.t(firstRun ? "gate.setup.sub" : "gate.unlock.sub");

  const form = el(doc, "form", "ui2-stack ui2-gate-form");
  form.id = "security-form";
  form.autocomplete = "off";
  form.noValidate = true;
  const secret = secretField(doc, "security-secret", i18n.t(firstRun ? "gate.field.newSecret" : "gate.field.secret"),
    firstRun ? "new-password" : "current-password", firstRun ? i18n.t("gate.setup.hint") : undefined);
  if (firstRun) secret.input.minLength = NEW_SECRET_MIN;
  secret.input.maxLength = SECRET_MAX;
  secret.input.required = true;
  const confirm = secretField(doc, "security-secret-confirm", i18n.t("gate.field.confirm"), "new-password");
  confirm.wrap.id = "security-confirm-row";
  if (firstRun) confirm.input.minLength = NEW_SECRET_MIN;
  confirm.input.maxLength = SECRET_MAX;
  confirm.wrap.hidden = !firstRun;
  confirm.input.required = firstRun;
  if (firstRun) addStrengthHint(doc, i18n, secret.wrap, secret.input);
  const error = errorLine(doc, "security-error");
  const submit = button(doc, "security-submit", i18n.t(firstRun ? "gate.setup.action" : "gate.unlock.action"), "primary", "submit");
  form.append(secret.wrap, confirm.wrap, error.node, submit);
  frame.card.append(form);

  if (status.configured && status.vault_mode === "encrypted") {
    mountRecoveryPanel(frame, invoke, root, onUnlocked, i18n, form);
  }

  const note = el(doc, "p", "ui2-gate-note");
  note.textContent = i18n.t(firstRun ? "gate.setup.honest" : "gate.note");
  frame.card.append(note);
  root.replaceChildren(frame.main);

  if (status.retry_after_ms > 0) error.set(i18n.t("gate.err.paused"));

  const setBusy = (busy: boolean) => {
    submit.disabled = busy;
    secret.input.disabled = busy;
    confirm.input.disabled = busy;
    form.setAttribute("aria-busy", busy ? "true" : "false");
  };

  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    if (submit.disabled) return;
    const value = secret.input.value;
    // Empty or short input never reaches the backend (and its rate limiter).
    const problem = firstRun ? newPasswordProblem(secret.input, confirm.input)
      : value ? null : { key: "gate.err.needSecret", input: secret.input } as const;
    if (problem) {
      error.set(i18n.t(problem.key));
      problem.input.focus();
      problem.input.select();
      return;
    }
    secret.input.value = "";
    confirm.input.value = "";
    error.set("");

    setBusy(true);
    try {
      const command = firstRun ? "initialize_security" : "unlock_security";
      let next: SecurityStatus;
      try {
        next = await invoke<SecurityStatus>(command, { secret: value });
      } catch (first) {
        // Defense in depth for the reload race: an owner session that is
        // still live natively is revoked (Lock confirmed) and the same
        // credential is tried exactly once more.
        if (firstRun || !SESSION_ALREADY_PRESENT.test(reasonOf(first))) throw first;
        await confirmNativeLock(invoke);
        next = await invoke<SecurityStatus>(command, { secret: value });
      }
      if (next.locked) throw new Error("MP_LOCKED");
      root.replaceChildren();
      onUnlocked();
    } catch (cause) {
      if (VAULT_SETUP_NEEDED.test(reasonOf(cause))) {
        try {
          const recoveryCode = await invoke<string>("begin_vault_setup", { secret: value });
          await presentVaultRecovery(root, invoke, recoveryCode, onUnlocked, i18n);
          return;
        } catch {
          error.set(i18n.t("gate.err.vaultSetup"));
        }
      } else {
        error.set(i18n.t(securityErrorKey(cause)));
      }
      setBusy(false);
      secret.input.focus();
    }
  });

  secret.input.focus();
}
