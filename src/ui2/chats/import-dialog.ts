import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2Dialog,
  createUi2Field,
  createUi2Icon,
  type Ui2FieldHandle,
} from "../ui-kit/index.js";

/**
 * MP-UI2-06 Import: a three-step dialog (Choose, Review, Import) over the native trio
 * `pick_import_source` -> `inspect_import_source` -> `start_import` (`start_import_batch`
 * for a Claude export split into several .zip files) and `cancel_import`.
 *
 * Security notes:
 * - The OS picker is opened by Rust. The page only ever holds opaque, epoch-bound selection
 *   tokens and file-name labels, never a path.
 * - The inspection token (`sourceToken`) is passed back as is and never shown.
 * - The passphrase is read from the field once, the field is cleared at once, and the value
 *   is handed to the fenced invoke. It is never stored in page state, logged or echoed.
 * - Errors are mapped from their stable code to plain words. Codes and detail text are never shown.
 */

export type ImportProvider = "chatgpt" | "claude" | "gemini";

export const IMPORT_PROVIDERS: readonly ImportProvider[] = ["chatgpt", "claude", "gemini"];

interface PickedSource {
  selection: string;
  label: string;
}

interface SourceInspection {
  files: number;
  bytes: number;
  candidates: ReadonlyArray<{ bytes: number }>;
  sourceToken: string;
}

export interface ImportReceipt {
  alreadyComplete: boolean;
  imported: number;
  deduplicated: number;
  rawOnly: number;
  rejected: number;
  indexSynced: boolean;
}

interface BatchPartResult {
  selection: string;
  ok: boolean;
  receipt?: ImportReceipt | null;
  error?: string | null;
  needsConfirmationAgain: boolean;
}

interface PartOutcome {
  label: string;
  receipt?: ImportReceipt;
  errorKey?: Ui2TranslationKey;
}

type Step = "choose" | "review" | "import";
type RunState = "running" | "cancelling" | "done" | "failed";

/** The most .zip parts one Claude import may take (matches the backend cap). */
const MAX_PARTS = 8;

const KIND_KEYS: Record<ImportProvider, { titleKey: Ui2TranslationKey; metaKey: Ui2TranslationKey }> = {
  chatgpt: { titleKey: "imp.k.chatgpt", metaKey: "imp.k.chatgptV" },
  claude: { titleKey: "imp.k.claude", metaKey: "imp.k.claudeV" },
  gemini: { titleKey: "imp.k.gemini", metaKey: "imp.k.geminiV" },
};

/**
 * Stable error code to plain words, matched with regular expressions so no code is ever a
 * renderable string here. Anything unknown gets the generic message.
 */
const ERROR_WORDS: ReadonlyArray<readonly [RegExp, Ui2TranslationKey]> = [
  [/^E_IMPORT_BUSY\b/, "imp.err.busy"],
  [/^E_IMPORT_NETWORK\b/, "imp.err.network"],
  [/^E_IMPORT_REPARSE\b/, "imp.err.cloud"],
  [/^E_IMPORT_PATH\b/, "imp.err.path"],
  [/^E_IMPORT_(?:SELECTION|AUTH_EXPIRED)\b/, "imp.err.expired"],
  [/^E_SOURCE_CHANGED\b/, "imp.err.changed"],
  [/^E_IMPORT_CANCELLED\b/, "imp.err.cancelled"],
  [/^E_IMPORT_(?:NO_MEMBERS|MEMBERS)\b/, "imp.err.noChats"],
  [/^E_IMPORT_TOO_MANY\b/, "imp.err.tooMany"],
  [/^MP_SECURITY_INVALID_CREDENTIALS\b/, "imp.err.passphrase"],
  [/^MP_SECURITY_RATE_LIMITED\b/, "imp.err.wait"],
  [/^(?:MP_LOCKED|MP_UI_SESSION_EXPIRED)\b/, "imp.err.locked"],
  [/^E_STORAGE_IO\b/, "imp.err.storage"],
];

export function importErrorKey(error: unknown): Ui2TranslationKey {
  const text = error instanceof Error ? error.message : String(error ?? "");
  return ERROR_WORDS.find(([rx]) => rx.test(text))?.[1] ?? "imp.err.generic";
}

/** Errors that mean "nothing ran, fix the passphrase and try again from Review". */
const REVIEW_ERRORS = new Set<Ui2TranslationKey>(["imp.err.passphrase", "imp.err.wait"]);
/** Errors that mean the picked file is no longer usable and must be chosen again. */
const CHOOSE_AGAIN_ERRORS = new Set<Ui2TranslationKey>([
  "imp.err.expired", "imp.err.changed", "imp.err.network", "imp.err.cloud", "imp.err.path", "imp.err.noChats",
]);

function countLabel(i18n: Ui2I18nController, base: "imp.r.added" | "imp.r.files", count: number): string {
  const locale = i18n.getLocale() === "id" ? "id-ID" : "en-US";
  const rule = new Intl.PluralRules(locale).select(count);
  const key = `${base}.${rule === "one" ? "one" : "other"}` as Ui2TranslationKey;
  return i18n.t(key, { n: i18n.formatNumber(count) });
}

export function sizeLabel(i18n: Ui2I18nController, bytes: number): string {
  const locale = i18n.getLocale() === "id" ? "id-ID" : "en-US";
  const fmt = (value: number) => new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(value);
  const kb = 1024;
  if (bytes >= kb * kb * kb) return i18n.t("imp.size.gb", { n: fmt(bytes / (kb * kb * kb)) });
  if (bytes >= kb * kb) return i18n.t("imp.size.mb", { n: fmt(bytes / (kb * kb)) });
  return i18n.t("imp.size.kb", { n: fmt(Math.max(1, Math.ceil(bytes / kb))) });
}

export interface ImportDialogDeps {
  doc: Document;
  /** Where the dialog is mounted: inside the shell, so it inherits the shell's type and box rules. */
  host: HTMLElement;
  i18n: Ui2I18nController;
  /** The shell's epoch-fenced invoke. */
  invoke: Invoke;
  /** Called after an import finished, failed or stopped, so the list can refresh. */
  onImported: () => void;
}

export interface ImportDialogHandle {
  open(opener?: HTMLElement | null): void;
  isOpen(): boolean;
  rebuild(): void;
  destroy(): void;
}

export function createImportDialog(deps: ImportDialogDeps): ImportDialogHandle {
  const { doc, i18n, invoke } = deps;
  const dialog = createUi2Dialog(doc, {
    title: i18n.t("imp.title"),
    closeLabel: i18n.t("action.close"),
    onClose: () => onClosed(),
  });
  dialog.dialog.classList.add("ui2-imp");
  deps.host.append(dialog.backdrop);

  let alive = true;
  let step: Step = "choose";
  let provider: ImportProvider = "chatgpt";
  let picks: PickedSource[] = [];
  let picking = false;
  let chooseError: Ui2TranslationKey | null = null;
  // Review
  let generation = 0;
  let inspections: SourceInspection[] | null = null;
  let inspectError: Ui2TranslationKey | null = null;
  let vaultMode: "encrypted" | "legacy" | "unknown" = "unknown";
  let reviewError: Ui2TranslationKey | null = null;
  let passphrase: Ui2FieldHandle | null = null;
  let hasPassphrase = false;
  // Import
  let run: RunState | null = null;
  let runError: Ui2TranslationKey | null = null;
  let outcomes: PartOutcome[] = [];

  function clearPassphrase(): void {
    if (passphrase) passphrase.input.value = "";
    hasPassphrase = false;
  }

  function resetAll(): void {
    generation += 1;
    step = "choose";
    picks = [];
    picking = false;
    chooseError = null;
    inspections = null;
    inspectError = null;
    reviewError = null;
    run = null;
    runError = null;
    outcomes = [];
    clearPassphrase();
  }

  function onClosed(): void {
    // Never keep a typed passphrase around after the dialog closes.
    clearPassphrase();
    // A running import keeps running; reopening shows its progress. Anything else starts over.
    if (run !== "running" && run !== "cancelling") resetAll();
  }

  function steps(current: 1 | 2 | 3): HTMLElement {
    const strip = doc.createElement("ol");
    strip.className = "ui2-imp-steps";
    const labels: Ui2TranslationKey[] = ["dlg.step1", "dlg.step2", "imp.step3"];
    labels.forEach((key, index) => {
      const item = doc.createElement("li");
      item.textContent = i18n.t(key);
      if (index + 1 === current) {
        item.className = "ui2-imp-step-current";
        item.setAttribute("aria-current", "step");
      }
      strip.append(item);
    });
    return strip;
  }

  function heading(key: Ui2TranslationKey): HTMLElement {
    const h = doc.createElement("h3");
    h.className = "ui2-h3";
    h.textContent = i18n.t(key);
    return h;
  }

  function note(text: string, kind: "muted" | "error" = "muted"): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = kind === "error" ? "ui2-chats-note ui2-chats-note-warn" : "ui2-chats-note";
    if (kind === "error") p.setAttribute("role", "alert");
    p.textContent = text;
    return p;
  }

  function para(text: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-imp-text";
    p.textContent = text;
    return p;
  }

  function pickedList(): HTMLElement {
    const list = doc.createElement("ul");
    list.className = "ui2-imp-picked";
    for (const pick of picks) {
      const item = doc.createElement("li");
      item.className = "ui2-imp-item";
      const label = doc.createElement("span");
      label.textContent = pick.label;
      item.append(createUi2Icon(doc, "file", 16), label);
      list.append(item);
    }
    return list;
  }

  function kindList(): HTMLElement {
    const group = doc.createElement("div");
    group.className = "ui2-list-card ui2-imp-kinds";
    group.setAttribute("role", "radiogroup");
    group.setAttribute("aria-label", i18n.t("imp.kindLabel"));
    const rows: HTMLButtonElement[] = [];
    IMPORT_PROVIDERS.forEach((kind, index) => {
      const selected = kind === provider;
      const row = doc.createElement("button");
      row.type = "button";
      row.className = "ui2-list-row ui2-imp-kind";
      row.setAttribute("role", "radio");
      row.setAttribute("aria-checked", String(selected));
      row.dataset.ui2ImportKind = kind;
      row.tabIndex = selected ? 0 : -1;
      const dot = doc.createElement("span");
      dot.className = selected ? "ui2-imp-dot ui2-imp-dot-on" : "ui2-imp-dot";
      dot.setAttribute("aria-hidden", "true");
      if (selected) dot.append(createUi2Icon(doc, "check", 12));
      const main = doc.createElement("span");
      main.className = "ui2-list-row-main";
      const title = doc.createElement("span");
      title.className = "ui2-list-row-title";
      title.textContent = i18n.t(KIND_KEYS[kind].titleKey);
      const meta = doc.createElement("span");
      meta.className = "ui2-list-row-meta";
      meta.textContent = i18n.t(KIND_KEYS[kind].metaKey);
      main.append(title, meta);
      row.append(dot, main);
      row.addEventListener("click", () => selectKind(kind, false));
      row.addEventListener("keydown", (event) => {
        const delta = event.key === "ArrowDown" || event.key === "ArrowRight" ? 1
          : event.key === "ArrowUp" || event.key === "ArrowLeft" ? -1 : 0;
        if (!delta) return;
        event.preventDefault();
        const next = IMPORT_PROVIDERS[(index + delta + IMPORT_PROVIDERS.length) % IMPORT_PROVIDERS.length]!;
        selectKind(next, true);
      });
      rows.push(row);
      group.append(row);
    });
    return group;
  }

  function selectKind(kind: ImportProvider, focus: boolean): void {
    if (picking) return;
    if (kind !== provider) {
      provider = kind;
      // A selection belongs to the kind it was picked for.
      picks = [];
      chooseError = null;
    }
    render();
    if (focus) {
      dialog.body.querySelector<HTMLButtonElement>(`[data-ui2-import-kind="${kind}"]`)?.focus();
    }
  }

  async function pick(): Promise<void> {
    if (picking) return;
    picking = true;
    chooseError = null;
    const mine = ++generation;
    render();
    try {
      const result = await invoke<{ selections?: PickedSource[] }>("pick_import_source", {
        provider,
        mode: "zip",
        multiple: provider === "claude",
      });
      if (!alive || mine !== generation) return;
      const selections = Array.isArray(result?.selections) ? result.selections.slice(0, MAX_PARTS) : [];
      // An empty list means the owner closed the window without choosing: keep what was there.
      if (selections.length) {
        picks = selections.map((s) => ({ selection: String(s.selection), label: String(s.label) }));
        inspections = null;
      }
    } catch (error) {
      if (!alive || mine !== generation) return;
      chooseError = importErrorKey(error);
    } finally {
      if (alive && mine === generation) {
        picking = false;
        render();
        dialog.body.querySelector<HTMLButtonElement>("[data-ui2-import-pick]")?.focus();
      }
    }
  }

  async function inspect(): Promise<void> {
    const mine = ++generation;
    inspections = null;
    inspectError = null;
    render();
    try {
      if (vaultMode === "unknown") {
        try {
          const status = await invoke<{ vault_mode?: string }>("get_security_status", {});
          if (status?.vault_mode === "encrypted" || status?.vault_mode === "legacy") vaultMode = status.vault_mode;
        } catch {
          // The notice is optional; leave it unknown.
        }
        if (!alive || mine !== generation) return;
      }
      const found: SourceInspection[] = [];
      for (const pick of picks) {
        const result = await invoke<SourceInspection>("inspect_import_source", { provider, selection: pick.selection });
        if (!alive || mine !== generation) return;
        found.push(result);
      }
      inspections = found;
    } catch (error) {
      if (!alive || mine !== generation) return;
      inspectError = importErrorKey(error);
    }
    render();
  }

  function receiptOf(value: unknown): ImportReceipt {
    const r = (value ?? {}) as Partial<ImportReceipt>;
    return {
      alreadyComplete: r.alreadyComplete === true,
      imported: Number(r.imported) || 0,
      deduplicated: Number(r.deduplicated) || 0,
      rawOnly: Number(r.rawOnly) || 0,
      rejected: Number(r.rejected) || 0,
      indexSynced: r.indexSynced !== false,
    };
  }

  async function startImport(): Promise<void> {
    if (!inspections || !passphrase || run === "running") return;
    // Read once, clear the field at once. The value is never kept in page state.
    let credential = passphrase.input.value;
    clearPassphrase();
    if (!credential) return;
    const parts = picks.map((p, i) => ({ pick: p, token: inspections![i]!.sourceToken }));
    const mine = ++generation;
    step = "import";
    run = "running";
    runError = null;
    reviewError = null;
    outcomes = [];
    render();
    try {
      if (parts.length === 1) {
        const request = invoke<unknown>("start_import", {
          provider,
          selection: parts[0]!.pick.selection,
          sourceToken: parts[0]!.token,
          credential,
        });
        credential = "";
        const receipt = await request;
        outcomes = [{ label: parts[0]!.pick.label, receipt: receiptOf(receipt) }];
      } else {
        const request = invoke<BatchPartResult[]>("start_import_batch", {
          provider,
          parts: parts.map((p) => ({ selection: p.pick.selection, sourceToken: p.token })),
          credential,
        });
        credential = "";
        const results = await request;
        const bySelection = new Map((Array.isArray(results) ? results : []).map((r) => [r.selection, r]));
        outcomes = parts.map((p) => {
          const r = bySelection.get(p.pick.selection);
          if (!r) return { label: p.pick.label, errorKey: "imp.err.generic" as Ui2TranslationKey };
          if (r.ok) return { label: p.pick.label, receipt: receiptOf(r.receipt) };
          return {
            label: p.pick.label,
            errorKey: r.needsConfirmationAgain ? "imp.err.again" as Ui2TranslationKey : importErrorKey(r.error),
          };
        });
      }
      if (!alive) return;
      run = "done";
    } catch (error) {
      credential = "";
      if (!alive) return;
      const key = importErrorKey(error);
      if (REVIEW_ERRORS.has(key) && mine === generation) {
        // Nothing ran: go back to Review with the reason, keeping the inspected file.
        step = "review";
        run = null;
        reviewError = key;
        render();
        passphrase?.input.focus();
        return;
      }
      run = "failed";
      runError = key;
    }
    deps.onImported();
    if (alive) render();
  }

  async function cancelRun(): Promise<void> {
    if (run !== "running") return;
    run = "cancelling";
    render();
    try {
      await invoke<boolean>("cancel_import", {});
    } catch {
      // The import result itself reports what happened.
    }
  }

  function renderChoose(body: HTMLElement, footer: HTMLElement): void {
    body.append(steps(1), kindList());
    if (picks.length) {
      const change = createUi2Button(doc, {
        label: i18n.t("dlg.change"), size: "sm", disabled: picking, onClick: () => { void pick(); },
      });
      change.dataset.ui2ImportPick = "";
      const changeRow = doc.createElement("div");
      changeRow.append(change);
      body.append(pickedList(), changeRow);
    } else {
      const choose = createUi2Button(doc, {
        label: i18n.t(provider === "claude" ? "imp.chooseMany" : "imp.choose"),
        icon: "file",
        disabled: picking,
        onClick: () => { void pick(); },
      });
      choose.classList.add("ui2-imp-wide");
      choose.dataset.ui2ImportPick = "";
      body.append(choose, note(i18n.t(provider === "claude" ? "imp.helpMany" : "imp.help")));
    }
    if (picking) body.append(note(i18n.t("imp.picking")));
    if (chooseError) body.append(note(i18n.t(chooseError), "error"));
    const next = createUi2Button(doc, {
      label: i18n.t("dlg.continue"),
      variant: "primary",
      disabled: picking || picks.length === 0,
      onClick: () => {
        step = "review";
        reviewError = null;
        void inspect();
      },
    });
    footer.append(createUi2Button(doc, { label: i18n.t("dlg.cancel"), onClick: () => dialog.close() }), next);
  }

  function renderReview(body: HTMLElement, footer: HTMLElement): void {
    body.append(steps(2), heading("imp.reviewT"), pickedList());
    const ready = inspections !== null && !inspectError;
    const noChats = ready && inspections!.some((i) => !Array.isArray(i.candidates) || i.candidates.length === 0);
    if (inspectError) {
      body.append(note(i18n.t(inspectError), "error"));
    } else if (!inspections) {
      const checking = note(i18n.t("imp.checking"));
      checking.setAttribute("role", "status");
      body.append(checking);
    } else if (noChats) {
      body.append(note(i18n.t("imp.err.noChats"), "error"));
    } else {
      const files = inspections.reduce((n, i) => n + (Number(i.files) || 0), 0);
      const bytes = inspections.reduce((n, i) => n + (Number(i.bytes) || 0), 0);
      const summary = para(i18n.t("imp.measured", { size: sizeLabel(i18n, bytes), files: countLabel(i18n, "imp.r.files", files) }));
      summary.classList.add("ui2-imp-strong");
      body.append(summary, para(i18n.t("imp.reviewV")));
      if (vaultMode === "encrypted") {
        body.append(createUi2Banner(doc, { tone: "ok", title: i18n.t("imp.vaultT"), message: i18n.t("imp.vault") }));
      }
      body.append(note(`${i18n.t("imp.note")} ${i18n.t("imp.older")}`));
      passphrase = createUi2Field(doc, {
        label: i18n.t("security.passphraseLabel"),
        type: "password",
        hint: i18n.t("imp.passHint"),
        onInput: (value) => {
          const had = hasPassphrase;
          hasPassphrase = value.length > 0;
          if (had !== hasPassphrase) {
            const go = dialog.footer.querySelector<HTMLButtonElement>("[data-ui2-import-go]");
            if (go) go.disabled = !hasPassphrase;
          }
        },
      });
      passphrase.input.autocomplete = "current-password";
      passphrase.input.addEventListener("keydown", (event) => {
        if (event.key === "Enter" && hasPassphrase) {
          event.preventDefault();
          void startImport();
        }
      });
      body.append(passphrase.element);
      if (reviewError) body.append(note(i18n.t(reviewError), "error"));
    }
    const back = createUi2Button(doc, {
      label: i18n.t("dlg.back"),
      onClick: () => {
        generation += 1;
        step = "choose";
        clearPassphrase();
        render();
      },
    });
    const go = createUi2Button(doc, {
      label: i18n.t("imp.go"),
      variant: "primary",
      disabled: !ready || noChats || !hasPassphrase,
      onClick: () => { void startImport(); },
    });
    go.dataset.ui2ImportGo = "";
    footer.append(back, go);
  }

  function receiptLines(receipt: ImportReceipt): string[] {
    if (receipt.alreadyComplete) return [i18n.t("imp.r.already")];
    const lines = [countLabel(i18n, "imp.r.added", receipt.imported)];
    if (receipt.deduplicated > 0) lines.push(i18n.t("imp.r.dedup", { n: i18n.formatNumber(receipt.deduplicated) }));
    if (receipt.rawOnly > 0) lines.push(i18n.t("imp.r.rawOnly", { n: i18n.formatNumber(receipt.rawOnly) }));
    if (receipt.rejected > 0) lines.push(i18n.t("imp.r.rejected", { n: i18n.formatNumber(receipt.rejected) }));
    if (!receipt.indexSynced) lines.push(i18n.t("imp.r.search"));
    return lines;
  }

  function renderImport(body: HTMLElement, footer: HTMLElement): void {
    body.append(steps(3));
    if (run === "running" || run === "cancelling") {
      body.append(heading("imp.runT"));
      const status = para(i18n.t(run === "cancelling" ? "imp.stopping" : "imp.running"));
      status.setAttribute("role", "status");
      body.append(status, note(i18n.t("imp.runNote")));
      footer.append(createUi2Button(doc, {
        label: i18n.t("imp.stop"),
        disabled: run === "cancelling",
        onClick: () => { void cancelRun(); },
      }));
      return;
    }
    if (run === "failed") {
      body.append(heading(runError === "imp.err.cancelled" ? "imp.stoppedT" : "imp.failedT"));
      body.append(note(i18n.t(runError ?? "imp.err.generic"), runError === "imp.err.cancelled" ? "muted" : "error"));
      const again = runError && CHOOSE_AGAIN_ERRORS.has(runError)
        ? createUi2Button(doc, { label: i18n.t("imp.chooseAgain"), onClick: () => { const p = provider; resetAll(); provider = p; render(); } })
        : createUi2Button(doc, { label: i18n.t("dlg.back"), onClick: () => { run = null; step = "review"; void inspect(); } });
      footer.append(again, createUi2Button(doc, { label: i18n.t("imp.close"), variant: "primary", onClick: () => dialog.close() }));
      return;
    }
    body.append(heading("imp.doneT"));
    const list = doc.createElement("div");
    list.className = "ui2-stack ui2-imp-results";
    for (const outcome of outcomes) {
      const part = doc.createElement("div");
      part.className = "ui2-imp-result";
      if (outcomes.length > 1) {
        const name = doc.createElement("p");
        name.className = "ui2-imp-text ui2-imp-strong";
        name.textContent = outcome.label;
        part.append(name);
      }
      if (outcome.receipt) {
        for (const line of receiptLines(outcome.receipt)) part.append(para(line));
      } else {
        part.append(note(i18n.t(outcome.errorKey ?? "imp.err.generic"), "error"));
      }
      list.append(part);
    }
    body.append(list);
    footer.append(createUi2Button(doc, { label: i18n.t("imp.close"), variant: "primary", onClick: () => dialog.close() }));
  }

  function render(): void {
    if (!alive) return;
    const title = dialog.dialog.querySelector(".ui2-dialog-head h2");
    if (title) title.textContent = i18n.t("imp.title");
    const closeButton = dialog.dialog.querySelector<HTMLButtonElement>(".ui2-dialog-head button");
    if (closeButton) {
      const closeText = i18n.t("action.close");
      closeButton.setAttribute("aria-label", closeText);
      const span = closeButton.querySelector("span");
      if (span) span.textContent = closeText;
    }
    const focusedKey = doc.activeElement instanceof doc.defaultView!.HTMLElement && dialog.dialog.contains(doc.activeElement)
      ? doc.activeElement.dataset.ui2ImportKind ?? null
      : null;
    // Passphrase never survives a repaint: the field is rebuilt empty.
    passphrase = null;
    hasPassphrase = false;
    const body = doc.createElement("div");
    body.className = "ui2-stack";
    const footer = doc.createElement("div");
    if (step === "choose") renderChoose(body, footer);
    else if (step === "review") renderReview(body, footer);
    else renderImport(body, footer);
    dialog.body.replaceChildren(...body.childNodes);
    dialog.footer.replaceChildren(...footer.childNodes);
    if (focusedKey) dialog.body.querySelector<HTMLButtonElement>(`[data-ui2-import-kind="${focusedKey}"]`)?.focus();
  }

  return {
    open(opener) {
      if (!alive) return;
      render();
      dialog.open(opener ?? null);
    },
    isOpen: () => dialog.isOpen(),
    rebuild() {
      if (dialog.isOpen()) render();
    },
    destroy() {
      alive = false;
      generation += 1;
      clearPassphrase();
      dialog.destroy();
    },
  };
}
