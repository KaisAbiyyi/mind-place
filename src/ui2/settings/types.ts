import type { Ui2TranslationKey } from "../i18n/index.js";

/** What Settings needs from `get_security_status`; locks and epochs are never shown. */
export type VaultMode = "encrypted" | "legacy";

export interface IndexStats {
  sources: number;
  revisions: number;
  chunks: number;
  generation: number;
  /** What search is doing: a failed update stays "attention" until a complete one succeeds. */
  update: SearchUpdate;
}

export type SearchUpdate = "ready" | "updating" | "attention";

export interface ListenerStatus {
  running: boolean;
}

export interface HelperStatus {
  running: boolean;
  verified: boolean;
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : null;
}

export function asVaultMode(value: unknown): VaultMode | null {
  const mode = record(value)?.vault_mode;
  return mode === "encrypted" || mode === "legacy" ? mode : null;
}

export function asIndexStats(value: unknown): IndexStats | null {
  const raw = record(value);
  if (!raw) return null;
  const sources = count(raw.sources);
  const revisions = count(raw.revisions);
  const chunks = count(raw.chunks);
  const generation = count(raw.generation);
  if (sources === null || revisions === null || chunks === null || generation === null) return null;
  // A rebuild answers with counts only, and only after it succeeded.
  const update = raw.update === "updating" || raw.update === "attention" ? raw.update : "ready";
  return { sources, revisions, chunks, generation, update };
}

export function asLockWithWindows(value: unknown): boolean | null {
  const flag = record(value)?.lock_with_windows;
  return typeof flag === "boolean" ? flag : null;
}

export function asListenerStatus(value: unknown): ListenerStatus | null {
  const running = record(value)?.running;
  return typeof running === "boolean" ? { running } : null;
}

export function asHelperStatus(value: unknown): HelperStatus | null {
  const raw = record(value);
  if (!raw || typeof raw.running !== "boolean") return null;
  return { running: raw.running, verified: raw.connection_verified === true };
}

/** Bytes on disk (MP-R1-WP09.8, D3). */
export interface StorageUse {
  archive: number;
  search: number;
  cache: number;
}

export function asStorageUse(value: unknown): StorageUse | null {
  const raw = record(value);
  const size = (item: unknown): item is number => typeof item === "number" && Number.isFinite(item) && item >= 0;
  if (!raw || !size(raw.archive) || !size(raw.search) || !size(raw.cache)) return null;
  return { archive: raw.archive, search: raw.search, cache: raw.cache };
}

/** A backup error becomes one fixed sentence. Native text (which can echo a path) is never shown. */
export function backupErrorKey(error: unknown): Ui2TranslationKey {
  const text = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  if (/ABSOLUTE_DESTINATION/.test(text)) return "set.bk.errPath";
  if (/ENCRYPTED_OWNER_ONLY/.test(text)) return "set.bk.errEnc";
  if (/SESSION_EXPIRED|LOCKED|REVOKED|NOT_READY/.test(text)) return "set.bk.errLocked";
  return "set.bk.errSave";
}

/** Looks like a full path: a drive letter, a network share, or a leading slash. */
export function isFullPath(path: string): boolean {
  return /^(?:[A-Za-z]:[\\/]|\\\\[^\\/]|\/)/.test(path);
}

/**
 * The new backup folder sits inside the chosen one. The separator follows the
 * one the person typed; trailing separators are dropped first.
 */
export function joinBackupPath(parent: string, name: string): string {
  const trimmed = parent.trim();
  const sep = trimmed.includes("\\") ? "\\" : "/";
  return `${trimmed.replace(/[\\/]+$/, "")}${sep}${name}`;
}

/** Folder-safe local date and time: `2026-12-06 1430` (no colons, which Windows refuses). */
export function backupStamp(date: Date): string {
  const two = (n: number) => String(n).padStart(2, "0");
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())} ${two(date.getHours())}${two(date.getMinutes())}`;
}
