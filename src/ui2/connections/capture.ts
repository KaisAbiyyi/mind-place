import type { SetupInfo } from "../../contracts.js";
import type { Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2InlineConfirm,
  createUi2ListCard,
  createUi2ListRow,
  createUi2SettingsCard,
  createUi2Tag,
} from "../ui-kit/primitives.js";
import type { ConnectionsSection } from "./section.js";

const BROWSERS = ["chrome", "edge", "brave"] as const;
type BrowserId = (typeof BROWSERS)[number];

const BROWSER_LABEL: Record<BrowserId, Ui2TranslationKey> = {
  chrome: "conn.browser.chrome",
  edge: "conn.browser.edge",
  brave: "conn.browser.brave",
};

/** Chrome and Brave read the same Windows registration, so they always switch together. */
const SHARED_CONNECTION: ReadonlySet<BrowserId> = new Set(["chrome", "brave"]);

/** One fixed sentence per stable code. Trying again only helps where the sentence says so. */
const REGISTER_ERRORS: ReadonlyArray<readonly [RegExp, Ui2TranslationKey]> = [
  [/\bMP_BROWSER_OTHER_INSTALL\b/, "conn.regErr.other"],
  [/\bMP_BROWSER_CHANGED\b/, "conn.regErr.changed"],
  [/\bMP_BROWSER_MACHINE_CONFLICT\b/, "conn.regErr.machine"],
  [/\bMP_BROWSER_(?:UNKNOWN_ENTRY|UNEXPECTED_FILE)\b/, "conn.regErr.unknown"],
  [/\bMP_BROWSER_HOST_MISSING\b/, "conn.regErr.incomplete"],
];

function registerErrorKey(error: unknown): Ui2TranslationKey {
  const reason = error instanceof Error ? error.message : String(error ?? "");
  return REGISTER_ERRORS.find(([pattern]) => pattern.test(reason))?.[1] ?? "conn.registerError";
}

const PROVIDERS: ReadonlyArray<{ nameKey: Ui2TranslationKey; descKey: Ui2TranslationKey }> = [
  { nameKey: "grants.provider.chatgpt", descKey: "conn.p.chatgpt" },
  { nameKey: "grants.provider.claude", descKey: "conn.p.claude" },
  { nameKey: "grants.provider.gemini", descKey: "conn.p.gemini" },
];

export interface CaptureDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
}

/**
 * Connections > Save chats from your browser, and Saving options. No status is
 * shown that Mind Place cannot verify: a provider row says what it can do, and
 * a browser is "Registered" only when the native setup reports it. A browser
 * connected to another Mind Place says so and is switched only through its own
 * two-step control, never by Register. Automatic
 * save is set inside the browser extension (opt-in, loaded messages only,
 * never scrolls), so this page explains it and does not offer a switch.
 */
export function createCaptureSection(deps: CaptureDeps): ConnectionsSection {
  const { doc, i18n, invoke } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack";

  let alive = true;
  let registered: ReadonlySet<string> | null = null;
  let otherInstalls: ReadonlyMap<string, string> = new Map();
  let setupState: "loading" | "ready" | "error" = "loading";
  const working = new Set<BrowserId>();
  let errorKey: Ui2TranslationKey | null = null;

  function accept(info: SetupInfo): void {
    registered = new Set(info.registered_browsers);
    otherInstalls = new Map((info.other_installs ?? []).map((item) => [item.browser, item.token]));
  }

  function heading(key: Ui2TranslationKey): HTMLElement {
    const h = doc.createElement("h3");
    h.className = "ui2-h3";
    h.textContent = i18n.t(key);
    return h;
  }

  /** Connected to another Mind Place: say so, and offer the two-step switch. */
  function otherInstallRow(id: BrowserId, browser: string, token: string): HTMLElement {
    const control = createUi2InlineConfirm(doc, {
      triggerLabel: i18n.t("conn.switch"),
      question: i18n.t(SHARED_CONNECTION.has(id) ? "conn.switchSharedQuestion" : "conn.switchQuestion", { browser }),
      confirmLabel: i18n.t("conn.switch"),
      cancelLabel: i18n.t("action.cancel"),
      onConfirm: () => void change(id, "replace_extension_registration", { browser: id, token }),
    });
    const trigger = control.element.querySelector("button");
    if (trigger) {
      trigger.disabled = working.has(id);
      trigger.setAttribute("aria-label", i18n.t("conn.switchBrowser", { browser }));
    }
    const row = createUi2ListRow(doc, {
      title: browser,
      meta: i18n.t("conn.otherInstall"),
      tag: { label: i18n.t("conn.otherInstallTag"), tone: "warn" },
      trailing: control.element,
    });
    row.classList.add("ui2-conn-app");
    row.dataset.ui2OtherInstall = id;
    return row;
  }

  function browserRows(): HTMLElement {
    if (setupState === "error") {
      return createUi2Banner(doc, {
        tone: "danger",
        title: i18n.t("conn.setupErrorTitle"),
        message: i18n.t("conn.setupErrorBody"),
        actionLabel: i18n.t("action.retry"),
        onAction: () => void loadSetup(),
      });
    }
    return createUi2ListCard(
      doc,
      BROWSERS.map((id) => {
        const browserName = i18n.t(BROWSER_LABEL[id]);
        const isRegistered = registered?.has(id) === true;
        const token = otherInstalls.get(id);
        if (setupState === "ready" && !isRegistered && token !== undefined) return otherInstallRow(id, browserName, token);
        const trailing =
          setupState === "loading" || registered === null || isRegistered
            ? undefined
            : createUi2Button(doc, {
                label: i18n.t("conn.register"),
                ariaLabel: i18n.t("conn.registerBrowser", { browser: browserName }),
                variant: "secondary",
                size: "sm",
                disabled: working.has(id),
                onClick: () => void change(id, "register_extension", { browser: id }),
              });
        return createUi2ListRow(doc, {
          title: browserName,
          ...(isRegistered ? { tag: { label: i18n.t("conn.registered"), tone: "ok" as const } } : {}),
          ...(trailing ? { trailing } : {}),
        });
      }),
    );
  }

  function render(): void {
    if (!alive) return;
    const parts: HTMLElement[] = [];
    const problem: HTMLElement[] = [];
    if (errorKey) {
      // One sentence that says what to do, next to the button that was pressed.
      const banner = createUi2Banner(doc, { tone: "danger", title: i18n.t(errorKey), message: "" });
      banner.querySelector(".ui2-banner-text")?.remove();
      problem.push(banner);
    }
    const browsersHeading = heading("conn.browsers");
    browsersHeading.tabIndex = -1;
    browsersHeading.dataset.ui2Control = "browsers";
    parts.push(
      heading("conn.saveH"),
      createUi2ListCard(
        doc,
        PROVIDERS.map((provider) =>
          createUi2ListRow(doc, { title: i18n.t(provider.nameKey), meta: i18n.t(provider.descKey) }),
        ),
      ),
      createUi2SettingsCard(doc, {
        title: i18n.t("conn.optH"),
        rows: [
          {
            title: i18n.t("conn.auto"),
            description: i18n.t("conn.autoV"),
            control: createUi2Tag(doc, { label: i18n.t("conn.autoWhere") }),
          },
          {
            title: i18n.t("conn.manual"),
            description: i18n.t("conn.manualV"),
            control: doc.createElement("span"),
          },
        ],
      }),
      browsersHeading,
      ...problem,
      browserRows(),
    );
    root.replaceChildren(...parts);
  }

  async function loadSetup(): Promise<void> {
    setupState = "loading";
    render();
    try {
      const info = await invoke<SetupInfo>("get_setup");
      if (!alive) return;
      accept(info);
      setupState = "ready";
    } catch {
      if (!alive) return;
      setupState = "error";
    }
    render();
  }

  async function change(browser: BrowserId, command: string, args: Record<string, unknown>): Promise<void> {
    working.add(browser);
    errorKey = null;
    render();
    let recheck = false;
    try {
      const info = await invoke<SetupInfo>(command, args);
      if (!alive) return;
      accept(info);
    } catch (error) {
      if (!alive) return;
      errorKey = registerErrorKey(error);
      // The rows no longer match what is registered; read them again.
      recheck = errorKey === "conn.regErr.other" || errorKey === "conn.regErr.changed";
    }
    working.delete(browser);
    if (recheck) await loadSetup();
    else render();
    // The button that was pressed is gone after the repaint.
    if (alive && (doc.activeElement === doc.body || doc.activeElement === null)) {
      root.querySelector<HTMLElement>('[data-ui2-control="browsers"]')?.focus();
    }
  }

  render();
  void loadSetup();

  return {
    element: root,
    rebuild: render,
    destroy() {
      alive = false;
      root.replaceChildren();
    },
  };
}
