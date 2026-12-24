import type { Ui2TranslationKey } from "../i18n/index.js";

/**
 * MP-UI2-11: the little Home needs from existing owner commands. Guards keep
 * only display fields; paths and scores are dropped here so they can never reach
 * the page. The ID is kept only to open the row (MP-R1-WP09.8, U6), never shown.
 */

export interface RecentChat {
  id?: string;
  title: string;
  provider: string;
  capturedAt: string;
  partial: boolean;
}

export interface LatestMemory {
  key?: string;
  statement: string;
  recordedAt: number;
  topicName?: string;
}

export interface LatestMemoriesSummary {
  total: number;
  items: LatestMemory[];
}

function record(value: unknown): Record<string, unknown> | null {
  return typeof value === "object" && value !== null && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

const isCount = (value: unknown): value is number => typeof value === "number" && Number.isSafeInteger(value) && value >= 0;

/** Saved chats = archive sources in the search index. */
export function asChatCount(value: unknown): number | null {
  const sources = record(value)?.sources;
  return isCount(sources) ? sources : null;
}

export function asRecentChats(value: unknown, limit: number): RecentChat[] | null {
  if (!Array.isArray(value)) return null;
  const out: RecentChat[] = [];
  for (const item of value) {
    const row = record(item);
    if (!row || typeof row.captured_at !== "string") continue;
    out.push({
      ...(typeof row.id === "string" && row.id ? { id: row.id } : {}),
      title: typeof row.title === "string" ? row.title.trim() : "",
      provider: typeof row.provider === "string" ? row.provider : "",
      capturedAt: row.captured_at,
      partial: typeof row.completeness === "string" && row.completeness !== "complete",
    });
  }
  out.sort((a, b) => Date.parse(b.capturedAt) - Date.parse(a.capturedAt) || 0);
  return out.slice(0, limit);
}

export function asMemories(value: unknown): LatestMemoriesSummary | null {
  const obj = record(value);
  if (!obj || !Array.isArray(obj.items) || !isCount(obj.total)) return null;
  const out: Array<LatestMemory & { active: boolean }> = [];
  for (const item of obj.items) {
    const row = record(item);
    if (!row || typeof row.title !== "string" || !Number.isFinite(row.updated_at_ms)) continue;
    const topicName = typeof row.topic_name === "string" ? row.topic_name.trim() : "";
    out.push({
      ...(typeof row.key === "string" && row.key ? { key: row.key } : {}),
      statement: row.title.trim(),
      recordedAt: row.updated_at_ms as number,
      ...(topicName ? { topicName } : {}),
      active: row.status === undefined || row.status === "active",
    });
  }
  out.sort((a, b) => Number(b.active) - Number(a.active) || b.recordedAt - a.recordedAt);
  return {
    total: obj.total,
    items: out.map(({ active: _active, ...memory }) => memory),
  };
}

/** Folders the owner approved (pending and removed ones are not "shared"). */
export function asSharedFolderCount(value: unknown): number | null {
  if (!Array.isArray(value)) return null;
  return value.filter((item) => record(item)?.approval_state === "approved").length;
}

export const asConfigured = (value: unknown): boolean | null => {
  const configured = record(value)?.configured;
  return typeof configured === "boolean" ? configured : null;
};

export const asExtensionRegistered = (value: unknown): boolean | null => {
  const browsers = record(value)?.registered_browsers;
  return Array.isArray(browsers) ? browsers.length > 0 : null;
};

export const asRunning = (value: unknown): boolean | null => {
  const running = record(value)?.running;
  return typeof running === "boolean" ? running : null;
};

/** Brand names come from the catalog; an unknown provider is never echoed raw. */
export function providerKey(provider: string): Ui2TranslationKey {
  const name = provider.toLowerCase();
  if (name.includes("chatgpt") || name === "openai") return "prov.chatgpt";
  if (name.includes("claude") || name === "anthropic") return "prov.claude";
  if (name.includes("gemini") || name === "google") return "prov.gemini";
  return "prov.other";
}
