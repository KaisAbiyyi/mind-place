/**
 * MP-R1-WP06: minimal loopback MCP client used by the curation kit helper.
 *
 * - Loopback only: plain HTTP to 127.0.0.1 (the Mind Place listener refuses other Host values), no query string,
 *   no embedded credentials (`validateLoopbackUrl` from the stdio bridge).
 * - The bearer key is read from the environment variable the caller names; it is never printed, logged, put in a
 *   URL or an argument list, and is scrubbed from every error.
 * - Every tool result must carry the MP-SEC-11 untrusted-data envelope; the envelope is checked and removed, and
 *   the payload is treated as data.
 */
import http from 'node:http';
import { validateLoopbackUrl } from '../../mcp-stdio-bridge.mjs';
import { ENVELOPE_KEY, verifyBoundaryEnvelope } from '../../mcp-conformance/boundary.mjs';

export const DEFAULT_URL = 'http://127.0.0.1:43731/mcp';
export const DEFAULT_TOKEN_ENV = 'MIND_PLACE_MCP_TOKEN';
const PROTOCOL = '2026-07-28';
const TIMEOUT_MS = 60000;

export class McpCallError extends Error {
  constructor(tool, status, message) {
    super(message);
    this.tool = tool;
    this.status = status;
  }
}

/** Human explanation for a failed call; never includes the key or server internals. */
export function explainFailure(error) {
  if (!(error instanceof McpCallError)) return 'Mind Place is not reachable on 127.0.0.1. Is it open and unlocked, with sharing on?';
  switch (error.status) {
    case 401: return 'Mind Place did not accept the key. Check that the environment variable holds the current key.';
    case 403: return error.tool === 'curation_submit' || error.tool === 'topic_propose'
      ? 'Write not permitted: this key cannot curate (it was removed, lost read access or belongs to a remote app), the run was planned with another key, or Mind Place is locked.'
      : 'Access denied: the key was revoked, Mind Place is locked, or this chat/topic is not shared with this key.';
    case 400: return `Mind Place refused the request as invalid (${error.message}).`;
    case 409: return /busy/i.test(error.message) ? 'Another submit for this run was in progress; submit again.' : 'This run is closed (the owner published or rejected it). Plan again.';
    case 413: return error.tool === 'topic_propose' || error.tool === 'curation_plan'
      ? 'Too many drafts are waiting: this app already has 8 unpublished draft packages. Ask the owner to publish or discard some in Mind Place, or plan a smaller slice.'
      : 'Too large for one run: plan a smaller topic slice or fewer shards.';
    default: return `Mind Place could not complete ${error.tool} (HTTP ${error.status}).`;
  }
}

function scrub(text, token) {
  let out = String(text ?? '').replace(/mpc_v1_[0-9A-Za-z]{8,}|Bearer\s+[A-Za-z0-9._~+/=-]{12,}/g, '[redacted]');
  if (token && token.length >= 8) out = out.split(token).join('[redacted]');
  return out.slice(0, 240);
}

/**
 * @param {{url?: string, tokenEnv?: string, env?: NodeJS.ProcessEnv, timeoutMs?: number}} [options]
 */
export function createClient(options = {}) {
  const url = validateLoopbackUrl(options.url ?? DEFAULT_URL);
  if (url.hostname !== '127.0.0.1') throw new Error('The kit talks to Mind Place on 127.0.0.1 only.');
  const tokenEnv = options.tokenEnv ?? DEFAULT_TOKEN_ENV;
  if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(tokenEnv)) throw new Error('--token-env must be an environment variable name');
  const token = (options.env ?? process.env)[tokenEnv] ?? '';
  if (!token) throw new Error(`Set ${tokenEnv} in this shell first (the Mind Place key; never in a file or a command).`);
  const timeoutMs = options.timeoutMs ?? TIMEOUT_MS;
  let nextId = 1;

  function post(tool, args) {
    const message = {
      jsonrpc: '2.0',
      id: nextId++,
      method: 'tools/call',
      params: {
        name: tool,
        arguments: args,
        _meta: { 'io.modelcontextprotocol/protocolVersion': PROTOCOL, 'io.modelcontextprotocol/clientCapabilities': {} },
      },
    };
    const body = JSON.stringify(message);
    const headers = {
      Host: `${url.hostname}:${url.port || 80}`,
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
      'MCP-Protocol-Version': PROTOCOL,
      'Mcp-Method': 'tools/call',
      'Mcp-Name': tool,
      'Content-Length': Buffer.byteLength(body),
      Authorization: `Bearer ${token}`,
    };
    return new Promise((resolve, reject) => {
      const req = http.request({ host: url.hostname, port: Number(url.port || 80), path: url.pathname, method: 'POST', headers }, (res) => {
        const chunks = [];
        res.on('data', (c) => chunks.push(c));
        res.on('end', () => resolve({ status: res.statusCode ?? 0, text: Buffer.concat(chunks).toString('utf8') }));
      });
      req.setTimeout(timeoutMs, () => req.destroy(new Error('Mind Place did not answer in time')));
      req.on('error', (e) => reject(new Error(scrub(e?.message, token))));
      req.write(body);
      req.end();
    });
  }

  /** Calls one tool and returns its payload without the envelope. */
  async function call(tool, args) {
    const reply = await post(tool, args);
    let json = null;
    try { json = reply.text ? JSON.parse(reply.text) : null; } catch { /* non-JSON */ }
    if (reply.status !== 200 || !json || json.error) {
      throw new McpCallError(tool, reply.status === 200 ? 500 : reply.status, scrub(json?.error?.message ?? `HTTP ${reply.status}`, token));
    }
    const structured = json.result?.structuredContent;
    const check = verifyBoundaryEnvelope(structured, tool);
    if (!check.ok) throw new McpCallError(tool, 502, `untrusted-data envelope invalid: ${check.reason}`);
    const { [ENVELOPE_KEY]: _envelope, ...payload } = structured;
    return payload;
  }

  return { call, url: url.href, tokenEnv };
}
