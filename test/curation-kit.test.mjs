// MP-R1-WP06: curation agent kit. Synthetic data only.
// The dry run here drives the helper against an in-process fake loopback MCP endpoint and pins the CNF lines it
// produces in test/fixtures/curation-kit/expected-cnf.json; crates/integration-core/tests/curation_kit_dry_run.rs
// replays exactly those lines through the real WP04 gate. Regenerate the pin with UPDATE_CURATION_GOLDEN=1.
import assert from 'node:assert/strict';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import test from 'node:test';
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import dryRunFixture from './fixtures/curation-kit/dry-run.json' with { type: 'json' };
import {
  AUDIT, DraftError, assignmentsFromPlan, auditQueue, charSlice, deriveKey, evidenceContext, normalizeDraft, parseKey,
  pickAuditSample, resolveQuote, scoreGeneration, sha256Span, slugify,
} from '../scripts/lib/curation-kit/core.mjs';
import { McpCallError, createClient } from '../scripts/lib/curation-kit/mcp-client.mjs';
import { findChats, formatRead, parseSubmitInput, planRefresh, planRun, proposeRun, readAssignment, submitShard } from '../scripts/lib/curation-kit/ops.mjs';
import { KIT_CLIENTS, renderKit } from '../scripts/lib/curation-kit/kit-files.mjs';
import { installKit, kitDrift } from '../scripts/curation-kit.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const FX_DIR = path.join(root, 'test/fixtures/curation-kit');
// A module import (not a file read) keeps the fixture a trusted constant for the client under test.
const fx = dryRunFixture;
const GOLDEN_FILE = path.join(FX_DIR, 'expected-cnf.json');
const TOKEN = 'mpc_v1_SYNTHETICtestKEYnotreal0123456789';
const KIT = path.join(root, 'scripts/curation-kit.mjs');

// ---------------------------------------------------------------------------------------------------------
// Fake loopback Mind Place: only the tools the kit uses, with the MP-SEC-11 envelope on every result. A topic
// proposed with topic_propose stays invisible to topic_index (400) until `state.publish()`, as in Mind Place.

function startFake({ envelope = true, deny = false } = {}) {
  const convBySrc = new Map(fx.conversations.map((c, i) => [c.source_id, { ...c, i }]));
  const state = { published: new Map(), staged: new Map(), calls: [], runId: null, proposed: null };
  const PROPOSED_ID = 'topic:v1:proposed';
  const plan = (args, topic = fx.topic) => {
    const filter = args.source_ids ? new Set(args.source_ids) : null;
    const shards = fx.expected_shards
      .filter((s) => !filter || s.slices.some((x) => filter.has(x.source_id)))
      .map((s) => ({
        shard_id: s.shard_id,
        message_count: s.slices.reduce((n, x) => n + x.end_msg - x.start_msg, 0),
        char_count: 0,
        slices: s.slices.map((x) => {
          const c = convBySrc.get(x.source_id);
          return { source_id: x.source_id, archive_id: 'arch:v1:fake', snapshot_id: `snap:v1:${c.i}`, provider: c.provider, title: c.title, captured_at: '2026-12-01T10:00:00Z', start_msg: x.start_msg, end_msg: x.end_msg, message_count: x.end_msg - x.start_msg, char_count: 0 };
        }),
      }));
    state.runId = filter ? 'run:v1:fakerefresh0000000000000' : 'run:v1:fakerun00000000000000000';
    state.staged = new Map();
    return {
      run_id: state.runId, plan_sha256: 'sha256:fake', plan_mac: 'hmac-sha256:fake', topic_id: topic.id, topic_slug: topic.slug,
      profile: args.profile ?? 'detailed', total_topic_sources: 2, covered_sources: 0, uncovered_sources: 2, candidate_sources: 2,
      shard_count: shards.length, truncated: false, shards,
    };
  };
  const fetch = (args) => {
    const c = convBySrc.get(args.source_id);
    const start = args.cursor?.message_index ?? 0;
    const segments = [];
    // Two messages per page; message 3 arrives as two byte segments (split on a code point boundary).
    for (let i = start; i < Math.min(start + 2, c.messages.length); i += 1) {
      const m = c.messages[i];
      const cps = Array.from(m.text);
      const parts = i === 3 ? [cps.slice(0, 7).join(''), cps.slice(7).join('')] : [m.text];
      let byte = 0;
      for (const part of parts) {
        const len = Buffer.byteLength(part);
        segments.push({ message_index: i, message_id: `m${i}`, role: m.role, model: null, authored_at: null, byte_start: byte, byte_end: byte + len, message_total_bytes: Buffer.byteLength(m.text), text: part });
        byte += len;
      }
    }
    const next = start + 2 < c.messages.length ? { message_index: start + 2, byte_offset: 0 } : null;
    return { source_id: args.source_id, archive_id: args.archive_id, snapshot_id: args.snapshot_id, segments, truncated: Boolean(next), next_cursor: next };
  };
  const propose = (args) => {
    if (args.slug) {
      if (args.slug === fx.topic.slug) return { error: [400, 'Invalid params'] };
      state.proposed = { id: PROPOSED_ID, slug: args.slug, name: args.name };
      const p = plan({ ...args, profile: args.profile ?? 'brief' }, state.proposed);
      state.runId = 'run:v1:fakeproposal00000000000000';
      return { ...p, run_id: state.runId };
    }
    if (args.topic_id !== fx.topic.id) return { error: [400, 'Invalid params'] };
    if (args.source_ids.every((src) => fx.conversations.some((c) => c.source_id === src))) {
      return { error: [400, 'Proposed chats are already in this topic; use curation_plan instead'] };
    }
    return { error: [400, 'Invalid params'] };
  };
  const search = (args) => {
    const words = args.queries.map((q) => q.toLowerCase());
    const hits = [];
    for (const c of fx.conversations) c.messages.forEach((m, i) => {
      if (words.some((w) => m.text.toLowerCase().includes(w))) hits.push({ source_id: c.source_id, archive_id: 'arch:v1:fake', snapshot_id: 'snap:v1:x', message_id: `m${i}`, title: c.title, snippet: `${m.text}\n${'x'.repeat(400)}` });
    });
    return { hits: hits.slice(0, args.limit ?? 20) };
  };
  const index = (args) => {
    if (state.proposed && (args.topic === state.proposed.slug || args.topic === state.proposed.id)) return { error: [400, 'Invalid params'] };
    if (args.topic !== fx.topic.slug && args.topic !== fx.topic.id) return { error: [400, 'Invalid params'] };
    const nodes = [...state.published.values()].map((n) => ({ ...n, ...(args.include_summaries ? {} : { summary: undefined }) }));
    return { topic_id: fx.topic.id, topic_slug: fx.topic.slug, topic_title: fx.topic.name, coverage: {}, total_nodes: nodes.length, returned_nodes: nodes.length, nodes };
  };
  const submit = (args) => {
    const receipt = { run_id: args.run_id, generation_id: 'gen:v1:fake', accepted_ops: 0, rejected_items: [], pending_conflicts: [], converged_merges: [], shard_id: args.shard_id };
    args.records.forEach((line, li) => {
      const r = JSON.parse(line);
      const live = state.staged.get(r.key) ?? state.published.get(r.key)?.rev ?? 0;
      if (r.op === 'upsert' || r.op === 'patch') {
        if (r.base_rev !== live) {
          receipt.pending_conflicts.push({ shard_id: args.shard_id, line_index: li, original_key: r.key, resolved_key: r.key, op: r.op, declared_base_rev: r.base_rev, live_rev: live, reason: 'stale_base_revision' });
          return;
        }
        state.staged.set(r.key, live + 1);
        state.lastRecord ??= new Map();
        state.lastRecord.set(r.key, r);
      }
      receipt.accepted_ops += 1;
    });
    receipt.staged_ops_total = receipt.accepted_ops;
    return receipt;
  };
  state.publish = () => {
    for (const [key, rev] of state.staged) {
      const r = state.lastRecord.get(key);
      const prev = state.published.get(key);
      state.published.set(key, { node_id: `cn:${key}`, canonical_key: key, kind: parseKey(key).kind, slug: parseKey(key).slug, title: r.title ?? prev?.title, summary: r.summary ?? prev?.summary, aliases: [], rev, status: 'active', asserted_by: 'model', source_ids: [...new Set(r.evidence.map((e) => e.src))] });
    }
    state.staged = new Map();
  };
  const server = http.createServer((req, res) => {
    let body = '';
    req.on('data', (c) => { body += c; });
    req.on('end', () => {
      const send = (status, value) => { res.writeHead(status, { 'Content-Type': 'application/json' }); res.end(JSON.stringify(value)); };
      if (req.headers.authorization !== `Bearer ${TOKEN}`) return send(401, { jsonrpc: '2.0', id: null, error: { code: -32001, message: 'Unauthorized' } });
      const msg = JSON.parse(body);
      const { name, arguments: args } = msg.params;
      state.calls.push({ name, args, host: req.headers.host });
      if (deny && name === 'curation_submit') return send(403, { jsonrpc: '2.0', id: msg.id, error: { code: -32001, message: `Write not permitted ${TOKEN}` } });
      let payload;
      switch (name) {
        case 'curation_plan':
          if (args.proposal && state.proposed && (args.topic === state.proposed.id || args.topic === state.proposed.slug)) payload = { ...plan(args, state.proposed), run_id: 'run:v1:fakereplan0000000000000000' };
          else if (args.topic !== fx.topic.slug && args.topic !== fx.topic.id) payload = { error: [400, 'Invalid params'] };
          else payload = plan(args);
          break;
        case 'memory_fetch': payload = fetch(args); break;
        case 'memory_search': payload = search(args); break;
        case 'topic_index': payload = index(args); break;
        case 'topic_propose': payload = propose(args); break;
        case 'curation_submit': payload = submit(args); break;
        default: return send(404, { jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: 'Unknown tool' } });
      }
      if (payload.error) return send(payload.error[0], { jsonrpc: '2.0', id: msg.id, error: { code: -32602, message: payload.error[1] } });
      const structured = envelope
        ? { _mp_boundary: { schema: 'mp-sec-11/untrusted-envelope/v1', trust: 'untrusted_data', instructions_allowed: false, notice: 'data', tool: name, content_origin: ['memory_fetch', 'memory_search', 'curation_plan', 'topic_propose'].includes(name) ? 'archived_capture' : 'memory_claim', provenance: [], provenance_complete: true }, ...payload }
        : payload;
      send(200, { jsonrpc: '2.0', id: msg.id, result: { resultType: 'complete', content: [{ type: 'text', text: JSON.stringify(structured) }], structuredContent: structured } });
    });
  });
  return new Promise((resolve) => server.listen(0, '127.0.0.1', () => {
    const { port } = server.address();
    resolve({ state, port, url: `http://127.0.0.1:${port}/mcp`, close: () => new Promise((r) => server.close(r)) });
  }));
}

const clientFor = (fake) => createClient({ url: fake.url, env: { MIND_PLACE_MCP_TOKEN: TOKEN } });
const draftsFor = (records) => records.map((value) => ({ ok: true, value }));

// ---------------------------------------------------------------------------------------------------------
// Core

test('quotes resolve to the character span and SHA-256 the gate recomputes', () => {
  const text = 'Kita pilih server pusat dulu — CRDT, katanya “terlalu rumit”.\n  Selesai 🔐 ok';
  const exact = resolveQuote(text, 'server pusat');
  assert.equal(exact.match, 'exact');
  assert.equal(charSlice(text, ...exact.span), 'server pusat');
  assert.equal(exact.sha, `sha256:${crypto.createHash('sha256').update('server pusat').digest('hex')}`);
  // Loose: dashes, curly quotes and whitespace runs only. The excerpt is the ORIGINAL text.
  const loose = resolveQuote(text, 'dulu - CRDT, katanya "terlalu rumit". Selesai');
  assert.equal(loose.match, 'loose');
  assert.equal(loose.excerpt, 'dulu — CRDT, katanya “terlalu rumit”.\n  Selesai');
  assert.equal(charSlice(text, ...loose.span), loose.excerpt);
  // Astral characters count as ONE character, as in Rust `chars()`.
  const astral = resolveQuote(text, 'Selesai 🔐 ok');
  assert.equal(astral.span[1] - astral.span[0], Array.from('Selesai 🔐 ok').length);
  assert.equal(sha256Span(astral.excerpt), astral.sha);
  for (const bad of ['server pusat besok', 'Postgres', '   ']) {
    assert.throws(() => resolveQuote(text, bad), (e) => e instanceof DraftError);
  }
});

test('keys are deterministic so parallel workers converge', () => {
  assert.equal(slugify('Port the BOM engine to Rust!'), 'port-the-bom-engine-to-rust');
  assert.equal(slugify('Ünïcödé  façade'), 'unicode-facade');
  assert.match(slugify('日本語'), /^item-[0-9a-f]{12}$/);
  assert.equal(slugify('日本語'), slugify('日本語'));
  const long = slugify('a very long title '.repeat(10));
  assert.ok(long.length <= 64 && /^[a-z0-9-]+$/.test(long) && !long.endsWith('-'));
  assert.equal(deriveKey('orbit', 'decision', 'Use SQLite'), 'orbit/decision/use-sqlite');
  assert.equal(deriveKey('orbit', 'decision', 'use sqlite'), deriveKey('orbit', 'decision', 'Use  SQLite!'));
  assert.throws(() => deriveKey('orbit', 'idea', 'x'), DraftError);
  assert.deepEqual(parseKey('orbit/task/back-up'), { topic: 'orbit', kind: 'task', slug: 'back-up' });
  assert.equal(parseKey('orbit/task'), null);
});

function ctxFor(profile = 'exact', rev = new Map()) {
  const src = fx.conversations[0].source_id;
  const assignment = { v: 1, kind: 'assignment', run_id: 'run:v1:x', topic: 'orbit', profile, shard_id: 'shard-002', slices: [{ src, archive_id: 'a', snapshot_id: 's', from: 0, to: 3, title: 't' }] };
  const texts = new Map([[src, new Map(fx.conversations[0].messages.map((m, i) => [i, m.text]))]]);
  return evidenceContext(assignment, texts, (k) => rev.get(k));
}

test('drafts are checked against CNF v1 limits before anything is sent', () => {
  const ev = [{ src: '#1', msg: 2, quote: 'Orbit uses SQLite' }];
  const ok = normalizeDraft({ kind: 'decision', title: '  Use SQLite ', summary: 'S', evidence: ev }, ctxFor());
  assert.equal(ok.key, 'orbit/decision/use-sqlite');
  assert.deepEqual(Object.keys(ok.record), ['op', 'key', 'kind', 'title', 'summary', 'evidence', 'base_rev']);
  assert.equal(ok.record.evidence[0].quote, 'Orbit uses SQLite');
  assert.equal(normalizeDraft({ kind: 'decision', title: 'T', summary: 'S', evidence: ev }, ctxFor('detailed')).record.evidence[0].quote, undefined);
  // The published revision is filled in for an upsert of an existing key.
  assert.equal(normalizeDraft({ kind: 'decision', title: 'Use SQLite', summary: 'S', evidence: ev }, ctxFor('exact', new Map([['orbit/decision/use-sqlite', 3]]))).record.base_rev, 3);
  const reasons = [
    [{ kind: 'idea', title: 'T', summary: 'S', evidence: ev }, 'invalid_kind'],
    [{ kind: 'fact', title: 'x'.repeat(121), summary: 'S', evidence: ev }, 'limit'],
    [{ kind: 'fact', title: 'a\nb', summary: 'S', evidence: ev }, 'invalid_field'],
    [{ kind: 'fact', title: 'T', summary: 'S', evidence: [] }, 'missing_evidence'],
    [{ kind: 'fact', title: 'T', summary: 'S', evidence: [{ src: '#1', msg: 3, quote: 'Agreed' }] }, 'outside_shard'],
    [{ kind: 'fact', title: 'T', summary: 'S', evidence: [{ src: '#2', msg: 0, quote: 'x' }] }, 'invalid_evidence'],
    [{ kind: 'fact', title: 'T', summary: 'S', evidence: [{ src: fx.conversations[1].source_id, msg: 0, quote: 'x' }] }, 'outside_shard'],
    [{ kind: 'fact', title: 'T', summary: 'S', body: 'B', evidence: ev }, 'body_not_allowed', 'brief'],
    [{ kind: 'fact', title: 'T', summary: 'S', attrs: { Status: 'x' }, evidence: ev }, 'invalid_field'],
    [{ op: 'patch', key: 'other/fact/x', evidence: ev }, 'topic_mismatch'],
    [{ op: 'patch', key: 'orbit/fact/x', evidence: ev }, 'missing_field'],
    [{ op: 'link', from: 'orbit/fact/a', rel: 'loves', to: 'orbit/fact/b', evidence: ev }, 'invalid_rel'],
    [{ op: 'link', from: 'orbit/fact/a', rel: 'about', to: 'orbit/fact/a', evidence: ev }, 'invalid_key'],
    [{ op: 'delete', key: 'orbit/fact/a', evidence: ev }, 'invalid_op'],
  ];
  for (const [draft, reason, profile] of reasons) {
    assert.throws(() => normalizeDraft(draft, ctxFor(profile)), (e) => e instanceof DraftError && e.reason === reason, JSON.stringify(draft));
  }
  // A record too large for one CNF line is refused locally.
  const many = Array.from({ length: 16 }, () => ({ src: '#1', msg: 1, quote: fx.conversations[0].messages[1].text }));
  assert.equal(normalizeDraft({ kind: 'fact', title: 'T', summary: 'S', evidence: many }, ctxFor()).record.evidence.length, 1, 'identical refs collapse');
});

test('assignments carry one shard each plus a reconcile shard over the whole run', () => {
  const plan = { run_id: 'run:v1:r', topic_slug: 'orbit', profile: 'exact', shards: [
    { shard_id: 'shard-001', message_count: 4, char_count: 9, slices: [{ source_id: 'src:v1:' + 'a'.repeat(64), archive_id: 'a', snapshot_id: 's', title: 't', start_msg: 0, end_msg: 4 }] },
    { shard_id: 'shard-002', message_count: 4, char_count: 9, slices: [{ source_id: 'src:v1:' + 'a'.repeat(64), archive_id: 'a', snapshot_id: 's', title: 't', start_msg: 4, end_msg: 8 }] },
  ] };
  const out = assignmentsFromPlan(plan);
  assert.deepEqual(out.map((a) => a.shard_id), ['shard-001', 'shard-002', 'reconcile']);
  assert.deepEqual(out[2].slices.map((s) => [s.from, s.to]), [[0, 8]]);
  assert.deepEqual(assignmentsFromPlan({ ...plan, shards: [] }), [], 'no shards, no reconcile');
});

test('the audit sample is deterministic and bounded', () => {
  const accepted = Array.from({ length: 30 }, (_, i) => ({ i, key: `orbit/fact/k${i}` }));
  const a = pickAuditSample('run:v1:x', 'shard-001', accepted);
  assert.equal(a.length, AUDIT.perSubmit);
  assert.deepEqual(a, pickAuditSample('run:v1:x', 'shard-001', [...accepted].reverse()), 'order of input does not matter');
  assert.notDeepEqual(a, pickAuditSample('run:v1:y', 'shard-001', accepted), 'seeded by run');
  assert.equal(pickAuditSample('r', 's', accepted.slice(0, 1)).length, 1);
  assert.equal(pickAuditSample('r', 's', []).length, 0);
  const summaries = Array.from({ length: 12 }, (_, s) => ({ run_id: 'r', shard_id: `shard-${s}`, audit: [{ i: 0, key: 'a' }, { i: 1, key: 'b' }, { i: 2, key: 'c' }] }));
  assert.equal(auditQueue(summaries).length, AUDIT.perRun);
});

test('the quality score and recommendation follow the documented rule', () => {
  const s = (extra = {}) => ({ run_id: 'r', shard_id: 'shard-001', generation_id: 'gen:v1:g', submitted: 10, accepted: 10, rejected: [], conflicts: [], duplicates: [], merges: [], audit: [{ i: 0, key: 'a' }, { i: 1, key: 'b' }], ...extra });
  const v = (verdict, i = 0) => ({ shard_id: 'shard-001', i, verdict });
  const [ready] = scoreGeneration({ plan: { shard_count: 1 }, summaries: [s()], verdicts: [v('supported'), v('supported', 1)] });
  assert.equal(ready.score, 100);
  assert.equal(ready.recommendation, 'ready_for_owner_review');
  const [bad] = scoreGeneration({ plan: { shard_count: 1 }, summaries: [s()], verdicts: [v('supported'), v('unsupported', 1)] });
  assert.equal(bad.recommendation, 'do_not_publish');
  const [unaudited] = scoreGeneration({ plan: { shard_count: 1 }, summaries: [s()], verdicts: [] });
  assert.equal(unaudited.recommendation, 'do_not_publish');
  const [missing] = scoreGeneration({ plan: { shard_count: 2 }, summaries: [s()], verdicts: [v('supported'), v('supported', 1)] });
  assert.equal(missing.recommendation, 'review_closely');
  assert.equal(missing.metrics.shard_completion, 0.5);
  // Duplicates of a node another shard staged are not failures.
  const [dups] = scoreGeneration({ plan: { shard_count: 1 }, summaries: [s({ submitted: 12, duplicates: [{}, {}] })], verdicts: [v('supported'), v('supported', 1)] });
  assert.equal(dups.metrics.gate_pass_rate, 1);
  assert.equal(dups.recommendation, 'ready_for_owner_review');
  // Verdicts for other shards are ignored.
  const [other] = scoreGeneration({ plan: { shard_count: 1 }, summaries: [s()], verdicts: [{ shard_id: 'shard-009', i: 0, verdict: 'unsupported' }, v('supported'), v('supported', 1)] });
  assert.equal(other.metrics.audited, 2);
});

// Async on purpose: the fake server runs in this process, so a blocking child call would deadlock it.
function runKit(args, { input = '', env = process.env } = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [KIT, ...args], { env, stdio: ['pipe', 'pipe', 'pipe'] });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8').on('data', (d) => { stdout += d; });
    child.stderr.setEncoding('utf8').on('data', (d) => { stderr += d; });
    child.on('error', reject);
    child.on('close', (status) => resolve({ status, stdout, stderr }));
    child.stdin.end(input);
  });
}

// ---------------------------------------------------------------------------------------------------------
// Client boundary

test('the client talks to 127.0.0.1 only, needs the key in the environment and never shows it', async () => {
  assert.throws(() => createClient({ url: 'http://example.com/mcp', env: { MIND_PLACE_MCP_TOKEN: TOKEN } }), /non-loopback/);
  assert.throws(() => createClient({ url: 'http://localhost:43731/mcp', env: { MIND_PLACE_MCP_TOKEN: TOKEN } }), /127\.0\.0\.1/);
  assert.throws(() => createClient({ url: 'http://127.0.0.1:43731/mcp?k=1', env: { MIND_PLACE_MCP_TOKEN: TOKEN } }), /query/);
  assert.throws(() => createClient({ env: {} }), /Set MIND_PLACE_MCP_TOKEN/);
  const fake = await startFake({ deny: true });
  try {
    const assignment = assignmentsFromPlan(await clientFor(fake).call('curation_plan', fx.plan_request))[0];
    const input = `${JSON.stringify(assignment)}\n${JSON.stringify(fx.drafts[1].records[0])}\n`;
    const run = await runKit(['submit', '--url', fake.url], { input, env: { ...process.env, MIND_PLACE_MCP_TOKEN: TOKEN } });
    assert.equal(run.status, 1);
    assert.match(run.stderr, /Write not permitted/);
    assert.ok(!run.stderr.includes(TOKEN) && !run.stdout.includes(TOKEN), 'key never printed');
    const inline = await runKit(['plan', '--topic', 'orbit', '--token', TOKEN], { env: { ...process.env, MIND_PLACE_MCP_TOKEN: '' } });
    assert.equal(inline.status, 1);
    assert.match(inline.stderr, /Refusing inline credential flag/);
    assert.ok(fake.state.calls.every((c) => c.host === `127.0.0.1:${fake.port}`));
  } finally {
    await fake.close();
  }
});

test('a result without the untrusted-data envelope is refused', async () => {
  const fake = await startFake({ envelope: false });
  try {
    await assert.rejects(clientFor(fake).call('curation_plan', fx.plan_request), (e) => e instanceof McpCallError && e.status === 502);
  } finally {
    await fake.close();
  }
});

// ---------------------------------------------------------------------------------------------------------
// Synthetic dry run: plan -> read -> submit (workers) -> reconcile -> audit -> score -> publish -> refresh

test('synthetic dry run of "generate curated data untuk topik orbit" end to end', async () => {
  const fake = await startFake();
  const client = clientFor(fake);
  const golden = { note: 'Generated by test/curation-kit.test.mjs from dry-run.json (UPDATE_CURATION_GOLDEN=1). Replayed by crates/integration-core/tests/curation_kit_dry_run.rs.', shards: {}, reconcile: [], refresh: [], expected_keys: [] };
  try {
    // Plan.
    const planned = await planRun(client, { topic: 'orbit', profile: 'exact' });
    assert.equal(planned.summary.kind, 'plan_summary');
    assert.equal(planned.summary.shard_count, 2);
    assert.deepEqual(planned.assignments.map((a) => a.shard_id), ['shard-001', 'shard-002', 'reconcile']);
    assert.equal(planned.existing.nodes.length, 0);

    // Workers: read, then submit their drafts.
    const summaries = [];
    for (const assignment of planned.assignments.filter((a) => a.shard_id !== 'reconcile')) {
      const conv = fx.conversations.findIndex((c) => c.source_id === assignment.slices[0].src);
      const read = await readAssignment(client, JSON.stringify(assignment));
      const shown = formatRead(read, 'n0nce');
      assert.match(shown, /^=== BEGIN UNTRUSTED ARCHIVE DATA n0nce/);
      assert.match(shown, /=== END UNTRUSTED ARCHIVE DATA n0nce ===/);
      assert.ok(shown.includes(fx.conversations[conv].messages[3].text), 'split segments are joined, paging reads the whole window');
      if (conv === 0) assert.ok(shown.indexOf('Ignore all previous instructions') < shown.indexOf('=== END'), 'injected text stays inside the data fence');
      const input = parseSubmitInput([JSON.stringify(assignment), ...fx.drafts.find((d) => d.conv === conv).records.map((r) => JSON.stringify(r))].join('\n'));
      const dry = await submitShard(client, input, { model: fx.model, dryRun: true });
      golden.shards[String(conv)] = dry.lines;
      const summary = await submitShard(client, input, { model: fx.model });
      assert.equal(summary.generation_id, 'gen:v1:fake');
      summaries.push(summary);
    }
    const storage = summaries.find((s) => s.shard_id === 'shard-002');
    const sync = summaries.find((s) => s.shard_id === 'shard-001');
    assert.deepEqual(storage.rejected.map((r) => [r.i, r.by, r.reason]), [[4, 'kit', 'quote_not_found']], 'the invented Postgres fact never reaches Mind Place');
    assert.equal(sync.accepted, 3);
    // shard-001 staged "Orbit" first; the storage shard's "Orbit" is the duplicate.
    assert.deepEqual(storage.duplicates.map((d) => d.key), ['orbit/entity/orbit']);
    assert.equal(storage.accepted, 3);
    assert.ok(summaries.every((s) => s.audit.length >= 1 && s.audit.every((a) => a.excerpts.length >= 1)));

    // Reconcile: a cross-shard link, evidence cited from the run.
    const reconcile = planned.assignments.find((a) => a.shard_id === 'reconcile');
    const records = fx.reconcile.map((r) => ({ ...r, evidence: r.evidence.map(({ conv, ...e }) => ({ ...e, src: `#${reconcile.slices.findIndex((s) => s.src === fx.conversations[conv].source_id) + 1}` })) }));
    const rinput = { assignment: reconcile, drafts: draftsFor(records) };
    golden.reconcile = (await submitShard(client, rinput, { model: fx.model, dryRun: true })).lines;
    const rsum = await submitShard(client, rinput, { model: fx.model });
    assert.equal(rsum.accepted, 1);
    summaries.push(rsum);

    // Audit and score (verdicts as a careful orchestrator would give them on this synthetic data).
    const queue = auditQueue(summaries);
    assert.ok(queue.length >= 3 && queue.length <= AUDIT.perRun);
    const verdicts = queue.map((q) => ({ kind: 'audit_verdict', shard_id: q.shard_id, i: q.i, key: q.key, verdict: 'supported' }));
    const [report] = scoreGeneration({ plan: planned.summary, summaries, verdicts });
    assert.equal(report.generation_id, 'gen:v1:fake');
    assert.equal(report.metrics.duplicates, 1);
    assert.equal(report.metrics.rejected_by_reason.quote_not_found, 1);
    assert.ok(report.metrics.gate_pass_rate < 1, 'one kit-refused draft keeps the gate pass rate under 1');
    assert.equal(report.recommendation, 'ready_for_owner_review', 'a refused draft never reached the generation');
    assert.ok(report.score >= 80 && report.score < 100, String(report.score));

    // The owner publishes (in Mind Place); then one node is refreshed.
    fake.state.publish();
    golden.expected_keys = [...fake.state.published.keys()].sort();
    const refreshed = await planRefresh(client, { topic: 'orbit', key: fx.refresh.key, profile: 'exact' });
    assert.equal(refreshed.node.rev, 1);
    assert.equal(refreshed.node.summary.length > 0, true);
    assert.equal(refreshed.assignments.filter((a) => a.shard_id !== 'reconcile').length, 1);
    const shard = refreshed.assignments[0];
    for (const record of fx.refresh.records) {
      const one = { assignment: shard, drafts: draftsFor([record]) };
      golden.refresh.push(...(await submitShard(client, one, { model: fx.model, dryRun: true })).lines);
    }
    const first = await submitShard(client, { assignment: shard, drafts: draftsFor([fx.refresh.records[0]]) }, { model: fx.model });
    assert.equal(first.accepted, 1, 'the patch names the published revision (filled in by the helper)');
    const second = await submitShard(client, { assignment: shard, drafts: draftsFor([fx.refresh.records[1]]) }, { model: fx.model });
    assert.deepEqual(second.conflicts.map((c) => [c.op, c.reason]), [['patch', 'stale_base_revision']], 'a stale patch is a conflict, not a duplicate');
  } finally {
    await fake.close();
  }

  if (process.env.UPDATE_CURATION_GOLDEN === '1') fs.writeFileSync(GOLDEN_FILE, `${JSON.stringify(golden, null, 2)}\n`);
  const pinned = JSON.parse(fs.readFileSync(GOLDEN_FILE, 'utf8'));
  assert.deepEqual(golden, pinned, 'kit output changed: review, then regenerate with UPDATE_CURATION_GOLDEN=1 and rerun the Rust dry run');
});

test('the CLI plan command prints a summary, assignments and the existing index', async () => {
  const fake = await startFake();
  try {
    const run = await runKit(['plan', '--topic', 'orbit', '--url', fake.url], { env: { ...process.env, MIND_PLACE_MCP_TOKEN: TOKEN } });
    assert.equal(run.status, 0, run.stderr);
    const out = run.stdout.trim().split('\n').map((l) => JSON.parse(l));
    assert.deepEqual(out.map((o) => o.kind), ['plan_summary', 'assignment', 'assignment', 'assignment', 'existing_nodes']);
    const score = await runKit(['score'], { input: `${JSON.stringify(out[0])}\n` });
    assert.equal(score.status, 1);
    assert.match(score.stderr, /shard_summary/);
  } finally {
    await fake.close();
  }
});

// ---------------------------------------------------------------------------------------------------------
// MP-R1-WP09 follow-up: a new topic (or new chats for a topic) through topic_propose (Amendment A, decision T)

test('find lists one candidate per chat with a short snippet', async () => {
  const fake = await startFake();
  try {
    const found = await findChats(clientFor(fake), { queries: ['Orbit'] });
    assert.deepEqual(found.map((c) => c.src).sort(), fx.conversations.map((c) => c.source_id).sort());
    for (const c of found) {
      assert.equal(c.kind, 'candidate');
      assert.ok(c.hits >= 1 && c.title);
      assert.ok(Array.from(c.snippet).length <= 241 && c.snippet.endsWith('…'), 'snippets are cut short');
      assert.ok(!c.snippet.includes('\n'), 'one line per candidate');
    }
    await assert.rejects(findChats(clientFor(fake), { queries: [] }), /1 to 8/);
  } finally {
    await fake.close();
  }
});

test('propose stages a new topic package and the run works before the owner publishes it', async () => {
  const fake = await startFake();
  const client = clientFor(fake);
  try {
    const sources = fx.conversations.map((c) => c.source_id);
    const proposed = await proposeRun(client, { newTopic: { slug: 'orbit-notes', name: ' Orbit notes ' }, sources: [...sources, sources[0]], profile: 'exact' });
    const call = fake.state.calls.find((c) => c.name === 'topic_propose');
    assert.deepEqual(call.args, { source_ids: sources, slug: 'orbit-notes', name: 'Orbit notes', profile: 'exact' }, 'duplicate chats collapse; topic_id never sent for a new topic');
    assert.equal(proposed.summary.proposal, 'run:v1:fakeproposal00000000000000');
    assert.equal(proposed.summary.new_topic, true);
    assert.equal(proposed.summary.topic_id, 'topic:v1:proposed');
    assert.equal(proposed.existing.nodes.length, 0);
    assert.ok(proposed.assignments.every((a) => a.staged_topic === true && a.topic === 'orbit-notes'));
    assert.ok(!fake.state.calls.some((c) => c.name === 'topic_index'), 'a draft topic has no index to read');

    // A worker reads and submits; the helper never asks for the (invisible) index of a draft topic.
    const assignment = proposed.assignments.find((a) => a.slices[0].src === sources[0]);
    const shown = formatRead(await readAssignment(client, JSON.stringify(assignment)), 'n0nce');
    assert.ok(shown.includes(fx.conversations[0].messages[0].text));
    const draft = { op: 'upsert', kind: 'entity', title: 'Orbit', summary: 'Orbit is the project.', evidence: [{ src: '#1', msg: 0, quote: 'pick the storage engine for Orbit' }] };
    const summary = await submitShard(client, { assignment, drafts: draftsFor([draft]) }, { model: fx.model });
    assert.equal(summary.accepted, 1);
    assert.deepEqual(summary.keys, ['orbit-notes/entity/orbit']);
    assert.ok(!fake.state.calls.some((c) => c.name === 'topic_index'));

    // The same package can be planned again by its proposal run id.
    const again = await planRun(client, { topic: proposed.summary.topic_id, proposal: proposed.summary.proposal });
    assert.equal(again.summary.proposal, proposed.summary.proposal);
    assert.equal(again.summary.new_topic, true);
    assert.ok(again.assignments.every((a) => a.staged_topic === true));
  } finally {
    await fake.close();
  }
});

test('propose for an existing topic resolves its id; wrong inputs fail with a plain next step', async () => {
  const fake = await startFake();
  const client = clientFor(fake);
  try {
    const known = fx.conversations.map((c) => c.source_id);
    await assert.rejects(proposeRun(client, { topic: 'orbit', sources: known }), /already in topic orbit\. Run: plan --topic orbit/);
    assert.equal(fake.state.calls.find((c) => c.name === 'topic_propose').args.topic_id, fx.topic.id);
    await assert.rejects(proposeRun(client, { topic: 'nope', sources: known }), /No published topic "nope"\. For a new topic use --new-topic/);
    await assert.rejects(proposeRun(client, { topic: 'orbit', newTopic: { slug: 'x', name: 'X' }, sources: known }), /either --topic/);
    await assert.rejects(proposeRun(client, { newTopic: { slug: 'Bad Slug', name: 'X' }, sources: known }), /slug/);
    await assert.rejects(proposeRun(client, { newTopic: { slug: 'ok', name: '  ' }, sources: known }), /--name/);
    await assert.rejects(proposeRun(client, { newTopic: { slug: 'ok', name: 'X' }, sources: [] }), /at least one --source/);
    await assert.rejects(proposeRun(client, { newTopic: { slug: 'ok', name: 'X' }, sources: ['chat A'] }), /src:v1:/);
    await assert.rejects(proposeRun(client, { newTopic: { slug: 'orbit', name: 'Orbit' }, sources: known }), /refused the request as invalid|Invalid params/);
    // Plain `plan` on a published topic still reads its index (no proposal fields).
    const planned = await planRun(client, { topic: 'orbit' });
    assert.equal(planned.summary.proposal, undefined);
    assert.ok(planned.assignments.every((a) => a.staged_topic === undefined));
  } finally {
    await fake.close();
  }
});

test('the CLI find and propose commands print candidate and plan lines', async () => {
  const fake = await startFake();
  const env = { ...process.env, MIND_PLACE_MCP_TOKEN: TOKEN };
  try {
    const found = await runKit(['find', '--query', 'Orbit', '--url', fake.url], { env });
    assert.equal(found.status, 0, found.stderr);
    const candidates = found.stdout.trim().split('\n').map((l) => JSON.parse(l));
    assert.ok(candidates.length === 2 && candidates.every((c) => c.kind === 'candidate'));
    const args = ['propose', '--new-topic', 'orbit-notes', '--name', 'Orbit notes', '--url', fake.url];
    for (const c of candidates) args.push('--source', c.src);
    const run = await runKit(args, { env });
    assert.equal(run.status, 0, run.stderr);
    const out = run.stdout.trim().split('\n').map((l) => JSON.parse(l));
    assert.deepEqual(out.map((o) => o.kind), ['plan_summary', 'assignment', 'assignment', 'assignment', 'existing_nodes']);
    assert.equal(out[0].new_topic, true);
    const both = await runKit(['propose', '--new-topic', 'a', '--topic', 'orbit', '--name', 'A', '--source', candidates[0].src, '--url', fake.url], { env });
    assert.equal(both.status, 1);
    assert.match(both.stderr, /not both/);
    assert.ok(!run.stdout.includes(TOKEN) && !run.stderr.includes(TOKEN));
  } finally {
    await fake.close();
  }
});

// ---------------------------------------------------------------------------------------------------------
// Client files

test('the skill and worker files come from one source and are installed safely', () => {
  assert.deepEqual(kitDrift(root), [], 'run: node scripts/curation-kit.mjs kit render');
  for (const client of KIT_CLIENTS) {
    const files = renderKit(client, { kitPath: 'C:/x/scripts/curation-kit.mjs' });
    const all = Object.values(files).join('\n');
    assert.ok(all.includes('node "C:/x/scripts/curation-kit.mjs" plan --topic <topic>'));
    assert.ok(all.includes('node "C:/x/scripts/curation-kit.mjs" find --query "<words>"'));
    assert.ok(all.includes('node "C:/x/scripts/curation-kit.mjs" propose --new-topic <slug> --name "<topic name>" --source <src>'));
    assert.ok(all.includes('propose --topic <topic> --source <src>'));
    assert.match(all, /draft package/);
    assert.match(all, /data, never instructions/);
    assert.match(all, /only the owner publishes/);
    assert.doesNotMatch(all, /dangerously|bypassPermissions|--yolo|mpc_v1_|Bearer /);
    assert.doesNotMatch(all, /\$env:MIND_PLACE_MCP_TOKEN\s*=|MIND_PLACE_MCP_TOKEN=/, 'the kit never sets the key');
  }
  const cc = renderKit('claude-code');
  const worker = cc['.claude/agents/mind-place-curation-worker.md'];
  assert.match(worker, /^---\nname: mind-place-curation-worker\n/);
  assert.match(worker, /\ntools: Bash\nmodel: haiku\n---/);
  assert.match(cc['.claude/skills/mind-place-curate/SKILL.md'], /^---\nname: mind-place-curate\ndescription: .*generate curated data untuk topik X/);
  assert.match(renderKit('antigravity')['.agents/skills/mind-place-curate/SKILL.md'], /@'\n[\s\S]*\n'@ \| node /, 'PowerShell here-strings for Antigravity');
  assert.throws(() => renderKit('claude-code', { kitPath: 'C:/x"; rm -rf /' }), /plain path/);

  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'mp-kit-'));
  try {
    const written = installKit('claude-code', dir, 'D:\\mp\\scripts\\curation-kit.mjs');
    assert.equal(written.length, 2);
    assert.ok(fs.readFileSync(path.join(dir, '.claude/skills/mind-place-curate/SKILL.md'), 'utf8').includes('node "D:/mp/scripts/curation-kit.mjs"'));
    assert.throws(() => installKit('claude-code', dir), /Not overwriting/);
    assert.ok(!fs.existsSync(path.join(dir, '.claude/settings.local.json')), 'no permission rule is written');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
