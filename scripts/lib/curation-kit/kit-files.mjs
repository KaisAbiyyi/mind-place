/**
 * MP-R1-WP06 / WP09.6: the curation agent kit as files, for Claude Code and Antigravity.
 *
 * The prompts live in `src/ui2/connections/curation-skill.mjs` (also used by the Connections page). They call
 * Mind Place's MCP tools directly; no helper script is part of the kit.
 *
 * - `renderKit(client)` returns `{ relativePath: text }` for one client.
 * - The committed reference copies under `docs/curation/agent-kit/` are checked for drift by `npm run verify:repo`.
 * No side effects on import.
 */
import { curationSkill, SKILL_CLIENTS, SKILL_NAME, SKILL_PATHS, WORKER_NAME } from '../../../src/ui2/connections/curation-skill.mjs';

export { SKILL_NAME, WORKER_NAME };
export const KIT_CLIENTS = SKILL_CLIENTS;
export const REFERENCE_DIR = 'docs/curation/agent-kit';
export const KIT_FILES = Object.freeze({
  'claude-code': { skill: SKILL_PATHS['claude-code'], worker: `.claude/agents/${WORKER_NAME}.md` },
  antigravity: { skill: SKILL_PATHS.antigravity, worker: `.agents/skills/${SKILL_NAME}/WORKER.md` },
});

export function renderKit(client) {
  const text = curationSkill(client);
  const files = KIT_FILES[client];
  return { [files.skill]: text.skill, [files.worker]: text.worker };
}
