import type { Invoke } from "../../reader.js";
import type { Ui2TranslationKey } from "../i18n/index.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import { asMigrationStatus } from "../settings/migration.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2EmptyState,
  createUi2ListCard,
  createUi2ListRow,
  createUi2LoadingSkeleton,
  createUi2StatCard,
} from "../ui-kit/index.js";
import {
  asChatCount,
  asConfigured,
  asExtensionRegistered,
  asMemories,
  asRecentChats,
  asRunning,
  asSharedFolderCount,
  providerKey,
  type LatestMemoriesSummary,
  type RecentChat,
} from "./types.js";

export interface HomePageDeps extends Ui2PageContext {
  /** Epoch-fenced native call from the shell. */
  invoke: Invoke;
}

type Loaded<T> = { state: "loading" } | { state: "ready"; value: T } | { state: "failed" };

const LATEST_MEMORIES = 4;
const RECENT_CHATS = 3;
const MAX_TITLE_CHARS = 160;

interface SetupStep {
  key: Ui2TranslationKey;
  done: boolean;
  path: string;
}

function clip(text: string, max: number): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1).trimEnd()}…` : flat;
}

/**
 * MP-UI2-11: Home. Memory first, then recent chats, then the setup checklist
 * (hidden once all four steps are done). Every count and step comes from a real
 * answer; a failed answer shows "—" or a retry line, never a guess or demo data.
 * Rows open the chat or memory itself; records are never put in the URL.
 */
export function createHomePage(deps: HomePageDeps): Ui2PageHandle {
  const { doc, i18n, invoke } = deps;
  let alive = true;
  let token = 0;
  let chats: Loaded<number> = { state: "loading" };
  let memories: Loaded<LatestMemoriesSummary> = { state: "loading" };
  let recent: Loaded<RecentChat[]> = { state: "loading" };
  let folders: Loaded<number> = { state: "loading" };
  let configured: boolean | null = null;
  let extension: boolean | null = null;
  let aiAccess: boolean | null = null;
  /** True only when the backend said so. Unknown or failed shows nothing here; Settings says "Unknown". */
  let upgradeNeeded = false;

  const root = doc.createElement("div");
  root.className = "ui2-stack ui2-home";
  root.dataset.ui2Page = "home";

  const go = (path: string) => () => deps.navigate?.(path);
  const goTo = (path: string, kind: "chat" | "memory", id: string | undefined) => () =>
    id ? deps.navigate?.(path, { kind, id }) : deps.navigate?.(path);

  function control<T extends HTMLElement>(element: T, id: string): T {
    element.dataset.ui2Control = id;
    return element;
  }

  function count(value: Loaded<number>): string {
    if (value.state === "ready") return i18n.formatNumber(value.value);
    return i18n.t("home.countUnknown");
  }

  function sectionHead(titleKey: Ui2TranslationKey, link?: { key: Ui2TranslationKey; path: string; id: string }): HTMLElement {
    const head = doc.createElement("div");
    head.className = "ui2-home-head";
    const title = doc.createElement("h3");
    title.className = "ui2-h3";
    title.textContent = i18n.t(titleKey);
    head.append(title);
    if (link) {
      head.append(control(createUi2Button(doc, { label: i18n.t(link.key), variant: "ghost", size: "sm", onClick: go(link.path) }), link.id));
    }
    return head;
  }

  function failedLine(id: string): HTMLElement {
    const line = doc.createElement("div");
    line.className = "ui2-home-failed";
    const text = doc.createElement("p");
    text.className = "ui2-lead";
    text.textContent = i18n.t("home.partFailed");
    line.append(text, control(createUi2Button(doc, { label: i18n.t("action.retry"), size: "sm", onClick: () => void refresh() }), id));
    return line;
  }

  function memorySection(): HTMLElement {
    const section = doc.createElement("section");
    section.className = "ui2-stack-sm";
    section.dataset.ui2Section = "memories";
    const hasMemories = memories.state === "ready" && memories.value.items.length > 0;
    section.append(sectionHead("home.latestMem", hasMemories ? { key: "home.allMem", path: "/memory", id: "all-memories" } : undefined));
    if (memories.state === "loading") section.append(createUi2LoadingSkeleton(doc, i18n.t("home.loadingAria"), i18n));
    else if (memories.state === "failed") section.append(failedLine("retry-memories"));
    else if (!hasMemories) {
      section.append(createUi2EmptyState(doc, { icon: "memory", title: i18n.t("home.memEmpty"), body: i18n.t("home.memEmptySub") }));
    } else {
      section.append(createUi2ListCard(doc, memories.value.items.slice(0, LATEST_MEMORIES).map((memory) =>
        createUi2ListRow(doc, {
          title: clip(memory.statement, MAX_TITLE_CHARS),
          meta: memory.topicName ? `${memory.topicName} · ${i18n.formatDate(memory.recordedAt)}` : i18n.formatDate(memory.recordedAt),
          onClick: goTo("/memory", "memory", memory.key),
        }))));
    }
    return section;
  }

  function chatSection(): HTMLElement {
    const section = doc.createElement("section");
    section.className = "ui2-stack-sm";
    section.dataset.ui2Section = "chats";
    const hasChats = recent.state === "ready" && recent.value.length > 0;
    section.append(sectionHead("home.recent", hasChats ? { key: "home.allChats", path: "/archive", id: "all-chats" } : undefined));
    if (recent.state === "loading") section.append(createUi2LoadingSkeleton(doc, i18n.t("home.loadingAria"), i18n));
    else if (recent.state === "failed") section.append(failedLine("retry-chats"));
    else if (!hasChats) {
      section.append(createUi2EmptyState(doc, {
        icon: "chat",
        title: i18n.t("home.chatsEmpty"),
        body: i18n.t("home.chatsEmptySub"),
        actionLabel: i18n.t("home.quick.import"),
        onAction: go("/archive"),
      }));
    } else {
      section.append(createUi2ListCard(doc, recent.value.map((chat) =>
        createUi2ListRow(doc, {
          title: clip(chat.title, MAX_TITLE_CHARS) || i18n.t("home.untitled"),
          meta: i18n.t("home.chatMeta", {
            provider: i18n.t(providerKey(chat.provider)),
            saved: i18n.t("home.chatSaved", { d: i18n.formatDate(chat.capturedAt) }),
          }),
          ...(chat.partial ? { tag: { label: i18n.t("home.partial"), tone: "warn" as const } } : {}),
          onClick: goTo("/archive", "chat", chat.id),
        }))));
    }
    return section;
  }

  function setupSteps(): SetupStep[] {
    const hasChat = chats.state === "ready" ? chats.value > 0 : recent.state === "ready" ? recent.value.length > 0 : false;
    return [
      { key: "setup.1", done: configured === true, path: "/settings" },
      { key: "setup.2", done: extension === true, path: "/connections" },
      { key: "setup.3", done: hasChat, path: "/archive" },
      { key: "setup.4", done: aiAccess === true, path: "/connections" },
    ];
  }

  function setupSection(): HTMLElement | null {
    if (chats.state === "loading" || recent.state === "loading") return null;
    const steps = setupSteps();
    const done = steps.filter((step) => step.done).length;
    if (done === steps.length) return null;
    const section = doc.createElement("section");
    section.className = "ui2-stack-sm";
    section.dataset.ui2Section = "setup";
    const head = sectionHead("home.setup");
    const progress = doc.createElement("span");
    progress.className = "ui2-home-progress";
    progress.textContent = i18n.t("home.setupN", { n: done });
    head.append(progress);
    section.append(head, createUi2ListCard(doc, steps.map((step, index) =>
      createUi2ListRow(doc, {
        title: i18n.t(step.key),
        ...(step.done ? { icon: "check" as const } : {
          trailing: control(createUi2Button(doc, { label: i18n.t("home.setupBtn"), size: "sm", onClick: go(step.path) }), `setup-${index + 1}`),
        }),
      }))));
    return section;
  }

  function paint(): void {
    if (!alive) return;
    const active = doc.activeElement as HTMLElement | null;
    const focused = active && root.contains(active) ? active.dataset.ui2Control ?? null : null;
    root.replaceChildren();

    const lead = doc.createElement("p");
    lead.className = "ui2-lead";
    lead.textContent = i18n.t("home.sub");

    const actions = doc.createElement("div");
    actions.className = "ui2-row-flex";
    actions.append(
      control(createUi2Button(doc, { label: i18n.t("home.quick.import"), icon: "download", onClick: go("/archive") }), "quick-import"),
      control(createUi2Button(doc, { label: i18n.t("home.quick.connect"), icon: "link", onClick: go("/connections") }), "quick-connect"),
    );

    const stats = doc.createElement("div");
    stats.className = "ui2-stat-grid";
    stats.dataset.ui2Section = "stats";
    stats.append(
      createUi2StatCard(doc, { label: i18n.t("home.stat.mem"), value: count(memories.state === "ready" ? { state: "ready", value: memories.value.total } : memories) }),
      createUi2StatCard(doc, { label: i18n.t("home.stat.saved"), value: count(chats) }),
      createUi2StatCard(doc, { label: i18n.t("home.stat.src"), value: count(folders) }),
    );

    if (upgradeNeeded && deps.navigate) {
      // MP-R1-WP03-F1: a quiet pointer, never a blocker. The upgrade itself lives in Settings.
      const banner = createUi2Banner(doc, {
        tone: "warn",
        title: i18n.t("set.mig.banner"),
        message: "",
        actionLabel: i18n.t("set.mig.bannerGo"),
        onAction: go("/settings"),
      });
      banner.querySelector(".ui2-banner-text")?.remove();
      banner.dataset.ui2Banner = "upgrade";
      const goButton = banner.querySelector<HTMLElement>("button");
      if (goButton) goButton.dataset.ui2Control = "upgrade-go";
      root.append(banner);
    }
    root.append(lead, actions, stats, memorySection(), chatSection());
    const setup = setupSection();
    if (setup) root.append(setup);
    if (focused) root.querySelector<HTMLElement>(`[data-ui2-control="${focused}"]`)?.focus();
  }

  async function load<T>(command: string, guard: (value: unknown) => T | null, args?: Record<string, unknown>): Promise<Loaded<T>> {
    try {
      const value = guard(await invoke<unknown>(command, args));
      return value === null ? { state: "failed" } : { state: "ready", value };
    } catch {
      return { state: "failed" };
    }
  }

  const known = <T>(value: Loaded<T>): T | null => (value.state === "ready" ? value.value : null);

  async function refresh(): Promise<void> {
    const mine = ++token;
    chats = { state: "loading" };
    memories = { state: "loading" };
    recent = { state: "loading" };
    folders = { state: "loading" };
    paint();
    const [nextChats, nextMemories, nextRecent, nextFolders, security, setup, mcp, migration] = await Promise.all([
      load("get_archive_index_stats", asChatCount),
      load("list_curated_memories", asMemories, { topic: null, query: null }),
      load("list_conversations", (value) => asRecentChats(value, RECENT_CHATS), { query: "" }),
      load("list_document_roots", asSharedFolderCount),
      load("get_security_status", asConfigured),
      load("get_setup", asExtensionRegistered),
      load("get_local_mcp_status", asRunning),
      load("get_vault_state_migration_status", asMigrationStatus),
    ]);
    if (!alive || mine !== token) return;
    chats = nextChats;
    memories = nextMemories;
    recent = nextRecent;
    folders = nextFolders;
    configured = known(security);
    extension = known(setup);
    aiAccess = known(mcp);
    upgradeNeeded = migration.state === "ready" && migration.value.kind === "required";
    paint();
  }

  void refresh();
  const unsubscribe = i18n.subscribe(() => paint());

  return {
    element: root,
    destroy() {
      if (!alive) return;
      alive = false;
      unsubscribe();
      root.replaceChildren();
      root.remove();
    },
  };
}
