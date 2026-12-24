import type { Invoke } from "../../reader.js";
import { createI18nController, type Ui2I18nController, type Ui2TestLocale, type Ui2TranslationKey } from "../i18n/index.js";
import {
  createUi2Breadcrumb, createUi2Button, createUi2EmptyState,
  createUi2Icon, createUi2Segmented, ensureUi2IconSprite,
} from "../ui-kit/index.js";
import { UI2_SHELL_DESTINATIONS, readUi2Hash, ui2HashForPath, resolveUi2Route, type Ui2ResolvedRoute } from "./routes.js";
import type { Ui2OpenRequest, Ui2PageDetail, Ui2PageHandle, Ui2PageMap } from "./page.js";
import { createUi2SignInToast, type Ui2SignInToastHandle } from "./sign-in-toast.js";
import { createUi2Preferences, type Ui2PreferencesController } from "./preferences.js";
import { createUi2GlobalSearch } from "../search/global-search.js";

export interface Ui2ShellOptions {
  onLock(): void | Promise<void>;
  i18n?: Ui2I18nController;
  /** Pages that replace the "not ready" placeholder for a destination's root path. */
  pages?: Ui2PageMap;
  /**
   * Epoch-fenced native call used only to ask whether a remote sign-in waits.
   * When given, a toast on every page announces it and opens Connections.
   */
  watchSignIns?: Invoke;
  /** Appearance and map-name choices; created from local storage when absent. */
  preferences?: Ui2PreferencesController;
  /** Epoch-fenced native call for the top bar's Search. Without it only Go to is offered. */
  search?: Invoke;
  /** Search typing delay; tests pass 0. */
  searchDebounceMs?: number;
  /** Sign-in watch interval; tests pass a short one. */
  signInWatchMs?: number;
}

export interface Ui2ShellHandle {
  readonly i18n: Ui2I18nController;
  getRoute(): Ui2ResolvedRoute;
  navigate(path: string, open?: Ui2OpenRequest): void;
  destroy(): void;
}

/** Both initiation and completion must belong to the same native unlock epoch. */
export function fenceUi2EpochInvoke(invoke: Invoke, isCurrent: () => boolean): Invoke {
  return async <T>(command: string, args?: Record<string, unknown>): Promise<T> => {
    if (!isCurrent()) throw new Error("MP_UI_SESSION_EXPIRED");
    const result = await invoke<T>(command, args);
    if (!isCurrent()) throw new Error("MP_UI_SESSION_EXPIRED");
    return result;
  };
}

export function mountUi2Shell(root: HTMLElement, options: Ui2ShellOptions): Ui2ShellHandle {
  const doc = root.ownerDocument;
  const win = doc.defaultView ?? (() => { throw new Error("MP_UI2_DOCUMENT_WINDOW_MISSING"); })();
  ensureUi2IconSprite(doc);
  const previousDocumentLanguage = doc.documentElement.lang;
  let storage: Storage | undefined;
  try { storage = win.localStorage; } catch { storage = undefined; }
  const i18n = options.i18n ?? createI18nController({ storage });
  const preferences = options.preferences ?? createUi2Preferences({ storage });
  // Applied while the shell lives; the previous attributes come back on Lock.
  const detachAppearance = preferences.attach(doc.documentElement);
  /** Destination labels; the map page carries the name chosen in Settings. */
  const navLabel = (key: Ui2TranslationKey): string => key === "nav.constellation" ? preferences.get().mapName : i18n.t(key);
  const requestLock = (): void => { if (!disposed) void options.onLock(); };
  const shell = doc.createElement("div");
  shell.className = "ui2-root ui2-shell";
  const routeAtMount = readUi2Hash(win.location.hash);
  let route = routeAtMount;
  let collapsed = false;
  let mobileOpen = false;
  let disposed = false;
  // At most one live page: the one for the destination the owner is on.
  // Leaving the destination destroys it, so secrets a page holds never outlive it.
  let livePage: { destination: string; handle: Ui2PageHandle } | undefined;
  let signInToast: Ui2SignInToastHandle | undefined;
  /** The record the next page opens; taken once when that page is created. */
  let openRequest: Ui2OpenRequest | undefined;
  // The open record of the live page (a chat, for example), if the page set one.
  let pageDetail: Ui2PageDetail | null = null;

  function destroyLivePage(): void {
    pageDetail = null;
    livePage?.handle.destroy();
    livePage = undefined;
  }

  function setPageDetail(detail: Ui2PageDetail | null): void {
    if (disposed || !livePage) return;
    pageDetail = detail;
    render();
  }

  function pageForRoute(): Ui2PageHandle | undefined {
    const factory = route.recognized ? options.pages?.[route.destination] : undefined;
    const root = UI2_SHELL_DESTINATIONS.find((item) => item.destination === route.destination);
    if (!factory || !root || route.path !== root.path) {
      destroyLivePage();
      return undefined;
    }
    if (livePage && livePage.destination !== route.destination) destroyLivePage();
    if (!livePage) {
      const open = openRequest;
      openRequest = undefined;
      livePage = {
        destination: route.destination,
        handle: factory({ doc, i18n, setDetail: setPageDetail, navigate, preferences, lock: requestLock, ...(open ? { open } : {}) }),
      };
    }
    return livePage.handle;
  }

  const isNarrow = () => win.matchMedia?.("(max-width: 780px)").matches ?? false;

  function focusAfterRender(selector: string): void {
    shell.querySelector<HTMLElement>(selector)?.focus();
  }

  // Transformed-off-screen drawers remain tabbable unless explicitly inert.
  function syncNavigationAccessibility(): void {
    const sidebar = shell.querySelector<HTMLElement>(".ui2-shell-sidebar");
    const closedDrawer = isNarrow() && !mobileOpen;
    if (sidebar) {
      sidebar.inert = closedDrawer;
      if (closedDrawer) sidebar.setAttribute("aria-hidden", "true");
      else sidebar.removeAttribute("aria-hidden");
    }
    shell.querySelector<HTMLButtonElement>('[data-ui2-control="sidebar"]')
      ?.setAttribute("aria-expanded", String(isNarrow() ? mobileOpen : !collapsed));
  }

  function closeMobileNavigation(restoreFocus: boolean): void {
    if (!mobileOpen) return;
    mobileOpen = false;
    shell.dataset.mobileOpen = "false";
    const toggle = shell.querySelector<HTMLButtonElement>('[data-ui2-control="sidebar"]');
    toggle?.setAttribute("aria-expanded", "false");
    const scrim = shell.querySelector<HTMLElement>(".ui2-shell-scrim");
    if (scrim) scrim.hidden = true;
    syncNavigationAccessibility();
    if (restoreFocus) toggle?.focus();
  }

  function navigate(path: string, open?: Ui2OpenRequest): void {
    if (disposed) return;
    const next = resolveUi2Route(path);
    if (!next.recognized) return;
    // Choosing the destination you are already on, while one of its records is
    // open, returns to the destination's own page.
    if (open) {
      // A chosen record always gets a fresh page, also on its own destination.
      destroyLivePage();
      openRequest = open;
    } else if (pageDetail && next.path === route.path) {
      pageDetail.onBack();
      return;
    }
    route = next;
    const hash = ui2HashForPath(next.path);
    if (win.location.hash !== hash) win.location.hash = hash;
    mobileOpen = false;
    render("heading");
  }

  const onHashChange = () => {
    if (disposed) return;
    const next = readUi2Hash(win.location.hash);
    if (route.path === next.path && route.recognized === next.recognized) return;
    route = next;
    mobileOpen = false;
    render("heading");
  };

  const onResize = () => {
    if (disposed) return;
    if (!isNarrow()) {
      mobileOpen = false;
      shell.dataset.mobileOpen = "false";
      const scrim = shell.querySelector<HTMLElement>(".ui2-shell-scrim");
      if (scrim) scrim.hidden = true;
    }
    syncNavigationAccessibility();
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (disposed) return;
    if ((event.ctrlKey || event.metaKey) && !event.altKey && event.key.toLowerCase() === "k") {
      event.preventDefault();
      openSearch();
      return;
    }
    if (event.key === "Escape" && mobileOpen) {
      event.preventDefault();
      closeMobileNavigation(true);
      return;
    }
    const nav = (event.target as Element | null)?.closest?.(".ui2-shell-navigation");
    if (!nav) return;
    const buttons = Array.from(nav.querySelectorAll<HTMLButtonElement>("button:not(:disabled)"));
    const index = buttons.indexOf(event.target as HTMLButtonElement);
    if (index < 0) return;
    let next = index;
    if (event.key === "ArrowDown") next = (index + 1) % buttons.length;
    else if (event.key === "ArrowUp") next = (index + buttons.length - 1) % buttons.length;
    else if (event.key === "Home") next = 0;
    else if (event.key === "End") next = buttons.length - 1;
    else if (event.key === "Tab" && mobileOpen && isNarrow()) {
      // The drawer is modal on narrow windows; cycle keyboard focus inside.
      if (event.shiftKey && index === 0) next = buttons.length - 1;
      else if (!event.shiftKey && index === buttons.length - 1) next = 0;
      else return;
    } else return;
    event.preventDefault();
    buttons[next]?.focus();
  };

  function openSearch(): void {
    if (disposed || globalSearch.isOpen()) return;
    closeMobileNavigation(false);
    const trigger = shell.querySelector<HTMLButtonElement>('[data-ui2-control="search"]') ?? null;
    globalSearch.open(trigger);
  }

  function render(focus: "none" | "heading" | "language" = "none"): void {
    if (disposed) return;
    // A page change under an open Search closes it; its query stays for next time.
    if (globalSearch.isOpen()) globalSearch.close();
    const activeControl = (doc.activeElement as HTMLElement | null)?.getAttribute("data-ui2-control");
    shell.replaceChildren();
    doc.documentElement.lang = i18n.getLocale() === "id" ? "id" : "en";
    shell.dataset.collapsed = String(collapsed);
    shell.dataset.mobileOpen = String(mobileOpen);
    shell.dataset.activeRoute = route.destination;

    const skip = doc.createElement("a");
    skip.href = "#ui2-main";
    skip.className = "ui2-shell-skip";
    skip.textContent = i18n.t("app.skipToMain");
    skip.addEventListener("click", (event) => {
      event.preventDefault();
      focusAfterRender("#ui2-main");
    });

    const aside = doc.createElement("aside");
    aside.className = "ui2-shell-sidebar";
    aside.setAttribute("aria-label", i18n.t("shell.navAria"));
    const brand = doc.createElement("div");
    brand.className = "ui2-shell-brand";
    brand.setAttribute("aria-label", i18n.t("app.name"));
    const logo = doc.createElement("span");
    logo.className = "ui2-shell-mark";
    logo.setAttribute("aria-hidden", "true");
    logo.textContent = "m";
    brand.append(logo);
    aside.append(brand);

    const nav = doc.createElement("nav");
    nav.className = "ui2-shell-navigation";
    nav.setAttribute("aria-label", i18n.t("shell.navAria"));
    for (const item of UI2_SHELL_DESTINATIONS) {
      const button = doc.createElement("button");
      button.type = "button";
      button.className = "ui2-shell-nav-button";
      button.dataset.ui2Route = item.path;
      button.setAttribute("aria-label", navLabel(item.labelKey));
      button.title = navLabel(item.labelKey);
      if (item.destination === route.destination) button.setAttribute("aria-current", "page");
      button.append(createUi2Icon(doc, item.icon, 18));
      const label = doc.createElement("span");
      label.className = "ui2-shell-nav-label";
      label.textContent = navLabel(item.labelKey);
      button.append(label);
      button.addEventListener("click", () => navigate(item.path));
      nav.append(button);
    }
    aside.append(nav);

    const scrim = doc.createElement("button");
    scrim.type = "button";
    scrim.className = "ui2-shell-scrim";
    scrim.setAttribute("aria-label", i18n.t("shell.closeSidebar"));
    scrim.hidden = !mobileOpen;
    scrim.addEventListener("click", () => closeMobileNavigation(true));

    const mainColumn = doc.createElement("div");
    mainColumn.className = "ui2-shell-main-column";
    const bar = doc.createElement("header");
    bar.className = "ui2-shell-topbar";

    const toggle = createUi2Button(doc, {
      label: i18n.t("top.toggleSidebar"), ariaLabel: i18n.t("top.toggleSidebar"),
      variant: "ghost", icon: "panel",
      onClick: () => {
        if (isNarrow()) {
          mobileOpen = !mobileOpen;
          shell.dataset.mobileOpen = String(mobileOpen);
          scrim.hidden = !mobileOpen;
          syncNavigationAccessibility();
          if (mobileOpen) focusAfterRender(".ui2-shell-nav-button");
          else toggle.focus();
        } else {
          collapsed = !collapsed;
          shell.dataset.collapsed = String(collapsed);
          syncNavigationAccessibility();
        }
      },
    });
    toggle.classList.add("ui2-shell-icon-button");
    toggle.dataset.ui2Control = "sidebar";
    toggle.setAttribute("aria-controls", "ui2-sidebar");
    toggle.setAttribute("aria-expanded", String(isNarrow() ? mobileOpen : !collapsed));
    aside.id = "ui2-sidebar";
    bar.append(toggle);

    // Resolve the page first: a page's open record (detail) changes both the
    // breadcrumb and who owns the heading.
    const page = pageForRoute();
    const detail = page ? pageDetail : null;
    const crumbSteps = route.breadcrumbs.map((step, index) => ({
      id: step.path,
      label: navLabel(step.labelKey),
      onClick: detail && index === route.breadcrumbs.length - 1
        ? () => detail.onBack()
        : () => navigate(step.path),
    }));
    if (detail) crumbSteps.push({ id: "detail", label: detail.title, onClick: () => detail.onBack() });
    const breadcrumb = createUi2Breadcrumb(doc, { ariaLabel: i18n.t("breadcrumb.ariaLabel"), items: crumbSteps });
    bar.append(breadcrumb);

    const search = createUi2Button(doc, {
      label: i18n.t("top.searchPlaceholder"), ariaLabel: i18n.t("top.searchPlaceholder"),
      variant: "secondary", icon: "search", onClick: openSearch,
    });
    search.classList.add("ui2-shell-search");
    search.dataset.ui2Control = "search";
    const shortcut = doc.createElement("kbd");
    shortcut.className = "ui2-shell-shortcut";
    shortcut.textContent = i18n.t("top.searchShortcut");
    search.append(shortcut);
    bar.append(search);

    const language = createUi2Segmented<Ui2TestLocale>(doc, {
      ariaLabel: i18n.t("top.languageLabel"),
      options: [
        { value: "en", label: i18n.t("lang.short.en") },
        { value: "id", label: i18n.t("lang.short.id") },
      ],
      value: i18n.getLocale(),
      onChange: (value) => i18n.setLocale(value),
    });
    language.classList.add("ui2-shell-language");
    language.dataset.ui2Control = "language";
    bar.append(language);

    const lock = createUi2Button(doc, {
      label: i18n.t("top.lock"), ariaLabel: i18n.t("top.lock"),
      variant: "ghost", icon: "lock", onClick: () => {
        lock.disabled = true;
        void options.onLock();
      },
    });
    lock.classList.add("ui2-shell-icon-button", "ui2-shell-lock");
    lock.dataset.ui2Control = "lock";
    bar.append(lock);
    mainColumn.append(bar);

    const main = doc.createElement("main");
    main.id = "ui2-main";
    main.className = "ui2-shell-view";
    main.tabIndex = -1;
    const header = doc.createElement("header");
    header.className = "ui2-header";
    const heading = doc.createElement("h1");
    heading.className = "ui2-h1";
    heading.tabIndex = -1;
    heading.dataset.ui2Control = "heading";
    const last = route.breadcrumbs[route.breadcrumbs.length - 1];
    heading.textContent = route.recognized ? navLabel(last.labelKey) : i18n.t("shell.invalidTitle");
    header.append(heading);
    if (page && detail) {
      // An open record (a chat): the page renders its own heading and actions.
      main.append(page.element);
    } else if (page) {
      // The page owns everything below the heading, including its lead.
      main.append(header, page.element);
    } else {
      const lead = doc.createElement("p");
      lead.className = "ui2-lead";
      lead.textContent = i18n.t("shell.previewLead");
      header.append(lead);
      const placeholder = createUi2EmptyState(doc, {
        icon: "info", title: route.recognized ? i18n.t("shell.previewTitle") : i18n.t("shell.invalidTitle"),
        body: route.recognized ? i18n.t("shell.previewBody") : i18n.t("shell.invalidBody"),
      });
      placeholder.classList.add("ui2-shell-placeholder");
      main.append(header, placeholder);
    }
    mainColumn.append(main);
    shell.append(skip, aside, scrim, mainColumn);
    syncNavigationAccessibility();

    globalSearch.rebuild();
    shell.append(globalSearch.backdrop);
    if (signInToast) {
      // Connections shows waiting sign-ins in place and polls itself.
      signInToast.setSuppressed(route.destination === "connections");
      signInToast.repaint();
      shell.append(signInToast.element, signInToast.live);
    }
    if (focus === "heading") {
      if (page && detail) main.focus();
      else heading.focus();
    } else if (focus === "language" || activeControl === "language") {
      focusAfterRender('[data-ui2-seg-value="' + i18n.getLocale() + '"]');
    }
  }

  const globalSearch = createUi2GlobalSearch({
    doc,
    i18n,
    ...(options.search ? { invoke: options.search } : {}),
    ...(options.searchDebounceMs !== undefined ? { debounceMs: options.searchDebounceMs } : {}),
    navigate,
    mapLabel: () => preferences.get().mapName,
  });
  const unsubscribe = i18n.subscribe(() => render("language"));
  const unsubscribePreferences = preferences.subscribe(() => render("none"));
  doc.addEventListener("keydown", onKeyDown);
  win.addEventListener("hashchange", onHashChange);
  win.addEventListener("resize", onResize);
  root.replaceChildren(shell);
  if (options.watchSignIns) {
    signInToast = createUi2SignInToast({
      doc,
      i18n,
      invoke: options.watchSignIns,
      ...(options.signInWatchMs ? { intervalMs: options.signInWatchMs } : {}),
      onReview: () => {
        // An open search dialog must not stay over the page the toast opens.
        if (globalSearch.isOpen()) globalSearch.close();
        navigate("/connections");
      },
    });
  }
  render();

  return {
    i18n,
    getRoute: () => route,
    navigate,
    destroy() {
      if (disposed) return;
      disposed = true;
      unsubscribe();
      unsubscribePreferences();
      detachAppearance();
      doc.removeEventListener("keydown", onKeyDown);
      win.removeEventListener("hashchange", onHashChange);
      win.removeEventListener("resize", onResize);
      globalSearch.destroy();
      signInToast?.destroy();
      signInToast = undefined;
      destroyLivePage();
      shell.remove();
      doc.documentElement.lang = previousDocumentLanguage;
    },
  };
}
