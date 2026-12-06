import { createBrowserProgressStore, hasFinishedOnboarding } from "./onboarding-workspace.js";
import { mountReader, type ClipboardWriter, type Invoke, type ReaderHandle } from "./reader.js";
import { mountSecurityGate, type SecurityStatus } from "./security.js";
import { isUi2ShellEnabled, setUi2ShellEnabled } from "./ui2/shell/feature-flag.js";
import type { Ui2ShellHandle } from "./ui2/shell/shell.js";

interface ApplicationOptions {
  root: HTMLElement;
  invoke: Invoke;
  clipboard?: ClipboardWriter;
}

/** Own the reader's authorization lifetime; a disposed reader never serves a new epoch. */
export async function mountApplication({ root, invoke, clipboard }: ApplicationOptions): Promise<void> {
  let reader: ReaderHandle | undefined;
  let ui2Shell: Ui2ShellHandle | undefined;
  let generation = 0;
  let locking = false;
  // True only for a session in which the owner created the unlock secret on the lock screen.
  let firstRunSession = false;

  const showGate = async (requireLocked = false) => {
    const expectedGeneration = generation;
    const gateInvoke: Invoke = async <T>(command: string, args?: Record<string, unknown>) => {
      if (generation !== expectedGeneration) throw new Error("MP_UI_SESSION_EXPIRED");
      const result = await invoke<T>(command, args);
      if (generation !== expectedGeneration) throw new Error("MP_UI_SESSION_EXPIRED");
      if (command === "get_security_status" && (result as SecurityStatus).configured === false) firstRunSession = true;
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
        const openOnboarding = firstRunSession;
        firstRunSession = false;
        // UI2-11 has not implemented onboarding yet: preserve the existing first-run wizard
        // in the classic reader while keeping the preview flag intact for subsequent unlocks.
        const preserveClassicOnboarding =
          openOnboarding && !hasFinishedOnboarding(createBrowserProgressStore(root.ownerDocument.defaultView));
        if (isUi2ShellEnabled() && !preserveClassicOnboarding) {
          // Only load UI2 styles and code after the existing native gate has unlocked.
          // A late import must not resurrect a shell after Lock or a later epoch.
          void import("./ui2/shell/entry.js").then(async ({ mountUi2Shell, ensureUi2Styles, createUi2Pages, fenceUi2EpochInvoke }) => {
            await ensureUi2Styles();
            if (generation !== epoch || locking) return;
            // Pages only ever get the epoch-fenced invoke: a call that starts or
            // finishes after Lock or a new unlock fails instead of disclosing.
            const pageInvoke = fenceUi2EpochInvoke(invoke, () => generation === epoch && !locking);
            const pageClipboard = clipboard ?? root.ownerDocument.defaultView?.navigator.clipboard;
            ui2Shell = mountUi2Shell(root, {
              pages: createUi2Pages({ invoke: pageInvoke, clipboard: pageClipboard }),
              watchSignIns: pageInvoke,
              search: pageInvoke,
              onLock: () => { void lock(); },
              onSwitchClassic: () => {
                if (setUi2ShellEnabled(false)) root.ownerDocument.defaultView?.location.reload();
              },
            });
          }).catch(() => {
            // A failed shell load is not permission to fall back to the reader.
            if (generation === epoch) void lock();
          });
          return;
        }
        const currentReader = mountReader({ root, invoke, clipboard, openOnboarding, onLock: () => { void lock(); } });
        reader = currentReader;
        // The first library read and the derived index would otherwise scan
        // the same thousands of archive files concurrently on cold unlock.
        // Let the owner see the library before starting the background index.
        // A late list completion must never start indexing after Lock.
        void currentReader.ready.then(() => {
          if (generation !== epoch || reader !== currentReader) return;
          return invoke("refresh_archive_index");
        }).catch(() => {});
      },
    });
  };

  const lock = async (): Promise<void> => {
    if (locking) return;
    locking = true;
    generation++;
    firstRunSession = false;
    reader?.destroy();
    reader = undefined;
    ui2Shell?.destroy();
    ui2Shell = undefined;
    root.replaceChildren();
    const status = root.ownerDocument.createElement("p");
    status.setAttribute("role", "status");
    status.textContent = "Locking Mind Place…";
    root.append(status);
    try {
      const result = await invoke<SecurityStatus>("lock_security");
      if (!result.locked) throw new Error("MP_UI_LOCK_UNCONFIRMED");
      await showGate(true);
    } catch {
      // Hiding the reader is not proof of native lock; no unlock form until confirmed.
      root.innerHTML = '<main class="security-gate"><section class="security-card">' +
        '<h1>Lock not confirmed</h1><p role="alert">Mind Place could not confirm the lock. Services may still be running. Retry Lock or quit Mind Place.</p>' +
        '<button type="button" class="primary-button" data-action="retry-lock">Retry Lock</button></section></main>';
      const retry = root.querySelector<HTMLButtonElement>("[data-action='retry-lock']")!;
      retry.addEventListener("click", () => { void lock(); });
      retry.focus();
    } finally {
      locking = false;
    }
  };

  await showGate();
}
