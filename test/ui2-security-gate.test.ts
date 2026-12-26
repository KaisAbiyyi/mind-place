import assert from "node:assert/strict";
import { setTimeout as delay } from "node:timers/promises";
import { JSDOM } from "jsdom";
import { test } from "node:test";
import {
  mountSecurityGate,
  renderGateLockUnconfirmed,
  renderGateStartupFailure,
  securityErrorKey,
  type SecurityStatus,
} from "../src/security.js";
import type { Invoke } from "../src/reader.js";
import { EN_CATALOG, ID_CATALOG, createI18nController, type Ui2TranslationKey } from "../src/ui2/i18n/index.js";

const RAW_ID = /\b(?:MP|E)_[A-Z0-9_]{3,}\b|sha256:|rev_[0-9a-f]{3,}|[A-Za-z]:\\|https?:\/\//;

function domRoot(locale?: "en" | "id") {
  const dom = new JSDOM("<!doctype html><html><body><div id='app'></div></body></html>", { url: "https://gate.test/" });
  if (locale) dom.window.localStorage.setItem("mind_place.ui2.locale", locale);
  return { dom, root: dom.window.document.querySelector<HTMLElement>("#app")! };
}

const locked: SecurityStatus = { configured: true, locked: true, epoch: 0, retry_after_ms: 0 };
const lockedEncrypted: SecurityStatus = { ...locked, vault_mode: "encrypted" };
const unlocked: SecurityStatus = { configured: true, locked: false, epoch: 1, retry_after_ms: 0 };

function submit(dom: JSDOM, form: HTMLFormElement) {
  form.dispatchEvent(new dom.window.Event("submit", { bubbles: true, cancelable: true }));
}

test("gate keys exist in both catalogs with no raw identifiers", () => {
  const keys = Object.keys(EN_CATALOG).filter((key) => key.startsWith("gate."));
  assert.ok(keys.length >= 40);
  for (const key of keys) {
    const en = EN_CATALOG[key as Ui2TranslationKey];
    const id = ID_CATALOG[key as Ui2TranslationKey];
    assert.ok(id && id.length > 0, `missing ID for ${key}`);
    assert.doesNotMatch(en, RAW_ID, key);
    assert.doesNotMatch(id, RAW_ID, key);
  }
});

test("locked gate renders the saved Indonesian copy and focuses the secret field", async () => {
  const { dom, root } = domRoot("id");
  await mountSecurityGate({ root, invoke: (async () => locked) as Invoke, onUnlocked() {} });
  assert.equal(root.querySelector("#security-title")?.textContent, ID_CATALOG["gate.unlock.title"]);
  assert.equal(root.querySelector("#security-submit")?.textContent, ID_CATALOG["gate.unlock.action"]);
  assert.equal(dom.window.document.documentElement.lang, "id");
  assert.equal(dom.window.document.activeElement?.id, "security-secret");
  assert.ok(root.querySelector("main.ui2-root.ui2-gate section.ui2-card"));
  assert.doesNotMatch(root.textContent ?? "", RAW_ID);
});

test("backend error codes and paths never reach the view (EN and ID)", async () => {
  for (const locale of ["en", "id"] as const) {
    const reasons = [
      "MP_SECURITY_INVALID_CONFIG at C:\\Users\\owner\\vault rev_abc123 sha256:deadbeefcafe",
      "MP_SECURITY_RATE_LIMITED",
      "MP_SECURITY_INVALID_CREDENTIALS",
      "MP_VAULT_IPC_OWNER_DACL_FAILED",
      "E_STORAGE_IO https://127.0.0.1:8123/internal",
    ];
    for (const reason of reasons) {
      const { dom, root } = domRoot(locale);
      const invoke: Invoke = async <T>(command: string) => {
        if (command === "get_security_status") return locked as T;
        throw new Error(reason);
      };
      await mountSecurityGate({ root, invoke, onUnlocked() {} });
      root.querySelector<HTMLInputElement>("#security-secret")!.value = "a-correct-length-secret";
      submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
      await delay(0);
      const text = root.querySelector("#security-error")?.textContent ?? "";
      assert.ok(text.length > 0, `no message for ${reason}`);
      assert.doesNotMatch(root.textContent ?? "", RAW_ID, `${locale}: ${reason}`);
      const catalog = locale === "id" ? ID_CATALOG : EN_CATALOG;
      assert.equal(text, catalog[securityErrorKey(new Error(reason))]);
    }
  }
});

test("empty unlock never reaches the backend rate limiter", async () => {
  const { dom, root } = domRoot("en");
  const calls: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    return locked as T;
  };
  await mountSecurityGate({ root, invoke, onUnlocked() {} });
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  await delay(0);
  assert.deepEqual(calls, ["get_security_status"]);
  assert.equal(root.querySelector("#security-error")?.textContent, EN_CATALOG["gate.err.needSecret"]);
});

test("secret inputs are cleared before the unlock call resolves", async () => {
  const { dom, root } = domRoot("en");
  let release!: (value: SecurityStatus) => void;
  let seenWhilePending = "unset";
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_security_status") return locked as T;
    seenWhilePending = root.querySelector<HTMLInputElement>("#security-secret")!.value;
    return new Promise<T>((resolve) => { release = resolve as (value: SecurityStatus) => void; });
  };
  let opened = 0;
  await mountSecurityGate({ root, invoke, onUnlocked: () => { opened++; } });
  root.querySelector<HTMLInputElement>("#security-secret")!.value = "a-correct-length-secret";
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  await delay(0);
  assert.equal(seenWhilePending, "");
  assert.equal(root.querySelector("#security-form")?.getAttribute("aria-busy"), "true");
  release(unlocked);
  await delay(0);
  assert.equal(opened, 1);
  assert.equal(root.children.length, 0, "gate is removed before the shell mounts");
});

test("reload while unlocked confirms Lock before any unlock form is shown", async () => {
  const { root } = domRoot("en");
  const calls: string[] = [];
  let formSeenBeforeLock = false;
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    if (command === "get_security_status") return { ...unlocked, vault_mode: "encrypted" } as T;
    if (command === "resume_vault_setup") throw new Error("MP_VAULT_NO_PENDING_SETUP");
    if (command === "lock_security") {
      formSeenBeforeLock = Boolean(root.querySelector("#security-form"));
      return { ...locked, epoch: 2 } as T;
    }
    throw new Error(`unexpected ${command}`);
  };
  let opened = 0;
  await mountSecurityGate({ root, invoke, onUnlocked: () => { opened++; } });
  assert.deepEqual(calls, ["get_security_status", "resume_vault_setup", "lock_security"]);
  assert.equal(formSeenBeforeLock, false);
  assert.equal(opened, 0);
  assert.ok(root.querySelector("#security-form"), "unlock form after confirmed Lock");
  assert.ok(root.querySelector("#vault-recover-open"), "encrypted vault keeps recovery");
});

test("reload while unlocked with an unconfirmed Lock shows no unlock form (ID)", async () => {
  const { root } = domRoot("id");
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_security_status") return { ...unlocked, vault_mode: "encrypted" } as T;
    if (command === "resume_vault_setup") throw new Error("MP_VAULT_NO_PENDING_SETUP");
    if (command === "lock_security") return unlocked as T;
    throw new Error(`unexpected ${command}`);
  };
  await mountSecurityGate({ root, invoke, onUnlocked() { assert.fail("must not open"); } });
  assert.equal(root.querySelector("#security-form"), null);
  assert.equal(root.querySelector("[role='alert']")?.textContent, ID_CATALOG["gate.lockUnconfirmed.body"]);
  assert.doesNotMatch(root.textContent ?? "", RAW_ID);
});

test("a still-live native session is revoked and the unlock is retried exactly once", async () => {
  const { dom, root } = domRoot("en");
  const calls: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    if (command === "get_security_status") return locked as T;
    if (command === "lock_security") return locked as T;
    if (command === "unlock_security") throw new Error("MP_VAULT_IPC_SESSION_ALREADY_PRESENT");
    throw new Error(`unexpected ${command}`);
  };
  await mountSecurityGate({ root, invoke, onUnlocked() { assert.fail("must not open"); } });
  root.querySelector<HTMLInputElement>("#security-secret")!.value = "a-correct-length-secret";
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  await delay(0);
  await delay(0);
  assert.deepEqual(calls, ["get_security_status", "unlock_security", "lock_security", "unlock_security"]);
  assert.equal(root.querySelector("#security-error")?.textContent, EN_CATALOG["gate.err.generic"]);
  assert.equal(root.querySelector<HTMLButtonElement>("#security-submit")?.disabled, false);
});

test("recovery form: Escape closes it, clears both secrets and returns focus", async () => {
  const { dom, root } = domRoot("en");
  await mountSecurityGate({ root, invoke: (async () => lockedEncrypted) as Invoke, onUnlocked() {} });
  const open = root.querySelector<HTMLButtonElement>("#vault-recover-open")!;
  open.click();
  const form = root.querySelector<HTMLFormElement>("#vault-recover-form")!;
  assert.equal(form.hidden, false);
  assert.equal(root.querySelector<HTMLFormElement>("#security-form")!.hidden, true);
  assert.equal(dom.window.document.activeElement?.id, "vault-recover-code");
  root.querySelector<HTMLInputElement>("#vault-recover-password")!.value = "secret";
  root.querySelector<HTMLInputElement>("#vault-recover-code")!.value = "code";
  form.dispatchEvent(new dom.window.KeyboardEvent("keydown", { key: "Escape", bubbles: true, cancelable: true }));
  assert.equal(form.hidden, true);
  assert.equal(root.querySelector<HTMLInputElement>("#vault-recover-password")!.value, "");
  assert.equal(root.querySelector<HTMLInputElement>("#vault-recover-code")!.value, "");
  assert.equal(dom.window.document.activeElement, open);
});

test("recovery failure shows plain words and keeps the vault locked", async () => {
  const { dom, root } = domRoot("id");
  let opened = 0;
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_security_status") return lockedEncrypted as T;
    throw new Error("MP_SECURITY_INVALID_CREDENTIALS rev_0123abc");
  };
  await mountSecurityGate({ root, invoke, onUnlocked: () => { opened++; } });
  root.querySelector<HTMLButtonElement>("#vault-recover-open")!.click();
  root.querySelector<HTMLInputElement>("#vault-recover-password")!.value = "a-correct-length-secret";
  root.querySelector<HTMLInputElement>("#vault-recover-password-again")!.value = "a-correct-length-secret";
  root.querySelector<HTMLInputElement>("#vault-recover-code")!.value = "synthetic-offline-code";
  submit(dom, root.querySelector<HTMLFormElement>("#vault-recover-form")!);
  await delay(0);
  assert.equal(opened, 0);
  assert.equal(root.querySelector("#vault-recover-error")?.textContent, ID_CATALOG["gate.recover.err"]);
  assert.equal(root.querySelector<HTMLInputElement>("#vault-recover-code")!.value, "");
  assert.doesNotMatch(root.textContent ?? "", RAW_ID);
});

function recover(root: HTMLElement, dom: JSDOM, password: string, again = password) {
  root.querySelector<HTMLButtonElement>("#vault-recover-open")!.click();
  root.querySelector<HTMLInputElement>("#vault-recover-code")!.value = "synthetic-offline-code";
  root.querySelector<HTMLInputElement>("#vault-recover-password")!.value = password;
  root.querySelector<HTMLInputElement>("#vault-recover-password-again")!.value = again;
  submit(dom, root.querySelector<HTMLFormElement>("#vault-recover-form")!);
}

test("the recovery code sets a new password, then that password unlocks", async () => {
  const { dom, root } = domRoot("en");
  const calls: Array<[string, Record<string, unknown> | undefined]> = [];
  const invoke: Invoke = async <T>(command: string, args?: Record<string, unknown>) => {
    calls.push([command, args]);
    if (command === "get_security_status") return lockedEncrypted as T;
    if (command === "unlock_security") return unlocked as T;
    return undefined as T;
  };
  let opened = 0;
  await mountSecurityGate({ root, invoke, onUnlocked: () => { opened++; } });
  recover(root, dom, "a brand new password");
  await delay(0);
  assert.deepEqual(calls.slice(1), [
    ["reset_password_with_recovery", { code: "synthetic-offline-code", newPassword: "a brand new password" }],
    ["unlock_security", { secret: "a brand new password" }],
  ]);
  assert.equal(opened, 1);
});

test("a short or mistyped new password never reaches the backend", async () => {
  for (const [password, again, key] of [
    ["elevenchars", "elevenchars", "gate.err.weak"],
    ["a brand new password", "a brand new passwort", "gate.err.mismatch"],
  ] as const) {
    const { dom, root } = domRoot("en");
    const calls: string[] = [];
    const invoke: Invoke = async <T>(command: string) => { calls.push(command); return lockedEncrypted as T; };
    await mountSecurityGate({ root, invoke, onUnlocked() {} });
    recover(root, dom, password, again);
    await delay(0);
    assert.deepEqual(calls, ["get_security_status"]);
    assert.equal(root.querySelector("#vault-recover-error")?.textContent, EN_CATALOG[key]);
  }
});

test("first run asks for twelve characters and says how long the entry is", async () => {
  const { dom, root } = domRoot("en");
  const calls: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    return { configured: false, locked: true, epoch: 0, retry_after_ms: 0 } as T;
  };
  await mountSecurityGate({ root, invoke, onUnlocked() {} });
  const secret = root.querySelector<HTMLInputElement>("#security-secret")!;
  const hint = root.querySelector<HTMLElement>("[data-ui2-strength]")!;
  for (const [value, key] of [["elevenchars", "gate.strength.short"], ["twelve chars", "gate.strength.ok"], ["sixteen or more!", "gate.strength.strong"]] as const) {
    secret.value = value;
    secret.dispatchEvent(new dom.window.Event("input"));
    assert.equal(hint.textContent, EN_CATALOG[key]);
  }
  secret.value = "elevenchars";
  root.querySelector<HTMLInputElement>("#security-secret-confirm")!.value = "elevenchars";
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  await delay(0);
  assert.deepEqual(calls, ["get_security_status"]);
  assert.equal(root.querySelector("#security-error")?.textContent, EN_CATALOG["gate.err.weak"]);
});

test("an empty field is asked for by name, keeps the rest and never reaches the backend", async () => {
  const LONG = "a brand new password";
  // [form, typed values, field that gets focus, sentence]
  const cases = [
    ["first", { "security-secret": "", "security-secret-confirm": "" }, "security-secret", "gate.err.needNew"],
    ["first", { "security-secret": LONG, "security-secret-confirm": "" }, "security-secret-confirm", "gate.err.needAgain"],
    ["first", { "security-secret": "", "security-secret-confirm": LONG }, "security-secret", "gate.err.needNew"],
    ["first", { "security-secret": "short", "security-secret-confirm": "" }, "security-secret-confirm", "gate.err.needAgain"],
    ["recover", { "vault-recover-code": "", "vault-recover-password": LONG, "vault-recover-password-again": LONG }, "vault-recover-code", "gate.err.needCode"],
    ["recover", { "vault-recover-code": "synthetic", "vault-recover-password": "", "vault-recover-password-again": "" }, "vault-recover-password", "gate.err.needNew"],
    ["recover", { "vault-recover-code": "synthetic", "vault-recover-password": LONG, "vault-recover-password-again": "" }, "vault-recover-password-again", "gate.err.needAgain"],
  ] as const;
  for (const locale of ["en", "id"] as const) {
    for (const [kind, typed, focus, key] of cases) {
      const { dom, root } = domRoot(locale);
      const calls: string[] = [];
      const invoke: Invoke = async <T>(command: string) => {
        calls.push(command);
        return (kind === "first" ? { configured: false, locked: true, epoch: 0, retry_after_ms: 0 } : lockedEncrypted) as T;
      };
      await mountSecurityGate({ root, invoke, onUnlocked: () => assert.fail("must stay locked") });
      if (kind === "recover") root.querySelector<HTMLButtonElement>("#vault-recover-open")!.click();
      for (const [id, value] of Object.entries(typed)) root.querySelector<HTMLInputElement>(`#${id}`)!.value = value;
      submit(dom, root.querySelector<HTMLFormElement>(kind === "first" ? "#security-form" : "#vault-recover-form")!);
      await delay(0);
      const label = `${locale} ${kind} ${key}`;
      assert.deepEqual(calls, ["get_security_status"], label);
      for (const [id, value] of Object.entries(typed)) assert.equal(root.querySelector<HTMLInputElement>(`#${id}`)!.value, value, label);
      assert.equal(dom.window.document.activeElement?.id, focus, label);
      const catalog = locale === "en" ? EN_CATALOG : ID_CATALOG;
      assert.equal(root.querySelector(kind === "first" ? "#security-error" : "#vault-recover-error")?.textContent, catalog[key], label);
    }
  }
});

test("after a refused entry the finished form is sent once and its fields are emptied first", async () => {
  const { dom, root } = domRoot("en");
  const secret = () => root.querySelector<HTMLInputElement>("#security-secret");
  const again = () => root.querySelector<HTMLInputElement>("#security-secret-confirm");
  let left: string[] = [];
  const calls: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    calls.push(command);
    if (command === "get_security_status") return { configured: false, locked: true, epoch: 0, retry_after_ms: 0 } as T;
    left = [secret()!.value, again()!.value];
    return unlocked as T;
  };
  await mountSecurityGate({ root, invoke, onUnlocked() {} });
  secret()!.value = "a brand new password";
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  again()!.value = "a brand new password";
  submit(dom, root.querySelector<HTMLFormElement>("#security-form")!);
  await delay(0);
  assert.deepEqual(calls, ["get_security_status", "initialize_security"]);
  assert.deepEqual(left, ["", ""]);
});

test("an archive that cannot be opened here points to the recovery code", async () => {
  assert.equal(securityErrorKey(new Error("MP_SECURITY_CRYPTO")), "gate.err.cannotOpen");
  assert.equal(securityErrorKey(new Error("MP_SECURITY_VAULT_DOWNGRADE")), "gate.err.oldFile");
  assert.equal(securityErrorKey(new Error("MP_SECURITY_CHANGE_PENDING")), "gate.err.changePending");
});

test("lock-unconfirmed retry and fail-closed startup screens are localized", () => {
  const { dom, root } = domRoot("id");
  let retries = 0;
  renderGateLockUnconfirmed(root, { onRetry: () => { retries++; } });
  const retry = root.querySelector<HTMLButtonElement>("[data-action='retry-lock']")!;
  assert.equal(retry.textContent, ID_CATALOG["gate.lockUnconfirmed.retry"]);
  assert.equal(dom.window.document.activeElement, retry);
  retry.click();
  assert.equal(retries, 1);

  renderGateStartupFailure(root, createI18nController({ initialLocale: "en" }));
  assert.equal(root.querySelector("h1")?.textContent, EN_CATALOG["gate.startup.title"]);
  assert.equal(root.querySelector("form"), null);
});
