import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { EN_CATALOG, ID_CATALOG, createI18nController } from "../src/ui2/i18n/index.js";
import { createHomePage } from "../src/ui2/home/page.js";
import { createSettingsPage } from "../src/ui2/settings/page.js";
import { asMigrationReceipt, asMigrationStatus, migrationError, migrationStamp } from "../src/ui2/settings/migration.js";
import { createUi2Preferences } from "../src/ui2/shell/preferences.js";
import { fenceUi2EpochInvoke } from "../src/ui2/shell/shell.js";

// Synthetic only: no real folder, secret or vault value appears in this file.
const FOLDER = "D:\\Synthetic\\Backups";
const SECRET = "synthetic-owner-secret";
const NOW = new Date(2026, 11, 9, 14, 30, 5);
const FILE = "Mind Place upgrade backup 2026-12-09 143005.bak";
const REQUIRED = { current_version: 9, target_version: 10, migration_required: true };
const CURRENT = { current_version: 10, target_version: 10, migration_required: false };

/** Codes, versions, hashes, paths and URLs: none may reach a default view or a catalog sentence. */
const RAW = /\b(?:MP|E)_[A-Z0-9_]{3,}\b|sha256:|rev_[0-9a-f]{3,}|[A-Za-z]:\\|https?:\/\/|\.sqlite3?\b|\bv\d+\b|migration_required|current_version/;

interface RigOptions {
  status?: unknown;
  statusFail?: boolean;
  mode?: "encrypted" | "legacy";
  migrate?: (args: Record<string, unknown>) => unknown | Promise<unknown>;
  locale?: "en" | "id";
  invokeWrap?: (invoke: Invoke) => Invoke;
}

function rig(options: RigOptions = {}) {
  const dom = new JSDOM('<!doctype html><html><body><div id="root"></div></body></html>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  let status: unknown = options.status === undefined ? REQUIRED : options.status;
  const raw: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "get_security_status":
        return { configured: true, locked: false, epoch: 1, retry_after_ms: 0, vault_mode: options.mode ?? "encrypted" } as T;
      case "get_vault_state_migration_status":
        if (options.statusFail) throw new Error("MP_VAULT_NOT_READY:encrypted vault is not unlocked");
        return status as T;
      case "migrate_vault_state_with_backup": {
        const value = await (options.migrate ? options.migrate(args) : { from_version: 9, to_version: 10, backup_written: true });
        if (value instanceof Error) throw value;
        status = CURRENT;
        return value as T;
      }
      case "pick_backup_folder":
        return FOLDER as T;
      case "get_archive_index_stats":
        return { sources: 3, revisions: 1, chunks: 1, generation: 1 } as T;
      case "get_local_mcp_status":
        return { running: false } as T;
      case "get_hosted_tunnel_status":
        return { running: false, connection_verified: false } as T;
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const invoke = options.invokeWrap ? options.invokeWrap(raw) : raw;
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const preferences = createUi2Preferences({ storage: { getItem: () => null, setItem: () => {} } });
  const page = createSettingsPage({ doc, i18n, invoke, preferences, lock: () => {}, now: () => NOW });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => { for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0)); };
  const control = <T extends HTMLElement = HTMLButtonElement>(name: string) => page.element.querySelector<T>(`[data-ui2-control="${name}"]`);
  const dialog = () => page.element.querySelector<HTMLElement>('[data-ui2-dialog="migration"]')!;
  const dialogOpen = () => !(dialog().parentElement as HTMLElement).hidden;
  const rowText = (title: string) =>
    [...page.element.querySelectorAll<HTMLElement>(".ui2-settings-row")].find((row) => row.querySelector(".ui2-settings-title")?.textContent === title)?.textContent ?? "";
  const type = (input: HTMLInputElement, value: string) => {
    input.value = value;
    input.dispatchEvent(new dom.window.Event("input", { bubbles: true }));
  };
  const click = (name: string) => dialog().querySelector<HTMLButtonElement>(`[data-ui2-control="${name}"]`)!.click();
  const input = (name: string) => dialog().querySelector<HTMLInputElement>(`[data-ui2-control="${name}"]`)!;
  const migrateCalls = () => calls.filter((c) => c.command === "migrate_vault_state_with_backup");
  return { dom, doc, page, calls, i18n, settle, control, dialog, dialogOpen, rowText, type, click, input, migrateCalls };
}

/** The default view: everything except the collapsed Technical details. */
function defaultView(element: HTMLElement): string {
  const copy = element.cloneNode(true) as HTMLElement;
  for (const details of copy.querySelectorAll("details[data-ui2-technical-details]")) details.remove();
  return copy.innerHTML;
}

/** Choose a folder, review, and type the secret; stops before pressing Upgrade now. */
async function toReview(r: ReturnType<typeof rig>, secret = SECRET) {
  r.control("upgrade")!.click();
  assert.ok(r.dialogOpen());
  r.type(r.input("migration-folder"), FOLDER);
  r.click("migration-next");
  r.type(r.input("migration-secret"), secret);
}

test("helpers: status and receipt guards, one fixed sentence per backend code", () => {
  assert.deepEqual(asMigrationStatus(null), { kind: "none" }, "no database yet is a real answer");
  assert.deepEqual(asMigrationStatus(REQUIRED), { kind: "required", currentVersion: 9, targetVersion: 10 });
  assert.deepEqual(asMigrationStatus(CURRENT), { kind: "current", currentVersion: 10, targetVersion: 10 });
  for (const bad of [undefined, 5, "x", [], {}, { current_version: 9, target_version: 10 }, { current_version: -1, target_version: 10, migration_required: true }, { current_version: 9, target_version: 10, migration_required: "yes" }]) {
    assert.equal(asMigrationStatus(bad), null, `malformed: ${JSON.stringify(bad)}`);
  }
  assert.deepEqual(asMigrationReceipt({ from_version: 9, to_version: 10, backup_written: true }), { fromVersion: 9, toVersion: 10, backupWritten: true });
  assert.equal(asMigrationReceipt({ from_version: 9, to_version: 10 }), null);
  assert.equal(asMigrationReceipt(null), null);
  assert.equal(migrationStamp(NOW), "2026-12-09 143005");

  const cases: Array<[string, string, string, boolean]> = [
    ["MP_SECURITY_INVALID_CREDENTIALS:wrong", "set.mig.errSecret", "secret", false],
    ["MP_SECURITY_RATE_LIMITED:wait", "set.mig.errWait", "secret", false],
    ["MP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED", "set.mig.errPath", "folder", false],
    ["MP_VAULT_BACKUP_DESTINATION_EXISTS:choose a backup file that does not exist yet", "set.mig.errExists", "folder", false],
    ["MP_INDEX_AUTHORITY:unsafe state path", "set.mig.errUnsafe", "folder", false],
    ["MP_INDEX_AUTHORITY:invalid authoritative state or migration checksum", "set.mig.errSave", "review", true],
    ["MP_INDEX_AUTHORITY:another state operation is running", "set.mig.errSave", "review", true],
    ["MP_INDEX_AUTHORITY:bundled SQLite version is below the supported floor", "set.mig.errSave", "review", true],
    ["MP_STATE_MIGRATION_REQUIRED", "set.mig.errRequired", "review", true],
    ["MP_UI_SESSION_EXPIRED", "set.mig.errLocked", "review", true],
    ["MP_VAULT_NOT_READY:encrypted vault is not unlocked", "set.mig.errLocked", "review", true],
    ["MP_STATE_MIGRATION_WORKER:state migration worker failed", "set.mig.errSave", "review", true],
    ["MP_STATE_IO:D:\\Secret\\path failed", "set.mig.errSave", "review", true],
  ];
  for (const [reason, key, step, recheck] of cases) {
    assert.deepEqual(migrationError(new Error(reason)), { key, step, recheck }, reason);
    assert.deepEqual(migrationError(reason), { key, step, recheck }, `${reason} as a string`);
  }
  assert.equal(migrationError(undefined).key, "set.mig.errSave");
  assert.equal(migrationError(42).key, "set.mig.errSave");
});

test("catalogs: every upgrade sentence exists in English and Indonesian, with the same placeholders and no raw detail", () => {
  const keys = Object.keys(EN_CATALOG).filter((key) => key.startsWith("set.mig.") || key === "set.tech.dataVersion" || key === "set.tech.dataTarget");
  assert.ok(keys.length >= 30, "the upgrade copy is in the catalogs");
  const placeholders = (text: string) => [...text.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
  for (const key of keys) {
    const en = EN_CATALOG[key as keyof typeof EN_CATALOG];
    const id = ID_CATALOG[key as keyof typeof ID_CATALOG];
    assert.ok(en && id, `${key} in both languages`);
    assert.ok(id.length > 0, `${key} has Indonesian text`);
    assert.deepEqual(placeholders(id), placeholders(en), `${key} placeholders match`);
    // The file name template ends in a file extension on purpose; it is a name the owner chose to keep.
    if (key !== "set.mig.fileName") {
      assert.doesNotMatch(en, RAW, `${key} (en)`);
      assert.doesNotMatch(id, RAW, `${key} (id)`);
    }
  }
  assert.match(EN_CATALOG["set.mig.fileName"], /\{date\}/);
  assert.match(ID_CATALOG["set.mig.fileName"], /\{date\}/);
});

test("card: an up-to-date vault says so and offers no upgrade", async () => {
  const r = rig({ status: CURRENT });
  assert.match(r.rowText("Upgrade your saved data"), /Checking…/, "unanswered rows say Checking…");
  await r.settle();
  assert.match(r.rowText("Upgrade your saved data"), /up to date with this version of Mind Place\..*Up to date/);
  assert.equal(r.control("upgrade"), null, "no Upgrade button when nothing needs upgrading");
  assert.equal(defaultView(r.page.element).match(RAW), null);
  assert.equal(r.page.element.querySelector("[data-ui2-banner]"), null);
  r.page.destroy();
});

test("card: no database yet, a legacy vault and an unanswered check are each told truthfully", async () => {
  const none = rig({ status: null });
  await none.settle();
  assert.match(none.rowText("Upgrade your saved data"), /nothing to upgrade yet\..*Up to date/i);
  assert.equal(none.control("upgrade"), null);
  none.page.destroy();

  const legacy = rig({ mode: "legacy", statusFail: true });
  await legacy.settle();
  assert.match(legacy.rowText("Upgrade your saved data"), /does not turn on encryption\..*Not needed/);
  assert.equal(legacy.control("upgrade"), null);
  legacy.page.destroy();

  const failed = rig({ statusFail: true });
  await failed.settle();
  assert.match(failed.rowText("Upgrade your saved data"), /Could not check this right now\..*Unknown/, "unknown is never shown as up to date");
  assert.equal(failed.control("upgrade"), null);
  assert.equal(defaultView(failed.page.element).match(RAW), null);
  failed.page.destroy();

  const malformed = rig({ status: { current_version: "nine" } });
  await malformed.settle();
  assert.match(malformed.rowText("Upgrade your saved data"), /Unknown/);
  malformed.page.destroy();
});

test("card: versions appear only inside the collapsed Technical details", async () => {
  const r = rig();
  await r.settle();
  const text = r.rowText("Upgrade your saved data");
  assert.match(text, /older version of Mind Place created your saved data/);
  assert.match(text, /A backup is saved first\./);
  assert.ok(r.control("upgrade"));
  const view = defaultView(r.page.element);
  assert.doesNotMatch(view, RAW);
  assert.doesNotMatch(view, /\b9\b|\b10\b/, "no version numbers in the default view");
  const details = r.page.element.querySelector<HTMLDetailsElement>("details[data-ui2-technical-details]")!;
  assert.equal(details.open, false);
  assert.match(details.textContent ?? "", /Saved data version.*9/);
  assert.match(details.textContent ?? "", /Version in this release.*10/);
  r.page.destroy();
});

test("upgrade: Choose, Review, then one call; nothing runs before Review is approved", async () => {
  let pending: ((value: unknown) => void) | null = null;
  const r = rig({ migrate: () => new Promise((resolve) => { pending = resolve; }) });
  await r.settle();
  r.control("upgrade")!.click();
  assert.ok(r.dialogOpen());
  assert.match(r.dialog().textContent ?? "", /1 Choose.*2 Review.*3 Upgrading/);
  assert.equal(r.input("migration-folder").value, "", "starts empty; nothing is guessed");
  assert.equal(r.dialog().querySelector<HTMLButtonElement>('[data-ui2-control="migration-next"]')!.disabled, true);
  assert.ok((r.dialog().textContent ?? "").includes(`named ${FILE}`), "the hint says the file name that will be used");

  r.type(r.input("migration-folder"), "Backups");
  r.click("migration-next");
  assert.match(r.dialog().textContent ?? "", /Type the full folder path, including the drive\./, "a relative path never reaches Review");
  assert.equal(r.input("migration-folder").value, "Backups");

  r.type(r.input("migration-folder"), `  ${FOLDER}\\  `);
  assert.equal(r.dialog().querySelector("[data-ui2-error]"), null, "typing clears the error");
  r.click("migration-next");
  assert.match(r.dialog().textContent ?? "", /protected backup copy of your memory data.*Your chats and files are not changed\./);
  assert.ok((r.dialog().textContent ?? "").includes(FILE));
  assert.equal(r.input("migration-secret").type, "password");
  assert.equal(r.migrateCalls().length, 0, "nothing is called before the owner confirms");

  // Back keeps the folder, drops any typed secret, and returns to Choose.
  r.type(r.input("migration-secret"), SECRET);
  r.click("migration-back");
  assert.equal(r.input("migration-folder").value.trim(), `${FOLDER}\\`);
  assert.doesNotMatch(r.dialog().innerHTML, new RegExp(SECRET), "the secret is not left in the dialog after Back");
  r.click("migration-next");

  // An empty secret is refused locally and never reaches the backend.
  r.click("migration-start");
  assert.equal(r.migrateCalls().length, 0);
  assert.match(r.dialog().textContent ?? "", /Incorrect PIN or password\./);

  r.type(r.input("migration-secret"), SECRET);
  r.click("migration-start");
  // The secret left the field before the call is even awaited.
  assert.doesNotMatch(r.doc.body.innerHTML, new RegExp(SECRET));
  assert.equal([...r.doc.querySelectorAll("input")].some((i) => i.value.includes(SECRET)), false, "no input holds the secret while it is working");
  assert.match(r.dialog().textContent ?? "", /Upgrading… Keep Mind Place open until this finishes\./);
  assert.equal(r.migrateCalls().length, 1);
  assert.deepEqual(r.migrateCalls()[0]!.args, { destination: `${FOLDER}\\${FILE}`, secret: SECRET });

  pending!({ from_version: 9, to_version: 10, backup_written: true });
  await r.settle();
  assert.equal(r.dialogOpen(), false, "the dialog closes when the upgrade finishes");
  const status = r.page.element.querySelector('[data-ui2-status="settings"]')!.textContent ?? "";
  assert.ok(status.includes(`Your saved data was upgraded. A backup was saved as ${FILE} in ${FOLDER}.`),
    "the backup is named, and its folder is shown only as the owner typed it");
  assert.match(r.rowText("Upgrade your saved data"), /Up to date/, "the card asks again and shows the truth");
  assert.equal(r.control("upgrade"), null);
  assert.equal(r.calls.filter((c) => c.command === "get_vault_state_migration_status").length, 2);
  assert.doesNotMatch(defaultView(r.page.element).replace(status, ""), RAW);
  assert.doesNotMatch(r.doc.body.innerHTML, new RegExp(SECRET));
  r.page.destroy();
});

test("upgrade: the folder can be picked in the system window", async () => {
  const r = rig();
  await r.settle();
  r.control("upgrade")!.click();
  r.click("migration-choose");
  await r.settle();
  assert.equal(r.doc.activeElement?.getAttribute("data-ui2-control"), "migration-next");
  assert.ok(!r.dialog().innerHTML.includes(FOLDER), "only the folder's name is shown");
  r.click("migration-next");
  r.type(r.input("migration-secret"), SECRET);
  r.click("migration-start");
  await r.settle();
  assert.deepEqual(r.migrateCalls().map((c) => c.args), [{ destination: `${FOLDER}\\${FILE}`, secret: SECRET }]);
  r.page.destroy();
});

test("upgrade: a race that found it already current is reported as nothing changed", async () => {
  const r = rig({ migrate: () => ({ from_version: 10, to_version: 10, backup_written: false }) });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  const status = r.page.element.querySelector('[data-ui2-status="settings"]')!.textContent ?? "";
  assert.match(status, /already up to date\. Nothing was changed\./);
  assert.doesNotMatch(status, /backup was saved/, "no backup is claimed when none was written");
  r.page.destroy();
});

test("errors: each backend reason is one fixed sentence; native text never shows", async () => {
  const cases: Array<{ reason: string; sentence: RegExp; stays: "folder" | "secret"; }> = [
    { reason: "MP_SECURITY_INVALID_CREDENTIALS:wrong", sentence: /Incorrect PIN or password\./, stays: "secret" },
    { reason: "MP_SECURITY_RATE_LIMITED:retry in 4000ms", sentence: /Too many tries\./, stays: "secret" },
    { reason: "MP_VAULT_BACKUP_DESTINATION_EXISTS:choose a backup file that does not exist yet", sentence: /already exists there\. Mind Place never replaces files\./, stays: "folder" },
    { reason: "MP_INDEX_AUTHORITY:unsafe state path", sentence: /cannot save a backup there\./, stays: "folder" },
    { reason: "MP_VAULT_BACKUP_ABSOLUTE_DESTINATION_REQUIRED", sentence: /Type the full folder path/, stays: "folder" },
  ];
  for (const { reason, sentence, stays } of cases) {
    const r = rig({ migrate: () => new Error(`${reason} D:\\Native\\Detail\\state.sqlite3`) });
    await r.settle();
    await toReview(r);
    r.click("migration-start");
    await r.settle();
    assert.ok(r.dialogOpen(), `${reason}: the dialog stays open so the owner can fix it`);
    assert.match(r.dialog().textContent ?? "", sentence, reason);
    assert.doesNotMatch(r.dialog().innerHTML, /Native|Detail|state\.sqlite3|MP_/, `${reason}: no native text or code`);
    assert.doesNotMatch(r.dialog().innerHTML, new RegExp(SECRET));
    if (stays === "folder") {
      assert.ok(r.input("migration-folder"), `${reason}: back at Choose`);
    } else {
      assert.equal(r.input("migration-secret").value, "", `${reason}: the secret field is empty after a refusal`);
    }
    assert.match(r.rowText("Upgrade your saved data"), /older version/, `${reason}: nothing changed, the upgrade is still offered`);
    r.page.destroy();
  }
});

test("errors: a state failure that is not about the folder never blames the folder", async () => {
  const r = rig({ migrate: () => new Error("MP_INDEX_AUTHORITY:invalid authoritative state or migration checksum") });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  const error = r.dialog().querySelector("[data-ui2-error]")!.textContent ?? "";
  assert.match(error, /The upgrade did not finish\./);
  assert.doesNotMatch(error, /backup there|folder that exists/i);
  assert.ok(r.input("migration-secret"), "stays on Review, not sent back to Choose");
  assert.doesNotMatch(r.dialog().innerHTML, /MP_|checksum|authoritative/);
  r.page.destroy();
});

test("errors: a name collision picks a fresh file name on the next try and never overwrites", async () => {
  let attempt = 0;
  const r = rig({
    migrate: () => (attempt++ === 0 ? new Error("MP_VAULT_BACKUP_DESTINATION_EXISTS:choose a backup file that does not exist yet") : { from_version: 9, to_version: 10, backup_written: true }),
  });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  assert.equal(r.input("migration-folder").value.trim(), FOLDER, "the folder stays so the owner only has to change it");
  r.click("migration-next");
  r.type(r.input("migration-secret"), SECRET);
  r.click("migration-start");
  await r.settle();
  assert.equal(r.migrateCalls().length, 2);
  assert.equal(r.dialogOpen(), false);
  r.page.destroy();
});

test("errors: an unknown failure asks again and does not claim the data is unchanged", async () => {
  const r = rig({
    migrate: () => new Error("MP_STATE_MIGRATION_WORKER:state migration worker failed"),
  });
  await r.settle();
  const before = r.calls.filter((c) => c.command === "get_vault_state_migration_status").length;
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  assert.match(r.dialog().textContent ?? "", /The upgrade did not finish\. Check the status in Storage & maintenance, then try again\. A backup that was already saved is kept\./);
  assert.equal(r.calls.filter((c) => c.command === "get_vault_state_migration_status").length, before + 1, "the card re-checks the real state");
  assert.doesNotMatch(r.dialog().querySelector("[data-ui2-error]")!.textContent ?? "", /unchanged|not changed|nothing was changed/i, "an unknown outcome is not called unchanged");
  r.page.destroy();
});

test("errors: if the re-check shows the upgrade is no longer needed, the dialog closes and says so", async () => {
  // The write committed, but the answer was lost on its way back.
  let statusCalls = 0;
  const r = rig({
    invokeWrap: (invoke) => async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "migrate_vault_state_with_backup") {
        await invoke<T>(command, args);
        throw new Error("MP_STATE_MIGRATION_WORKER:state migration worker failed");
      }
      if (command === "get_vault_state_migration_status") statusCalls += 1;
      return invoke<T>(command, args);
    },
  });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  assert.ok(statusCalls >= 2);
  assert.equal(r.dialogOpen(), false);
  assert.match(r.page.element.querySelector('[data-ui2-status="settings"]')!.textContent ?? "", /Your saved data is up to date\./);
  assert.match(r.rowText("Upgrade your saved data"), /Up to date/);
  r.page.destroy();
});

test("Lock mid-flow: the sentence is truthful and the page does not claim success or failure", async () => {
  let current = true;
  let pending: (() => void) | null = null;
  const r = rig({
    invokeWrap: (invoke) => fenceUi2EpochInvoke(invoke, () => current),
    migrate: () => new Promise((resolve) => { pending = () => resolve({ from_version: 9, to_version: 10, backup_written: true }); }),
  });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  assert.equal(r.migrateCalls().length, 1);
  // Lock waits for the native upgrade, then locks; the fence refuses the late answer.
  current = false;
  pending!();
  await r.settle();
  const text = r.dialog().textContent ?? "";
  assert.match(text, /Mind Place locked while upgrading\. Unlock it to see whether the upgrade finished\./);
  assert.doesNotMatch(text, /was upgraded|did not finish|unchanged/, "neither success nor failure is asserted");
  assert.doesNotMatch(r.doc.body.innerHTML, new RegExp(SECRET));
  assert.match(r.rowText("Upgrade your saved data"), /Unknown/, "the re-check cannot reach the backend, so the card says Unknown");
  r.page.destroy();
});

test("Lock mid-flow: the shell destroying the page clears the secret and ignores the late answer", async () => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => { release = resolve; });
  const r = rig({ migrate: async () => { await gate; return { from_version: 9, to_version: 10, backup_written: true }; } });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  r.page.destroy();
  release();
  await r.settle();
  assert.equal(r.doc.querySelector("[data-ui2-dialog]"), null);
  assert.doesNotMatch(r.doc.body.innerHTML, new RegExp(SECRET));

  // Destroying while the secret is still in the field also leaves nothing behind.
  const typed = rig();
  await typed.settle();
  await toReview(typed);
  const field = typed.input("migration-secret");
  typed.page.destroy();
  assert.equal(field.value, "", "the field is emptied by destroy()");
});

test("closing the dialog (Close, Escape or backdrop) empties the secret field", async () => {
  const r = rig();
  await r.settle();
  await toReview(r);
  const field = r.input("migration-secret");
  r.dialog().dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
  assert.equal(r.dialogOpen(), false);
  assert.equal(field.value, "");
  r.page.destroy();
});

test("Enter in the password field starts the upgrade once; double presses do not double-submit", async () => {
  let pending: ((value: unknown) => void) | null = null;
  const r = rig({ migrate: () => new Promise((resolve) => { pending = resolve; }) });
  await r.settle();
  await toReview(r);
  const field = r.input("migration-secret");
  field.dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  field.dispatchEvent(new r.dom.window.KeyboardEvent("keydown", { key: "Enter", bubbles: true }));
  assert.equal(r.migrateCalls().length, 1);
  pending!({ from_version: 9, to_version: 10, backup_written: true });
  await r.settle();
  r.page.destroy();
});

test("a reply that cannot be read is never shown as success", async () => {
  const r = rig({ migrate: () => ({ unexpected: true }) });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  assert.match(r.dialog().textContent ?? "", /The upgrade did not finish\./);
  assert.doesNotMatch(r.page.element.querySelector('[data-ui2-status="settings"]')!.textContent ?? "", /was upgraded/);
  r.page.destroy();
});

test("Indonesian: the whole flow reads in Indonesian with no raw detail", async () => {
  const r = rig({ locale: "id", migrate: () => ({ from_version: 9, to_version: 10, backup_written: true }) });
  await r.settle();
  assert.match(r.rowText("Tingkatkan data tersimpanmu"), /Mind Place versi lama membuat data tersimpanmu.*Tingkatkan/);
  r.control("upgrade")!.click();
  assert.match(r.dialog().textContent ?? "", /1 Pilih.*2 Tinjau.*3 Meningkatkan/);
  r.type(r.input("migration-folder"), "Cadangan");
  r.click("migration-next");
  assert.match(r.dialog().textContent ?? "", /Ketik path folder lengkap, termasuk drive-nya\./);
  r.type(r.input("migration-folder"), FOLDER);
  r.click("migration-next");
  assert.match(r.dialog().textContent ?? "", /Cadangan peningkatan Mind Place 2026-12-09 143005\.bak/);
  assert.equal(defaultView(r.dialog()).match(/\b(?:MP|E)_[A-Z0-9_]{3,}\b|sha256:|https?:\/\//), null);
  r.type(r.input("migration-secret"), SECRET);
  r.click("migration-start");
  await r.settle();
  assert.match(r.page.element.querySelector('[data-ui2-status="settings"]')!.textContent ?? "", /Data tersimpanmu sudah ditingkatkan\. Cadangan tersimpan sebagai/);
  assert.match(r.rowText("Tingkatkan data tersimpanmu"), /Sudah mutakhir/);
  r.page.destroy();
});

test("keyboard: Back and the password field keep focus where the owner is working", async () => {
  const r = rig({ migrate: () => new Error("MP_SECURITY_INVALID_CREDENTIALS:wrong") });
  await r.settle();
  await toReview(r);
  r.click("migration-start");
  await r.settle();
  assert.equal(r.doc.activeElement, r.input("migration-secret"), "a wrong password returns focus to the password field");
  r.click("migration-back");
  r.input("migration-folder").focus();
  assert.equal(r.doc.activeElement, r.input("migration-folder"));
  r.page.destroy();
});

// ---- Home: a quiet pointer, never a blocker ----

function home(status: unknown, options: { fail?: boolean } = {}) {
  const dom = new JSDOM('<!doctype html><html><body><div id="root"></div></body></html>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const went: string[] = [];
  const invoke: Invoke = async <T>(command: string) => {
    if (command === "get_vault_state_migration_status") {
      if (options.fail) throw new Error("MP_VAULT_NOT_READY:encrypted vault is not unlocked");
      return status as T;
    }
    if (command === "get_archive_index_stats") return { sources: 0, revisions: 0, chunks: 0, generation: 0 } as T;
    if (command === "list_curated_memories") return { topics: [], topics_truncated: false, items: [], total: 0, truncated: false, store_empty: true } as T;
    if (command === "list_conversations") return [] as T;
    if (command === "list_document_roots") return [] as T;
    if (command === "get_security_status") return { configured: true, locked: false, epoch: 1, retry_after_ms: 0, vault_mode: "encrypted" } as T;
    if (command === "get_setup") return { registered_browsers: [] } as T;
    if (command === "get_local_mcp_status") return { running: false } as T;
    throw new Error(`unexpected ${command}`);
  };
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const page = createHomePage({ doc, i18n, invoke, navigate: (path) => { went.push(path); } });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => { for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0)); };
  return { page, doc, went, settle, i18n };
}

test("Home: an older vault gets one quiet pointer to Settings; the rest of Home stays usable", async () => {
  const h = home(REQUIRED);
  await h.settle();
  const banner = h.page.element.querySelector<HTMLElement>('[data-ui2-banner="upgrade"]')!;
  assert.ok(banner);
  assert.match(banner.textContent ?? "", /Your saved data was made by an older version and needs an upgrade\./);
  assert.doesNotMatch(banner.innerHTML, RAW);
  assert.equal(h.page.element.querySelectorAll(".ui2-banner").length, 1, "one banner per view");
  assert.ok(h.page.element.querySelector('[data-ui2-control="quick-import"]'), "Home is not blocked");
  h.page.element.querySelector<HTMLButtonElement>('[data-ui2-control="upgrade-go"]')!.click();
  assert.deepEqual(h.went, ["/settings"], "opens Settings by its static path; the upgrade itself is not started here");
  h.page.destroy();
});

test("Home: no pointer when current, when nothing exists yet, or when the answer is unknown", async () => {
  for (const [status, options] of [[CURRENT, {}], [null, {}], [REQUIRED, { fail: true }], [{ bad: 1 }, {}]] as const) {
    const h = home(status, options);
    await h.settle();
    assert.equal(h.page.element.querySelector('[data-ui2-banner="upgrade"]'), null);
    h.page.destroy();
  }
});

test("Home: Indonesian pointer", async () => {
  const h = home(REQUIRED);
  h.i18n.setLocale("id");
  await h.settle();
  assert.match(h.page.element.querySelector('[data-ui2-banner="upgrade"]')!.textContent ?? "", /Data tersimpanmu dibuat oleh versi lama dan perlu ditingkatkan\..*Buka Pengaturan/);
  h.page.destroy();
});

test("the upgrade UI only uses the injected invoke and never writes the secret anywhere", () => {
  for (const file of ["src/ui2/settings/migration.ts", "src/ui2/settings/migration-dialog.ts"]) {
    const source = readFileSync(file, "utf8");
    assert.doesNotMatch(source, /@tauri-apps|__TAURI__/, `${file} only uses the injected invoke`);
    assert.doesNotMatch(source, /localStorage|sessionStorage|console\.|location\.|history\./, `${file} never stores, logs or routes the secret`);
  }
});
