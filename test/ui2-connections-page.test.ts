import assert from "node:assert/strict";
import test from "node:test";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createConnectionsPage } from "../src/ui2/connections/page.js";
import { createCurationSection } from "../src/ui2/connections/curation.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";
import type { Ui2PageMap } from "../src/ui2/shell/page.js";

const sid = (n: number) => `src:v1:${n.toString(16).padStart(64, "0")}`;
const KEY = `mpc_v1_${"a".repeat(64)}`;

interface Client {
  id: string;
  display_name: string;
  state: string;
  policy_revision: number;
}

const HOSTED_TUNNEL_NAME = "Mind Place hosted tunnel (ephemeral read-only)";

function rig(options: { running?: boolean; failShare?: boolean; failIssue?: boolean; failRegister?: boolean | string; otherInstalls?: Array<{ browser: string; token: string }>; failReplace?: string; registered?: string[]; tunnelError?: string; packaged?: boolean; clipboard?: "ok" | "missing" | "reject"; clientReload?: Promise<void>; grantCount?: Promise<void>; includeTunnelClient?: boolean; tunnelSources?: string[] } = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const clients: Client[] = [
    { id: "client:v1:one", display_name: "Claude Code", state: "enabled", policy_revision: 2 },
    { id: "client:v1:two", display_name: "Empty app", state: "enabled", policy_revision: 1 },
    ...(options.includeTunnelClient
      ? [{ id: "client:v1:tunnel", display_name: HOSTED_TUNNEL_NAME, state: "enabled", policy_revision: 1 }]
      : []),
    { id: "client:v1:old", display_name: "Old app", state: "revoked", policy_revision: 3 },
  ];
  const sources: Record<string, string[]> = {
    "client:v1:one": [sid(1), sid(2)],
    "client:v1:two": [],
    "client:v1:tunnel": options.tunnelSources ?? [],
  };
  let running = options.running ?? false;
  let registered = options.registered ?? ["chrome"];
  let others = options.otherInstalls ?? [];
  let tunnelRunning = false;
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const invoke: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "get_local_mcp_status":
        return { running, endpoint: "x" } as T;
      case "start_local_mcp":
      case "stop_local_mcp":
        if (options.failShare) throw new Error("MP_X");
        running = command === "start_local_mcp";
        return { running, endpoint: "x" } as T;
      case "list_local_mcp_clients":
        if (calls.filter((call) => call.command === command).length > 1) await options.clientReload;
        return clients.map((c) => ({ ...c })) as T;
      case "list_local_mcp_client_sources":
        await options.grantCount;
        return (sources[String(args.clientId)] ?? []) as T;
      case "issue_local_mcp_reader": {
        if (options.failIssue) throw new Error("MP_X");
        const id = `client:v1:new${clients.length}`;
        clients.push({ id, display_name: String(args.displayName), state: "enabled", policy_revision: 1 });
        sources[id] = [];
        return { client_id: id, display_name: args.displayName, credential: KEY, endpoint: "x" } as T;
      }
      case "revoke_local_mcp_client": {
        const client = clients.find((c) => c.id === args.clientId)!;
        client.state = "revoked";
        return undefined as T;
      }
      case "get_setup":
        return { registered_browsers: registered, other_installs: others } as T;
      case "register_extension":
        if (options.failRegister) throw new Error(options.failRegister === true ? "MP_X" : options.failRegister);
        registered = [...registered, String(args.browser)];
        return { registered_browsers: registered, other_installs: others } as T;
      case "replace_extension_registration":
        if (options.failReplace) throw new Error(options.failReplace);
        registered = [...registered, ...others.map((item) => item.browser)];
        others = [];
        return { registered_browsers: registered, other_installs: others } as T;
      case "get_hosted_tunnel_status":
        return { running: tunnelRunning, tunnel_id: tunnelRunning ? "tunnel_secret_id" : null, connection_verified: false, packaged: options.packaged ?? true } as T;
      case "start_hosted_tunnel":
        if (options.tunnelError) throw new Error(options.tunnelError);
        tunnelRunning = true;
        return { running: true, tunnel_id: String(args.tunnelId), connection_verified: false } as T;
      case "stop_hosted_tunnel":
        tunnelRunning = false;
        return { running: false, tunnel_id: null, connection_verified: false } as T;
      case "list_local_mcp_grantable_chats":
        return { total: 0, allowed: 0, rows: [] } as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const written: string[] = [];
  const page = createConnectionsPage({
    doc,
    i18n,
    invoke,
    ...(options.clipboard === "missing"
      ? {}
      : {
          clipboard: {
            writeText: async (value: string) => {
              if (options.clipboard === "reject") throw new Error("NotAllowedError");
              written.push(value);
            },
          },
        }),
  });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => {
    for (let i = 0; i < 8; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const button = (label: string) =>
    [...page.element.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label);
  return { dom, doc, page, calls, i18n, settle, button, written, clients };
}

test("renders capture and AI access sections with local read-all copy and no identifiers", async () => {
  const r = rig();
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Save chats from your browser/);
  assert.match(text, /Saving options/);
  assert.match(text, /Set in the browser extension/);
  assert.match(text, /Let an AI app read your memory/);
  assert.match(text, /Local apps you add can read all saved chats/);
  assert.match(text, /Sharing is off/);
  assert.doesNotMatch(text, /Connected/, "nothing claims a verified connection");
  assert.doesNotMatch(r.doc.body.innerHTML, /client:v1:|src:v1:|mpc_v1_/);
  assert.match(text, /All saved chats/);
  assert.match(text, /Can read all saved chats · Revoke access to stop it/);
  assert.doesNotMatch(text, /Can read 2 chats|Cannot read any chats yet|Choose chats/);
  assert.equal(r.calls.some((c) => c.command === "list_local_mcp_client_sources"), false, "local apps do not query per-chat grants");
  assert.match(text, /Revoked apps \(1\)/);

  r.i18n.setLocale("id");
  const idText = r.page.element.textContent ?? "";
  assert.match(idText, /Semua obrolan tersimpan/);
  assert.match(idText, /Bisa membaca semua obrolan tersimpan · Cabut akses untuk menghentikan/);
  assert.doesNotMatch(idText, /Belum bisa membaca obrolan apa pun|Pilih obrolan/);
});

test("sharing switch starts and stops the listener, and a failure leaves it unchanged with an error", async () => {
  const ok = rig();
  await ok.settle();
  const sw = () => ok.page.element.querySelector<HTMLButtonElement>("[role=switch]")!;
  assert.equal(sw().getAttribute("aria-checked"), "false");
  sw().click();
  await ok.settle();
  assert.ok(ok.calls.some((c) => c.command === "start_local_mcp"));
  assert.equal(sw().getAttribute("aria-checked"), "true");
  assert.match(ok.page.element.textContent ?? "", /Sharing is on/);
  const bad = rig({ failShare: true });
  await bad.settle();
  bad.page.element.querySelector<HTMLButtonElement>("[role=switch]")!.click();
  await bad.settle();
  assert.match(bad.page.element.textContent ?? "", /Could not change sharing\. Nothing was changed\. Try again\./);
  assert.equal(bad.page.element.querySelector<HTMLButtonElement>("[role=switch]")!.getAttribute("aria-checked"), "false");
});

test("create access shows the key once, copies it, survives a language switch, and is cleared on destroy", async () => {
  const r = rig();
  await r.settle();
  r.button("Create access")!.click();
  await r.settle();
  const issue = r.calls.find((c) => c.command === "issue_local_mcp_reader")!;
  assert.equal(issue.args.displayName, "My AI app");
  assert.ok((r.page.element.textContent ?? "").includes(KEY));
  assert.match(r.page.element.textContent ?? "", /shown only once/);
  assert.match(r.page.element.textContent ?? "", /My AI app/, "the new app appears in the list");
  r.button("Copy")!.click();
  await r.settle();
  assert.deepEqual(r.written, [KEY]);
  assert.ok(r.button("Copied"));
  r.i18n.setLocale("id");
  await r.settle();
  assert.ok((r.page.element.textContent ?? "").includes(KEY), "language switch keeps the one-time key");
  assert.match(r.page.element.textContent ?? "", /Buat akses/);
  r.page.destroy();
  assert.equal((r.doc.body.textContent ?? "").includes(KEY), false, "destroy clears the key from the page");
  assert.equal(r.page.element.childElementCount, 0);
});

test("copy never reports success when the clipboard is missing", async () => {
  const r = rig({ clipboard: "missing" });
  await r.settle();
  r.button("Create access")!.click();
  await r.settle();
  assert.equal(r.button("Copy"), undefined);
  const select = r.button("Select key")!;
  select.focus();
  select.click();
  assert.equal(r.doc.activeElement, select);
  assert.equal(r.doc.getSelection()?.toString(), KEY);
  assert.equal(r.button("Copied"), undefined, "no false success");
  assert.match(r.page.element.textContent ?? "", /press Ctrl\+C/);
  assert.ok((r.page.element.textContent ?? "").includes(KEY), "the key stays visible for manual copy");
});

test("copy never reports success when the clipboard rejects, and a later success still works", async () => {
  const r = rig({ clipboard: "reject" });
  await r.settle();
  r.button("Create access")!.click();
  await r.settle();
  r.button("Copy")!.click();
  await r.settle();
  assert.equal(r.button("Copied"), undefined, "no false success");
  assert.ok(r.button("Copy"), "button stays available for another try");
  assert.match(r.page.element.textContent ?? "", /Could not copy automatically/);
  r.button("Select key")!.click();
  assert.equal(r.doc.getSelection()?.toString(), KEY);
  assert.deepEqual(r.written, []);
  const ok = rig();
  await ok.settle();
  ok.button("Create access")!.click();
  await ok.settle();
  ok.button("Copy")!.click();
  await ok.settle();
  assert.ok(ok.button("Copied"));
  assert.equal(ok.button("Select key"), undefined);
});

test("manual key selection survives the client refresh after issuance", async () => {
  let reload!: () => void;
  const clientReload = new Promise<void>((resolve) => { reload = resolve; });
  const r = rig({ clipboard: "missing", clientReload });
  await r.settle();
  r.button("Create access")!.click();
  await r.settle();
  const select = r.button("Select key")!;
  select.focus();
  select.click();
  assert.equal(r.doc.getSelection()?.toString(), KEY);
  reload();
  await r.settle();
  assert.equal(r.doc.activeElement, r.button("Select key"));
  assert.equal(r.doc.getSelection()?.toString(), KEY);
  r.page.destroy();
  assert.equal(r.doc.getSelection()?.toString(), "");
});

test("keyboard focus stays put when the card re-renders (switch, create, revoke)", async () => {
  const r = rig();
  await r.settle();
  const active = () => (r.doc.activeElement as HTMLElement | null)?.getAttribute("aria-label") ?? r.doc.activeElement?.textContent?.trim() ?? "BODY";
  const sw = () => r.page.element.querySelector<HTMLButtonElement>("[role=switch]")!;
  sw().focus();
  sw().click();
  await r.settle();
  assert.equal(active(), "Share memory with AI apps", "the sharing switch keeps focus after it is toggled");
  const create = r.button("Create access")!;
  create.focus();
  create.click();
  await r.settle();
  assert.notEqual(r.doc.activeElement, r.doc.body, "focus is not dropped after Create access");
  assert.equal(active(), "Create access");
  const confirmOpen = [...r.page.element.querySelectorAll<HTMLButtonElement>(".ui2-conn-app button")].find((b) => b.textContent === "Revoke access")!;
  confirmOpen.click();
  const confirm = [...r.page.element.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].find((b) => b.textContent === "Revoke access")!;
  confirm.focus();
  confirm.click();
  await r.settle();
  assert.notEqual(r.doc.activeElement, r.doc.body, "focus lands on the list heading when the revoked app's controls disappear");
});

test("a failed create shows an error and never shows a key", async () => {
  const r = rig({ failIssue: true });
  await r.settle();
  r.button("Create access")!.click();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Could not create access\. Try again\./);
  assert.equal((r.page.element.textContent ?? "").includes(KEY), false);
});

test("revoke is an inline two-step; revoking moves the app to the revoked list", async () => {
  const r = rig();
  await r.settle();
  const revokeButtons = () => [...r.page.element.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "Revoke access");
  revokeButtons()[0].click();
  assert.match(r.page.element.textContent ?? "", /Turn off Claude Code's access\? It stops working right away\./);
  assert.equal(r.calls.some((c) => c.command === "revoke_local_mcp_client"), false, "first click only asks");
  const confirm = [...r.page.element.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].find(
    (b) => b.textContent === "Revoke access",
  )!;
  confirm.click();
  await r.settle();
  assert.deepEqual(
    r.calls.filter((c) => c.command === "revoke_local_mcp_client").map((c) => c.args.clientId),
    ["client:v1:one"],
  );
  assert.match(r.page.element.textContent ?? "", /Revoked apps \(2\)/);
});

test("revoke describes the question on focused Cancel and Escape restores the same trigger", async () => {
  let refreshCounts!: () => void;
  const grantCount = new Promise<void>((resolve) => { refreshCounts = resolve; });
  const r = rig({ includeTunnelClient: true, grantCount });
  await r.settle();
  const row = r.page.element.querySelectorAll(".ui2-conn-app")[2]!;
  const trigger = row.querySelector<HTMLButtonElement>(".ui2-inline-confirm > button")!;
  trigger.focus();
  trigger.click();
  const group = row.querySelector<HTMLElement>("[role=group]")!;
  const cancel = group.querySelector("button")!;
  const question = group.getAttribute("aria-labelledby")!;
  assert.equal(group.hidden, false);
  assert.match(r.doc.getElementById(question)?.textContent ?? "", /Turn off Mind Place hosted tunnel/);
  assert.equal(r.doc.activeElement, cancel);
  assert.equal(cancel.getAttribute("aria-describedby"), question);
  refreshCounts();
  await r.settle();
  assert.equal(group.isConnected, true, "grant-count refresh keeps the confirmation open");
  assert.equal(r.doc.activeElement, cancel);
  const escape = new r.dom.window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true });
  cancel.dispatchEvent(escape);
  assert.equal(escape.defaultPrevented, true);
  assert.equal(group.hidden, true);
  assert.equal(r.doc.activeElement, trigger);
  assert.equal(r.calls.some((call) => call.command === "revoke_local_mcp_client"), false);
});

test("hosted tunnel stays default deny per chat and keeps Choose chats while local apps do not", async () => {
  const denied = rig({ includeTunnelClient: true, tunnelSources: [] });
  await denied.settle();
  const rows = [...denied.page.element.querySelectorAll(".ui2-conn-app")];
  assert.equal(rows.length, 3);
  assert.doesNotMatch(rows[0]!.textContent ?? "", /Choose chats|Cannot read any chats yet/);
  assert.match(rows[0]!.textContent ?? "", /All saved chats/);
  assert.match(rows[2]!.textContent ?? "", /Cannot read any chats yet/);
  assert.match(rows[2]!.textContent ?? "", /Choose chats/);
  denied.button("Choose chats")!.click();
  await denied.settle();
  assert.match(denied.doc.body.textContent ?? "", /Choose chats for Mind Place hosted tunnel/);
  assert.match(denied.doc.body.textContent ?? "", /sent to .*AI provider/, "hosted tunnel warns that allowed chats leave this computer");
  assert.ok(denied.calls.some((c) => c.command === "list_local_mcp_grantable_chats" && c.args.clientId === "client:v1:tunnel"));

  const granted = rig({ includeTunnelClient: true, tunnelSources: [sid(1), sid(2)] });
  await granted.settle();
  assert.match(granted.page.element.textContent ?? "", /Can read 2 chats/);
});

test("browser registration shows registered browsers and registers the others", async () => {
  const r = rig();
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /Registered/);
  const registerButtons = [...r.page.element.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "Register");
  assert.equal(registerButtons.length, 2, "Edge and Brave can be registered, Chrome already is");
  registerButtons[0].click();
  await r.settle();
  assert.deepEqual(r.calls.filter((c) => c.command === "register_extension").map((c) => c.args), [{ browser: "edge" }]);
  const failing = rig({ failRegister: true });
  await failing.settle();
  [...failing.page.element.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Register")!.click();
  await failing.settle();
  assert.match(failing.page.element.textContent ?? "", /Could not register this browser\. Nothing was changed\. Try again\./);
  assert.doesNotMatch(failing.page.element.textContent ?? "", /Unlock or try again/, "unlocking has nothing to do with it");
});

const TOKEN = "c".repeat(64);
const SHARED_KEY = [{ browser: "chrome", token: TOKEN }, { browser: "brave", token: TOKEN }];
const otherRow = (r: ReturnType<typeof rig>, id: string) => r.page.element.querySelector<HTMLElement>(`[data-ui2-other-install="${id}"]`);
const press = (scope: ParentNode, label: string, last = false) => {
  const found = [...scope.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === label);
  (last ? found.at(-1) : found[0])!.click();
};

test("a browser connected to another Mind Place says so and is switched only after a confirmation", async () => {
  const r = rig({ registered: [], otherInstalls: SHARED_KEY });
  await r.settle();
  const sent = () => r.calls.filter((c) => /^(register|replace)_/.test(c.command));
  assert.match(otherRow(r, "chrome")!.textContent ?? "", /Connected to a different copy of Mind Place, which may be old or already removed\./);
  assert.deepEqual([...r.page.element.querySelectorAll("button")].filter((b) => b.textContent === "Register").map((b) => b.getAttribute("aria-label")), ["Register Edge"]);
  assert.ok(!r.page.element.innerHTML.includes(TOKEN), "the token is never in the page");

  press(otherRow(r, "chrome")!, "Use this copy");
  assert.match(otherRow(r, "chrome")!.textContent ?? "", /Connect Chrome and Brave to this copy.*both stop using the other copy\. The other copy is not deleted\./);
  press(otherRow(r, "chrome")!, "Cancel");
  await r.settle();
  assert.equal(sent().length, 0, "declining sends nothing");

  press(otherRow(r, "chrome")!, "Use this copy");
  press(otherRow(r, "chrome")!, "Use this copy", true);
  await r.settle();
  assert.deepEqual(sent(), [{ command: "replace_extension_registration", args: { browser: "chrome", token: TOKEN } }]);
  assert.equal(otherRow(r, "chrome"), null);
  assert.equal(otherRow(r, "brave"), null, "Brave shares the connection");
  assert.equal(r.doc.activeElement?.getAttribute("data-ui2-control"), "browsers", "focus stays in the section");
});

test("registration errors are one fixed sentence each, without paths or codes", async () => {
  for (const [reason, sentence, rechecks] of [
    ["MP_BROWSER_OTHER_INSTALL:C:\\x", /connected to a different copy of Mind Place\. Nothing was changed\./, true],
    ["MP_BROWSER_CHANGED:x", /changed in the meantime/, true],
    ["MP_BROWSER_MACHINE_CONFLICT:x", /set for everyone on this computer/, false],
    ["MP_BROWSER_UNKNOWN_ENTRY:x", /does not recognise.*Trying again will not help/, false],
    ["MP_BROWSER_UNEXPECTED_FILE:x", /does not recognise/, false],
    ["MP_BROWSER_HOST_MISSING:x", /Install Mind Place again/, false],
    ["MP_BROWSER_WRITE_FAILED:x", /Could not register this browser/, false],
  ] as const) {
    const r = rig({ registered: [], failRegister: reason });
    await r.settle();
    press(r.page.element, "Register");
    await r.settle();
    const alert = r.page.element.querySelector(".ui2-banner-danger")!;
    assert.match(alert.textContent ?? "", sentence);
    assert.equal(alert.querySelectorAll("p").length, 1);
    assert.doesNotMatch(r.page.element.textContent ?? "", /MP_|C:\\|Unlock or try again/);
    assert.equal(r.calls.filter((c) => c.command === "get_setup").length, rechecks ? 2 : 1, reason);
  }
  const late = rig({ registered: [], otherInstalls: SHARED_KEY, failReplace: "MP_BROWSER_CHANGED:x" });
  await late.settle();
  press(otherRow(late, "brave")!, "Use this copy", true);
  await late.settle();
  assert.match(late.page.element.textContent ?? "", /did not switch it/);
  assert.ok(otherRow(late, "brave"), "the current state is read again");
});

test("Register keeps its visible label and names each browser in both locales", async () => {
  const r = rig({ registered: [] });
  await r.settle();
  const names = (label: string) =>
    [...r.page.element.querySelectorAll("button")]
      .filter((button) => button.textContent === label)
      .map((button) => button.getAttribute("aria-label"));
  assert.deepEqual(names("Register"), ["Register Chrome", "Register Edge", "Register Brave"]);
  r.i18n.setLocale("id");
  assert.deepEqual(names("Daftarkan"), ["Daftarkan Chrome", "Daftarkan Edge", "Daftarkan Brave"]);
});

test("the shell mounts the page on Connections only, and destroys it on leaving, locking and destroy", async () => {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true, url: "http://localhost/" });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_local_mcp_status") return { running: false } as T;
    if (command === "list_local_mcp_clients") return [] as T;
    if (command === "get_setup") return { registered_browsers: [] } as T;
    return undefined as T;
  };
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  // Every destination has a live page in createUi2Pages, so mount a partial map
  // (Connections only) to keep exercising the "not ready" placeholder fallback.
  const pages: Ui2PageMap = { connections: createUi2Pages({ invoke }).connections! };
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock: () => {}, i18n, pages });
  shell.navigate("/memory");
  assert.match(doc.body.textContent ?? "", /This section is not ready/, "other destinations keep the placeholder");
  shell.navigate("/connections");
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(doc.body.textContent ?? "", /Let an AI app read your memory/);
  assert.doesNotMatch(doc.body.textContent ?? "", /This section is not ready/);
  shell.navigate("/memory");
  assert.doesNotMatch(doc.body.textContent ?? "", /Let an AI app read your memory/, "leaving destroys the page");
  shell.navigate("/connections");
  shell.destroy();
  assert.equal(doc.body.textContent?.includes("Let an AI app read your memory"), false);
});

function hostedControls(r: ReturnType<typeof rig>) {
  const details = [...r.page.element.querySelectorAll<HTMLDetailsElement>("details")].find((d) =>
    (d.textContent ?? "").includes("Advanced: connect hosted ChatGPT"),
  )!;
  const inputs = details.querySelectorAll<HTMLInputElement>("input");
  return {
    details,
    id: inputs[0],
    key: inputs[1],
    consent: details.querySelector<HTMLButtonElement>("[role=switch]")!,
    start: [...details.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Start connection")!,
    stop: [...details.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === "Stop and revoke access")!,
  };
}

test("hosted connection is collapsed, needs explicit consent, clears the key when sent, and never claims connected", async () => {
  const r = rig();
  await r.settle();
  let c = hostedControls(r);
  assert.equal(c.details.open, false, "Advanced is collapsed by default");
  assert.equal(c.key.type, "password");
  assert.equal(c.start.disabled, true);
  c.id.value = "tunnel_abc";
  c.id.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  c.key.value = "sk-private-runtime-key";
  c.key.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  assert.equal(c.start.disabled, true, "id and key alone are not consent");
  c.consent.click();
  assert.equal(c.start.disabled, false);
  c.start.click();
  await r.settle();
  const started = r.calls.find((call) => call.command === "start_hosted_tunnel")!;
  assert.deepEqual(started.args, { tunnelId: "tunnel_abc", apiKey: "sk-private-runtime-key", acknowledgedRemoteAccess: true });
  c = hostedControls(r);
  assert.equal(c.key.value, "", "the key is cleared from the field once sent");
  assert.equal((r.doc.body.innerHTML).includes("sk-private-runtime-key"), false, "the key is not left in the page");
  const text = r.page.element.textContent ?? "";
  assert.match(text, /The connection helper is running\. It has not been checked that ChatGPT is connected\./);
  assert.doesNotMatch(text, /Connected|tunnel_secret_id/, "no connected claim and no tunnel identifier in the default view");
  c.stop.click();
  await r.settle();
  assert.ok(r.calls.some((call) => call.command === "stop_hosted_tunnel"));
  assert.match(r.page.element.textContent ?? "", /The hosted connection is off\./);
});

test("the hosted card is absent when this build has no helper", async () => {
  const without = rig({ packaged: false });
  await without.settle();
  const title = without.i18n.t("conn.advH");
  assert.equal(without.page.element.textContent?.includes(title), false);
  without.i18n.setLocale("id");
  assert.equal(without.page.element.textContent?.includes(without.i18n.t("conn.advH")), false);
  without.page.destroy();
  const withHelper = rig();
  await withHelper.settle();
  assert.equal(withHelper.page.element.textContent?.includes(title), true);
  withHelper.page.destroy();
});

test("hosted start errors are plain, and a damaged helper gets repair guidance; destroy drops secrets", async () => {
  const bad = rig({ tunnelError: "MP_TUNNEL_INTEGRITY:damaged" });
  await bad.settle();
  const c = hostedControls(bad);
  c.id.value = "tunnel_abc";
  c.id.dispatchEvent(new bad.dom.window.Event("input", { bubbles: true }));
  c.key.value = "sk-another-private-key";
  c.key.dispatchEvent(new bad.dom.window.Event("input", { bubbles: true }));
  c.consent.click();
  c.start.click();
  await bad.settle();
  assert.match(bad.page.element.textContent ?? "", /bundled connection helper is missing or damaged/);
  assert.equal(bad.doc.body.innerHTML.includes("sk-another-private-key"), false);
  const generic = rig({ tunnelError: "MP_X" });
  await generic.settle();
  const g = hostedControls(generic);
  g.id.value = "tunnel_abc";
  g.id.dispatchEvent(new generic.dom.window.Event("input", { bubbles: true }));
  g.key.value = "k";
  g.key.dispatchEvent(new generic.dom.window.Event("input", { bubbles: true }));
  g.consent.click();
  g.start.click();
  await generic.settle();
  assert.match(generic.page.element.textContent ?? "", /Could not start\. Check the tunnel ID and key, then try again\./);
  generic.page.destroy();
  assert.equal(generic.page.element.childElementCount, 0);
});

test("the curation skill is copied per app, uses MCP tools only, and names where to save it", async () => {
  const dom = new JSDOM('<!doctype html><body></body>', { pretendToBeVisual: true });
  Object.assign(globalThis, { document: dom.window.document, window: dom.window });
  const written: string[] = [];
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const section = createCurationSection({
    doc: dom.window.document, i18n, clipboard: { writeText: async (value: string) => { written.push(value); } },
  });
  dom.window.document.body.append(section.element);
  const text = section.element.textContent ?? "";
  assert.match(text, /~\/\.claude\/skills\/mind-place-curate\/SKILL\.md/);
  assert.match(text, /~\/\.agents\/skills\/mind-place-curate\/SKILL\.md/);
  section.element.querySelector<HTMLButtonElement>('[data-ui2-skill="antigravity"]')!.click();
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.equal(written.length, 1);
  assert.match(written[0]!, /curation_submit/);
  assert.doesNotMatch(written[0]!, /curation-kit/);
  assert.equal(section.element.querySelector('[data-ui2-skill="antigravity"]')?.textContent, "Copied");
  i18n.setLocale("id");
  section.rebuild();
  assert.match(section.element.textContent ?? "", /Salin skill/);
  section.destroy();
});
