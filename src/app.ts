import type { ClipboardWriter, Invoke } from "./reader.js";
import { mountSecurityGate, renderGateLockUnconfirmed, renderGateLocking, type SecurityStatus } from "./security.js";
import { reportUserActivity } from "./ui2/security/activity.js";
import type { ArchiveUpdates } from "./ui2/chats/page.js";
import type { Ui2ShellHandle } from "./ui2/shell/shell.js";

interface ApplicationOptions {
  root: HTMLElement;
  invoke: Invoke;
  clipboard?: ClipboardWriter;
  /** Desktop signal that a browser capture was saved. */
  archiveUpdates?: ArchiveUpdates;
  /** Desktop signal that it locked on its own (sleep, Windows lock, idle). */
  autoLocks?: (listener: () => void) => () => void;
  /**
   * Upper bound before the derived archive index refresh starts when no page
   * has listed conversations yet. Tests pass a short value.
   */
  indexRefreshFallbackMs?: number;
}

/** The first library read and the derived index scan the same archive files. */
const INDEX_REFRESH_FALLBACK_MS = 2000;

/**
 * Own the UI2 shell's authorization lifetime; a disposed shell never serves a
 * new epoch. Since MP-UI2-12 (hard cutover) UI2 is the only interface.
 */
export async function mountApplication({
  root,
  invoke,
  clipboard,
  archiveUpdates,
  autoLocks,
  indexRefreshFallbackMs = INDEX_REFRESH_FALLBACK_MS,
}: ApplicationOptions): Promise<void> {
  let ui2Shell: Ui2ShellHandle | undefined;
  let generation = 0;
  let locking = false;
  let stopActivity: (() => void) | undefined;

  const showGate = async (requireLocked = false) => {
    const expectedGeneration = generation;
    const gateInvoke: Invoke = async <T>(command: string, args?: Record<string, unknown>) => {
      if (generation !== expectedGeneration) throw new Error("MP_UI_SESSION_EXPIRED");
      const result = await invoke<T>(command, args);
      if (generation !== expectedGeneration) throw new Error("MP_UI_SESSION_EXPIRED");
      if (requireLocked && command === "get_security_status" && !(result as SecurityStatus).locked) {
        throw new Error("MP_UI_LOCK_UNCONFIRMED");
      }
      return result;
    };
    await mountSecurityGate({
      root,
      invoke: gateInvoke,
      onUnlocked: () => {
        if (generation !== expectedGeneration) return;
        generation++;
        const epoch = generation;
        const current = () => generation === epoch && !locking;
        // Only load UI2 styles and code after the native gate has unlocked.
        // A late import must not resurrect a shell after Lock or a later epoch.
        void import("./ui2/shell/entry.js").then(async ({ mountUi2Shell, ensureUi2Styles, createUi2Pages, fenceUi2EpochInvoke }) => {
          await ensureUi2Styles();
          if (!current()) return;
          // Pages only ever get the epoch-fenced invoke: a call that starts or
          // finishes after Lock or a new unlock fails instead of disclosing.
          const fenced = fenceUi2EpochInvoke(invoke, current);
          const indexRefresh = scheduleIndexRefresh(fenced, current, indexRefreshFallbackMs);
          const pageInvoke: Invoke = async <T>(command: string, args?: Record<string, unknown>) => {
            if (command !== "list_conversations") return fenced<T>(command, args);
            try {
              return await fenced<T>(command, args);
            } finally {
              indexRefresh.start();
            }
          };
          const pageClipboard = clipboard ?? root.ownerDocument.defaultView?.navigator.clipboard;
          const view = root.ownerDocument.defaultView;
          if (view) stopActivity = reportUserActivity(view, fenced);
          ui2Shell = mountUi2Shell(root, {
            pages: createUi2Pages({
              invoke: pageInvoke,
              clipboard: pageClipboard,
              ...(archiveUpdates ? { archiveUpdates } : {}),
            }),
            watchSignIns: pageInvoke,
            search: pageInvoke,
            onLock: () => { indexRefresh.cancel(); void lock(); },
          });
        }).catch(() => {
          // A failed shell load leaves nothing to show: return to a confirmed lock.
          if (generation === epoch) void lock();
        });
      },
    });
  };

  const lock = async (): Promise<void> => {
    if (locking) return;
    locking = true;
    generation++;
    stopActivity?.();
    stopActivity = undefined;
    ui2Shell?.destroy();
    ui2Shell = undefined;
    renderGateLocking(root);
    try {
      const result = await invoke<SecurityStatus>("lock_security");
      if (!result.locked) throw new Error("MP_UI_LOCK_UNCONFIRMED");
      await showGate(true);
    } catch {
      // Hiding the shell is not proof of native lock; no unlock form until confirmed.
      renderGateLockUnconfirmed(root, { onRetry: () => { void lock(); } });
    } finally {
      locking = false;
    }
  };

  // The desktop already locked; this shows the locked gate and confirms it.
  autoLocks?.(() => { void lock(); });
  await showGate();
}

/**
 * Refresh the rebuildable archive index once per unlock epoch, after the
 * first conversation list settles (or a bounded fallback), so a cold unlock
 * does not scan the same archive files twice at once. Never runs after Lock.
 */
function scheduleIndexRefresh(invoke: Invoke, current: () => boolean, fallbackMs: number) {
  let started = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  const start = () => {
    if (started) return;
    started = true;
    if (timer !== undefined) clearTimeout(timer);
    if (!current()) return;
    void invoke("refresh_archive_index").catch(() => {});
  };
  timer = setTimeout(start, fallbackMs);
  return {
    start,
    cancel() {
      started = true;
      if (timer !== undefined) clearTimeout(timer);
    },
  };
}
