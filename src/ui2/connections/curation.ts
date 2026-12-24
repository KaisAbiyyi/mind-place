import type { ClipboardWriter } from "../../reader.js";
import type { Ui2I18nController } from "../i18n/index.js";
import {
  createUi2Button, createUi2Disclosure, createUi2SettingsCard,
} from "../ui-kit/primitives.js";
import { curationSkill, SKILL_CLIENTS, SKILL_PATHS, type CurationSkillClient } from "./curation-skill.mjs";
import type { ConnectionsSection } from "./section.js";

export interface CurationSectionDeps {
  doc: Document;
  i18n: Ui2I18nController;
  clipboard?: ClipboardWriter;
}

/** Product names are not translated. */
const APP_NAMES: Readonly<Record<CurationSkillClient, string>> = {
  "claude-code": "Claude Code",
  antigravity: "Antigravity",
};

/**
 * MP-R1-WP09.6 Part E: hand an AI app the instructions for tidying a topic.
 * Copy only: Mind Place writes nothing into another program's folders, and the
 * text can be read before it is pasted.
 */
export function createCurationSection(deps: CurationSectionDeps): ConnectionsSection {
  const { doc, i18n, clipboard } = deps;
  const root = doc.createElement("div");
  root.className = "ui2-stack";
  let alive = true;
  // The app whose skill was copied last, or could not be.
  let copied: CurationSkillClient | null = null;
  let failed = false;

  async function copy(client: CurationSkillClient): Promise<void> {
    try {
      await clipboard!.writeText(curationSkill(client).skill);
      copied = client;
      failed = false;
    } catch {
      copied = null;
      failed = true;
    }
    if (!alive) return;
    render();
    root.querySelector<HTMLButtonElement>(`[data-ui2-skill="${client}"]`)?.focus();
  }

  function render(): void {
    const card = createUi2SettingsCard(doc, {
      title: i18n.t("conn.skillH"),
      rows: SKILL_CLIENTS.map((client) => {
        const button = createUi2Button(doc, {
          label: i18n.t(copied === client ? "action.copied" : "conn.skillCopy"),
          ariaLabel: i18n.t("conn.skillCopyFor", { app: APP_NAMES[client] }),
          size: "sm",
          icon: "copy",
          disabled: !clipboard,
          onClick: () => { void copy(client); },
        });
        button.dataset.ui2Skill = client;
        return {
          title: APP_NAMES[client],
          description: i18n.t("conn.skillSaveAs", { path: `~/${SKILL_PATHS[client]}` }),
          control: button,
        };
      }),
    });

    const note = doc.createElement("p");
    note.className = "ui2-conn-note";
    note.textContent = i18n.t("conn.skillHow");
    const parts: HTMLElement[] = [card, note];

    const status = doc.createElement("p");
    status.className = "ui2-conn-note";
    status.setAttribute("role", "status");
    status.textContent = failed ? i18n.t("conn.skillCopyFailed") : "";
    parts.push(status);

    // Readable without a clipboard, and before pasting it anywhere.
    const text = doc.createElement("pre");
    text.className = "ui2-conn-skill";
    text.tabIndex = 0;
    text.textContent = curationSkill("claude-code").skill;
    parts.push(createUi2Disclosure(doc, { summaryLabel: i18n.t("conn.skillShow"), body: text }));
    root.replaceChildren(...parts);
  }

  render();

  return {
    element: root,
    rebuild: render,
    destroy() {
      alive = false;
      root.replaceChildren();
    },
  };
}
