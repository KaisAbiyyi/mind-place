import { getWebSharing, listMcpClientSources, type WebSharingStatus } from "../../mcp-read-grants.js";
import type { ClipboardWriter, Invoke } from "../../reader.js";
import type { Ui2I18nController, Ui2TranslationKey } from "../i18n/index.js";
import {
  createUi2Banner,
  createUi2Button,
  createUi2Disclosure,
  createUi2Field,
  createUi2InlineConfirm,
  createUi2ListCard,
  createUi2ListRow,
  createUi2Segmented,
  createUi2SettingsRow,
  createUi2Switch,
  createUi2Tag,
  createUi2TechnicalDetails,
  renderUi2TechnicalCode,
  type Ui2DialogHandle,
  type Ui2InlineConfirmHandle,
} from "../ui-kit/primitives.js";
import { openChooseChatsDialog } from "./choose-chats-dialog.js";
import type { ConnectionsSection } from "./section.js";

type AppClass = "claude" | "gemini_app";

interface GatewayStatus {
  running: boolean;
  address: string | null;
  waiting: number;
  /** Moves when the app list may have changed; null if the backend does not say. */
  changes: number | null;
}
interface SetupCheck {
  ready: boolean;
  problem: string | null;
  address: string | null;
}
interface Registered {
  id: string;
  display_name: string;
  class: AppClass;
  mode: "confidential" | "public";
  client_id: string;
  client_secret: string | null;
}
interface ConnectionFacts {
  redirect_uri: string | null;
  authorize_sent_resource: boolean | null;
  approved: boolean;
  token_called: boolean;
  token_auth_method: string | null;
  token_sent_resource: boolean | null;
  /** The app reached /token but proving itself (secret or method) was refused. */
  token_auth_refused?: boolean;
  refreshed: boolean;
}
interface RemoteApp {
  id: string;
  display_name: string;
  class: AppClass;
  mode: "confidential" | "public";
  state: string;
  paused: boolean;
  facts: ConnectionFacts | null;
}
interface SignIn {
  id: string;
  client_name: string;
  class: AppClass;
}

/** How often the page asks for status and waiting sign-ins while remote access is on. */
const POLL_MS = 2000;

/** Known setup problems, keyed by the lowercase suffix of the backend's stable code. */
const PROBLEM_KEYS: Record<string, Ui2TranslationKey> = {
  not_installed: "conn.remote.p.notInstalled",
  untrusted_install: "conn.remote.p.untrusted",
  not_running: "conn.remote.p.notRunning",
  signed_out: "conn.remote.p.signedOut",
  magicdns_off: "conn.remote.p.magicDnsOff",
  https_off: "conn.remote.p.httpsOff",
  not_allowed: "conn.remote.p.notAllowed",
  port_in_use: "conn.remote.p.portInUse",
  name_unreadable: "conn.remote.p.nameUnreadable",
  cli_failed: "conn.remote.p.cliFailed",
  cli_timeout: "conn.remote.p.cliTimeout",
};

/** The suffix of a setup problem code ("MP_FUNNEL_SIGNED_OUT:..." -> "signed_out"), or null. */
function problemSuffix(value: unknown): string | null {
  const match = /MP_FUNNEL_([A-Z_]+)/.exec(String(value ?? ""));
  return match ? match[1].toLowerCase() : null;
}

function asStatus(value: unknown): GatewayStatus | null {
  const candidate = value as Partial<GatewayStatus> | null | undefined;
  return candidate && typeof candidate.running === "boolean"
    ? {
        running: candidate.running,
        address: candidate.address ?? null,
        waiting: Number(candidate.waiting) || 0,
        changes: typeof candidate.changes === "number" ? candidate.changes : null,
      }
    : null;
}

export interface RemoteDeps {
  doc: Document;
  i18n: Ui2I18nController;
  invoke: Invoke;
  clipboard?: ClipboardWriter;
}

export type RemoteSection = ConnectionsSection;

/**
 * Connections > Advanced: let Claude and Gemini reach your memory
 * (MP-R1-WP08, MP-ADR-018 D6). Collapsed by default. Remote access needs
 * explicit consent each time it starts, and every sign-in needs the owner's
 * Allow here (T13). The app ID and secret are shown once and cleared when the
 * page is left or the app locks (the shell destroys the page). Raw identifiers
 * and what the gateway saw appear only in the one-time copy box and under
 * Technical details.
 */
export function createRemoteSection(deps: RemoteDeps): RemoteSection {
  const { doc, i18n, invoke } = deps;
  const root = doc.createElement("div");

  let alive = true;
  let open = false;
  let techOpen = false;
  let status: GatewayStatus | null = null;
  let setup: SetupCheck | null = null;
  let checking = false;
  let busy = false;
  let message: string | null = null;
  let consent = false;
  let nameValue = "";
  let appClass: AppClass = "claude";
  let publicMode = false;
  let creating = false;
  let issued: Registered | null = null;
  let copiedField: string | null = null;
  let apps: RemoteApp[] = [];
  let listState: "loading" | "ready" | "error" = "loading";
  let signIns: SignIn[] = [];
  let timer: ReturnType<typeof setInterval> | undefined;
  let lastPoll = "";
  // The status counter value the app list was last reloaded at (null: reload next poll).
  let listChanges: number | null = null;
  let confirmations = new Map<string, { question: string; control: Ui2InlineConfirmHandle }>();
  let previousConfirmations = confirmations;
  // Which apps finished the sharing step, and how many chats are private.
  // Null while unknown: nothing is claimed about what an app may read.
  let sharing: WebSharingStatus | null = null;
  // Per-chat grants, for apps that have not finished the step (none by default).
  const counts = new Map<string, number | null>();
  let openDialog: Ui2DialogHandle | undefined;

  // Focus survives re-renders (the poll re-renders while someone may be typing).
  const mark = <T extends HTMLElement>(element: T, key: string): T => {
    element.dataset.remoteFocus = key;
    return element;
  };
  const opaque = new Map<string, string>();
  const keyFor = (id: string): string => {
    let key = opaque.get(id);
    if (!key) {
      key = `r${opaque.size + 1}`;
      opaque.set(id, key);
    }
    return key;
  };

  function captureFocus(): { key: string; range: [number | null, number | null] } | null {
    const active = doc.activeElement as HTMLElement | null;
    if (!active || !root.contains(active)) return null;
    const key = active.closest<HTMLElement>("[data-remote-focus]")?.dataset.remoteFocus;
    if (!key) return null;
    const input = active as HTMLInputElement;
    return { key, range: [input.selectionStart ?? null, input.selectionEnd ?? null] };
  }

  function restoreFocus(saved: ReturnType<typeof captureFocus>): void {
    if (!saved) return;
    const holder = [...root.querySelectorAll<HTMLElement>("[data-remote-focus]")].find(
      (element) => element.dataset.remoteFocus === saved.key,
    );
    if (!holder) return;
    const target = holder.matches("button, input, [tabindex]")
      ? holder
      : holder.querySelector<HTMLElement>("button:not([hidden]):not(:disabled), input:not(:disabled)");
    if (!target) return;
    target.focus();
    if (saved.range[0] !== null && saved.range[1] !== null) {
      try {
        (target as HTMLInputElement).setSelectionRange(saved.range[0], saved.range[1]);
      } catch {
        // Not a text field.
      }
    }
  }

  function hint(text: string, role?: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-field-hint";
    if (role) p.setAttribute("role", role);
    p.textContent = text;
    return p;
  }

  function label(text: string): HTMLParagraphElement {
    const p = doc.createElement("p");
    p.className = "ui2-field-label";
    p.textContent = text;
    return p;
  }

  /** Same wrapping row layout as the local app list (narrow widths stack the actions). */
  function asAppRow(row: HTMLElement): HTMLElement {
    row.classList.add("ui2-conn-app");
    return row;
  }

  function className(value: AppClass): string {
    return i18n.t(value === "gemini_app" ? "conn.remote.gemini" : "conn.remote.claude");
  }

  function renderSetup(body: HTMLElement): void {
    if (status?.running) return;
    const row = doc.createElement("div");
    row.className = "ui2-row-flex";
    const suffix = setup && !setup.ready ? problemSuffix(setup.problem) : null;
    const tag = checking
      ? createUi2Tag(doc, { label: i18n.t("state.loading"), tone: "muted" })
      : setup === null
        ? createUi2Tag(doc, { label: i18n.t("state.unknown"), tone: "muted" })
        : setup.ready
          ? createUi2Tag(doc, { label: i18n.t("conn.remote.ready"), tone: "ok" })
          : createUi2Tag(doc, { label: i18n.t("conn.remote.needsSetup"), tone: "warn" });
    const check = createUi2Button(doc, {
      label: i18n.t("conn.remote.check"),
      variant: "secondary",
      size: "sm",
      disabled: checking || busy,
      onClick: () => void checkSetup(),
    });
    row.append(tag, mark(check, "check"));
    body.append(row);
    if (setup && !setup.ready) {
      const key = suffix ? PROBLEM_KEYS[suffix] : undefined;
      body.append(hint(key ? i18n.t(key) : i18n.t("conn.remote.p.cliFailed"), "status"));
    }
  }

  function renderSignIns(body: HTMLElement): void {
    if (signIns.length === 0) return;
    const heading = label(i18n.t("conn.remote.waitingH"));
    heading.tabIndex = -1;
    body.append(mark(heading, "waiting"));
    const previous = previousConfirmations;
    body.append(
      createUi2ListCard(
        doc,
        signIns.map((signIn) => {
          const question = i18n.t("conn.remote.denyQuestion", { app: signIn.client_name });
          const key = `deny:${signIn.id}`;
          const old = previous.get(key);
          const deny = old?.question === question && old.control.isOpen()
            ? old.control
            : createUi2InlineConfirm(doc, {
                triggerLabel: i18n.t("conn.remote.deny"),
                question,
                confirmLabel: i18n.t("conn.remote.deny"),
                cancelLabel: i18n.t("action.cancel"),
                onConfirm: () => void decide(signIn, false),
              });
          confirmations.set(key, { question, control: deny });
          const actions = doc.createElement("div");
          actions.className = "ui2-row-flex";
          actions.append(
            mark(
              createUi2Button(doc, {
                label: i18n.t("conn.remote.allow"),
                variant: "primary",
                size: "sm",
                disabled: busy,
                onClick: () => void decide(signIn, true),
              }),
              `allow:${keyFor(signIn.id)}`,
            ),
            mark(deny.element, `deny:${keyFor(signIn.id)}`),
          );
          return asAppRow(createUi2ListRow(doc, {
            title: signIn.client_name,
            meta: className(signIn.class),
            tag: { label: i18n.t("conn.remote.waitingTag"), tone: "warn" },
            trailing: actions,
          }));
        }),
      ),
    );
  }

  function renderCopyItem(box: HTMLElement, name: string, labelKey: Ui2TranslationKey, value: string): void {
    box.append(label(i18n.t(labelKey)));
    const code = renderUi2TechnicalCode(doc, value);
    code.setAttribute("aria-label", i18n.t(labelKey));
    box.append(code);
    const clipboard = deps.clipboard;
    if (!clipboard) return;
    const current = issued;
    box.append(
      mark(
        createUi2Button(doc, {
          label: i18n.t(copiedField === name ? "action.copied" : "action.copy"),
          variant: "secondary",
          size: "sm",
          onClick: () => {
            void (async () => {
              let ok = false;
              try {
                await clipboard.writeText(value);
                ok = true;
              } catch {
                // The value stays on screen for manual copy.
              }
              if (!alive || issued !== current) return;
              copiedField = ok ? name : null;
              if (!ok) message = i18n.t("conn.copyManual");
              render();
            })();
          },
        }),
        `copy:${name}`,
      ),
    );
  }

  function renderIssued(body: HTMLElement): void {
    if (!issued) return;
    const box = doc.createElement("div");
    box.className = "ui2-stack-sm";
    box.append(createUi2Banner(doc, { tone: "ok", title: i18n.t("conn.keyT"), message: i18n.t("conn.remote.keyV") }));
    const address = status?.address ?? setup?.address ?? null;
    if (address) renderCopyItem(box, "address", "conn.remote.address", address);
    else box.append(hint(i18n.t("conn.remote.addressLater")));
    renderCopyItem(box, "id", "conn.remote.appId", issued.client_id);
    if (issued.client_secret) renderCopyItem(box, "secret", "conn.remote.secret", issued.client_secret);
    body.append(box);
  }

  function renderAdd(body: HTMLElement): void {
    body.append(label(i18n.t("conn.remote.addH")));
    const kind = createUi2Segmented<AppClass>(doc, {
      ariaLabel: i18n.t("conn.remote.appType"),
      options: [
        { value: "claude", label: i18n.t("conn.remote.claude") },
        { value: "gemini_app", label: i18n.t("conn.remote.gemini") },
      ],
      value: appClass,
      onChange: (value) => {
        appClass = value;
      },
    });
    body.append(mark(kind, "kind"));
    const form = doc.createElement("div");
    form.className = "ui2-row-flex";
    const field = createUi2Field(doc, {
      label: i18n.t("conn.appName"),
      value: nameValue,
      onInput: (value) => {
        nameValue = value;
      },
    });
    field.element.style.flex = "1";
    field.input.autocomplete = "off";
    mark(field.element, "name");
    const create = createUi2Button(doc, {
      label: i18n.t("conn.remote.create"),
      variant: "primary",
      disabled: creating,
      onClick: () => void register(),
    });
    form.append(field.element, mark(create, "create"));
    body.append(form);
    body.append(
      createUi2SettingsRow(doc, {
        title: i18n.t("conn.remote.public"),
        description: i18n.t("conn.remote.publicV"),
        control: mark(
          createUi2Switch(doc, {
            ariaLabel: i18n.t("conn.remote.public"),
            checked: publicMode,
            onChange: (checked) => {
              publicMode = checked;
            },
          }),
          "public",
        ),
      }),
    );
  }

  function renderApps(body: HTMLElement): void {
    body.append(label(i18n.t("conn.remote.apps")));
    const shown = apps.filter((app) => app.state !== "revoked");
    if (listState === "error" && shown.length === 0) {
      body.append(
        createUi2Banner(doc, {
          tone: "danger",
          title: i18n.t("conn.listErrorTitle"),
          message: i18n.t("conn.listErrorBody"),
          actionLabel: i18n.t("action.retry"),
          onAction: () => void loadApps(),
        }),
      );
      return;
    }
    if (shown.length === 0) {
      body.append(hint(listState === "loading" ? i18n.t("state.loading") : i18n.t("conn.remote.noApps")));
      return;
    }
    const previous = previousConfirmations;
    body.append(
      createUi2ListCard(
        doc,
        shown.map((app) => {
          const question = i18n.t("conn.revokeQuestion", { app: app.display_name });
          const key = `revoke:${app.id}`;
          const old = previous.get(key);
          const revoke = old?.question === question && old.control.isOpen()
            ? old.control
            : createUi2InlineConfirm(doc, {
                triggerLabel: i18n.t("action.revoke"),
                question,
                confirmLabel: i18n.t("action.revoke"),
                cancelLabel: i18n.t("action.cancel"),
                onConfirm: () => void revokeApp(app),
              });
          confirmations.set(key, { question, control: revoke });
          const actions = doc.createElement("div");
          actions.className = "ui2-row-flex";
          const confirmed = isConfirmed(app.id);
          actions.append(
            mark(
              createUi2Button(doc, {
                label: i18n.t(confirmed ? "conn.remote.changePrivate" : "conn.remote.finishSetup"),
                variant: confirmed ? "secondary" : "primary",
                size: "sm",
                onClick: (event) => openSharing(app, !confirmed, event.currentTarget as HTMLElement),
              }),
              `share:${keyFor(app.id)}`,
            ),
          );
          // An app added earlier keeps its per-chat list until the step is done.
          if (!confirmed && (counts.get(app.id) ?? 0) > 0) {
            actions.append(
              mark(
                createUi2Button(doc, {
                  label: i18n.t("conn.chooseChats"),
                  variant: "secondary",
                  size: "sm",
                  onClick: (event) => openChoose(app, event.currentTarget as HTMLElement),
                }),
                `choose:${keyFor(app.id)}`,
              ),
            );
          }
          if (app.paused) {
            actions.append(
              mark(
                createUi2Button(doc, {
                  label: i18n.t("conn.remote.resume"),
                  variant: "secondary",
                  size: "sm",
                  onClick: () => void resume(app),
                }),
                `resume:${keyFor(app.id)}`,
              ),
            );
          }
          actions.append(mark(revoke.element, `revoke:${keyFor(app.id)}`));
          return asAppRow(createUi2ListRow(doc, {
            title: app.display_name,
            meta: metaFor(app),
            ...(tagFor(app) ? { tag: tagFor(app)! } : {}),
            trailing: actions,
          }));
        }),
      ),
    );
  }

  function isConfirmed(id: string): boolean {
    return sharing?.confirmed.includes(id) ?? false;
  }

  /** The row's standing line: after the sharing step it says what stays hidden. */
  function metaFor(app: RemoteApp): string {
    const details = i18n.t(app.mode === "public" ? "conn.remote.metaPublic" : "conn.remote.meta", {
      app: className(app.class),
    });
    if (!sharing || !isConfirmed(app.id)) return details;
    const n = sharing.private;
    const reads = n === 0
      ? i18n.t("conn.remote.readsAllNone")
      : n === 1
        ? i18n.t("conn.remote.readsAllOne")
        : i18n.t("conn.remote.readsAll", { n: i18n.formatNumber(n) });
    return i18n.t("conn.remote.line", { details, reads });
  }

  /** One tag per row: Paused wins; otherwise how many chats the app may read. */
  function tagFor(app: RemoteApp): { label: string; tone?: "warn" } | undefined {
    if (app.paused) return { label: i18n.t("conn.remote.paused"), tone: "warn" };
    if (isConfirmed(app.id)) return undefined;
    const count = counts.get(app.id);
    if (count === undefined || count === null) return undefined;
    return count === 0
      ? { label: i18n.t("conn.allowedNone"), tone: "warn" }
      : { label: i18n.t("conn.allowed", { chats: i18n.tPlural("count.chats", count) }) };
  }

  function openChoose(app: RemoteApp, opener: HTMLElement): void {
    openDialog?.close();
    openDialog = openChooseChatsDialog({
      doc,
      i18n,
      invoke,
      client: { id: app.id, displayName: app.display_name },
      opener,
      remote: true,
      onSaved: () => void refreshCount(app.id),
    });
  }

  function openSharing(app: RemoteApp, setupStep: boolean, opener: HTMLElement | null): void {
    openDialog?.close();
    openDialog = openChooseChatsDialog({
      doc,
      i18n,
      invoke,
      client: { id: app.id, displayName: app.display_name },
      opener,
      privacy: { setup: setupStep },
      onSaved: () => void refreshSharing(),
    });
  }

  async function refreshSharing(): Promise<void> {
    const ids = apps.filter((app) => app.state !== "revoked").map((app) => app.id);
    let next: WebSharingStatus | null = null;
    if (ids.length > 0) {
      try {
        const result = await getWebSharing(invoke, ids);
        next = result && Array.isArray(result.confirmed) ? result : null;
      } catch {
        next = null;
      }
    }
    if (!alive) return;
    sharing = next;
    render();
  }

  async function refreshCount(id: string): Promise<void> {
    try {
      counts.set(id, (await listMcpClientSources(invoke, id)).length);
    } catch {
      counts.set(id, null);
    }
    if (alive) render();
  }

  function renderFacts(body: HTMLElement): void {
    const yesNo = (value: boolean | null | undefined): string =>
      value === null || value === undefined
        ? i18n.t("conn.remote.notSeen")
        : i18n.t(value ? "conn.remote.yes" : "conn.remote.no");
    const entries: { label: string; value: string }[] = [];
    for (const app of apps) {
      if (app.state === "revoked" || !app.facts) continue;
      const facts = app.facts;
      const name = app.display_name;
      entries.push(
        { label: i18n.t("conn.remote.f.redirect", { app: name }), value: facts.redirect_uri ?? i18n.t("conn.remote.notSeen") },
        { label: i18n.t("conn.remote.f.askResource", { app: name }), value: yesNo(facts.authorize_sent_resource) },
        { label: i18n.t("conn.remote.f.approved", { app: name }), value: yesNo(facts.approved) },
        { label: i18n.t("conn.remote.f.token", { app: name }), value: yesNo(facts.token_called) },
        { label: i18n.t("conn.remote.f.refused", { app: name }), value: yesNo(facts.token_auth_refused === true) },
        {
          label: i18n.t("conn.remote.f.method", { app: name }),
          value: facts.token_auth_method ?? i18n.t("conn.remote.notSeen"),
        },
        { label: i18n.t("conn.remote.f.keyResource", { app: name }), value: yesNo(facts.token_sent_resource) },
        { label: i18n.t("conn.remote.f.refresh", { app: name }), value: yesNo(facts.refreshed) },
      );
    }
    if (entries.length === 0) return;
    const details = createUi2TechnicalDetails(doc, {
      summaryLabel: i18n.t("conn.remote.tech"),
      entries,
      defaultOpen: techOpen,
    });
    // The 2-second refresh re-renders; an open Technical details stays open.
    details.addEventListener("toggle", () => {
      techOpen = details.open;
    });
    body.append(details);
  }

  function render(): void {
    if (!alive) return;
    const saved = captureFocus();
    const keep = doc.activeElement as HTMLElement | null;
    previousConfirmations = confirmations;
    confirmations = new Map();
    const body = doc.createElement("div");
    body.className = "ui2-stack";
    body.append(hint(i18n.t("conn.remote.lead")));

    if (message) {
      body.append(createUi2Banner(doc, { tone: "danger", title: message, message: i18n.t("state.errorHint") }));
    }

    renderSetup(body);

    if (!status?.running) {
      body.append(
        createUi2SettingsRow(doc, {
          title: i18n.t("conn.remote.consent"),
          control: mark(
            createUi2Switch(doc, {
              ariaLabel: i18n.t("conn.remote.consent"),
              checked: consent,
              onChange: (checked) => {
                consent = checked;
                start.disabled = !canStart();
              },
            }),
            "consent",
          ),
        }),
      );
    }
    const actions = doc.createElement("div");
    actions.className = "ui2-row-flex";
    const start = createUi2Button(doc, {
      label: i18n.t("conn.remote.start"),
      variant: "primary",
      disabled: !canStart(),
      onClick: () => void startGateway(),
    });
    const stop = createUi2Button(doc, {
      label: i18n.t("conn.remote.stop"),
      variant: "secondary",
      disabled: busy || status?.running !== true,
      onClick: () => void stopGateway(),
    });
    actions.append(mark(start, "start"), mark(stop, "stop"));
    body.append(actions);
    body.append(
      hint(
        status === null ? i18n.t("state.unknown") : i18n.t(status.running ? "conn.remote.on" : "conn.remote.off"),
        "status",
      ),
    );

    renderSignIns(body);
    renderAdd(body);
    renderIssued(body);
    renderApps(body);
    body.append(hint(i18n.t("conn.remote.how")));
    renderFacts(body);

    const disclosure = createUi2Disclosure(doc, {
      summaryLabel: i18n.t("conn.remote.h"),
      body,
      defaultOpen: open,
    });
    disclosure.addEventListener("toggle", () => {
      open = disclosure.open;
    });
    root.replaceChildren(disclosure);
    // An open two-step confirmation keeps its buttons across a background refresh.
    if (keep && root.contains(keep) && keep.closest(".ui2-inline-confirm-box")) keep.focus();
    else restoreFocus(saved);
  }

  function canStart(): boolean {
    return !busy && consent && status?.running !== true && setup?.ready === true;
  }

  async function checkSetup(): Promise<void> {
    checking = true;
    render();
    try {
      const result = await invoke<SetupCheck>("check_cloud_gateway_setup");
      setup = result && typeof result.ready === "boolean" ? result : null;
    } catch (error) {
      const suffix = problemSuffix(error);
      setup = suffix ? { ready: false, problem: String(error), address: null } : null;
    }
    checking = false;
    render();
  }

  async function poll(): Promise<void> {
    let next: GatewayStatus | null;
    try {
      next = asStatus(await invoke<GatewayStatus>("get_cloud_gateway_status"));
    } catch {
      next = null;
    }
    if (!alive) return;
    let waiting: SignIn[] = [];
    if (next?.running && (next.waiting > 0 || signIns.length > 0)) {
      try {
        waiting = (await invoke<SignIn[]>("list_cloud_sign_ins")) ?? [];
      } catch {
        waiting = signIns;
      }
    }
    if (!alive) return;
    // While remote access is on, what the gateway saw (facts), paused state and
    // newly added apps change without a page action. The status carries a
    // counter that moves when they may have; reload the list only then.
    const listStale = next?.changes == null || next.changes !== listChanges;
    if (next?.running && listState !== "loading" && listStale) {
      try {
        const result = await invoke<RemoteApp[]>("list_cloud_clients");
        if (!alive) return;
        if (Array.isArray(result)) {
          apps = result;
          listState = "ready";
          listChanges = next.changes;
          void refreshSharing();
          for (const app of apps) {
            if (app.state !== "revoked" && !counts.has(app.id)) void refreshCount(app.id);
          }
        }
      } catch {
        // Keep the last list; the next poll tries again.
      }
    }
    if (!alive) return;
    const wasRunning = status?.running === true;
    const fingerprint = JSON.stringify([next, waiting.map((item) => item.id), next?.running ? apps : null]);
    status = next;
    const hadSignIns = signIns.length > 0;
    signIns = next?.running ? waiting : [];
    // The shell's toast sends the owner here; the waiting sign-in must be in view.
    if (!hadSignIns && signIns.length > 0) open = true;
    if (!status?.running) listChanges = null;
    if (wasRunning && !status?.running) {
      // Stopped by lock, sharing off or a closed helper: consent is asked again.
      consent = false;
      void loadApps();
    }
    schedule();
    if (fingerprint !== lastPoll) {
      lastPoll = fingerprint;
      render();
    }
  }

  function schedule(): void {
    const want = alive && status?.running === true;
    if (want && timer === undefined) timer = setInterval(() => void poll(), POLL_MS);
    if (!want && timer !== undefined) {
      clearInterval(timer);
      timer = undefined;
    }
  }

  async function loadApps(): Promise<void> {
    listState = "loading";
    try {
      const result = await invoke<RemoteApp[]>("list_cloud_clients");
      if (!alive) return;
      apps = Array.isArray(result) ? result : [];
      listState = "ready";
      for (const app of apps) {
        if (app.state !== "revoked" && !counts.has(app.id)) void refreshCount(app.id);
      }
    } catch {
      if (!alive) return;
      listState = "error";
    }
    render();
    await refreshSharing();
  }

  async function startGateway(): Promise<void> {
    if (!canStart()) return;
    busy = true;
    message = null;
    render();
    try {
      status = asStatus(await invoke<GatewayStatus>("start_cloud_gateway", { acknowledgedPublicAccess: consent }));
    } catch (error) {
      const text = String(error);
      const suffix = problemSuffix(text);
      if (suffix) {
        setup = { ready: false, problem: text, address: null };
      } else {
        message = /MP_GATEWAY_LOCAL:/.test(text) ? i18n.t("conn.remote.errLocal") : i18n.t("conn.remote.errStart");
      }
    }
    busy = false;
    if (!alive) return;
    await poll();
    render();
  }

  async function stopGateway(): Promise<void> {
    busy = true;
    message = null;
    render();
    try {
      status = asStatus(await invoke<GatewayStatus>("stop_cloud_gateway"));
    } catch {
      message = i18n.t("conn.remote.errStop");
    }
    busy = false;
    consent = false;
    signIns = [];
    if (!alive) return;
    await poll();
    await loadApps();
  }

  async function register(): Promise<void> {
    creating = true;
    message = null;
    render();
    const name = nameValue.trim() || className(appClass);
    try {
      const result = await invoke<Registered>("register_cloud_client", {
        displayName: name,
        class: appClass,
        mode: publicMode ? "public" : "confidential",
      });
      if (!alive) return;
      issued = result;
      copiedField = null;
      nameValue = "";
      publicMode = false;
    } catch {
      message = i18n.t("conn.remote.createError");
    }
    creating = false;
    if (!alive) return;
    await loadApps();
    // A new app reads nothing until the owner finishes this step.
    const added = apps.find((app) => app.id === issued?.id);
    if (alive && added) openSharing(added, true, null);
  }

  async function revokeApp(app: RemoteApp): Promise<void> {
    try {
      await invoke("revoke_cloud_client", { clientId: app.id });
      if (issued?.id === app.id) issued = null;
      counts.delete(app.id);
      message = null;
    } catch {
      message = i18n.t("conn.revokeError");
    }
    if (!alive) return;
    await loadApps();
  }

  async function resume(app: RemoteApp): Promise<void> {
    try {
      await invoke("reset_cloud_client_pause", { clientId: app.id });
      message = null;
    } catch {
      message = i18n.t("conn.remote.resumeError");
    }
    if (!alive) return;
    await loadApps();
  }

  async function decide(signIn: SignIn, allow: boolean): Promise<void> {
    busy = true;
    message = null;
    render();
    try {
      await invoke(allow ? "approve_cloud_sign_in" : "deny_cloud_sign_in", { requestId: signIn.id });
    } catch {
      message = i18n.t("conn.remote.signInError");
    }
    busy = false;
    signIns = signIns.filter((item) => item.id !== signIn.id);
    if (!alive) return;
    lastPoll = "";
    await poll();
    if (allow) await loadApps();
  }

  render();
  void poll();
  void checkSetup();
  void loadApps();

  return {
    element: root,
    rebuild: render,
    destroy() {
      alive = false;
      if (timer !== undefined) clearInterval(timer);
      timer = undefined;
      // Nothing secret survives the page: the one-time ID and secret, the typed
      // name and the consent are dropped.
      issued = null;
      copiedField = null;
      nameValue = "";
      consent = false;
      signIns = [];
      apps = [];
      sharing = null;
      openDialog?.close();
      openDialog = undefined;
      counts.clear();
      opaque.clear();
      confirmations.clear();
      root.replaceChildren();
    },
  };
}
