import type { Invoke } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import { createUi2Icon } from "../ui-kit/index.js";

/** How often the shell asks whether a remote sign-in waits for the owner. */
export const UI2_SIGN_IN_WATCH_MS = 2000;

export interface Ui2SignInToastOptions {
  doc: Document;
  i18n: Ui2I18nController;
  /** Epoch-fenced native call; after Lock every call fails and the toast hides. */
  invoke: Invoke;
  /** Opens Connections, where the owner allows or refuses the sign-in. */
  onReview(): void;
  intervalMs?: number;
}

export interface Ui2SignInToastHandle {
  readonly element: HTMLButtonElement;
  /** Polite live region; the shell keeps it in the page next to the toast. */
  readonly live: HTMLElement;
  /** Repaint the text after a language change. */
  repaint(): void;
  /** One status check now (tests and the first paint use this). */
  refresh(): Promise<void>;
  /**
   * While on Connections the page shows waiting sign-ins itself and polls on
   * its own, so the toast hides and stops asking; leaving resumes it.
   */
  setSuppressed(suppressed: boolean): void;
  destroy(): void;
}

interface Waiting {
  count: number;
  /** Name the owner gave the app; only used when exactly one sign-in waits. */
  app: string | null;
}

/**
 * A floating toast on every page while a remote app (Claude, Gemini) waits for
 * the owner's Allow (MP-ADR-018 T13). It only announces; allowing happens on
 * Connections. Uses the guide's toast placement (fixed, bottom centre) and
 * stays while something waits instead of fading out. Shows no identifiers.
 */
export function createUi2SignInToast(options: Ui2SignInToastOptions): Ui2SignInToastHandle {
  const { doc, i18n, invoke } = options;
  const win = doc.defaultView;
  const el = doc.createElement("button");
  el.type = "button";
  el.className = "ui2-toast ui2-toast-floating";
  el.dataset.ui2Toast = "sign-in";
  el.hidden = true;
  const text = doc.createElement("span");
  // Explicit separator so the text reads "... allow it · Review", not "allow itReview".
  const separator = doc.createElement("span");
  separator.setAttribute("aria-hidden", "true");
  const action = doc.createElement("span");
  action.className = "ui2-toast-action";
  el.append(createUi2Icon(doc, "info", 16), text, separator, action);
  el.addEventListener("click", () => options.onReview());

  // A separate live region keeps the announcement polite without making the
  // button itself a status element.
  const live = doc.createElement("span");
  live.className = "ui2-visually-hidden";
  live.setAttribute("role", "status");
  live.setAttribute("aria-live", "polite");

  let waiting: Waiting = { count: 0, app: null };
  let alive = true;
  let inFlight = false;
  let timer: number | undefined;
  let suppressed = false;
  const intervalMs = options.intervalMs ?? UI2_SIGN_IN_WATCH_MS;

  function startTimer(): void {
    if (win && timer === undefined) timer = win.setInterval(() => void refresh(), intervalMs);
  }

  function stopTimer(): void {
    if (timer !== undefined) win?.clearInterval(timer);
    timer = undefined;
  }

  function message(): string {
    return waiting.count === 1 && waiting.app
      ? i18n.t("conn.remote.bannerOne", { app: waiting.app })
      : i18n.t("conn.remote.bannerMany", { n: waiting.count });
  }

  function repaint(): void {
    el.hidden = suppressed || waiting.count === 0;
    if (waiting.count === 0) {
      text.textContent = "";
      separator.textContent = "";
      action.textContent = "";
      el.removeAttribute("aria-label");
      return;
    }
    text.textContent = message();
    separator.textContent = " · ";
    action.textContent = i18n.t("conn.remote.review");
    el.setAttribute("aria-label", message() + ". " + i18n.t("conn.remote.bannerV"));
  }

  function apply(next: Waiting): void {
    const changed = next.count !== waiting.count || next.app !== waiting.app;
    waiting = next;
    if (!changed) return;
    repaint();
    live.textContent = next.count > 0 && !suppressed ? message() : "";
  }

  /**
   * MP-R1-WP09: hand the Windows notification its words in the current
   * language. The title keeps its {app} placeholder; the desktop side fills
   * in only the name the owner gave the app (no ids, addresses or tokens).
   */
  function pushNoticeText(): void {
    try {
      void Promise.resolve(
        invoke("set_sign_in_notice_text", {
          text: {
            title: i18n.t("conn.remote.bannerOne"),
            body: i18n.t("conn.remote.bannerV"),
            allow: i18n.t("conn.remote.allow"),
            deny: i18n.t("conn.remote.deny"),
          },
        })
      ).catch(() => undefined);
    } catch {
      // Not available (tests, older desktop build): the in-app toast still works.
    }
  }

  async function refresh(): Promise<void> {
    if (!alive || inFlight || suppressed) return;
    inFlight = true;
    try {
      const status = await invoke<{ running?: unknown; waiting?: unknown } | null>("get_cloud_gateway_status");
      const count = status && status.running === true ? Number(status.waiting) || 0 : 0;
      let app: string | null = null;
      if (count === 1) {
        const list = await invoke<Array<{ client_name?: unknown }> | null>("list_cloud_sign_ins");
        const name = list?.[0]?.client_name;
        app = typeof name === "string" && name.trim() ? name.trim() : null;
      }
      if (alive) apply({ count, app });
    } catch {
      // Locked, stopped or not available: nothing is announced.
      if (alive) apply({ count: 0, app: null });
    } finally {
      inFlight = false;
    }
  }

  startTimer();
  pushNoticeText();
  void refresh();

  return {
    element: el,
    live,
    repaint() {
      repaint();
      pushNoticeText();
    },
    refresh,
    setSuppressed(next: boolean) {
      if (!alive || next === suppressed) return;
      suppressed = next;
      if (suppressed) {
        stopTimer();
        live.textContent = "";
        repaint();
        return;
      }
      repaint();
      startTimer();
      void refresh();
    },
    destroy() {
      alive = false;
      stopTimer();
      waiting = { count: 0, app: null };
      el.remove();
      live.remove();
    },
  };
}
