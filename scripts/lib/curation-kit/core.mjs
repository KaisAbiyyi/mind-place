/**
 * MP-R1-WP06: pure, deterministic core of the curation agent kit.
 *
 * Models read and judge; this module does everything that must be exact so the WP04 gate accepts it:
 * - turns a quoted passage into the Unicode character span and SHA-256 the gate checks (`resolveQuote`);
 * - derives the same canonical key for the same thing in every worker (`deriveKey`), so parallel shards converge;
 * - validates drafted records against the CNF v1 limits before anything is sent (`normalizeDraft`);
 * - builds shard assignments from a plan, picks the audit sample and computes the quality score.
 *
 * Local checks are a convenience: Mind Place re-checks every record on the server. No I/O, no side effects.
 */
import crypto from 'node:crypto';

export const KIT_VERSION = 1;
export const RECONCILE_SHARD = 'reconcile';
export const KINDS = Object.freeze(['topic', 'entity', 'concept', 'decision', 'fact', 'question', 'task', 'event', 'artifact']);
export const RELS = Object.freeze(['part_of', 'about', 'depends_on', 'supports', 'contradicts', 'supersedes', 'decided_in', 'mentions', 'related_to']);
export const PROFILES = Object.freeze(['exact', 'detailed', 'brief']);
export const OPS = Object.freeze(['upsert', 'patch', 'supersede', 'retire', 'link', 'unlink']);
export const VERDICTS = Object.freeze(['supported', 'partial', 'unsupported', 'wrong_kind']);
/** Mirrors crates/state-core/src/curated.rs (CNF v1). */
export const LIMITS = Object.freeze({
  recordBytes: 8 * 1024,
  recordsPerSubmit: 200,
  evidencePerRecord: 16,
  titleChars: 120,
  summaryChars: 400,
  bodyBytes: 4 * 1024,
  attrs: 16,
  attrKeyChars: 48,
  attrStringChars: 512,
  aliases: 16,
  quoteBytes: 8 * 1024,
  slugChars: 64,
  reasonChars: 400,
});
export const AUDIT = Object.freeze({ perSubmit: 3, perRun: 24, excerptChars: 600 });

const SLUG_RE = /^[a-z0-9-]{1,64}$/;
const SRC_RE = /^src:v1:[0-9a-f]{64}$/;
const ATTR_KEY_RE = /^[a-z][a-z0-9_]{0,47}$/;
const utf8 = (s) => Buffer.byteLength(s, 'utf8');
const chars = (s) => Array.from(s);
const hasControl = (s) => /[\u0000-\u001f\u007f-\u009f]/.test(s);

export class DraftError extends Error {
  constructor(reason, detail) {
    super(detail);
    this.reason = reason;
  }
}
const fail = (reason, detail) => { throw new DraftError(reason, detail); };

export function sha256Span(text) {
  return `sha256:${crypto.createHash('sha256').update(text, 'utf8').digest('hex')}`;
}

/** `[start, end)` by Unicode scalar (code point) index, the unit the Rust gate uses. */
export function charSlice(text, start, end) {
  const cps = chars(text);
  if (start < 0 || end <= start || end > cps.length) return null;
  return cps.slice(start, end).join('');
}

// Characters a model tends to retype differently. Each folds to ONE character so indexes stay aligned.
const FOLD = new Map([
  ['‘', "'"], ['’', "'"], ['‚', "'"], ['‛', "'"], ['′', "'"],
  ['“', '"'], ['”', '"'], ['„', '"'], ['‟', '"'], ['″', '"'],
  ['‐', '-'], ['‑', '-'], ['‒', '-'], ['–', '-'], ['—', '-'], ['−', '-'],
]);
const isSpace = (c) => /\s/u.test(c);

/**
 * Builds a searchable string from code points. With `loose`, typographic quotes/dashes fold to ASCII and every
 * whitespace run becomes one space. Returns the string, the code-point index (in the ORIGINAL text) of each
 * emitted code point, and a UTF-16-unit to emitted-code-point map for `indexOf` results.
 */
function searchable(cps, loose) {
  let str = '';
  const orig = [];
  const unitToCp = [];
  let prevSpace = false;
  for (let i = 0; i < cps.length; i += 1) {
    let c = cps[i];
    if (loose) {
      if (isSpace(c)) {
        if (prevSpace) continue;
        c = ' ';
        prevSpace = true;
      } else {
        prevSpace = false;
        c = FOLD.get(c) ?? c;
      }
    }
    for (let u = 0; u < c.length; u += 1) unitToCp.push(orig.length);
    orig.push(i);
    str += c;
  }
  return { str, orig, unitToCp };
}

/**
 * Finds `quote` inside `text`. Exact match first; then a loose match that only forgives whitespace runs and
 * typographic quotes/dashes. The returned excerpt is always the ORIGINAL text of the span, so its hash and
 * (in `exact`) its quote are what the gate will recompute. Any occurrence is valid evidence (same text, same hash);
 * the first one is used.
 * @returns {{span:[number,number], excerpt:string, sha:string, match:'exact'|'loose'}}
 */
export function resolveQuote(text, quote) {
  if (typeof text !== 'string' || typeof quote !== 'string') fail('invalid_evidence', 'quote must be text');
  const q = quote.trim();
  if (!q) fail('invalid_evidence', 'empty quote');
  if (utf8(q) > LIMITS.quoteBytes) fail('limit', `quote longer than ${LIMITS.quoteBytes} bytes`);
  const cps = chars(text);
  for (const loose of [false, true]) {
    const hay = searchable(cps, loose);
    const needle = loose ? searchable(chars(q), true).str.trim() : q;
    if (!needle) continue;
    const at = hay.str.indexOf(needle);
    if (at < 0) continue;
    const first = hay.unitToCp[at];
    const last = hay.unitToCp[at + needle.length - 1];
    const start = hay.orig[first];
    const end = hay.orig[last] + 1;
    const excerpt = cps.slice(start, end).join('');
    return { span: [start, end], excerpt, sha: sha256Span(excerpt), match: loose ? 'loose' : 'exact' };
  }
  fail('quote_not_found', 'quote is not in the cited message (copy the words exactly)');
}

/** Deterministic CNF slug from a title: ASCII-folded, lower-case, `[a-z0-9-]{1,64}`. */
export function slugify(title) {
  const ascii = String(title).normalize('NFKD').replace(/[̀-ͯ]/g, '').toLowerCase();
  let slug = ascii.replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '');
  if (slug.length > LIMITS.slugChars) {
    const cut = slug.slice(0, LIMITS.slugChars);
    const at = cut.lastIndexOf('-');
    slug = (at >= 24 ? cut.slice(0, at) : cut).replace(/-+$/g, '');
  }
  if (!slug) slug = `item-${crypto.createHash('sha256').update(String(title), 'utf8').digest('hex').slice(0, 12)}`;
  return slug;
}

export function deriveKey(topicSlug, kind, title) {
  if (!SLUG_RE.test(topicSlug)) fail('invalid_key', 'topic slug is not a CNF slug');
  if (!KINDS.includes(kind)) fail('invalid_kind', `kind must be one of ${KINDS.join(', ')}`);
  return `${topicSlug}/${kind}/${slugify(title)}`;
}

export function parseKey(key) {
  const parts = typeof key === 'string' ? key.split('/') : [];
  if (parts.length !== 3 || !SLUG_RE.test(parts[0]) || !KINDS.includes(parts[1]) || !SLUG_RE.test(parts[2])) return null;
  return { topic: parts[0], kind: parts[1], slug: parts[2] };
}

/** A node reference in a draft: a canonical key, or `{kind, title}` from which the key is derived. */
function refKey(ref, topicSlug, field) {
  if (typeof ref === 'string') {
    const parsed = parseKey(ref);
    if (!parsed) fail('invalid_key', `${field} is not a key <topic>/<kind>/<slug>`);
    if (parsed.topic !== topicSlug) fail('topic_mismatch', `${field} belongs to another topic`);
    return ref;
  }
  if (ref && typeof ref === 'object' && typeof ref.title === 'string') return deriveKey(topicSlug, ref.kind, ref.title);
  return fail('invalid_key', `${field} must be a key or {"kind","title"}`);
}

function text(value, field, max, { optional = false } = {}) {
  if (value === undefined || value === null) {
    if (optional) return undefined;
    fail('missing_field', `${field} is required`);
  }
  if (typeof value !== 'string') fail('invalid_field', `${field} must be text`);
  const t = value.trim();
  if (!t) fail('missing_field', `${field} is empty`);
  if (chars(t).length > max) fail('limit', `${field} longer than ${max} characters`);
  if (hasControl(t.replace(/[\n\t]/g, ' ')) || (field === 'title' && /[\n\t]/.test(t))) fail('invalid_field', `${field} has control characters`);
  return t;
}

function attrs(value) {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'object' || Array.isArray(value)) fail('invalid_field', 'attrs must be a flat object');
  const keys = Object.keys(value).sort();
  if (keys.length > LIMITS.attrs) fail('limit', `at most ${LIMITS.attrs} attrs`);
  const out = {};
  for (const k of keys) {
    if (!ATTR_KEY_RE.test(k)) fail('invalid_field', `attr name "${k}" must be lower_snake_case`);
    const v = value[k];
    if (typeof v === 'boolean' || (typeof v === 'number' && Number.isFinite(v))) out[k] = v;
    else if (typeof v === 'string' && chars(v).length <= LIMITS.attrStringChars && !hasControl(v)) out[k] = v;
    else fail('invalid_field', `attr "${k}" must be a short text, number or true/false`);
  }
  return out;
}

function aliases(value) {
  if (value === undefined || value === null) return undefined;
  if (!Array.isArray(value)) fail('invalid_field', 'aliases must be a list');
  const set = [...new Set(value.map((a) => text(a, 'alias', LIMITS.titleChars)))].sort();
  if (set.length > LIMITS.aliases) fail('limit', `at most ${LIMITS.aliases} aliases`);
  return set;
}

function confidence(value) {
  if (value === undefined || value === null) return undefined;
  if (typeof value !== 'number' || !Number.isFinite(value) || value < 0 || value > 1) fail('invalid_field', 'confidence must be between 0 and 1');
  return value;
}

function baseRev(value, min, fallback) {
  if (value === undefined || value === null) {
    if (fallback !== undefined) return fallback;
    fail('missing_field', 'base_rev is required');
  }
  if (!Number.isInteger(value) || value < min) fail('invalid_field', `base_rev must be an integer >= ${min}`);
  return value;
}

/**
 * Resolves draft evidence `{src, msg, quote}` (`src` may be `#n`, the n-th slice of the assignment) into CNF
 * evidence. `messageText(src, msg)` returns the message text or undefined when it was not loaded.
 */
export function resolveEvidence(list, ctx) {
  if (!Array.isArray(list) || list.length === 0) fail('missing_evidence', 'every record needs at least one evidence quote');
  if (list.length > LIMITS.evidencePerRecord) fail('limit', `at most ${LIMITS.evidencePerRecord} evidence refs`);
  const out = [];
  const seen = new Set();
  for (const ref of list) {
    if (!ref || typeof ref !== 'object') fail('invalid_evidence', 'evidence must be {"src","msg","quote"}');
    const src = ctx.resolveSrc(ref.src);
    if (!Number.isInteger(ref.msg) || ref.msg < 0) fail('invalid_evidence', 'msg must be the message number shown by read');
    if (!ctx.inWindow(src, ref.msg)) fail('outside_shard', `message ${ref.msg} of ${ref.src} is not in this assignment`);
    const body = ctx.messageText(src, ref.msg);
    if (typeof body !== 'string') fail('message_not_loaded', `message ${ref.msg} of ${ref.src} could not be read`);
    let span;
    let excerpt;
    if (typeof ref.quote === 'string') {
      ({ span, excerpt } = resolveQuote(body, ref.quote));
    } else if (Array.isArray(ref.span) && ref.span.length === 2) {
      excerpt = charSlice(body, ref.span[0], ref.span[1]);
      if (excerpt === null) fail('invalid_evidence', 'span is outside the message');
      span = [ref.span[0], ref.span[1]];
    } else {
      fail('invalid_evidence', 'evidence needs a quote');
    }
    const id = `${src}|${ref.msg}|${span[0]}|${span[1]}`;
    if (seen.has(id)) continue;
    seen.add(id);
    const item = { src, msg: ref.msg, span, sha: sha256Span(excerpt) };
    if (ctx.profile === 'exact') item.quote = excerpt;
    out.push({ item, excerpt });
  }
  return out;
}

/**
 * Turns one drafted record into a canonical CNF v1 record (fixed field order, so output is byte-stable).
 * `ctx`: { topicSlug, profile, resolveSrc, inWindow, messageText, revOf(key) -> number|undefined }.
 * @returns {{record:object, line:string, key:string, excerpts:string[]}}
 */
export function normalizeDraft(draft, ctx) {
  if (!draft || typeof draft !== 'object' || Array.isArray(draft)) fail('invalid_record', 'a record must be one JSON object');
  const op = draft.op ?? 'upsert';
  if (!OPS.includes(op)) fail('invalid_op', `op must be one of ${OPS.join(', ')}`);
  const ev = resolveEvidence(draft.evidence, ctx);
  const evidence = ev.map((e) => e.item);
  const excerpts = ev.map((e) => e.excerpt);
  let record;
  let key;
  if (op === 'upsert' || op === 'supersede') {
    const kind = draft.kind;
    if (!KINDS.includes(kind)) fail('invalid_kind', `kind must be one of ${KINDS.join(', ')}`);
    const title = text(draft.title, 'title', LIMITS.titleChars);
    key = draft.key !== undefined ? refKey(draft.key, ctx.topicSlug, 'key') : deriveKey(ctx.topicSlug, kind, title);
    if (parseKey(key).kind !== kind) fail('invalid_key', 'key kind differs from kind');
    record = { op, key, kind };
    if (op === 'supersede') {
      record.supersedes = refKey(draft.supersedes, ctx.topicSlug, 'supersedes');
      if (record.supersedes === key) fail('invalid_key', 'a node cannot supersede itself');
    }
    record.title = title;
    record.summary = text(draft.summary, 'summary', LIMITS.summaryChars);
    const body = text(draft.body, 'body', Number.MAX_SAFE_INTEGER, { optional: true });
    if (body !== undefined) {
      if (ctx.profile === 'brief') fail('body_not_allowed', 'body is not allowed in the brief profile');
      if (utf8(body) > LIMITS.bodyBytes) fail('limit', `body larger than ${LIMITS.bodyBytes} bytes`);
      record.body = body;
    }
    const a = attrs(draft.attrs);
    if (a && Object.keys(a).length) record.attrs = a;
    const al = aliases(draft.aliases);
    if (al && al.length) record.aliases = al;
    record.evidence = evidence;
    const c = confidence(draft.confidence);
    if (c !== undefined) record.confidence = c;
    record.base_rev = baseRev(draft.base_rev, 0, op === 'upsert' ? (ctx.revOf?.(key) ?? 0) : 0);
  } else if (op === 'patch') {
    key = refKey(draft.key, ctx.topicSlug, 'key');
    record = { op, key };
    const title = text(draft.title, 'title', LIMITS.titleChars, { optional: true });
    if (title !== undefined) record.title = title;
    const summary = text(draft.summary, 'summary', LIMITS.summaryChars, { optional: true });
    if (summary !== undefined) record.summary = summary;
    const body = text(draft.body, 'body', Number.MAX_SAFE_INTEGER, { optional: true });
    if (body !== undefined) {
      if (ctx.profile === 'brief') fail('body_not_allowed', 'body is not allowed in the brief profile');
      if (utf8(body) > LIMITS.bodyBytes) fail('limit', `body larger than ${LIMITS.bodyBytes} bytes`);
      record.body = body;
    }
    if (draft.clear_body === true) {
      if (body !== undefined) fail('invalid_field', 'clear_body and body together');
      record.clear_body = true;
    }
    const a = attrs(draft.attrs);
    if (a) record.attrs = a;
    const al = aliases(draft.aliases);
    if (al) record.aliases = al;
    record.evidence = evidence;
    const c = confidence(draft.confidence);
    if (c !== undefined) record.confidence = c;
    record.base_rev = baseRev(draft.base_rev, 1, ctx.revOf?.(key));
  } else if (op === 'retire') {
    key = refKey(draft.key, ctx.topicSlug, 'key');
    record = { op, key };
    const reason = text(draft.reason, 'reason', LIMITS.reasonChars, { optional: true });
    if (reason !== undefined) record.reason = reason;
    record.evidence = evidence;
    record.base_rev = baseRev(draft.base_rev, 1, ctx.revOf?.(key));
  } else {
    if (!RELS.includes(draft.rel)) fail('invalid_rel', `rel must be one of ${RELS.join(', ')}`);
    const from = refKey(draft.from, ctx.topicSlug, 'from');
    const to = refKey(draft.to, ctx.topicSlug, 'to');
    if (from === to) fail('invalid_key', 'a link needs two different nodes');
    key = from;
    record = { op, from, rel: draft.rel, to, evidence };
    if (op === 'link') {
      const c = confidence(draft.confidence);
      if (c !== undefined) record.confidence = c;
    }
  }
  const line = JSON.stringify(record);
  if (utf8(line) > LIMITS.recordBytes) fail('limit', `record larger than ${LIMITS.recordBytes} bytes; shorten text or cite fewer quotes`);
  return { record, line, key, excerpts };
}

// ---------------------------------------------------------------------------------------------------------
// Plan -> assignments

/**
 * Compact per-shard assignment a worker passes back to `read` and `submit`. `stagedTopic` marks a plan for a topic
 * the agent proposed and the owner has not published yet: it has no published nodes and no readable index.
 */
export function assignmentsFromPlan(plan, { stagedTopic = false } = {}) {
  if (!plan || typeof plan.run_id !== 'string' || !Array.isArray(plan.shards)) throw new Error('not a curation plan');
  const base = { v: KIT_VERSION, kind: 'assignment', run_id: plan.run_id, topic: plan.topic_slug, profile: plan.profile };
  if (stagedTopic) base.staged_topic = true;
  const slice = (s) => ({ src: s.source_id, archive_id: s.archive_id, snapshot_id: s.snapshot_id, from: s.start_msg, to: s.end_msg, title: s.title });
  const out = plan.shards.map((shard) => ({
    ...base,
    shard_id: shard.shard_id,
    messages: shard.message_count,
    chars: shard.char_count,
    slices: shard.slices.map(slice),
  }));
  if (out.length) {
    // The reserved reconcile shard may cite anything the run covered.
    const union = new Map();
    for (const a of out) for (const s of a.slices) {
      const cur = union.get(s.src);
      if (!cur) union.set(s.src, { ...s });
      else {
        cur.from = Math.min(cur.from, s.from);
        cur.to = Math.max(cur.to, s.to);
      }
    }
    out.push({ ...base, shard_id: RECONCILE_SHARD, messages: 0, chars: 0, slices: [...union.values()] });
  }
  return out;
}

export function parseAssignment(value) {
  const a = typeof value === 'string' ? JSON.parse(value) : value;
  const ok = a && a.kind === 'assignment' && a.v === KIT_VERSION && typeof a.run_id === 'string' && typeof a.shard_id === 'string'
    && SLUG_RE.test(a.topic ?? '') && PROFILES.includes(a.profile) && Array.isArray(a.slices) && a.slices.length > 0
    && a.slices.every((s) => SRC_RE.test(s.src) && typeof s.archive_id === 'string' && typeof s.snapshot_id === 'string'
      && Number.isInteger(s.from) && Number.isInteger(s.to) && s.from >= 0 && s.to > s.from);
  if (!ok) throw new Error('The first input line must be an assignment line printed by "plan" (unchanged).');
  return a;
}

/** Evidence context over one assignment and a map `src -> Map(msg -> text)`. */
export function evidenceContext(assignment, texts, revOf) {
  const bySrc = new Map(assignment.slices.map((s) => [s.src, s]));
  return {
    topicSlug: assignment.topic,
    profile: assignment.profile,
    revOf,
    resolveSrc(raw) {
      if (typeof raw === 'string' && /^#\d+$/.test(raw)) {
        const s = assignment.slices[Number(raw.slice(1)) - 1];
        if (!s) fail('invalid_evidence', `${raw} is not a source of this assignment`);
        return s.src;
      }
      if (typeof raw !== 'string' || !SRC_RE.test(raw)) fail('invalid_evidence', 'src must be #n from read, or a src:v1: id');
      if (!bySrc.has(raw)) fail('outside_shard', 'that source is not in this assignment');
      return raw;
    },
    inWindow(src, msg) {
      const s = bySrc.get(src);
      return Boolean(s) && msg >= s.from && msg < s.to;
    },
    messageText: (src, msg) => texts.get(src)?.get(msg),
  };
}

// ---------------------------------------------------------------------------------------------------------
// Audit sample and quality score

const rank = (...parts) => crypto.createHash('sha256').update(parts.join('\u0000'), 'utf8').digest('hex');

/** Deterministic sample of accepted items: `ceil(sqrt(n))`, at most `max`, ordered by a seeded hash. */
export function pickAuditSample(runId, shardId, accepted, max = AUDIT.perSubmit) {
  const n = Math.min(max, Math.ceil(Math.sqrt(accepted.length)));
  return accepted
    .map((item) => ({ item, r: rank(runId, shardId, item.key, String(item.i)) }))
    .sort((a, b) => (a.r < b.r ? -1 : a.r > b.r ? 1 : 0))
    .slice(0, n)
    .map((x) => x.item);
}

/** Run-level audit list from all shard summaries: at most `AUDIT.perRun`, in the same seeded order. */
export function auditQueue(summaries, max = AUDIT.perRun) {
  const items = [];
  for (const s of summaries) for (const a of s.audit ?? []) items.push({ run_id: s.run_id, shard_id: s.shard_id, generation_id: s.generation_id, ...a });
  return items
    .map((a) => ({ a, r: rank(a.run_id, a.shard_id, a.key, String(a.i)) }))
    .sort((x, y) => (x.r < y.r ? -1 : x.r > y.r ? 1 : 0))
    .slice(0, max)
    .map((x) => x.a);
}

const ratio = (a, b) => (b > 0 ? a / b : 0);
const round3 = (x) => Math.round(x * 1000) / 1000;

/**
 * Per-generation quality score. Inputs are shard summaries (from `submit`), audit verdicts and the plan summary.
 * Advice for the owner, never authority: the owner publishes in Mind Place.
 */
export function scoreGeneration({ plan, summaries, verdicts }) {
  const byGen = new Map();
  for (const s of summaries) {
    const gen = s.generation_id ?? '(not staged)';
    if (!byGen.has(gen)) byGen.set(gen, []);
    byGen.get(gen).push(s);
  }
  const reports = [];
  for (const [generation, list] of byGen) {
    const submitted = list.reduce((n, s) => n + s.submitted, 0);
    const accepted = list.reduce((n, s) => n + s.accepted, 0);
    const conflicts = list.reduce((n, s) => n + (s.conflicts?.length ?? 0), 0);
    const duplicates = list.reduce((n, s) => n + (s.duplicates?.length ?? 0), 0);
    const merges = list.reduce((n, s) => n + (s.merges?.length ?? 0), 0);
    const reasons = {};
    for (const s of list) for (const r of s.rejected ?? []) reasons[r.reason] = (reasons[r.reason] ?? 0) + 1;
    const worked = new Set(list.filter((s) => s.shard_id !== RECONCILE_SHARD).map((s) => s.shard_id));
    const planned = plan?.shard_count ?? worked.size;
    const keys = new Set(list.flatMap((s) => (s.audit ?? []).map((a) => `${s.shard_id}|${a.i}`)));
    const mine = verdicts.filter((v) => keys.has(`${v.shard_id}|${v.i}`));
    const count = Object.fromEntries(VERDICTS.map((v) => [v, mine.filter((m) => m.verdict === v).length]));
    // Duplicates of a node another shard staged first are convergence, not failures.
    const considered = Math.max(submitted - duplicates, 0);
    const g = ratio(accepted, considered);
    const w = planned > 0 ? Math.min(1, worked.size / planned) : 1;
    const c = ratio(conflicts, Math.max(considered, 1));
    const a = mine.length ? (count.supported + 0.5 * count.partial) / mine.length : 0;
    const score = Math.round(100 * (0.45 * a + 0.3 * g + 0.15 * w + 0.1 * (1 - c)));
    const why = [];
    if (accepted === 0) why.push('nothing was accepted');
    if (count.unsupported) why.push(`${count.unsupported} audited record(s) not supported by their evidence`);
    if (accepted > 0 && mine.length === 0) why.push('no audited records');
    else if (mine.length && a < 0.6) why.push('audit support below 0.6');
    let recommendation = 'ready_for_owner_review';
    if (why.length) recommendation = 'do_not_publish';
    else {
      if (score < 80) why.push('score below 80');
      if (count.wrong_kind) why.push(`${count.wrong_kind} audited record(s) with the wrong kind`);
      if (w < 1) why.push(`${planned - worked.size} planned shard(s) never submitted`);
      if (why.length) recommendation = 'review_closely';
    }
    reports.push({
      kind: 'quality_report',
      v: KIT_VERSION,
      run_id: list[0].run_id,
      generation_id: generation,
      score,
      recommendation,
      reasons: why,
      metrics: {
        submitted, accepted, conflicts, duplicates, merges, rejected_by_reason: reasons,
        shards_planned: planned, shards_worked: worked.size,
        gate_pass_rate: round3(g), shard_completion: round3(w), conflict_rate: round3(c), audit_support: round3(a),
        audited: mine.length, verdicts: count,
      },
    });
  }
  return reports;
}
