/**
 * MP-R1-WP06: Mind Place curation agent kit helper. Used by the `mind-place-curate` skill (Claude Code,
 * Antigravity) and its workers; see docs/implementation-plan/2026-12-03-mp-r1-wp06-curation-agent-kit-design.md.
 *
 *   node scripts/curation-kit.mjs plan --topic <slug|id> [--profile exact|detailed|brief] [--source <src>]... [--include-covered] [--max-shards N] [--proposal <run>]
 *   node scripts/curation-kit.mjs find --query <words> [--query <words>]... [--limit N]
 *   node scripts/curation-kit.mjs propose (--new-topic <slug> --name <name> [--description <text>] | --topic <slug|id>) --source <src>... [--profile ...] [--max-shards N] [--model <name>]
 *   node scripts/curation-kit.mjs read [--msgs "#n:a-b,..."]           < assignment line
 *   node scripts/curation-kit.mjs submit [--model <name>] [--dry-run]  < assignment line + draft records (JSONL)
 *   node scripts/curation-kit.mjs refresh --topic <slug|id> --key <key> [--profile ...]
 *   node scripts/curation-kit.mjs audit                                < shard_summary lines
 *   node scripts/curation-kit.mjs score                                < plan_summary + shard_summary + audit_verdict lines
 *   node scripts/curation-kit.mjs kit render | kit check | kit install <claude-code|antigravity> --dir <project> [--kit <path>]
 *
 * Talks to Mind Place on 127.0.0.1 only (`--url`, default http://127.0.0.1:43731/mcp). The key is read from the
 * environment variable named by `--token-env` (default MIND_PLACE_MCP_TOKEN) and is never printed. Nothing here
 * publishes: records are staged for the owner.
 */
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { AUDIT, PROFILES, VERDICTS, auditQueue, scoreGeneration } from './lib/curation-kit/core.mjs';
import { createClient, explainFailure, McpCallError } from './lib/curation-kit/mcp-client.mjs';
import { findChats, formatRead, parseSubmitInput, planRefresh, planRun, proposeRun, readAssignment, submitShard } from './lib/curation-kit/ops.mjs';
import { KIT_CLIENTS, REFERENCE_DIR, renderKit } from './lib/curation-kit/kit-files.mjs';

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const selfPath = fileURLToPath(import.meta.url);

function options(args, { flags = [], multi = [] } = {}) {
  const out = { _: [] };
  for (let i = 0; i < args.length; i += 1) {
    const a = args[i];
    if (!a.startsWith('--')) { out._.push(a); continue; }
    const name = a.slice(2);
    if (/^(token|bearer|header|authorization|secret|key-value)$/i.test(name)) throw new Error(`Refusing inline credential flag ${a}; set the key in the environment instead.`);
    if (flags.includes(name)) { out[name] = true; continue; }
    const value = args[i + 1];
    if (value === undefined || value.startsWith('--')) throw new Error(`${a} requires a value`);
    i += 1;
    if (multi.includes(name)) (out[name] ??= []).push(value);
    else out[name] = value;
  }
  return out;
}

async function readStdin() {
  const chunks = [];
  for await (const chunk of process.stdin) chunks.push(chunk);
  return Buffer.concat(chunks).toString('utf8');
}
const jsonLines = (raw) => String(raw).replace(/^﻿/, '').split(/\r?\n/).map((l) => l.trim()).filter(Boolean).map((l) => {
  try { return JSON.parse(l); } catch { throw new Error(`Not a JSON line: ${l.slice(0, 60)}`); }
});
const print = (value) => process.stdout.write(`${typeof value === 'string' ? value : JSON.stringify(value)}\n`);

function client(o) {
  return createClient({ url: o.url, tokenEnv: o['token-env'] });
}

/** Committed reference copies whose text differs from the renderer. */
export function kitDrift(root = repoRoot) {
  const stale = [];
  for (const c of KIT_CLIENTS) {
    for (const [rel, body] of Object.entries(renderKit(c))) {
      const file = path.join(root, REFERENCE_DIR, c, rel);
      if (!fs.existsSync(file) || fs.readFileSync(file, 'utf8').replace(/\r\n/g, '\n') !== body) stale.push(path.posix.join(REFERENCE_DIR, c, rel));
    }
  }
  return stale;
}

/** Writes the kit into a project; refuses (writing nothing) if any target exists. */
export function installKit(client, dir, kitPath = selfPath) {
  const files = renderKit(client, { kitPath: kitPath.replace(/\\/g, '/') });
  const targets = Object.entries(files).map(([rel, body]) => [path.join(dir, rel), body]);
  const existing = targets.filter(([f]) => fs.existsSync(f)).map(([f]) => f);
  if (existing.length) throw new Error(`Not overwriting existing file(s): ${existing.join(', ')}`);
  for (const [file, body] of targets) {
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, body, { flag: 'wx' });
  }
  return targets.map(([f]) => f);
}

async function main(argv) {
  const [command, ...rest] = argv;
  switch (command) {
    case 'plan': {
      const o = options(rest, { flags: ['include-covered'], multi: ['source'] });
      if (!o.topic) throw new Error('plan needs --topic <slug or id>');
      if (o.profile && !PROFILES.includes(o.profile)) throw new Error(`--profile must be ${PROFILES.join(', ')}`);
      const r = await planRun(client(o), {
        topic: o.topic, profile: o.profile, sources: o.source, includeCovered: o['include-covered'],
        maxShards: o['max-shards'] ? Number(o['max-shards']) : undefined, proposal: o.proposal,
      });
      print(r.summary);
      for (const a of r.assignments) print(a);
      print(r.existing);
      return;
    }
    case 'find': {
      const o = options(rest, { multi: ['query'] });
      if (!o.query?.length) throw new Error('find needs --query <words> (up to 8)');
      for (const c of await findChats(client(o), { queries: o.query, limit: o.limit ? Number(o.limit) : undefined })) print(c);
      return;
    }
    case 'propose': {
      const o = options(rest, { multi: ['source'] });
      if (o.profile && !PROFILES.includes(o.profile)) throw new Error(`--profile must be ${PROFILES.join(', ')}`);
      if (o['new-topic'] && o.topic) throw new Error('propose takes --new-topic or --topic, not both');
      const r = await proposeRun(client(o), {
        topic: o.topic,
        newTopic: o['new-topic'] ? { slug: o['new-topic'], name: o.name, description: o.description } : undefined,
        sources: o.source, profile: o.profile, model: o.model,
        maxShards: o['max-shards'] ? Number(o['max-shards']) : undefined,
      });
      print(r.summary);
      for (const a of r.assignments) print(a);
      print(r.existing);
      return;
    }
    case 'refresh': {
      const o = options(rest);
      if (!o.topic || !o.key) throw new Error('refresh needs --topic and --key');
      const r = await planRefresh(client(o), { topic: o.topic, key: o.key, profile: o.profile });
      print(r.node);
      print(r.summary);
      for (const a of r.assignments) print(a);
      return;
    }
    case 'read': {
      const o = options(rest);
      const line = (await readStdin()).split(/\r?\n/).map((l) => l.trim()).find(Boolean);
      print(formatRead(await readAssignment(client(o), line, { msgs: o.msgs })));
      return;
    }
    case 'submit': {
      const o = options(rest, { flags: ['dry-run'] });
      const input = parseSubmitInput(await readStdin());
      const summary = await submitShard(client(o), input, { model: o.model, dryRun: o['dry-run'] });
      print(summary);
      return;
    }
    case 'audit': {
      for (const item of auditQueue(jsonLines(await readStdin()).filter((x) => x.kind === 'shard_summary'), AUDIT.perRun)) print({ kind: 'audit_item', ...item });
      return;
    }
    case 'score': {
      const items = jsonLines(await readStdin());
      const plan = items.find((x) => x.kind === 'plan_summary') ?? null;
      const summaries = items.filter((x) => x.kind === 'shard_summary');
      const verdicts = items.filter((x) => x.kind === 'audit_verdict');
      for (const v of verdicts) if (!VERDICTS.includes(v.verdict)) throw new Error(`verdict must be ${VERDICTS.join(', ')}`);
      if (!summaries.length) throw new Error('score needs the shard_summary lines');
      for (const r of scoreGeneration({ plan, summaries, verdicts })) print(r);
      if (!plan) process.stderr.write('note: no plan_summary line; shard completion assumes every shard was planned\n');
      return;
    }
    case 'kit': {
      const [sub, clientName, ...more] = rest;
      if (sub === 'render') {
        for (const c of KIT_CLIENTS) for (const [rel, body] of Object.entries(renderKit(c))) {
          const file = path.join(repoRoot, REFERENCE_DIR, c, rel);
          fs.mkdirSync(path.dirname(file), { recursive: true });
          fs.writeFileSync(file, body);
          print(`wrote ${path.posix.join(REFERENCE_DIR, c, rel)}`);
        }
      } else if (sub === 'check') {
        const stale = kitDrift();
        if (stale.length) throw new Error(`Curation kit copies are out of date: ${stale.join(', ')}. Run: node scripts/curation-kit.mjs kit render`);
        print('Curation kit copies match the source.');
      } else if (sub === 'install') {
        const o = options(more);
        if (!KIT_CLIENTS.includes(clientName)) throw new Error(`kit install needs a client: ${KIT_CLIENTS.join(' or ')}`);
        if (!o.dir) throw new Error('kit install needs --dir <project-folder>');
        for (const f of installKit(clientName, path.resolve(o.dir), o.kit ? path.resolve(o.kit) : selfPath)) print(`wrote ${f}`);
        print('Set MIND_PLACE_MCP_TOKEN in your shell (never in a file), then ask: "generate curated data untuk topik <topic>".');
      } else {
        throw new Error('kit render | kit check | kit install <client> --dir <folder>');
      }
      return;
    }
    default:
      process.stderr.write('Usage: curation-kit.mjs plan|find|propose|read|submit|refresh|audit|score|kit … (see the file header)\n');
      process.exitCode = 2;
  }
}

if (process.argv[1] && path.resolve(process.argv[1]).toLowerCase() === selfPath.toLowerCase()) {
  main(process.argv.slice(2)).catch((error) => {
    const message = error instanceof McpCallError || /reachable|ECONNREFUSED|did not answer/.test(String(error?.message)) ? explainFailure(error) : String(error?.message ?? error);
    process.stderr.write(`curation-kit: ${message}\n`);
    process.exitCode = 1;
  });
}
