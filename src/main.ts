import { invoke } from "@tauri-apps/api/core";
import "katex/dist/katex.min.css";
import "./base.css";
import "./ui2/ui-kit/tokens.css";
import "./ui2/ui-kit/primitives.css";
import "./ui2/security/gate.css";
import type { Invoke } from "./reader.js";
import { mountApplication } from "./app.js";
import { renderGateStartupFailure } from "./security.js";

const root = document.querySelector<HTMLElement>("#app");
if (!root) throw new Error("Mind Place reader root was not found.");

const tauriInvoke: Invoke = <T>(command: string, args?: Record<string, unknown>) => invoke<T>(command, args);

mountApplication({ root, invoke: tauriInvoke }).catch(() => {
  // Fail closed: no archive, no unlock form, only a restart instruction.
  renderGateStartupFailure(root);
});
