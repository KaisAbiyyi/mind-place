import type { Ui2TranslationKey } from "../i18n/index.js";

/**
 * MP-R1-WP03-F1: what the renderer may know about the encrypted state upgrade.
 * Versions are kept only for the collapsed Technical details; the default view
 * speaks in words. `none` means the vault has no state database yet, so there
 * is nothing to upgrade.
 */
export type MigrationStatus =
  | { kind: "none" }
  | { kind: "current"; currentVersion: number; targetVersion: number }
  | { kind: "required"; currentVersion: number; targetVersion: number };

export interface MigrationReceipt {
  fromVersion: number;
  toVersion: number;
  backupWritten: boolean;
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function version(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
}

/** `null` from the backend is a real answer (no database yet); anything malformed is unknown. */
export function asMigrationStatus(value: unknown): MigrationStatus | null {
  if (value === null) return { kind: "none" };
  const raw = record(value);
  if (!raw) return null;
  const currentVersion = version(raw.current_version);
  const targetVersion = version(raw.target_version);
  if (currentVersion === null || targetVersion === null || typeof raw.migration_required !== "boolean") return null;
  return { kind: raw.migration_required ? "required" : "current", currentVersion, targetVersion };
}

export function asMigrationReceipt(value: unknown): MigrationReceipt | null {
  const raw = record(value);
  if (!raw) return null;
  const fromVersion = version(raw.from_version);
  const toVersion = version(raw.to_version);
  if (fromVersion === null || toVersion === null || typeof raw.backup_written !== "boolean") return null;
  return { fromVersion, toVersion, backupWritten: raw.backup_written };
}

/** Which step of the dialog should show an error: the folder, the password, or the review. */
export type MigrationErrorStep = "folder" | "secret" | "review";

export interface MigrationError {
  key: Ui2TranslationKey;
  step: MigrationErrorStep;
  /**
   * The answer is not known to be "nothing changed": Lock or a lost session can
   * land before or after the commit, so the page asks again instead of guessing.
   */
  recheck: boolean;
}

const ERRORS: ReadonlyArray<readonly [RegExp, MigrationError]> = [
  [/\bMP_SECURITY_RATE_LIMITED\b/, { key: "set.mig.errWait", step: "secret", recheck: false }],
  [/\bMP_SECURITY_INVALID_CREDENTIALS\b/, { key: "set.mig.errSecret", step: "secret", recheck: false }],
  [/\bMP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED\b/, { key: "set.mig.errPath", step: "folder", recheck: false }],
  [/\bMP_VAULT_BACKUP_DESTINATION_EXISTS\b/, { key: "set.mig.errExists", step: "folder", recheck: false }],
  // MP_INDEX_AUTHORITY covers many state failures (corrupt, busy, SQLite too old);
  // only the unsafe-path one is about the folder the owner chose.
  [/\bMP_INDEX_AUTHORITY:unsafe state path\b/, { key: "set.mig.errUnsafe", step: "folder", recheck: false }],
  [/\bMP_STATE_MIGRATION_REQUIRED\b/, { key: "set.mig.errRequired", step: "review", recheck: true }],
  [/SESSION_EXPIRED|LOCKED|REVOKED|NOT_READY|NOT_UNLOCKED/, { key: "set.mig.errLocked", step: "review", recheck: true }],
];

const GENERIC: MigrationError = { key: "set.mig.errSave", step: "review", recheck: true };

/**
 * Every backend reason becomes one fixed sentence. Native text can echo a path
 * or an internal code, so it is matched, never shown.
 */
export function migrationError(error: unknown): MigrationError {
  const text = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  return ERRORS.find(([rx]) => rx.test(text))?.[1] ?? GENERIC;
}

/** `2026-12-09 143005`: folder-safe (no colons) and unlikely to collide within a day. */
export function migrationStamp(date: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())} ${two(date.getHours())}${two(date.getMinutes())}${two(date.getSeconds())}`;
}
