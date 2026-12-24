/**
 * MP-UI2-11: Global Search results, reduced to what a row may show. Guards drop
 * scores, virtual paths and versions here, so they never reach the DOM. The ID of
 * a chat or memory is kept only to open it (MP-R1-WP09.8, U6).
 */

export type SearchGroup = "mem" | "chats" | "map" | "files";

export interface SearchRow {
  title: string;
  meta: string;
  /** What to open when the row is chosen. It is never shown. */
  id?: string;
}

export const MAX_TITLE_CHARS = 120;
export const MAX_META_CHARS = 140;
export const MAX_QUERY_CHARS = 200;

export function clip(text: string, max: number): string {
  const flat = text.replace(/\s+/g, " ").trim();
  return flat.length > max ? `${flat.slice(0, max - 1).trimEnd()}…` : flat;
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

const text = (value: unknown): string => (typeof value === "string" ? value : "");

const identity = (value: unknown): { id?: string } => (text(value) ? { id: text(value) } : {});

/** `list_curated_memories`: one row per curated memory item. */
export function memoryRows(value: unknown): SearchRow[] | null {
  const items = record(value)?.items;
  if (!Array.isArray(items)) return null;
  const out: SearchRow[] = [];
  for (const item of items) {
    const row = record(item);
    const title = text(row?.title);
    if (!title.trim()) continue;
    const topic = text(row?.topic_name);
    const summary = text(row?.summary);
    out.push({
      title: clip(title, MAX_TITLE_CHARS),
      meta: clip(summary || topic, MAX_META_CHARS),
      ...identity(row?.key),
    });
  }
  return out;
}

/** `search_archive_index`: one row per chat even when several messages match. */
export function chatRows(value: unknown): SearchRow[] | null {
  if (!Array.isArray(value)) return null;
  const seen = new Set<string>();
  const out: SearchRow[] = [];
  for (const item of value) {
    const hit = record(item);
    if (!hit) continue;
    const chat = text(hit.archive_id) || text(hit.source_id);
    if (!chat || seen.has(chat)) continue;
    seen.add(chat);
    out.push({ title: clip(text(hit.title), MAX_TITLE_CHARS), meta: clip(text(hit.snippet), MAX_META_CHARS), ...identity(hit.archive_id) });
  }
  return out;
}

/** `read_constellation(find)`: map items with their topic. */
export function mapRows(value: unknown): SearchRow[] | null {
  const nodes = record(value)?.nodes;
  if (!Array.isArray(nodes)) return null;
  const out: SearchRow[] = [];
  for (const item of nodes) {
    const node = record(item);
    const title = text(node?.title);
    if (title.trim()) out.push({ title: clip(title, MAX_TITLE_CHARS), meta: clip(text(node?.topic_name), MAX_META_CHARS), ...identity(node?.key) });
  }
  return out;
}

/** Only a file's own name: never the virtual path or folder namespace. */
export function fileName(uri: string): string {
  const parts = uri.split(/[\\/]/).filter(Boolean);
  return parts[parts.length - 1] ?? "";
}

/** `search_document_index`: one row per file. */
export function fileRows(value: unknown): SearchRow[] | null {
  if (!Array.isArray(value)) return null;
  const seen = new Set<string>();
  const out: SearchRow[] = [];
  for (const item of value) {
    const hit = record(item);
    const uri = text(hit?.uri);
    if (!uri || seen.has(uri)) continue;
    seen.add(uri);
    out.push({ title: clip(fileName(uri), MAX_TITLE_CHARS), meta: clip(text(hit?.snippet), MAX_META_CHARS) });
  }
  return out;
}
