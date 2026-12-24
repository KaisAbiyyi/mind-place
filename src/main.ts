import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";
import "katex/dist/katex.min.css";
import "./base.css";
import "./ui2/ui-kit/tokens.css";
import "./ui2/ui-kit/primitives.css";
import "./ui2/security/gate.css";
import type { Invoke } from "./reader.js";
import { mountApplication } from "./app.js";
import { renderGateStartupFailure } from "./security.js";
import type { ArchiveUpdates } from "./ui2/chats/page.js";

const root = document.querySelector<HTMLElement>("#app");
if (!root) throw new Error("Mind Place reader root was not found.");

const tauriInvoke: Invoke = <T>(command: string, args?: Record<string, unknown>) => invoke<T>(command, args);

// Emitted by the desktop after a browser capture commits (see native_capture_ipc.rs).
const archiveUpdates: ArchiveUpdates = (listener) => {
  // Without the signal the list still reloads with its Refresh button.
  const stop = listen("mind-place://archive-updated", () => listener()).catch(() => () => {});
  return () => { void stop.then((unlisten) => unlisten()); };
};

// Emitted by the desktop after it locks on its own (see auto_lock.rs).
const autoLocks = (listener: () => void) => {
  const stop = listen("mind-place://auto-locked", () => listener()).catch(() => () => {});
  return () => { void stop.then((unlisten) => unlisten()); };
};

mountApplication({ root, invoke: tauriInvoke, archiveUpdates, autoLocks }).catch(() => {
  // Fail closed: no archive, no unlock form, only a restart instruction.
  renderGateStartupFailure(root);
});
