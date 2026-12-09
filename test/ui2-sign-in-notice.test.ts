import assert from "node:assert/strict";
import test from "node:test";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { createUi2SignInToast } from "../src/ui2/shell/sign-in-toast.js";

// MP-R1-WP09: the Windows Allow/Deny notification gets its words from the
// i18n catalogs (EN and ID together). The title keeps {app}: the desktop side
// fills in only the owner-given app name, never an id, address or token.
test("MP-R1-WP09: the sign-in watch hands the native notification EN/ID words with an {app} slot", async () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>");
  const sent: Array<Record<string, string>> = [];
  const invoke = (async (command: string, args?: Record<string, unknown>) => {
    if (command === "set_sign_in_notice_text") {
      sent.push((args as { text: Record<string, string> }).text);
      return null;
    }
    if (command === "get_cloud_gateway_status") return { running: false, waiting: 0 };
    throw new Error("unexpected");
  }) as Invoke;
  const i18n = createI18nController({ storage: undefined, initialLocale: "en" });
  const toast = createUi2SignInToast({
    doc: dom.window.document,
    i18n,
    invoke,
    onReview() {},
    intervalMs: 60_000,
  });
  try {
    await new Promise((resolve) => setTimeout(resolve, 10));
    assert.equal(sent.length, 1);
    assert.deepEqual(Object.keys(sent[0]).sort(), ["allow", "body", "deny", "title"]);
    assert.equal(sent[0].title.match(/\{app\}/g)?.length, 1);
    assert.equal(sent[0].allow, "Allow");
    assert.equal(sent[0].deny, "Deny");
    for (const field of ["body", "allow", "deny"]) assert.ok(!/[{}]/.test(sent[0][field]!), field);

    i18n.setLocale("id");
    toast.repaint();
    assert.equal(sent.length, 2);
    assert.equal(sent[1].title.match(/\{app\}/g)?.length, 1);
    assert.notEqual(sent[1].title, sent[0].title);
    assert.notEqual(sent[1].allow, sent[0].allow);
    for (const text of sent) {
      for (const value of Object.values(text)) {
        assert.ok(!/mpg_|https?:|req_/.test(value), value);
      }
    }
  } finally {
    toast.destroy();
    dom.window.close();
  }
});

test("MP-R1-WP09: a desktop build without the notification command keeps the in-app watch working", async () => {
  const dom = new JSDOM("<!doctype html><html><body></body></html>");
  const invoke = (async (command: string) => {
    if (command === "set_sign_in_notice_text") throw new Error("unknown command");
    if (command === "get_cloud_gateway_status") return { running: true, waiting: 1 };
    if (command === "list_cloud_sign_ins") return [{ client_name: "Gemini" }];
    throw new Error("unexpected");
  }) as Invoke;
  const toast = createUi2SignInToast({
    doc: dom.window.document,
    i18n: createI18nController({ storage: undefined, initialLocale: "en" }),
    invoke,
    onReview() {},
    intervalMs: 60_000,
  });
  try {
    await new Promise((resolve) => setTimeout(resolve, 10));
    await toast.refresh();
    assert.equal(toast.element.hidden, false);
    assert.match(toast.element.textContent ?? "", /Gemini/);
  } finally {
    toast.destroy();
    dom.window.close();
  }
});
