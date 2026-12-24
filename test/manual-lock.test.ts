import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { JSDOM } from "jsdom";
import { test } from "node:test";
import type { Invoke } from "../src/reader.js";
import { mountApplication } from "../src/app.js";

// MP-UI2-12 hard cutover: the owner Lock contract, previously proven on the
// classic reader, now holds for the UI2 shell, the only interface.

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((yes) => { resolve = yes; });
  return { promise, resolve };
}
const unlocked = { configured: true, locked: false, epoch: 1, retry_after_ms: 0 };
const locked = { ...unlocked, locked: true, epoch: 2 };

function fixture() {
  const dom = new JSDOM("<!doctype html><html><body><div id='app'></div></body></html>", { url: "https://lock.test/" });
  const root = dom.window.document.querySelector<HTMLElement>("#app")!;
  return { dom, root };
}
async function mountApp(root: HTMLElement, invoke: Invoke, indexRefreshFallbackMs = 60_000) {
  await mountApplication({ root, invoke, clipboard: { writeText: async () => {} }, indexRefreshFallbackMs });
  // The UI2 shell is imported lazily after unlock.
  for (let i = 0; i < 10 && !root.querySelector(".ui2-shell"); i++) await delay(10);
}
function lockButton(root: HTMLElement) {
  const button = root.querySelector<HTMLButtonElement>('[data-ui2-control="lock"]');
  assert.ok(button, "owner Lock must be reachable from the UI2 shell");
  return button;
}

test("UI2 Lock failure stays private and retry requires a confirmed locked result", async () => {
  const { dom, root } = fixture();
  let attempts = 0;
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_security_status") return (attempts >= 3 ? locked : unlocked) as T;
    if (command === "lock_security") {
      attempts++;
      if (attempts === 1) throw new Error("private-native-error");
      return (attempts === 2 ? unlocked : locked) as T;
    }
    throw new Error("unexpected command");
  };
  try {
    await mountApp(root, invoke);
    lockButton(root).click();
    await delay(0);
    assert.equal(root.querySelector(".ui2-shell"), null, "Lock removes the shell before native acknowledgement");
    assert.equal(root.querySelector("#security-form"), null);
    assert.doesNotMatch(root.textContent ?? "", /private-native-error/);
    assert.match(root.textContent ?? "", /could not confirm|not confirmed/i);
    root.querySelector<HTMLButtonElement>("[data-action='retry-lock']")!.click();
    await delay(0);
    assert.equal(root.querySelector("#security-form"), null, "an unlocked result is not a confirmed lock");
    root.querySelector<HTMLButtonElement>("[data-action='retry-lock']")!.click();
    await delay(0);
    assert.equal(attempts, 3);
    assert.ok(root.querySelector("#security-form"));
  } finally { dom.window.close(); }
});

test("late archive result cannot repopulate the locked UI, no index refresh after Lock, fresh unlock never starts MCP", async () => {
  const { dom, root } = fixture();
  const pendingList = deferred<unknown[]>();
  let security = unlocked;
  let lists = 0;
  const commands: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    commands.push(command);
    if (command === "get_security_status") return security as T;
    if (command === "list_conversations") return (lists++ === 0 ? await pendingList.promise : []) as T;
    if (command === "refresh_archive_index") return {} as T;
    if (command === "lock_security") { security = locked; return locked as T; }
    if (command === "unlock_security") { security = { ...unlocked, epoch: 3 }; return security as T; }
    throw new Error("unexpected command");
  };
  try {
    await mountApp(root, invoke);
    assert.ok(commands.includes("list_conversations"), "UI2 Home reads the library on unlock");
    assert.equal(commands.includes("refresh_archive_index"), false,
      "background index must not overlap the first library read");
    lockButton(root).click();
    await delay(0);
    pendingList.resolve([{ id: "a".repeat(64), title: "late private title", conversation_id: "fixture", provider: "chatgpt", source_url: "https://chatgpt.com/c/fixture", captured_at: "2026-10-21T00:00:00Z", message_count: 0, snapshot_count: 1, completeness: "partial", warnings: [] }]);
    await delay(10);
    assert.equal(commands.includes("refresh_archive_index"), false,
      "an expired unlock epoch must not schedule indexing after the list settles");
    assert.doesNotMatch(root.textContent ?? "", /late private title/);
    const input = root.querySelector<HTMLInputElement>("#security-secret")!;
    input.value = "fixture-password";
    root.querySelector<HTMLFormElement>("#security-form")!.dispatchEvent(new dom.window.Event("submit", { bubbles: true, cancelable: true }));
    for (let i = 0; i < 10 && !root.querySelector(".ui2-shell"); i++) await delay(10);
    assert.ok(root.querySelector(".ui2-shell"));
    assert.equal(root.querySelector("#security-form"), null);
    assert.equal(commands.includes("start_local_mcp"), false);
    assert.equal(commands.includes("start_hosted_tunnel"), false);
    assert.doesNotMatch(root.textContent ?? "", /late private title/);
  } finally { dom.window.close(); }
});

test("cold unlock loads the native library before starting derived indexing, once per epoch", async () => {
  const { dom, root } = fixture();
  const pendingList = deferred<unknown[]>();
  const commands: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    commands.push(command);
    if (command === "get_security_status") return unlocked as T;
    if (command === "list_conversations") return await pendingList.promise as T;
    if (command === "refresh_archive_index") return {} as T;
    throw new Error(`Unexpected native command: ${command}`);
  };
  try {
    await mountApp(root, invoke);
    assert.equal(commands.includes("refresh_archive_index"), false);
    pendingList.resolve([]);
    await delay(10);
    assert.equal(commands.filter(command => command === "refresh_archive_index").length, 1);
    assert.ok(commands.indexOf("list_conversations") < commands.indexOf("refresh_archive_index"));
    const archive = root.querySelector<HTMLButtonElement>('[data-ui2-route="/archive"]');
    assert.ok(archive, "the Archive destination is reachable from the shell");
    const listsBefore = commands.filter(command => command === "list_conversations").length;
    archive.click();
    await delay(20);
    assert.ok(commands.filter(command => command === "list_conversations").length > listsBefore,
      "Archive reads the library again, so the once-per-epoch rule is really exercised");
    assert.equal(commands.filter(command => command === "refresh_archive_index").length, 1,
      "later library reads never start a second refresh");
  } finally { dom.window.close(); }
});

test("index refresh still starts after a bounded fallback when no page lists the library", async () => {
  const { dom, root } = fixture();
  const commands: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    commands.push(command);
    if (command === "get_security_status") return unlocked as T;
    if (command === "list_conversations") return await new Promise<T>(() => {});
    if (command === "refresh_archive_index") return {} as T;
    throw new Error(`Unexpected native command: ${command}`);
  };
  try {
    await mountApp(root, invoke, 30);
    assert.equal(commands.includes("refresh_archive_index"), false);
    await delay(60);
    assert.equal(commands.filter(command => command === "refresh_archive_index").length, 1);
  } finally { dom.window.close(); }
});

test("a desktop auto-lock removes the shell; activity is reported only while it is open", async () => {
  const { dom, root } = fixture();
  let isLocked = false;
  const calls: string[] = [];
  let autoLock: () => void = () => assert.fail("no listener");
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    if (command === "get_security_status") return (isLocked ? locked : unlocked) as T;
    if (command === "lock_security") return locked as T;
    if (command === "note_user_activity") return undefined as T;
    throw new Error("synthetic page call");
  };
  await mountApplication({
    root, invoke, clipboard: { writeText: async () => {} }, indexRefreshFallbackMs: 60_000,
    autoLocks: (listener) => { autoLock = listener; return () => {}; },
  });
  for (let i = 0; i < 10 && !root.querySelector(".ui2-shell"); i++) await delay(10);
  const press = () => dom.window.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "a" }));
  press();
  press();
  await delay(0);
  assert.equal(calls.filter((command) => command === "note_user_activity").length, 1, "throttled");
  isLocked = true;
  autoLock();
  await delay(10);
  assert.equal(root.querySelector(".ui2-shell"), null);
  assert.ok(root.querySelector("#security-form"), "the locked gate is shown");
  const sent = calls.length;
  press();
  assert.equal(calls.length, sent, "nothing is reported from the locked gate");
});
