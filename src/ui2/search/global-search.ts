import type { Invoke } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import type { Ui2Navigate, Ui2OpenRequest } from "../shell/page.js";
import { UI2_SHELL_DESTINATIONS } from "../shell/routes.js";
import { createUi2ChipGroup, createUi2Dialog, type Ui2DialogHandle } from "../ui-kit/index.js";
import { MAX_QUERY_CHARS, chatRows, fileRows, mapRows, memoryRows, type SearchGroup, type SearchRow } from "./types.js";

export interface Ui2GlobalSearchDeps {
  doc: Document;
  i18n: Ui2I18nController;
  /** Epoch-fenced native call. Without it only the Go to group is offered. */
  invoke?: Invoke;
  /** Goes to a destination by its static path; a chosen record is handed over in memory, never in the URL. */
  navigate: Ui2Navigate;
  /** The map page's display name (the shell decides it). */
  mapLabel?: () => string;
  debounceMs?: number;
}

export interface Ui2GlobalSearchHandle {
  readonly backdrop: HTMLDivElement;
  open(opener?: HTMLElement | null): void;
  close(): void;
  isOpen(): boolean;
  /** Repaints text after a language change; keeps the query and scope. */
  rebuild(): void;
  destroy(): void;
}

type Scope = "all" | SearchGroup;
type GroupResult = { state: "ready"; rows: SearchRow[] } | { state: "failed" };

interface Option {
  title: string;
  meta: string;
  path: string;
  open?: Ui2OpenRequest;
}

/** Backend caps for curated memory (128) and map (64) find text. */
const MAX_MEM_QUERY_CHARS = 128;
const MAX_MAP_FIND_CHARS = 64;
const RESULT_LIMIT = 20;
const ORDER: readonly SearchGroup[] = ["mem", "chats", "map", "files"];
const GROUP_PATH: Record<SearchGroup, string> = { mem: "/memory", chats: "/archive", map: "/constellation", files: "/sources" };

/** Shared files have no page of their own, so they open Sources. */
const GROUP_KIND: Partial<Record<SearchGroup, Ui2OpenRequest["kind"]>> = { mem: "memory", chats: "chat", map: "map" };

let listCounter = 0;

/**
 * MP-UI2-11: the top bar's Search (`Ctrl+K`). One field, scope chips, grouped
 * results (Memory first, Go to last). The field is a combobox over a single
 * listbox: ↓/↑ move, Enter opens, Esc closes; Tab stays in the dialog. Every
 * call is the shell's epoch-fenced invoke, and an answer for an older query, a
 * closed dialog or a destroyed shell is dropped.
 */
export function createUi2GlobalSearch(deps: Ui2GlobalSearchDeps): Ui2GlobalSearchHandle {
  const { doc, i18n } = deps;
  const debounceMs = deps.debounceMs ?? 200;
  const listId = `ui2-search-results-${++listCounter}`;
  let alive = true;
  let query = "";
  let scope: Scope = "all";
  let token = 0;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let searching = false;
  let results: Partial<Record<SearchGroup, GroupResult>> = {};
  let resultsFor = "";
  let options: Option[] = [];
  let active = -1;

  const dialog: Ui2DialogHandle = createUi2Dialog(doc, {
    title: i18n.t("shell.searchTitle"),
    closeLabel: i18n.t("action.close"),
    onClose: () => { token += 1; clearTimer(); searching = false; },
  });
  dialog.dialog.classList.add("ui2-search-dialog");
  dialog.dialog.dataset.ui2Dialog = "search";

  const input = doc.createElement("input");
  input.type = "search";
  input.className = "ui2-input";
  input.maxLength = MAX_QUERY_CHARS;
  input.autocomplete = "off";
  input.spellcheck = false;
  input.dataset.ui2Control = "search-query";
  input.setAttribute("role", "combobox");
  input.setAttribute("aria-autocomplete", "list");
  input.setAttribute("aria-controls", listId);
  input.setAttribute("aria-expanded", "true");

  const chipsHost = doc.createElement("div");
  const status = doc.createElement("p");
  status.className = "ui2-search-status";
  status.setAttribute("role", "status");
  status.setAttribute("aria-live", "polite");
  const list = doc.createElement("div");
  list.id = listId;
  list.className = "ui2-search-results";
  list.setAttribute("role", "listbox");
  dialog.body.append(input, chipsHost, status, list);
  dialog.footer.remove();

  const mapLabel = () => deps.mapLabel?.() ?? i18n.t("nav.constellation");
  const groupLabel = (group: SearchGroup | "goto"): string =>
    group === "mem" ? i18n.t("q.mem")
      : group === "chats" ? i18n.t("q.chats")
        : group === "map" ? mapLabel()
          : group === "files" ? i18n.t("q.files")
            : i18n.t("q.goto");

  function clearTimer(): void {
    if (timer !== undefined) clearTimeout(timer);
    timer = undefined;
  }

  function paintChips(): void {
    const scopes: Scope[] = ["all", ...ORDER];
    const group = createUi2ChipGroup(doc, {
      ariaLabel: i18n.t("q.scopeAria"),
      items: scopes.map((id) => ({ id, label: id === "all" ? i18n.t("q.all") : groupLabel(id) })),
      activeId: scope,
      onChange: (id) => {
        scope = id as Scope;
        paintResults();
        if (query.trim() && resultsFor !== key()) schedule(0);
      },
    });
    group.dataset.ui2Control = "search-scope";
    chipsHost.replaceChildren(group);
  }

  function key(): string {
    return `${scope}\u0000${query.trim()}`;
  }

  function gotoOptions(): Option[] {
    if (scope !== "all") return [];
    const needle = query.trim().toLowerCase();
    return UI2_SHELL_DESTINATIONS.map((entry) => ({
      title: entry.destination === "constellation" ? mapLabel() : i18n.t(entry.labelKey),
      meta: "",
      path: entry.path,
    })).filter((entry) => !needle || entry.title.toLowerCase().includes(needle));
  }

  function setActive(index: number): void {
    active = options.length === 0 ? -1 : Math.max(0, Math.min(index, options.length - 1));
    for (const [n, el] of list.querySelectorAll<HTMLElement>("[role=option]").entries()) {
      const selected = n === active;
      el.setAttribute("aria-selected", String(selected));
      if (selected) el.scrollIntoView?.({ block: "nearest" });
    }
    if (active >= 0) input.setAttribute("aria-activedescendant", `${listId}-opt-${active}`);
    else input.removeAttribute("aria-activedescendant");
  }

  function optionElement(option: Option, index: number): HTMLElement {
    const el = doc.createElement("div");
    el.id = `${listId}-opt-${index}`;
    el.className = "ui2-list-row ui2-search-option";
    el.setAttribute("role", "option");
    el.setAttribute("aria-selected", "false");
    const main = doc.createElement("div");
    main.className = "ui2-list-row-main";
    const title = doc.createElement("span");
    title.className = "ui2-list-row-title";
    title.textContent = option.title;
    main.append(title);
    if (option.meta) {
      const meta = doc.createElement("span");
      meta.className = "ui2-list-row-meta";
      meta.textContent = option.meta;
      main.append(meta);
    }
    el.append(main);
    // The field keeps focus: a pointer press must not move it to the row.
    el.addEventListener("mousedown", (event) => event.preventDefault());
    el.addEventListener("mousemove", () => { if (active !== index) setActive(index); });
    el.addEventListener("click", () => choose(index));
    return el;
  }

  function groupBlock(label: string, items: HTMLElement[], note?: string): HTMLElement {
    const group = doc.createElement("div");
    group.setAttribute("role", "group");
    group.className = "ui2-search-group";
    const heading = doc.createElement("div");
    heading.className = "ui2-search-group-label";
    heading.id = `${listId}-g-${list.childElementCount}`;
    heading.textContent = label;
    group.setAttribute("aria-labelledby", heading.id);
    group.append(heading, ...items);
    if (note) {
      const line = doc.createElement("p");
      line.className = "ui2-search-note";
      line.textContent = note;
      group.append(line);
    }
    return group;
  }

  function paintResults(): void {
    list.replaceChildren();
    options = [];
    const trimmed = query.trim();
    const current = trimmed !== "" && resultsFor === key();
    const per = scope === "all" ? 3 : 8;
    let anyRows = false;
    let anyFailed = false;
    if (trimmed && current) {
      for (const group of ORDER) {
        if (scope !== "all" && scope !== group) continue;
        const result = results[group];
        if (!result) continue;
        if (result.state === "failed") {
          anyFailed = true;
          list.append(groupBlock(groupLabel(group), [], i18n.t("q.groupFailed", { group: groupLabel(group) })));
          continue;
        }
        if (result.rows.length === 0) continue;
        anyRows = true;
        const items = result.rows.slice(0, per).map((row) => {
          const kind = GROUP_KIND[group];
          const option: Option = {
            title: row.title || i18n.t("q.untitled"),
            meta: row.meta,
            path: GROUP_PATH[group],
            ...(kind && row.id ? { open: { kind, id: row.id } } : {}),
          };
          options.push(option);
          return optionElement(option, options.length - 1);
        });
        list.append(groupBlock(groupLabel(group), items));
      }
    }
    const gotos = gotoOptions();
    if (gotos.length > 0) {
      const items = gotos.map((option) => { options.push(option); return optionElement(option, options.length - 1); });
      list.append(groupBlock(groupLabel("goto"), items));
    }
    if (!trimmed) status.textContent = i18n.t("q.typeHint");
    else if (searching || !current) status.textContent = i18n.t("q.searching");
    else if (!anyRows && !anyFailed) status.textContent = i18n.t("q.none", { q: trimmed });
    else status.textContent = "";
    list.setAttribute("aria-label", i18n.t("q.resultsAria"));
    input.setAttribute("aria-expanded", String(options.length > 0));
    setActive(options.length > 0 ? Math.min(Math.max(active, 0), options.length - 1) : -1);
  }

  async function searchGroup(group: SearchGroup, text: string): Promise<GroupResult> {
    const invoke = deps.invoke;
    if (!invoke) return { state: "failed" };
    try {
      const rows =
        group === "mem" ? memoryRows(await invoke<unknown>("list_curated_memories", { topic: null, query: text.slice(0, MAX_MEM_QUERY_CHARS) }))
          : group === "chats" ? chatRows(await invoke<unknown>("search_archive_index", { query: text, limit: RESULT_LIMIT }))
            : group === "map" ? mapRows(await invoke<unknown>("read_constellation", { find: text.slice(0, MAX_MAP_FIND_CHARS) }))
              : fileRows(await invoke<unknown>("search_document_index", { query: text, limit: RESULT_LIMIT }));
      return rows ? { state: "ready", rows } : { state: "failed" };
    } catch {
      return { state: "failed" };
    }
  }

  async function run(): Promise<void> {
    timer = undefined;
    const text = query.trim();
    const runKey = key();
    const mine = ++token;
    if (!text || !alive || !dialog.isOpen()) { searching = false; paintResults(); return; }
    if (!deps.invoke) { searching = false; results = {}; resultsFor = runKey; paintResults(); return; }
    searching = true;
    paintResults();
    const groups = ORDER.filter((group) => scope === "all" || scope === group);
    const answers = await Promise.all(groups.map((group) => searchGroup(group, text)));
    if (!alive || mine !== token || !dialog.isOpen()) return;
    searching = false;
    results = {};
    groups.forEach((group, index) => { results[group] = answers[index]; });
    resultsFor = runKey;
    active = 0;
    paintResults();
  }

  function schedule(delay = debounceMs): void {
    clearTimer();
    token += 1;
    searching = query.trim() !== "";
    paintResults();
    if (!query.trim()) return;
    timer = setTimeout(() => void run(), delay);
  }

  function choose(index: number): void {
    const option = options[index];
    if (!option) return;
    dialog.close();
    if (option.open) deps.navigate(option.path, option.open);
    else deps.navigate(option.path);
  }

  input.addEventListener("input", () => {
    query = input.value.slice(0, MAX_QUERY_CHARS);
    active = 0;
    schedule();
  });
  input.addEventListener("keydown", (event) => {
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (options.length === 0) return;
      const step = event.key === "ArrowDown" ? 1 : -1;
      setActive((active + step + options.length) % options.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (active >= 0) choose(active);
    }
  });

  function paintAll(): void {
    const title = dialog.dialog.querySelector("h2");
    if (title) title.textContent = i18n.t("shell.searchTitle");
    const close = dialog.dialog.querySelector<HTMLButtonElement>(".ui2-dialog-head button");
    if (close) {
      close.setAttribute("aria-label", i18n.t("action.close"));
      const label = close.querySelector("span");
      if (label) label.textContent = i18n.t("action.close");
    }
    input.placeholder = i18n.t("q.placeholder");
    input.setAttribute("aria-label", i18n.t("q.placeholder"));
    paintChips();
    paintResults();
  }

  paintAll();

  return {
    backdrop: dialog.backdrop,
    open(opener) {
      if (!alive || dialog.isOpen()) return;
      active = 0;
      paintAll();
      dialog.open(opener ?? null);
      input.focus();
      input.select();
      if (query.trim() && resultsFor !== key()) schedule(0);
    },
    close: () => dialog.close(),
    isOpen: () => dialog.isOpen(),
    rebuild() { if (alive) paintAll(); },
    destroy() {
      if (!alive) return;
      alive = false;
      token += 1;
      clearTimer();
      dialog.destroy();
    },
  };
}
