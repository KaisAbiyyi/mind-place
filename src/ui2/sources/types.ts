import type { Ui2TranslationKey } from "../i18n/catalog-en.js";

/** `list_document_roots` / `pick_document_source` / `stage_document_root` row. */
export interface DocumentRoot {
  id: string;
  canonical_path: string;
  approval_state: "pending" | "approved" | "revoked";
  virtual_prefix: string;
}

/** The part of `refresh_document_root_index` the page shows. */
export interface IndexReport {
  indexedFiles: number;
  skippedFiles: number;
  autoRefresh: boolean;
}

/** Folder rows the page will ever render. Larger answers are cut. */
export const MAX_FOLDERS = 200;
const MAX_ID = 512;
const MAX_PATH = 4096;
const STATES = new Set(["pending", "approved", "revoked"]);

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function asRoot(value: unknown): DocumentRoot | null {
  if (!isRecord(value)) return null;
  const { id, canonical_path, approval_state, virtual_prefix } = value;
  if (typeof id !== "string" || id.length === 0 || id.length > MAX_ID) return null;
  if (typeof canonical_path !== "string" || canonical_path.length === 0 || canonical_path.length > MAX_PATH) return null;
  if (typeof approval_state !== "string" || !STATES.has(approval_state)) return null;
  return {
    id,
    canonical_path,
    approval_state: approval_state as DocumentRoot["approval_state"],
    virtual_prefix: typeof virtual_prefix === "string" ? virtual_prefix : "",
  };
}

/** Null when the answer is not a list. Malformed rows are dropped, never guessed. */
export function asRootList(value: unknown): DocumentRoot[] | null {
  if (!Array.isArray(value)) return null;
  const out: DocumentRoot[] = [];
  for (const row of value.slice(0, MAX_FOLDERS)) {
    const root = asRoot(row);
    if (root) out.push(root);
  }
  return out;
}

function count(value: unknown): number | null {
  return typeof value === "number" && Number.isInteger(value) && value >= 0 ? value : null;
}

export function asIndexReport(value: unknown): IndexReport | null {
  if (!isRecord(value)) return null;
  const indexedFiles = count(value.indexed_files);
  const skippedFiles = count(value.skipped_files);
  if (indexedFiles === null || skippedFiles === null) return null;
  return { indexedFiles, skippedFiles, autoRefresh: value.auto_refresh_active === true };
}

/**
 * The only part of a path ever put on screen: the folder's own name.
 * `\\?\C:\Users\you\Papers` -> `Papers`; a drive root -> `C:`.
 */
export function folderName(canonicalPath: string): string {
  const parts = canonicalPath.split(/[\\/]+/).filter((part) => part.length > 0 && part !== "?" && part !== ".");
  return parts.at(-1) ?? "";
}

/**
 * Fixed human text per native error code. The native message is never shown:
 * it can echo the picked or typed path.
 */
export function addErrorKey(error: unknown): Ui2TranslationKey {
  const message = error instanceof Error ? error.message : typeof error === "string" ? error : "";
  if (/^MP_SOURCE_PICKER_BUSY\b/.test(message)) return "src.err.busy";
  if (/^MP_SOURCE_NOT_LOCAL\b/.test(message)) return "src.err.notLocal";
  if (/^MP_SOURCE_NETWORK\b/.test(message)) return "src.err.network";
  if (/^MP_STATE_UNSAFE_PATH\b/.test(message)) return "src.err.unsafe";
  return "src.err.add";
}
