/**
 * MP-R1-WP07: shapes returned by the owner-only Constellation commands
 * (`src-tauri/src/constellation_commands.rs`, `crates/state-core/src/curated_graph.rs`).
 * Everything here is derived, AI-written text with provenance, never raw evidence.
 */
export type CuratedKind =
  | "topic"
  | "entity"
  | "concept"
  | "decision"
  | "fact"
  | "question"
  | "task"
  | "event"
  | "artifact";

export type CuratedRel =
  | "part_of"
  | "about"
  | "depends_on"
  | "supports"
  | "contradicts"
  | "supersedes"
  | "decided_in"
  | "mentions"
  | "related_to";

export type CuratedStatus = "active" | "superseded" | "retired";
export type Assertion = "user" | "model" | "import" | "deterministic";

export interface GraphTopic {
  slug: string;
  name: string;
  is_project: boolean;
  node_count: number;
}

export interface GraphNode {
  key: string;
  topic_slug: string;
  topic_name: string;
  kind: CuratedKind;
  title: string;
  summary: string;
  status: CuratedStatus;
  degree: number;
}

export interface GraphEdge {
  from_key: string;
  rel: CuratedRel;
  to_key: string;
}

export interface ConstellationGraph {
  topics: GraphTopic[];
  topics_truncated: boolean;
  nodes: GraphNode[];
  edges: GraphEdge[];
  truncated: boolean;
  store_empty: boolean;
}

export interface NodeLink {
  key: string;
  title: string;
  status: CuratedStatus;
}

export interface NodeRelation {
  rel: CuratedRel;
  outgoing: boolean;
  other: NodeLink;
}

export interface NodeRevision {
  rev: number;
  op: string;
  summary: string;
  recorded_at_ms: number;
  asserted_by: Assertion;
  is_current: boolean;
}

export interface NodeDetail {
  key: string;
  topic_slug: string;
  topic_name: string;
  kind: CuratedKind;
  title: string;
  summary: string;
  body: string | null;
  aliases: string[];
  status: CuratedStatus;
  asserted_by: Assertion;
  supersedes: NodeLink | null;
  superseded_by: NodeLink | null;
  relations: NodeRelation[];
  relations_truncated: boolean;
  revisions: NodeRevision[];
  evidence: { source_count: number; passage_count: number; quotes: string[] };
  updated_at_ms: number;
  current_rev: number;
  model_id: string | null;
}

export type ReviewChange = "new" | "changed" | "replaced" | "removed" | "linked" | "unlinked";
export type ReviewReason = "conflict" | "risky" | "low_confidence";

export interface ReviewItem {
  item_ref: string;
  change: ReviewChange;
  kind: CuratedKind | null;
  title: string;
  summary: string | null;
  rel: CuratedRel | null;
  other_title: string | null;
  evidence_count: number;
  confidence: number | null;
  reasons: ReviewReason[];
}

export interface StagedPackageMember {
  source_id: string;
  removed: boolean;
}

export interface StagedPackageChat {
  source_id: string;
  provider: string;
  title: string;
  captured_at: string;
}

export interface StagedSummary {
  generation_id: string;
  topic_slug: string;
  topic_name: string;
  asserted_by: Assertion;
  created_at_ms: number;
  item_count: number;
  staged_by_display_name?: string | null;
  topic_is_new?: boolean;
}

export interface StagedReview {
  generation_id: string;
  topic_slug: string;
  topic_name: string;
  asserted_by: Assertion;
  created_at_ms: number;
  total: number;
  counts: Record<ReviewChange, number>;
  conflict_count: number;
  exception_total: number;
  withheld: number;
  exceptions: ReviewItem[];
  exceptions_truncated: boolean;
  sample: ReviewItem[];
  can_publish: boolean;
  staged_by_display_name?: string | null;
  topic_is_new?: boolean;
  is_package?: boolean;
  package_members?: StagedPackageMember[];
}

const KINDS: readonly string[] = ["topic", "entity", "concept", "decision", "fact", "question", "task", "event", "artifact"];
const RELS: readonly string[] = ["part_of", "about", "depends_on", "supports", "contradicts", "supersedes", "decided_in", "mentions", "related_to"];
const STATUSES: readonly string[] = ["active", "superseded", "retired"];

export function isKind(value: unknown): value is CuratedKind {
  return typeof value === "string" && KINDS.includes(value);
}

export function isRel(value: unknown): value is CuratedRel {
  return typeof value === "string" && RELS.includes(value);
}

export function isStatus(value: unknown): value is CuratedStatus {
  return typeof value === "string" && STATUSES.includes(value);
}

/** A malformed answer is treated as unavailable, never rendered as an empty map. */
export function asGraph(value: unknown): ConstellationGraph | null {
  const candidate = value as Partial<ConstellationGraph> | null | undefined;
  if (
    !candidate ||
    !Array.isArray(candidate.nodes) ||
    !Array.isArray(candidate.edges) ||
    !Array.isArray(candidate.topics) ||
    typeof candidate.store_empty !== "boolean"
  ) {
    return null;
  }
  const nodes = candidate.nodes.filter(
    (n) => n && typeof n.key === "string" && typeof n.title === "string" && isKind(n.kind) && isStatus(n.status),
  );
  const keys = new Set(nodes.map((n) => n.key));
  const edges = candidate.edges.filter(
    (e) => e && isRel(e.rel) && keys.has(e.from_key) && keys.has(e.to_key),
  );
  return {
    topics: candidate.topics.filter((t) => t && typeof t.slug === "string" && typeof t.name === "string"),
    topics_truncated: candidate.topics_truncated === true,
    nodes,
    edges,
    truncated: candidate.truncated === true,
    store_empty: candidate.store_empty,
  };
}
