/**
 * Security gate entry point. Since the UI2 security-gate migration the gate
 * lives in src/ui2/security/gate.ts (tokens, primitives, EN/ID copy); this
 * module keeps the stable import path used by the app shell and tests.
 */
export {
  mountSecurityGate,
  renderGateLocking,
  renderGateLockUnconfirmed,
  renderGateStartupFailure,
  securityErrorKey,
  type SecurityGateOptions,
  type SecurityStatus,
} from "./ui2/security/gate.js";
