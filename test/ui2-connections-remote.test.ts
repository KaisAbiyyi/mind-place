import assert from "node:assert/strict";
import test from "node:test";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createConnectionsPage } from "../src/ui2/connections/page.js";
import { createRemoteSection } from "../src/ui2/connections/remote.js";
import { createI18nController } from "../src/ui2/i18n/index.js";

// Same shapes as the backend (#246): mpg_v1_<class><mode>_<32hex>, mpg_cs_v1_<64hex>.
const SECRET = `mpg_cs_v1_${"5".repeat(64)}`;
const APP_ID = `mpg_v1_cs_${"a".repeat(32)}`;
const HOST = "https://laptop.example-tailnet.ts.net/mcp";
const REQ = `req_${"r".repeat(30)}`;

interface App {
  id: string;
  display_name: string;
  class: "claude" | "gemini_app";
  mode: "confidential" | "public";
  state: string;
  paused: boolean;
  facts: Record<string, unknown> | null;
}

interface RigOptions {
  setupProblem?: string;
  startError?: string;
  apps?: App[];
  waiting?: Array<{ id: string; client_name: string; class: "claude" | "gemini_app" }>;
  running?: boolean;
  locale?: "en" | "id";
  /** Report a change counter in the status, as the current backend does. */
  counter?: boolean;
  /** Web apps that finished the sharing step, and the private-list size. */
  confirmed?: string[];
  privateChats?: number;
}

// jsdom drives focus fixup from a real setInterval. If a window is left open, that
// tick can still be pending when a later test mocks the timers: jsdom then clears
// it with the mocked clearInterval, the real interval survives, and the process
// never exits. So every window is closed as soon as its test ends.
const openWindows: JSDOM[] = [];
function openDom(): JSDOM {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  openWindows.push(dom);
  return dom;
}
test.afterEach(() => {
  for (const dom of openWindows.splice(0)) dom.window.close();
});

function rig(options: RigOptions = {}) {
  const dom = openDom();
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  let running = options.running ?? false;
  const apps: App[] = (options.apps ?? []).map((app) => ({ ...app }));
  let waiting = [...(options.waiting ?? [])];
  const counter = { value: 0 };
  const grants: Record<string, string[]> = { "client:v1:cloud:aaaa": [`src:v1:${"1".repeat(64)}`, `src:v1:${"2".repeat(64)}`] };
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const sharing = { confirmed: new Set<string>(options.confirmed ?? []), private: options.privateChats ?? 0 };
  const invoke: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "check_cloud_gateway_setup":
        if (options.setupProblem) return { ready: false, problem: options.setupProblem, address: null } as T;
        return { ready: true, problem: null, address: HOST } as T;
      case "get_cloud_gateway_status":
        return {
          running,
          address: running ? HOST : null,
          waiting: running ? waiting.length : 0,
          ...(options.counter ? { changes: running ? counter.value : 0 } : {}),
        } as T;
      case "start_cloud_gateway":
        if (options.startError) throw new Error(options.startError);
        running = true;
        return { running: true, address: HOST, waiting: 0 } as T;
      case "stop_cloud_gateway":
        running = false;
        waiting = [];
        return { running: false, address: null, waiting: 0 } as T;
      case "register_cloud_client": {
        const id = `client:v1:cloud:${"c".repeat(8)}${apps.length}`;
        const mode = args.mode as App["mode"];
        apps.push({ id, display_name: String(args.displayName), class: args.class as App["class"], mode, state: "enabled", paused: false, facts: null });
        return { id, display_name: args.displayName, class: args.class, mode, client_id: APP_ID, client_secret: mode === "public" ? null : SECRET } as T;
      }
      case "list_cloud_clients":
        return apps.map((app) => ({ ...app })) as T;
      case "revoke_cloud_client":
        apps.find((app) => app.id === args.clientId)!.state = "revoked";
        return undefined as T;
      case "reset_cloud_client_pause":
        apps.find((app) => app.id === args.clientId)!.paused = false;
        return undefined as T;
      case "list_local_mcp_client_sources":
        return (grants[String(args.clientId)] ?? []) as T;
      case "get_web_sharing":
        return { confirmed: (args.clientIds as string[]).filter((id) => sharing.confirmed.has(id)), private: sharing.private } as T;
      case "list_web_sharing_chats": {
        const found = [1, 2]
          .map((n) => ({ source_id: `src:v1:${String(n).repeat(64)}`, title: `Plan ${n}`, provider: "claude", captured_at: "2026-10-18T10:00:00Z", private: n <= sharing.private }))
          .filter((row) => row.title.includes(String(args.query ?? "")));
        return { total: found.length, private: found.filter((row) => row.private).length, rows: found } as T;
      }
      case "confirm_web_sharing":
        sharing.confirmed.add(String(args.clientId));
        sharing.private += (args.addPrivate as string[]).length - (args.removePrivate as string[]).length;
        return undefined as T;
      case "set_private_chats":
        sharing.private += (args.addPrivate as string[]).length - (args.removePrivate as string[]).length;
        return sharing.private as T;
      case "list_cloud_sign_ins":
        return waiting.map((item) => ({ ...item, client_id: APP_ID, waiting_ms: 1000 })) as T;
      case "approve_cloud_sign_in":
      case "deny_cloud_sign_in":
        waiting = waiting.filter((item) => item.id !== args.requestId);
        return undefined as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const written: string[] = [];
  const section = createRemoteSection({ doc, i18n, invoke, clipboard: { writeText: async (value) => void written.push(value) } });
  doc.getElementById("root")!.append(section.element);
  const settle = async () => {
    for (let i = 0; i < 10; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const buttons = () => [...doc.querySelectorAll<HTMLButtonElement>("button")];
  const button = (label: string) => buttons().find((b) => b.textContent === label && !b.closest("[hidden]"));
  const consentSwitch = () =>
    doc.querySelector<HTMLButtonElement>('[role=switch][aria-label="I understand my computer has a public web address while this is on."]');
  return { dom, doc, section, calls, settle, button, buttons, consentSwitch, written, apps, i18n, counter };
}

test("remote access is collapsed, plain about setup problems, and needs explicit consent to start", async () => {
  const r = rig({ setupProblem: "MP_FUNNEL_SIGNED_OUT" });
  await r.settle();
  const details = r.section.element.querySelector("details")!;
  assert.equal(details.open, false, "collapsed by default");
  assert.match(details.querySelector("summary")!.textContent ?? "", /Advanced: let Claude and Gemini reach your memory/);
  const text = r.section.element.textContent ?? "";
  assert.match(text, /Needs setup/);
  assert.match(text, /Tailscale is signed out\. Sign in to Tailscale, then check again\./);
  assert.doesNotMatch(r.doc.body.innerHTML, /MP_FUNNEL|MP_GATEWAY/);
  assert.equal(r.button("Start remote access")!.disabled, true);
  r.consentSwitch()!.click();
  assert.equal(r.button("Start remote access")!.disabled, true, "setup must be ready too");
  r.section.destroy();
});

test("start sends per-session consent, shows on, and stop asks for consent again", async () => {
  const r = rig();
  await r.settle();
  assert.match(r.section.element.textContent ?? "", /Ready/);
  assert.equal(r.button("Start remote access")!.disabled, true);
  r.consentSwitch()!.click();
  assert.equal(r.button("Start remote access")!.disabled, false);
  r.button("Start remote access")!.click();
  await r.settle();
  const start = r.calls.find((c) => c.command === "start_cloud_gateway")!;
  assert.deepEqual(start.args, { acknowledgedPublicAccess: true });
  assert.match(r.section.element.textContent ?? "", /Remote access is on\./);
  assert.equal(r.consentSwitch(), null, "no consent switch while on");
  r.button("Stop remote access")!.click();
  await r.settle();
  assert.match(r.section.element.textContent ?? "", /Remote access is off\./);
  assert.equal(r.consentSwitch()!.getAttribute("aria-checked"), "false", "consent is asked again");
  r.section.destroy();
});

test("start errors are plain words: sharing off, and a Tailscale problem becomes a setup sentence", async () => {
  const local = rig({ startError: "MP_GATEWAY_LOCAL:Start local MCP first" });
  await local.settle();
  local.consentSwitch()!.click();
  local.button("Start remote access")!.click();
  await local.settle();
  assert.match(local.section.element.textContent ?? "", /Turn on sharing above first, then start remote access\./);
  local.section.destroy();
  const port = rig({ startError: "MP_FUNNEL_PORT_IN_USE:Tailscale is not ready" });
  await port.settle();
  port.consentSwitch()!.click();
  port.button("Start remote access")!.click();
  await port.settle();
  assert.match(port.section.element.textContent ?? "", /Another Funnel on this computer already uses the public port\./);
  assert.doesNotMatch(port.doc.body.innerHTML, /MP_FUNNEL|MP_GATEWAY/);
  port.section.destroy();
});

test("adding an app shows the address, app ID and secret once, and destroy clears them", async () => {
  const r = rig({ running: true });
  await r.settle();
  const name = r.section.element.querySelector<HTMLInputElement>("input[type=text], input:not([type])")!;
  name.value = "My Claude";
  name.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  r.button("Create sign-in")!.click();
  await r.settle();
  const reg = r.calls.find((c) => c.command === "register_cloud_client")!;
  assert.deepEqual(reg.args, { displayName: "My Claude", class: "claude", mode: "confidential" });
  // Exactly three one-time values, each in its own code box, in this order.
  const codes = [...r.section.element.querySelectorAll(".ui2-tech-code")].map((code) => code.textContent);
  assert.deepEqual(codes, [HOST, APP_ID, SECRET]);
  assert.match(r.section.element.textContent ?? "", /Copy your key now/);
  assert.match(r.section.element.textContent ?? "", /My Claude/);
  assert.match(r.section.element.textContent ?? "", /Claude · Read only/);
  assert.doesNotMatch(r.section.element.textContent ?? "", /client:v1:cloud:/, "row ids never shown");
  const copies = r.buttons().filter((b) => b.textContent === "Copy");
  assert.equal(copies.length, 3);
  copies[2].click();
  await r.settle();
  assert.deepEqual(r.written, [SECRET]);
  r.section.destroy();
  assert.equal(r.section.element.innerHTML, "");
  assert.ok(!r.doc.body.innerHTML.includes(SECRET));
});

test("a Gemini app without a secret is registered in public mode and shows no secret", async () => {
  const r = rig();
  await r.settle();
  r.buttons().find((b) => b.textContent === "Gemini")!.click();
  r.doc.querySelector<HTMLButtonElement>('[role=switch][aria-label="Sign in without a secret"]')!.click();
  r.button("Create sign-in")!.click();
  await r.settle();
  const reg = r.calls.find((c) => c.command === "register_cloud_client")!;
  assert.deepEqual(reg.args, { displayName: "Gemini", class: "gemini_app", mode: "public" });
  assert.ok(!r.section.element.innerHTML.includes(SECRET));
  assert.match(r.section.element.textContent ?? "", /Gemini · Read only · No secret/);
  assert.match(r.section.element.textContent ?? "", /Cannot read any chats yet/, "a new remote app reads nothing until chats are chosen");
  assert.ok(r.button("Finish setup"), "the sharing step stays one click away");
  assert.equal(r.button("Choose chats"), undefined, "a new app has no per-chat list");
  r.section.destroy();
});

test("a waiting sign-in opens the section; Allow approves, Deny is two-step, no request id is shown", async () => {
  const r = rig({ running: true, waiting: [{ id: REQ, client_name: "My Claude", class: "claude" }, { id: `${REQ}2`, client_name: "Work Gemini", class: "gemini_app" }] });
  await r.settle();
  assert.equal(r.section.element.querySelector("details")!.open, true, "the shell toast sends the owner here");
  assert.ok(!r.doc.body.innerHTML.includes(REQ), "request ids never reach the page");
  r.button("Allow")!.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "approve_cloud_sign_in")!.args, { requestId: REQ });
  r.button("Deny")!.click();
  assert.equal(r.calls.some((c) => c.command === "deny_cloud_sign_in"), false, "first click only asks");
  assert.match(r.section.element.textContent ?? "", /Deny this sign-in from Work Gemini\?/);
  const confirm = [...r.doc.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].find((b) => b.textContent === "Deny")!;
  confirm.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "deny_cloud_sign_in")!.args, { requestId: `${REQ}2` });
  r.section.destroy();
});

test("a paused app shows Paused and Resume; facts appear only under technical details", async () => {
  const r = rig({
    apps: [
      {
        id: "client:v1:cloud:aaaa",
        display_name: "My Claude",
        class: "claude",
        mode: "confidential",
        state: "enabled",
        paused: true,
        facts: { redirect_uri: "https://claude.example/callback", authorize_sent_resource: true, approved: true, token_called: true, token_auth_method: "client_secret_basic", token_sent_resource: false, refreshed: false },
      },
      { id: "client:v1:cloud:bbbb", display_name: "Gone", class: "claude", mode: "confidential", state: "revoked", paused: false, facts: null },
    ],
  });
  await r.settle();
  const text = r.section.element.textContent ?? "";
  assert.match(text, /Paused/);
  assert.doesNotMatch(text, /Gone/, "revoked apps are not listed");
  const tech = r.section.element.querySelector("[data-ui2-technical-details]")!;
  assert.ok(tech, "technical details exist");
  assert.equal((tech as HTMLDetailsElement).open, false);
  assert.match(tech.textContent ?? "", /client_secret_basic/);
  assert.match(tech.textContent ?? "", /https:\/\/claude\.example\/callback/);
  const outside = text.replace(tech.textContent ?? "", "");
  assert.doesNotMatch(outside, /client_secret_basic|claude\.example/);
  r.button("Resume")!.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "reset_cloud_client_pause")!.args, { clientId: "client:v1:cloud:aaaa" });
  assert.doesNotMatch(r.section.element.textContent ?? "", /Paused/);
  assert.match(r.section.element.textContent ?? "", /Can read 2 chats/, "after Resume the row shows its read grants");
  r.button("Revoke access")!.click();
  const confirm = [...r.doc.querySelectorAll<HTMLButtonElement>(".ui2-inline-confirm-box button")].find((b) => b.textContent === "Revoke access")!;
  confirm.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "revoke_cloud_client")!.args, { clientId: "client:v1:cloud:aaaa" });
  assert.match(r.section.element.textContent ?? "", /No web apps have access yet\./);
  r.section.destroy();
});

const FACTS = {
  redirect_uri: "https://claude.example/callback",
  authorize_sent_resource: true,
  approved: true,
  token_called: true,
  token_auth_method: "client_secret_basic",
  token_sent_resource: false,
  token_auth_refused: false,
  refreshed: false,
};

test("while on, the poll refreshes the app list: new apps, paused state and facts appear", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const r = rig({
    running: true,
    apps: [{ id: "client:v1:cloud:aaaa", display_name: "My Claude", class: "claude", mode: "confidential", state: "enabled", paused: false, facts: null }],
  });
  await r.settle();
  assert.doesNotMatch(r.section.element.textContent ?? "", /Paused/);
  assert.equal(r.section.element.querySelector("[data-ui2-technical-details]"), null);

  r.apps[0].paused = true;
  r.apps[0].facts = { ...FACTS, token_auth_refused: true };
  r.apps.push({ id: "client:v1:cloud:dddd", display_name: "Added elsewhere", class: "gemini_app", mode: "confidential", state: "enabled", paused: false, facts: null });
  t.mock.timers.tick(2000);
  await r.settle();
  const text = r.section.element.textContent ?? "";
  assert.match(text, /Paused/);
  assert.match(text, /Added elsewhere/);
  assert.ok(r.calls.some((c) => c.command === "list_local_mcp_client_sources" && c.args.clientId === "client:v1:cloud:dddd"), "new app gets its read count");
  const tech = r.section.element.querySelector("[data-ui2-technical-details]")!;
  const refused = [...tech.querySelectorAll("dt")].find((dt) => /its key request was refused/.test(dt.textContent ?? ""))!;
  assert.ok(refused, "refused fact is shown");
  assert.equal(refused.nextElementSibling?.textContent, "Yes");
  r.section.destroy();
});

test("with a change counter, the poll reloads the app list only when it moves", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const r = rig({
    running: true,
    counter: true,
    apps: [{ id: "client:v1:cloud:aaaa", display_name: "My Claude", class: "claude", mode: "confidential", state: "enabled", paused: false, facts: null }],
  });
  await r.settle();
  const lists = () => r.calls.filter((c) => c.command === "list_cloud_clients").length;
  t.mock.timers.tick(2000);
  await r.settle();
  const settled = lists();
  r.apps[0].paused = true;
  t.mock.timers.tick(2000);
  await r.settle();
  t.mock.timers.tick(2000);
  await r.settle();
  assert.equal(lists(), settled, "no reload while the counter stands still");
  assert.doesNotMatch(r.section.element.textContent ?? "", /Paused/);
  r.counter.value += 1;
  t.mock.timers.tick(2000);
  await r.settle();
  assert.equal(lists(), settled + 1, "one reload when it moves");
  assert.match(r.section.element.textContent ?? "", /Paused/);
  r.section.destroy();
});

test("an open Technical details stays open across the background refresh", async (t) => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  const r = rig({
    running: true,
    apps: [{ id: "client:v1:cloud:aaaa", display_name: "My Claude", class: "claude", mode: "confidential", state: "enabled", paused: false, facts: { ...FACTS } }],
  });
  await r.settle();
  const first = r.section.element.querySelector<HTMLDetailsElement>("[data-ui2-technical-details]")!;
  first.open = true;
  first.dispatchEvent(new r.dom.window.Event("toggle"));
  r.apps[0].facts = { ...FACTS, refreshed: true };
  t.mock.timers.tick(2000);
  await r.settle();
  const second = r.section.element.querySelector<HTMLDetailsElement>("[data-ui2-technical-details]")!;
  assert.notEqual(second, first, "the refresh re-rendered");
  assert.equal(second.open, true);
  r.section.destroy();
});

test("Indonesian copy is complete for the remote section", async () => {
  const r = rig({ locale: "id", setupProblem: "MP_FUNNEL_NOT_INSTALLED" });
  await r.settle();
  const text = r.section.element.textContent ?? "";
  assert.match(text, /Lanjutan: izinkan Claude dan Gemini menjangkau memorimu/);
  assert.match(text, /Tailscale belum terpasang\./);
  assert.match(text, /Mulai akses jarak jauh/);
  r.section.destroy();
});

test("the local app list hides remote apps but keeps paging on the raw list", async () => {
  const dom = openDom();
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const invoke: Invoke = async <T>(command: string) => {
    switch (command) {
      case "get_local_mcp_status":
        return { running: true } as T;
      case "list_local_mcp_clients":
        return [
          { id: "client:v1:one", display_name: "Local app", state: "enabled" },
          { id: "client:v1:cloud:zz", display_name: "Remote app", state: "enabled" },
        ] as T;
      case "list_local_mcp_client_sources":
        return [] as T;
      case "list_cloud_clients":
        return [{ id: "client:v1:cloud:zz", display_name: "Remote app", class: "claude", mode: "confidential", state: "enabled", paused: false, facts: null }] as T;
      case "get_setup":
        return { registered_browsers: [] } as T;
      case "check_cloud_gateway_setup":
        return { ready: true, problem: null, address: null } as T;
      case "get_cloud_gateway_status":
        return { running: false, address: null, waiting: 0 } as T;
      case "get_hosted_tunnel_status":
        return { running: false, tunnel_id: null, connection_verified: false } as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const page = createConnectionsPage({ doc, i18n, invoke });
  doc.getElementById("root")!.append(page.element);
  for (let i = 0; i < 10; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  const remote = [...page.element.querySelectorAll("details")].find((d) => /let Claude and Gemini/.test(d.querySelector("summary")?.textContent ?? ""))!;
  const localRows = [...page.element.querySelectorAll(".ui2-conn-app")].filter((row) => !remote.contains(row)).map((row) => row.textContent ?? "");
  assert.equal(localRows.length, 1);
  assert.match(localRows[0], /Local app/);
  assert.match(remote.textContent ?? "", /Remote app/);
  page.destroy();
});

const webApp = (id: string, name: string): App => ({ id, display_name: name, class: "claude", mode: "confidential", state: "enabled", paused: false, facts: null });
const dialogOf = (doc: Document) => [...doc.querySelectorAll<HTMLElement>(".ui2-dialog")].at(-1)!;
const dialogButton = (doc: Document, label: string) =>
  [...dialogOf(doc).querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent === label)!;

test("a new web app opens the private-chat step, and confirming it with nothing private is allowed", async () => {
  const r = rig({ running: true });
  await r.settle();
  const name = r.section.element.querySelector<HTMLInputElement>("input[type=text], input:not([type])")!;
  name.value = "My Claude";
  name.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  r.button("Create sign-in")!.click();
  await r.settle();
  const text = dialogOf(r.doc).textContent ?? "";
  assert.match(text, /Choose chats to keep private/);
  assert.match(text, /My Claude can read all your chats, including ones you save later\./);
  assert.match(text, /its text is sent to the company behind it/);
  assert.match(text, /One private list covers the web apps you add here\. A ChatGPT connection is set up separately, chat by chat\./);
  assert.match(text, /AI apps on this computer can still read private chats\./);
  const switches = [...dialogOf(r.doc).querySelectorAll("[role=switch]")];
  assert.deepEqual(switches.map((s) => [s.getAttribute("aria-label"), s.getAttribute("aria-checked")]), [["Share Plan 1", "true"], ["Share Plan 2", "true"]]);
  const removeAll = dialogButton(r.doc, "Remove all access");
  assert.ok(!removeAll || removeAll.closest("[hidden]"), "no remove-all for the private list");
  assert.equal(r.calls.filter((c) => c.command === "confirm_web_sharing").length, 0, "nothing is shared before confirming");
  dialogButton(r.doc, "Review changes").click();
  assert.match(dialogOf(r.doc).textContent ?? "", /No change to the private list\./);
  dialogButton(r.doc, "Allow and continue").click();
  await r.settle();
  const confirm = r.calls.find((c) => c.command === "confirm_web_sharing")!;
  assert.deepEqual(confirm.args.addPrivate, []);
  assert.deepEqual(confirm.args.removePrivate, []);
  assert.match(r.section.element.textContent ?? "", /Claude · Read only · Can read all chats/);
  assert.ok(r.button("Change private chats"));
  assert.equal(r.button("Choose chats"), undefined, "no per-chat list after the step");
  assert.doesNotMatch(r.doc.body.innerHTML, /src:v1:|client:v1:/);
  r.section.destroy();
});

test("an app added earlier keeps its per-chat button until the step is finished, then only the private list changes", async () => {
  const r = rig({ apps: [webApp("client:v1:cloud:aaaa", "Old Claude")] });
  await r.settle();
  assert.ok(r.button("Choose chats"), "its grants stay editable");
  assert.match(r.section.element.textContent ?? "", /Can read 2 chats/);
  r.button("Finish setup")!.click();
  await r.settle();
  dialogOf(r.doc).querySelectorAll<HTMLButtonElement>("[role=switch]")[1].click();
  // A search narrows the rows, not the summary's whole-list counts.
  const search = dialogOf(r.doc).querySelector<HTMLInputElement>("input[type=search]")!;
  search.value = "Plan 1";
  search.dispatchEvent(new r.dom.window.Event("input", { bubbles: true }));
  await new Promise((resolve) => setTimeout(resolve, 400));
  await r.settle();
  assert.equal(dialogOf(r.doc).querySelectorAll("[role=switch]").length, 1);
  assert.match(dialogOf(r.doc).textContent ?? "", /Private: 1 of 2 chats/);
  dialogButton(r.doc, "Review changes").click();
  assert.match(dialogOf(r.doc).textContent ?? "", /Will be private: 1 chat/);
  dialogButton(r.doc, "Allow and continue").click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "confirm_web_sharing")!.args, {
    clientId: "client:v1:cloud:aaaa",
    addPrivate: [`src:v1:${"2".repeat(64)}`],
    removePrivate: [],
  });
  assert.match(r.section.element.textContent ?? "", /Can read all chats except 1 private one/);
  r.button("Change private chats")!.click();
  await r.settle();
  const save = () => dialogButton(r.doc, "Review changes");
  assert.equal(save().disabled, true, "changing later needs a change");
  dialogOf(r.doc).querySelectorAll<HTMLButtonElement>("[role=switch]")[0].click();
  save().click();
  assert.match(dialogOf(r.doc).textContent ?? "", /Will be shared with web apps again: 1 chat/);
  dialogButton(r.doc, "Approve and save").click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "set_private_chats")!.args, {
    addPrivate: [],
    removePrivate: [`src:v1:${"1".repeat(64)}`],
  });
  r.section.destroy();
});

test("the standing line and the private-chat step are in Indonesian too", async () => {
  const r = rig({ locale: "id", apps: [webApp("client:v1:cloud:aaaa", "Claude saya")], confirmed: ["client:v1:cloud:aaaa"], privateChats: 3 });
  await r.settle();
  assert.match(r.section.element.textContent ?? "", /Bisa membaca semua obrolan, kecuali 3 yang privat/);
  r.button("Ubah obrolan privat")!.click();
  await r.settle();
  const text = dialogOf(r.doc).textContent ?? "";
  assert.match(text, /Pilih obrolan yang tetap privat/);
  assert.match(text, /teksnya dikirim ke penyedianya/);
  assert.match(text, /Koneksi ChatGPT diatur terpisah, per obrolan\./);
  r.section.destroy();
});
