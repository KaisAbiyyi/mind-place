/**
 * MP-UI2-05: shapes returned by the owner-only memory commands
 * (`list_memory_inspection`, `get_memory_inspection`, `resolve_memory_evidence_chats`,
 * `resolve_curated_node_chats`). Memories are derived assertions with provenance,
 * never raw evidence. A malformed answer is treated as unavailable.
 */

export interface MemoryClaim {
  id: string;
  statement: string;
  asserted_by: string;
  epistemic_origin: string;
  revision: number;
  status: string;
  recorded_at_ms: number;
  evidence: ReadonlyArray<{ source_ref: string; evidence_kind: string }>;
}

export interface RankedMemory {
  claim: MemoryClaim;
  disposition: string;
  related_claim_ids: string[];
}

export interface MemoryRevision {
  revision: number;
  recorded_at_ms: number;
  event_type: string;
  status: string;
  reason: string | null;
  evidence_count: number;
}

export interface MemoryRelation {
  other_claim_id: string;
  direction: "outgoing" | "incoming";
  relation: string;
}

export interface MemoryDetail {
  ranked: RankedMemory;
  history: MemoryRevision[];
  relations: MemoryRelation[];
}

/** One archive chat behind a memory or a Constellation item (catalogue metadata only). */
export interface EvidenceChat {
  id: string;
  provider: string;
  title: string;
  captured_at: string;
  message_count: number;
}

const isString = (value: unknown): value is string => typeof value === "string";
const isNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

function asClaim(value: unknown): MemoryClaim | null {
  const c = value as Partial<MemoryClaim> | null | undefined;
  if (!c || !isString(c.id) || !isString(c.statement) || !isNumber(c.revision) || !isNumber(c.recorded_at_ms)) {
    return null;
  }
  return {
    id: c.id,
    statement: c.statement,
    asserted_by: isString(c.asserted_by) ? c.asserted_by : "",
    epistemic_origin: isString(c.epistemic_origin) ? c.epistemic_origin : "",
    revision: c.revision,
    status: isString(c.status) ? c.status : "",
    recorded_at_ms: c.recorded_at_ms,
    evidence: Array.isArray(c.evidence) ? c.evidence.filter((e) => e && isString(e.source_ref)) : [],
  };
}

function asRanked(value: unknown): RankedMemory | null {
  const r = value as Partial<RankedMemory> | null | undefined;
  const claim = asClaim(r?.claim);
  if (!r || !claim) return null;
  return {
    claim,
    disposition: isString(r.disposition) ? r.disposition : "",
    related_claim_ids: Array.isArray(r.related_claim_ids) ? r.related_claim_ids.filter(isString) : [],
  };
}

export function asMemoryList(value: unknown): RankedMemory[] | null {
  if (!Array.isArray(value)) return null;
  return value.map(asRanked).filter((r): r is RankedMemory => r !== null).slice(0, 50);
}

export function asMemoryDetail(value: unknown, expectedId: string): MemoryDetail | null | "gone" {
  if (value === null) return "gone";
  const d = value as { ranked?: unknown; history?: unknown; relations?: unknown } | undefined;
  const ranked = asRanked(d?.ranked);
  // A detail for another memory than the one asked for is refused, never shown.
  if (!d || !ranked || ranked.claim.id !== expectedId) return null;
  const history = Array.isArray(d.history)
    ? d.history
        .map((h: Record<string, unknown>) =>
          h && isNumber(h.revision) && isNumber(h.recorded_at_ms)
            ? {
                revision: h.revision,
                recorded_at_ms: h.recorded_at_ms,
                event_type: isString(h.event_type) ? h.event_type : "",
                status: isString(h.status) ? h.status : "",
                reason: isString(h.reason) && h.reason.trim() ? h.reason : null,
                evidence_count: Array.isArray(h.evidence) ? h.evidence.length : 0,
              }
            : null,
        )
        .filter((h): h is MemoryRevision => h !== null)
    : [];
  const relations = Array.isArray(d.relations)
    ? d.relations
        .filter((r: Record<string, unknown>) => r && isString(r.other_claim_id) && isString(r.relation))
        .map((r: Record<string, unknown>) => ({
          other_claim_id: r.other_claim_id as string,
          direction: r.direction === "incoming" ? ("incoming" as const) : ("outgoing" as const),
          relation: r.relation as string,
        }))
    : [];
  return { ranked, history, relations };
}

/** At most 16 rows; anything malformed is dropped rather than guessed. */
export function asEvidenceChats(value: unknown): EvidenceChat[] {
  if (!Array.isArray(value)) return [];
  return value
    .filter(
      (c) => c && isString(c.id) && isString(c.title) && isString(c.provider) && isString(c.captured_at),
    )
    .slice(0, 16)
    .map((c) => ({
      id: c.id,
      provider: c.provider,
      title: c.title,
      captured_at: c.captured_at,
      message_count: isNumber(c.message_count) ? Math.max(0, Math.floor(c.message_count)) : 0,
    }));
}
