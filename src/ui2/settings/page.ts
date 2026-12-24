import type { Invoke } from "../../reader.js";
import type { Ui2PageContext, Ui2PageHandle } from "../shell/page.js";
import type { Ui2Preferences } from "../shell/preferences.js";
import {
  UI2_MAP_NAMES,
  createUi2Banner,
  createUi2Button,
  createUi2InlineConfirm,
  createUi2Segmented,
  createUi2SettingsCard,
  createUi2Switch,
  createUi2Tag,
  createUi2TechnicalDetails,
  type Ui2InlineConfirmHandle,
  type Ui2SettingsRowOptions,
  type Ui2TechnicalEntry,
} from "../ui-kit/index.js";
import { createBackupDialog } from "./backup-dialog.js";
import { asMigrationStatus, type MigrationStatus } from "./migration.js";
import { createMigrationDialog } from "./migration-dialog.js";
import { createPasswordDialog } from "./password-dialog.js";
import {
  asHelperStatus,
  asIndexStats,
  asListenerStatus,
  asLockWithWindows,
  asStorageUse,
  asVaultMode,
  type HelperStatus,
  type IndexStats,
  type ListenerStatus,
  type StorageUse,
  type VaultMode,
} from "./types.js";

export interface SettingsPageDeps extends Ui2PageContext {
  /** Epoch-fenced native call from the shell. */
  invoke: Invoke;
  now?: () => Date;
}

type Loaded<T> = { state: "loading" } | { state: "ready"; value: T } | { state: "failed" };

const LOCALES = ["en", "id"] as const;
const SEARCH_POLL_MS = 1500;

/** Legacy (unencrypted) vaults upgrade by themselves; only encrypted ones need the owner. */
type MigrationView = MigrationStatus | { kind: "notNeeded" };

/**
 * MP-UI2-10: Settings with Health. Preferences apply at once (they are local);
 * rows that need the backend say "Checking…" until answered and never guess.
 * Machine detail lives only in the collapsed Technical details.
 */
export function createSettingsPage(deps: SettingsPageDeps): Ui2PageHandle {
  const { doc, i18n, invoke, preferences } = deps;
  const now = deps.now ?? (() => new Date());
  let alive = true;
  let vault: Loaded<VaultMode> = { state: "loading" };
  let stats: Loaded<IndexStats> = { state: "loading" };
  let listener: Loaded<ListenerStatus> = { state: "loading" };
  let helper: Loaded<HelperStatus> = { state: "loading" };
  let migration: Loaded<MigrationView> = { state: "loading" };
  let storage: Loaded<StorageUse> = { state: "loading" };
  let lockWithWindows: Loaded<boolean> = { state: "loading" };
  let rebuilding = false;
  let clearing = false;
  let notice: { kind: "ok" | "warn"; text: () => string } | null = null;
  let techOpen = false;
  let searchTimer: ReturnType<typeof setTimeout> | undefined;
  let rebuildConfirm: Ui2InlineConfirmHandle | null = null;
  let recoveryConfirm: Ui2InlineConfirmHandle | null = null;

  const root = doc.createElement("div");
  root.className = "ui2-stack ui2-set";
  root.dataset.ui2Page = "settings";
  const status = doc.createElement("div");
  status.dataset.ui2Status = "settings";
  status.setAttribute("role", "status");
  status.setAttribute("aria-live", "polite");
  const cards = doc.createElement("div");
  cards.className = "ui2-stack";
  root.append(status, cards);

  const backup = createBackupDialog({
    doc,
    i18n,
    invoke,
    host: root,
    now,
    onSaved: (name) => { setNotice("ok", () => i18n.t("set.bk.saved", { name })); },
    onFailedClosed: (key) => { setNotice("warn", () => i18n.t(key)); },
  });

  const upgrade = createMigrationDialog({
    doc,
    i18n,
    invoke,
    host: root,
    now,
    onDone: ({ receipt, name, folder }) => {
      setNotice("ok", () => receipt.backupWritten ? i18n.t("set.mig.done", { name, folder }) : i18n.t("set.mig.doneNoBackup"));
      void recheckMigration();
    },
    onFailedClosed: (key, recheck) => {
      setNotice("warn", () => i18n.t(key));
      if (recheck) void recheckMigration();
    },
    onFailed: (recheck) => { if (recheck) void recheckMigration(); },
  });

  const passwords = createPasswordDialog({
    doc,
    i18n,
    invoke,
    host: root,
    onChanged: () => { setNotice("ok", () => i18n.t("set.pw.changed")); },
    onFailedClosed: (key) => { setNotice("warn", () => i18n.t(key)); },
  });

  function setNotice(kind: "ok" | "warn", text: () => string): void {
    if (!alive) return;
    notice = { kind, text };
    paintStatus();
  }

  function paintStatus(): void {
    status.replaceChildren();
    if (!notice) return;
    const banner = createUi2Banner(doc, { tone: notice.kind, title: notice.text(), message: "" });
    banner.querySelector(".ui2-banner-text")?.remove();
    status.append(banner);
  }

  function control<T extends HTMLElement>(element: T, id: string): T {
    element.dataset.ui2Control = id;
    return element;
  }

  /** Focuses a control by its stable name; a segmented group focuses its chosen button. */
  function refocus(id: string): void {
    const target = root.querySelector<HTMLElement>(`[data-ui2-control="${id}"]`);
    if (!target) return;
    if (/^(BUTTON|INPUT|SELECT)$/.test(target.tagName)) { target.focus(); return; }
    (target.querySelector<HTMLElement>('[aria-checked="true"]') ?? target.querySelector<HTMLElement>("button"))?.focus();
  }

  /** The shell re-renders when a preference changes; focus stays on the control used. */
  function setPreference(patch: Partial<Ui2Preferences>, id: string): void {
    preferences?.set(patch);
    refocus(id);
  }

  function prefs(): Ui2Preferences | null {
    return preferences?.get() ?? null;
  }

  function preferenceRows(): Ui2SettingsRowOptions[] {
    const current = prefs();
    const rows: Ui2SettingsRowOptions[] = [];
    if (current && preferences) {
      rows.push({
        title: i18n.t("set.appearance"),
        description: i18n.t("set.appearanceV"),
        control: control(createUi2Segmented(doc, {
          ariaLabel: i18n.t("set.appearance"),
          options: [
            { value: "light", label: i18n.t("set.light") },
            { value: "dark", label: i18n.t("set.dark") },
            { value: "system", label: i18n.t("set.system") },
          ],
          value: current.theme,
          onChange: (theme) => { setPreference({ theme }, "theme"); },
        }), "theme"),
      });
    }
    const locale = i18n.getLocale();
    rows.push({
      title: i18n.t("set.language"),
      description: i18n.t("set.languageV"),
      control: control(createUi2Segmented(doc, {
        ariaLabel: i18n.t("set.language"),
        options: LOCALES.map((value) => ({ value, label: i18n.t(value === "id" ? "set.lang.id" : "set.lang.en") })),
        value: locale === "id" ? "id" : "en",
        onChange: (value) => {
          i18n.setLocale(value);
          // The shell re-renders on a language change; keep focus on this control.
          refocus("language");
        },
      }), "language"),
    });
    if (current && preferences) {
      const select = doc.createElement("select");
      select.className = "ui2-input ui2-set-select";
      select.setAttribute("aria-label", i18n.t("set.mapName"));
      for (const name of UI2_MAP_NAMES) {
        const option = doc.createElement("option");
        option.value = name;
        option.textContent = name;
        option.selected = name === current.mapName;
        select.append(option);
      }
      select.addEventListener("change", () => {
        const picked = UI2_MAP_NAMES.find((name) => name === select.value);
        if (picked) setPreference({ mapName: picked }, "map-name");
      });
      rows.push(
        { title: i18n.t("set.mapName"), description: i18n.t("set.mapNameV"), control: control(select, "map-name") },
        {
          title: i18n.t("set.compact"),
          description: i18n.t("set.compactV"),
          control: control(createUi2Switch(doc, {
            ariaLabel: i18n.t("set.compact"),
            checked: current.density === "compact",
            onChange: (on) => { setPreference({ density: on ? "compact" : "comfortable" }, "compact"); },
          }), "compact"),
        },
        {
          title: i18n.t("settings.reducedMotion"),
          description: i18n.t("set.motionV"),
          control: control(createUi2Switch(doc, {
            ariaLabel: i18n.t("settings.reducedMotion"),
            checked: current.reducedMotion,
            onChange: (on) => { setPreference({ reducedMotion: on }, "motion"); },
          }), "motion"),
        },
      );
    }
    return rows;
  }

  /**
   * The guide draws Rebuild and Start recovery as plain buttons; neither deletes
   * anything. The two-step keeps its confirmation, but its trigger is the
   * default button like every other row's.
   */
  function plainTrigger(handle: Ui2InlineConfirmHandle): void {
    handle.trigger.classList.remove("ui2-btn-danger", "ui2-btn-sm");
  }

  function checkingTag(): HTMLElement {
    return createUi2Tag(doc, { label: i18n.t("set.checking"), tone: "muted" });
  }

  async function setLockWithWindows(enabled: boolean): Promise<void> {
    let saved: Loaded<boolean> = { state: "failed" };
    try {
      const value = asLockWithWindows(await invoke<unknown>("set_lock_with_windows", { enabled }));
      if (value !== null) saved = { state: "ready", value };
    } catch {
      // Keep what was there and say it was not saved.
    }
    if (!alive) return;
    if (saved.state === "ready") lockWithWindows = saved;
    else notice = { kind: "warn", text: () => i18n.t("set.lockWin.failed") };
    paint();
    refocus("lock-windows");
  }

  function lockWithWindowsRow(): Ui2SettingsRowOptions {
    const title = i18n.t("set.lockWin");
    if (lockWithWindows.state !== "ready") {
      const loading = lockWithWindows.state === "loading";
      return {
        title,
        description: i18n.t(loading ? "set.checking" : "set.unknownV"),
        control: loading ? checkingTag() : createUi2Tag(doc, { label: i18n.t("state.unknown"), tone: "muted" }),
      };
    }
    const on = lockWithWindows.value;
    return {
      title,
      description: i18n.t(on ? "set.lockWin.onV" : "set.lockWin.offV"),
      control: control(createUi2Switch(doc, {
        ariaLabel: title,
        checked: on,
        onChange: (next) => { void setLockWithWindows(next); },
      }), "lock-windows"),
    };
  }

  function securityRows(): Ui2SettingsRowOptions[] {
    const encrypted = vault.state === "ready" && vault.value === "encrypted";
    const lockButton = control(createUi2Button(doc, {
      label: i18n.t("top.lock"),
      icon: "lock",
      disabled: !deps.lock,
      onClick: () => deps.lock?.(),
    }), "lock");
    let encTag: HTMLElement;
    let encText: string;
    if (vault.state === "loading") { encTag = checkingTag(); encText = i18n.t("set.checking"); }
    else if (vault.state === "failed") { encTag = createUi2Tag(doc, { label: i18n.t("state.unknown"), tone: "muted" }); encText = i18n.t("set.unknownV"); }
    else if (encrypted) { encTag = createUi2Tag(doc, { label: i18n.t("set.on"), tone: "ok" }); encText = i18n.t("set.encOnV"); }
    else { encTag = createUi2Tag(doc, { label: i18n.t("set.off") }); encText = i18n.t("set.encV"); }
    encTag.dataset.ui2Control = "encryption";

    const backupButton = control(createUi2Button(doc, {
      label: i18n.t("set.backupBtn"),
      disabled: !encrypted,
      onClick: () => backup.open(backupButton),
    }), "backup");
    const restoreButton = control(createUi2Button(doc, { label: i18n.t("set.restoreBtn"), disabled: true }), "restore");

    const passwordButton = control(createUi2Button(doc, {
      label: i18n.t("set.pw.btn"),
      disabled: vault.state !== "ready",
      onClick: () => passwords.open(passwordButton),
    }), "password");

    return [
      { title: i18n.t("set.lock"), description: i18n.t("set.lockV"), control: lockButton },
      lockWithWindowsRow(),
      { title: i18n.t("set.pw"), description: i18n.t("set.pwV"), control: passwordButton },
      { title: i18n.t("set.enc"), description: encText, control: encTag },
      {
        title: i18n.t("set.backup"),
        description: vault.state === "loading" ? i18n.t("set.checking") : encrypted ? i18n.t("set.backupOnV") : i18n.t("set.backupV"),
        control: backupButton,
      },
      { title: i18n.t("set.restore"), description: i18n.t("set.restoreV"), control: restoreButton },
    ];
  }

  function searchSentence(): { tag: HTMLElement; text: string } {
    if (stats.state === "loading") return { tag: checkingTag(), text: i18n.t("set.checking") };
    if (stats.state === "failed") {
      return { tag: createUi2Tag(doc, { label: i18n.t("state.unknown"), tone: "muted" }), text: i18n.t("set.searchUnknown") };
    }
    if (stats.value.update === "attention") {
      return { tag: createUi2Tag(doc, { label: i18n.t("set.searchAttention"), tone: "warn" }), text: i18n.t("set.searchAttentionV") };
    }
    if (stats.value.update === "updating") {
      return { tag: createUi2Tag(doc, { label: i18n.t("set.searchUpdating"), tone: "muted" }), text: i18n.t("set.searchUpdatingV") };
    }
    return {
      tag: createUi2Tag(doc, { label: i18n.t("set.ready"), tone: "ok" }),
      text: i18n.t("set.searchReady", { chats: i18n.tPlural("count.chats", stats.value.sources) }),
    };
  }

  /**
   * MP-R1-WP03-F1: one row. The words say what is true now; the Upgrade button
   * only exists while an upgrade is needed. Versions live in Technical details.
   */
  function upgradeRow(): Ui2SettingsRowOptions {
    const title = i18n.t("set.mig.title");
    const view = migration.state === "ready" ? migration.value : null;
    if (migration.state === "loading") {
      return { title, description: i18n.t("set.checking"), control: checkingTag() };
    }
    if (view === null) {
      return { title, description: i18n.t("set.unknownV"), control: createUi2Tag(doc, { label: i18n.t("state.unknown"), tone: "muted" }) };
    }
    if (view.kind === "required") {
      const button = control(createUi2Button(doc, {
        label: i18n.t("set.mig.btn"),
        onClick: () => upgrade.open(button),
      }), "upgrade");
      return { title, description: i18n.t("set.mig.requiredV"), control: button };
    }
    const tag = view.kind === "notNeeded"
      ? createUi2Tag(doc, { label: i18n.t("set.mig.tagNotNeeded"), tone: "muted" })
      : createUi2Tag(doc, { label: i18n.t("set.mig.tagCurrent"), tone: "ok" });
    tag.dataset.ui2Control = "upgrade-status";
    return {
      title,
      description: i18n.t(view.kind === "notNeeded" ? "set.mig.notNeededV" : view.kind === "none" ? "set.mig.noneV" : "set.mig.currentV"),
      control: tag,
    };
  }

  /** Sizes in the units people know; an exact byte count helps nobody here. */
  function sizeText(bytes: number): string {
    const mega = bytes / 1_000_000;
    if (mega < 1) return i18n.t("set.space.small");
    if (mega < 1000) return i18n.t("set.space.mb", { n: i18n.formatNumber(Math.round(mega)) });
    return i18n.t("set.space.gb", { n: i18n.formatNumber(Math.round(mega / 100) / 10) });
  }

  function spaceRow(): Ui2SettingsRowOptions {
    const description = storage.state === "loading" ? i18n.t("set.checking")
      : storage.state === "failed" ? i18n.t("set.unknownV")
        : i18n.t("set.spaceV", {
          archive: sizeText(storage.value.archive),
          search: sizeText(storage.value.search),
          cache: sizeText(storage.value.cache),
        });
    return {
      title: i18n.t("set.space"),
      description,
      control: control(createUi2Button(doc, {
        label: i18n.t(clearing ? "set.space.clearing" : "set.space.clear"),
        disabled: clearing || storage.state !== "ready",
        onClick: () => void clearCache(),
      }), "clear-cache"),
    };
  }

  function maintenanceRows(): Ui2SettingsRowOptions[] {
    const search = searchSentence();
    search.tag.dataset.ui2Control = "search-status";

    const wasRebuildOpen = rebuildConfirm?.isOpen() ?? false;
    let rebuildControl: HTMLElement;
    if (rebuilding) {
      rebuildConfirm = null;
      rebuildControl = control(createUi2Button(doc, { label: i18n.t("set.rebuilding"), disabled: true }), "rebuild-busy");
    } else {
      rebuildConfirm = createUi2InlineConfirm(doc, {
        triggerLabel: i18n.t("set.rebuildBtn"),
        question: i18n.t("set.rebuildQ"),
        confirmLabel: i18n.t("set.rebuildBtn"),
        cancelLabel: i18n.t("action.cancel"),
        onConfirm: () => void rebuild(),
      });
      plainTrigger(rebuildConfirm);
      rebuildConfirm.trigger.dataset.ui2Control = "rebuild";
      if (wasRebuildOpen) rebuildConfirm.trigger.click();
      rebuildControl = rebuildConfirm.element;
    }

    const encrypted = vault.state === "ready" && vault.value === "encrypted";
    const wasRecoveryOpen = recoveryConfirm?.isOpen() ?? false;
    let recoveryControl: HTMLElement;
    if (encrypted && deps.lock) {
      recoveryConfirm = createUi2InlineConfirm(doc, {
        triggerLabel: i18n.t("set.recoveryBtn"),
        question: i18n.t("set.recoveryQ"),
        confirmLabel: i18n.t("set.recoveryGo"),
        cancelLabel: i18n.t("action.cancel"),
        onConfirm: () => deps.lock?.(),
      });
      plainTrigger(recoveryConfirm);
      recoveryConfirm.trigger.dataset.ui2Control = "recovery";
      if (wasRecoveryOpen) recoveryConfirm.trigger.click();
      recoveryControl = recoveryConfirm.element;
    } else {
      recoveryConfirm = null;
      recoveryControl = control(createUi2Button(doc, { label: i18n.t("set.recoveryBtn"), disabled: true }), "recovery");
    }

    return [
      { title: i18n.t("set.search"), description: search.text, control: search.tag },
      upgradeRow(),
      { title: i18n.t("set.rebuild"), description: i18n.t("set.rebuildV"), control: rebuildControl },
      spaceRow(),
      {
        title: i18n.t("set.recovery"),
        description: vault.state === "loading" ? i18n.t("set.checking") : encrypted ? i18n.t("set.recoveryV") : i18n.t("set.backupV"),
        control: recoveryControl,
      },
    ];
  }

  function technicalEntries(): Ui2TechnicalEntry[] {
    const unknown = i18n.t("state.unknown");
    const yesNo = (value: boolean) => i18n.t(value ? "set.tech.yes" : "set.tech.no");
    const runStop = (value: boolean) => i18n.t(value ? "set.tech.running" : "set.tech.stopped");
    return [
      {
        label: i18n.t("set.tech.mode"),
        value: vault.state === "ready" ? i18n.t(vault.value === "encrypted" ? "set.tech.modeEncrypted" : "set.tech.modeLegacy") : unknown,
      },
      { label: i18n.t("set.tech.generation"), value: stats.state === "ready" ? String(stats.value.generation) : unknown },
      { label: i18n.t("set.tech.sources"), value: stats.state === "ready" ? i18n.formatNumber(stats.value.sources) : unknown },
      { label: i18n.t("set.tech.revisions"), value: stats.state === "ready" ? i18n.formatNumber(stats.value.revisions) : unknown },
      { label: i18n.t("set.tech.chunks"), value: stats.state === "ready" ? i18n.formatNumber(stats.value.chunks) : unknown },
      {
        label: i18n.t("set.tech.dataVersion"),
        value: migration.state === "ready" && (migration.value.kind === "current" || migration.value.kind === "required") ? String(migration.value.currentVersion) : unknown,
      },
      {
        label: i18n.t("set.tech.dataTarget"),
        value: migration.state === "ready" && (migration.value.kind === "current" || migration.value.kind === "required") ? String(migration.value.targetVersion) : unknown,
      },
      { label: i18n.t("set.tech.local"), value: listener.state === "ready" ? runStop(listener.value.running) : unknown },
      { label: i18n.t("set.tech.remote"), value: helper.state === "ready" ? runStop(helper.value.running) : unknown },
      { label: i18n.t("set.tech.verified"), value: helper.state === "ready" ? yesNo(helper.value.verified) : unknown },
    ];
  }

  function paint(): void {
    if (!alive) return;
    const active = doc.activeElement as HTMLElement | null;
    const owner = active && cards.contains(active) ? active.closest<HTMLElement>("[data-ui2-control]") : null;
    const focused = owner?.dataset.ui2Control ?? null;
    const previousTech = cards.querySelector<HTMLDetailsElement>("details[data-ui2-technical-details]");
    if (previousTech) techOpen = previousTech.open;
    cards.replaceChildren();
    const maintenance = createUi2SettingsCard(doc, { title: i18n.t("settings.group.data"), rows: maintenanceRows() });
    const tech = createUi2TechnicalDetails(doc, {
      summaryLabel: i18n.t("constellation.tech.summary"),
      entries: technicalEntries(),
      defaultOpen: techOpen,
    });
    tech.classList.add("ui2-set-tech");
    tech.addEventListener("toggle", () => { techOpen = tech.open; });
    maintenance.append(tech);
    cards.append(
      createUi2SettingsCard(doc, { title: i18n.t("settings.group.preferences"), rows: preferenceRows() }),
      createUi2SettingsCard(doc, { title: i18n.t("settings.group.security"), rows: securityRows() }),
      maintenance,
    );
    paintStatus();
    backup.rebuild();
    upgrade.rebuild();
    if (focused) refocus(focused);
  }

  async function load<T>(command: string, guard: (value: unknown) => T | null): Promise<Loaded<T>> {
    try {
      const value = guard(await invoke<unknown>(command));
      return value === null ? { state: "failed" } : { state: "ready", value };
    } catch {
      return { state: "failed" };
    }
  }

  async function refresh(): Promise<void> {
    const [nextVault, nextStats, nextListener, nextHelper, nextMigration, nextLockWithWindows] = await Promise.all([
      load("get_security_status", asVaultMode),
      load("get_archive_index_stats", asIndexStats),
      load("get_local_mcp_status", asListenerStatus),
      load("get_hosted_tunnel_status", asHelperStatus),
      load("get_vault_state_migration_status", asMigrationStatus),
      load("get_auto_lock_settings", asLockWithWindows),
    ]);
    if (!alive) return;
    vault = nextVault;
    migration = migrationFor(nextVault, nextMigration);
    stats = nextStats;
    lockWithWindows = nextLockWithWindows;
    listener = nextListener;
    helper = nextHelper;
    paint();
    followSearchUpdate();
    // Adding up a large archive can take a moment, so the rest does not wait for it.
    storage = await load("get_storage_use", asStorageUse);
    if (alive) paint();
  }

  async function clearCache(): Promise<void> {
    if (clearing || !alive) return;
    clearing = true;
    notice = null;
    paint();
    let cleared = true;
    try { await invoke<unknown>("clear_app_cache"); } catch { cleared = false; }
    const next = await load("get_storage_use", asStorageUse);
    if (!alive) return;
    storage = next;
    clearing = false;
    notice = { kind: cleared ? "ok" : "warn", text: () => i18n.t(cleared ? "set.space.cleared" : "set.space.failed") };
    paint();
    refocus("clear-cache");
  }

  /** While search is being updated, ask again until it says how that ended. */
  function followSearchUpdate(): void {
    clearTimeout(searchTimer);
    if (!alive || stats.state !== "ready" || stats.value.update !== "updating") return;
    searchTimer = setTimeout(() => {
      void load("get_archive_index_stats", asIndexStats).then((next) => {
        if (!alive || rebuilding) return;
        const same = stats.state === "ready" && next.state === "ready" && stats.value.update === next.value.update;
        stats = next;
        if (!same) paint();
        followSearchUpdate();
      });
    }, SEARCH_POLL_MS);
  }

  /** A legacy vault is never asked; everything else shows only what the backend answered. */
  function migrationFor(current: Loaded<VaultMode>, answer: Loaded<MigrationStatus>): Loaded<MigrationView> {
    if (current.state === "ready" && current.value === "legacy") return { state: "ready", value: { kind: "notNeeded" } };
    return answer;
  }

  /** Ask again after an upgrade or a stop whose outcome is not known to be "unchanged". */
  async function recheckMigration(): Promise<void> {
    const answer = await load("get_vault_state_migration_status", asMigrationStatus);
    if (!alive) return;
    migration = migrationFor(vault, answer);
    if (!(answer.state === "ready" && answer.value.kind === "required") && upgrade.isOpen() && !upgrade.isBusy()) {
      // The upgrade is no longer needed (it finished); do not leave its dialog up.
      upgrade.close();
      if (answer.state === "ready") setNotice("ok", () => i18n.t("set.mig.nowCurrent"));
    }
    paint();
  }

  async function rebuild(): Promise<void> {
    if (rebuilding || !alive) return;
    rebuilding = true;
    notice = null;
    paint();
    refocus("rebuild-busy");
    const result = await load("rebuild_archive_index", asIndexStats);
    if (!alive) return;
    rebuilding = false;
    if (result.state === "ready") {
      stats = result;
      const sources = result.value.sources;
      notice = { kind: "ok", text: () => i18n.t("set.rebuilt", { chats: i18n.tPlural("count.chats", sources) }) };
    } else {
      notice = { kind: "warn", text: () => i18n.t("set.rebuildFailed") };
    }
    paint();
    refocus("rebuild");
  }

  paint();
  void refresh();

  const unsubscribeLocale = i18n.subscribe(() => paint());
  const unsubscribePreferences = preferences?.subscribe(() => paint()) ?? (() => undefined);

  return {
    element: root,
    destroy() {
      if (!alive) return;
      alive = false;
      clearTimeout(searchTimer);
      unsubscribeLocale();
      unsubscribePreferences();
      backup.destroy();
      upgrade.destroy();
      passwords.destroy();
      root.replaceChildren();
      root.remove();
    },
  };
}
