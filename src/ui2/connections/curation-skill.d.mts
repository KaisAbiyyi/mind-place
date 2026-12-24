export type CurationSkillClient = "claude-code" | "antigravity";

export declare const SKILL_NAME: string;
export declare const WORKER_NAME: string;
export declare const MCP_SERVER_NAME: string;
export declare const MCP_URL: string;
export declare const SKILL_CLIENTS: readonly CurationSkillClient[];
export declare const SKILL_PATHS: Readonly<Record<CurationSkillClient, string>>;
export declare function curationSkill(client: CurationSkillClient): { skill: string; worker: string };
