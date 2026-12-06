import assert from "node:assert/strict";
import test from "node:test";
import { readFileSync } from "node:fs";
import { JSDOM } from "jsdom";
import type { Invoke } from "../src/reader.js";
import { createI18nController } from "../src/ui2/i18n/index.js";
import { createSourcesPage } from "../src/ui2/sources/page.js";
import { folderName } from "../src/ui2/sources/types.js";
import { fenceUi2EpochInvoke, mountUi2Shell } from "../src/ui2/shell/shell.js";
import { createUi2Pages } from "../src/ui2/shell/pages.js";

// Synthetic only: no real user folder appears in this file.
const BASE = "\\\\?\\C:\\Users\\synthetic-owner\\Documents";
const ID = (n: number) => `root:${n.toString(16).padStart(64, "0")}`;
const PREFIX = (n: number) => `docs/${n.toString(16).padStart(16, "0")}`;

interface Root { id: string; canonical_path: string; approval_state: "pending" | "approved" | "revoked"; virtual_prefix: string }

function root(n: number, name: string, approval_state: Root["approval_state"]): Root {
  return { id: ID(n), canonical_path: `${BASE}\\${name}`, approval_state, virtual_prefix: PREFIX(n) };
}

interface RigOptions {
  roots?: Root[];
  list?: unknown;
  failList?: boolean;
  pick?: () => unknown;
  stage?: (path: string) => unknown;
  approveFails?: boolean;
  refresh?: (id: string) => unknown;
  revokeFails?: boolean;
  locale?: "en" | "id";
  invokeWrap?: (invoke: Invoke) => Invoke;
}

function rig(options: RigOptions = {}) {
  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const roots: Root[] = (options.roots ?? [
    root(1, "Papers", "approved"),
    root(2, "Thesis notes", "pending"),
    root(3, "Old drafts", "revoked"),
  ]).map((r) => ({ ...r }));
  const calls: Array<{ command: string; args: Record<string, unknown> }> = [];
  const raw: Invoke = async <T>(command: string, args: Record<string, unknown> = {}) => {
    calls.push({ command, args });
    switch (command) {
      case "list_document_roots":
        if (options.failList) throw new Error(`MP_STATE_IO:could not open ${BASE}`);
        return (options.list ?? roots.map((r) => ({ ...r }))) as T;
      case "pick_document_source": {
        const value = options.pick ? options.pick() : null;
        if (value instanceof Error) throw value;
        if (value && typeof value === "object") roots.push({ ...(value as Root) });
        return value as T;
      }
      case "stage_document_root": {
        const value = options.stage ? options.stage(String(args.path)) : null;
        if (value instanceof Error) throw value;
        if (value && typeof value === "object") roots.push({ ...(value as Root) });
        return value as T;
      }
      case "approve_document_root": {
        if (options.approveFails) throw new Error(`MP_STATE_UNSAFE_PATH:${BASE}\\Thesis notes changed`);
        const found = roots.find((r) => r.id === args.rootId)!;
        found.approval_state = "approved";
        return { ...found } as T;
      }
      case "refresh_document_root_index": {
        if (options.refresh) {
          const value = options.refresh(String(args.rootId));
          if (value instanceof Error) throw value;
          return value as T;
        }
        return { root_id: args.rootId, scanned_files: 14, indexed_files: 12, skipped_files: 2, indexed_chunks: 80, generation: 3, auto_refresh_active: true } as T;
      }
      case "pause_document_root_refresh":
        return undefined as T;
      case "revoke_document_root": {
        if (options.revokeFails) throw new Error(`MP_STATE_IO:${BASE}\\Papers is busy`);
        roots.find((r) => r.id === args.rootId)!.approval_state = "revoked";
        return undefined as T;
      }
      default:
        throw new Error(`unexpected ${command}`);
    }
  };
  const invoke = options.invokeWrap ? options.invokeWrap(raw) : raw;
  const i18n = createI18nController({ initialLocale: options.locale ?? "en", storage: { getItem: () => null, setItem: () => {} } });
  const page = createSourcesPage({ doc, i18n, invoke });
  doc.getElementById("root")!.append(page.element);
  const settle = async () => {
    for (let i = 0; i < 12; i += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  };
  const rows = () => [...page.element.querySelectorAll<HTMLElement>(".ui2-src-row")];
  const control = (name: string) => page.element.querySelector<HTMLButtonElement>(`[data-ui2-control="${name}"]`);
  const dialog = () => page.element.querySelector<HTMLElement>('[data-ui2-dialog="add-folder"]')!;
  const dialogOpen = () => !(dialog().parentElement as HTMLElement).hidden;
  const button = (label: string, scope: ParentNode = page.element) =>
    [...scope.querySelectorAll<HTMLButtonElement>("button")].find((b) => b.textContent?.trim() === label);
  return { dom, doc, page, roots, calls, i18n, settle, rows, control, dialog, dialogOpen, button };
}

/** Anything that is not a folder's own name: IDs, namespaces, full paths, codes. */
const RAW = /root:|docs\/|[0-9a-f]{16,}|synthetic-owner|Users|\\\\|C:\\|MP_|E_[A-Z]/;

function assertNoRaw(html: string) {
  assert.doesNotMatch(html, RAW, "no IDs, namespaces, paths or codes in the DOM");
}

test("folderName keeps only the last part of a path", () => {
  assert.equal(folderName(`${BASE}\\Papers`), "Papers");
  assert.equal(folderName("/home/synthetic/notes/"), "notes");
  assert.equal(folderName("\\\\?\\D:\\"), "D:");
  assert.equal(folderName(""), "");
});

test("lists folders by name only: waiting ones first, removed ones hidden, no IDs or paths anywhere", async () => {
  const r = rig();
  await r.settle();
  const rows = r.rows();
  assert.equal(rows.length, 2, "the revoked folder is not listed");
  assert.match(rows[0]!.textContent ?? "", /Thesis notes.*Nothing is read until you approve.*Waiting for your OK/s);
  assert.match(rows[1]!.textContent ?? "", /Papers.*Index status not known yet.*Allowed/s);
  assert.ok(r.control("folder-0-approve"), "a waiting folder offers Approve");
  assert.ok(r.control("folder-1-index"), "an allowed folder with unknown status offers Index now");
  assert.match(r.page.element.textContent ?? "", /Folders and files Mind Place may read/);
  assert.match(r.page.element.textContent ?? "", /Your files are never deleted/);
  assert.equal(r.button("Add files (coming later)")?.disabled, true);
  assertNoRaw(r.doc.body.innerHTML);
  r.page.destroy();
});

test("Add folder: native picker -> Review -> Approve and start -> indexing, then Ready with Pause", async () => {
  const picked = root(9, "Lab reports", "pending");
  const r = rig({ roots: [], pick: () => picked });
  await r.settle();
  assert.match(r.page.element.textContent ?? "", /No folders yet/);
  r.control("sources-add")!.click();
  assert.ok(r.dialogOpen());
  assert.match(r.dialog().textContent ?? "", /1 Choose.*2 Review.*3 Indexing/s);
  assert.equal(r.control("folder-continue")!.disabled, true, "nothing to continue with yet");
  r.control("folder-choose")!.click();
  await r.settle();
  assert.equal(r.calls.filter((c) => c.command === "pick_document_source").length, 1);
  assert.match(r.dialog().querySelector("[data-ui2-picked]")!.textContent ?? "", /^Lab reports$/);
  assert.equal(r.rows().length, 1, "the staged folder is listed as waiting");
  r.control("folder-continue")!.click();
  await r.settle();
  assert.match(r.dialog().textContent ?? "", /Review before reading.*Nothing is read until you approve/s);
  assert.equal(r.calls.some((c) => c.command === "approve_document_root"), false, "nothing approved before the Review step");
  assertNoRaw(r.doc.body.innerHTML);
  r.control("folder-approve")!.click();
  await r.settle();
  assert.equal(r.dialogOpen(), false);
  assert.deepEqual(r.calls.find((c) => c.command === "approve_document_root")!.args, { rootId: picked.id });
  assert.deepEqual(r.calls.find((c) => c.command === "refresh_document_root_index")!.args, { rootId: picked.id });
  const row = r.rows()[0]!;
  assert.match(row.textContent ?? "", /Lab reports.*every 5 minutes.*2 files could not be read.*Ready · 12 files/s);
  assert.match(r.page.element.querySelector('[data-ui2-status="sources"]')!.textContent ?? "", /Lab reports is allowed/);
  assert.ok(r.control("folder-0-pause"));
  assertNoRaw(r.doc.body.innerHTML);
  r.page.destroy();
});

test("Pause stops the 5-minute check; Resume indexes again", async () => {
  const r = rig({ roots: [root(1, "Papers", "approved")] });
  await r.settle();
  r.control("folder-0-index")!.click();
  await r.settle();
  r.control("folder-0-pause")!.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "pause_document_root_refresh")!.args, { rootId: ID(1) });
  assert.match(r.rows()[0]!.textContent ?? "", /Not checking for changes.*Paused/s);
  const before = r.calls.filter((c) => c.command === "refresh_document_root_index").length;
  r.control("folder-0-resume")!.click();
  await r.settle();
  assert.equal(r.calls.filter((c) => c.command === "refresh_document_root_index").length, before + 1);
  assert.match(r.rows()[0]!.textContent ?? "", /Ready · 12 files/);
  r.page.destroy();
});

test("while indexing the row says so; without automatic checks it offers Index again", async () => {
  let release!: (v: unknown) => void;
  const r = rig({
    roots: [root(1, "Papers", "approved")],
    refresh: () => new Promise((resolve) => { release = resolve; }),
  });
  await r.settle();
  r.control("folder-0-index")!.click();
  await r.settle();
  assert.match(r.rows()[0]!.textContent ?? "", /Reading the files in this folder.*Indexing…/s);
  assert.equal(r.control("folder-0-remove")!.disabled, true, "no removal mid-run");
  release({ root_id: ID(1), scanned_files: 1, indexed_files: 1, skipped_files: 0, indexed_chunks: 1, generation: 1, auto_refresh_active: false });
  await r.settle();
  assert.match(r.rows()[0]!.textContent ?? "", /Does not check for changes on its own.*Ready · 1 file(?!s)/s);
  assert.ok(r.control("folder-0-reindex"));
  r.page.destroy();
});

test("Remove access is two-step: the first click only asks; Confirm revokes and the row goes", async () => {
  const r = rig({ roots: [root(1, "Papers", "approved")] });
  await r.settle();
  r.control("folder-0-remove")!.click();
  await r.settle();
  assert.equal(r.calls.some((c) => c.command === "revoke_document_root"), false, "asking is not removing");
  assert.match(r.rows()[0]!.textContent ?? "", /Stop Mind Place reading Papers\? Your files are never deleted\./);
  r.button("Cancel", r.rows()[0]!)!.click();
  assert.equal(r.calls.some((c) => c.command === "revoke_document_root"), false, "Cancel removes nothing");
  r.control("folder-0-remove")!.click();
  const confirm = [...r.rows()[0]!.querySelectorAll<HTMLButtonElement>("button")].filter((b) => b.textContent === "Remove access" && !b.hidden).at(-1)!;
  confirm.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "revoke_document_root")!.args, { rootId: ID(1) });
  assert.equal(r.rows().length, 0);
  assert.match(r.page.element.textContent ?? "", /Access removed\. Your files were not touched\./);
  r.page.destroy();
});

test("errors are fixed sentences: native text with paths or codes never reaches the screen", async () => {
  const cases: Array<[unknown, RegExp]> = [
    [new Error(`MP_SOURCE_NETWORK:${BASE}`), /Network drives are not supported/],
    [new Error("MP_SOURCE_PICKER_BUSY:A folder picker is already open"), /A folder window is already open/],
    [new Error("MP_SOURCE_NOT_LOCAL:x"), /Choose a folder on this computer/],
    [new Error(`MP_STATE_UNSAFE_PATH:${BASE}\\link`), /linked or system folder/],
    [new Error(`boom ${BASE}`), /The folder could not be added/],
    [{ id: 7 }, /The folder could not be added/],
  ];
  for (const [failure, expected] of cases) {
    const r = rig({ roots: [], pick: () => failure });
    await r.settle();
    r.control("sources-add")!.click();
    r.control("folder-choose")!.click();
    await r.settle();
    assert.match(r.dialog().textContent ?? "", expected);
    assertNoRaw(r.doc.body.innerHTML);
    r.page.destroy();
  }
  // Pasted path: a failure never echoes it back (the field keeps what was typed).
  const typed = `${BASE}\\Secret plans`;
  const r = rig({ roots: [], stage: () => new Error(`MP_STATE_INVALID_VALUE:${typed} is not a directory`) });
  await r.settle();
  r.control("sources-add")!.click();
  const input = r.page.element.querySelector<HTMLInputElement>('[data-ui2-control="folder-path"]')!;
  input.value = typed;
  input.dispatchEvent(new r.dom.window.Event("input"));
  assert.equal(r.control("folder-continue")!.disabled, false);
  r.control("folder-continue")!.click();
  await r.settle();
  assert.deepEqual(r.calls.find((c) => c.command === "stage_document_root")!.args, { path: typed });
  assert.match(r.dialog().textContent ?? "", /The folder could not be added/);
  assert.doesNotMatch(r.page.element.textContent ?? "", /Secret plans|synthetic-owner/);
  r.page.destroy();
  // Approve, index and remove failures.
  const a = rig({ roots: [root(2, "Thesis notes", "pending")], approveFails: true });
  await a.settle();
  a.control("folder-0-approve")!.click();
  a.control("folder-approve")!.click();
  await a.settle();
  assert.match(a.dialog().textContent ?? "", /could not be approved/);
  assertNoRaw(a.doc.body.innerHTML);
  a.page.destroy();
  const b = rig({ roots: [root(1, "Papers", "approved")], refresh: () => new Error(`MP_INDEX_IO:${BASE}\\Papers\\a.pdf`), revokeFails: true });
  await b.settle();
  b.control("folder-0-index")!.click();
  await b.settle();
  assert.match(b.page.element.textContent ?? "", /could not be indexed/);
  b.control("folder-0-remove")!.click();
  [...b.rows()[0]!.querySelectorAll<HTMLButtonElement>("button")].filter((x) => x.textContent === "Remove access" && !x.hidden).at(-1)!.click();
  await b.settle();
  assert.match(b.page.element.textContent ?? "", /Access could not be removed/);
  assert.equal(b.rows().length, 1);
  assertNoRaw(b.doc.body.innerHTML);
  b.page.destroy();
});

test("picker closed, folder already allowed, list failures and malformed answers", async () => {
  const closed = rig({ roots: [], pick: () => null });
  await closed.settle();
  closed.control("sources-add")!.click();
  closed.control("folder-choose")!.click();
  await closed.settle();
  assert.ok(closed.dialogOpen(), "closing the system window keeps the dialog at Choose");
  assert.equal(closed.dialog().querySelector("[data-ui2-picked]"), null);
  closed.page.destroy();

  const already = root(1, "Papers", "approved");
  const again = rig({ roots: [already], pick: () => ({ ...already }) });
  await again.settle();
  again.control("sources-add")!.click();
  again.control("folder-choose")!.click();
  await again.settle();
  assert.equal(again.dialogOpen(), false);
  assert.match(again.page.element.textContent ?? "", /Mind Place can already read Papers\./);
  again.page.destroy();

  const failed = rig({ failList: true });
  await failed.settle();
  assert.match(failed.page.element.textContent ?? "", /Could not load this view.*The folder list could not be loaded/s);
  assertNoRaw(failed.doc.body.innerHTML);
  failed.page.destroy();

  const malformed = rig({ list: { roots: [] } });
  await malformed.settle();
  assert.match(malformed.page.element.textContent ?? "", /The folder list could not be loaded/);
  malformed.page.destroy();

  const partial = rig({ list: [root(1, "Papers", "approved"), { id: 5 }, null, { ...root(2, "X", "approved"), approval_state: "weird" }] });
  await partial.settle();
  assert.equal(partial.rows().length, 1, "malformed rows are dropped, never guessed");
  partial.page.destroy();
});

test("every call goes through the injected, epoch-fenced invoke; a lock stops later calls", async () => {
  let current = true;
  const r = rig({ roots: [root(1, "Papers", "approved")], invokeWrap: (invoke) => fenceUi2EpochInvoke(invoke, () => current) });
  await r.settle();
  assert.equal(r.rows().length, 1);
  current = false; // the owner locks
  const before = r.calls.length;
  r.control("folder-0-index")!.click();
  await r.settle();
  assert.equal(r.calls.length, before, "nothing reaches the backend after the lock");
  assert.match(r.page.element.textContent ?? "", /could not be indexed/);
  assertNoRaw(r.doc.body.innerHTML);
  r.page.destroy();
  for (const file of ["src/ui2/sources/page.ts", "src/ui2/sources/add-folder.ts", "src/ui2/sources/types.ts"]) {
    assert.doesNotMatch(readFileSync(file, "utf8"), /@tauri-apps|__TAURI__/, `${file} only uses the injected invoke`);
  }
});

test("destroy() clears the page and dialog, ignores late answers and drops the locale listener", async () => {
  let releaseList!: () => void;
  const gate = new Promise<void>((resolve) => { releaseList = resolve; });
  const r = rig({
    roots: [root(1, "Papers", "approved")],
    invokeWrap: (invoke) => async <T>(command: string, args?: Record<string, unknown>) => {
      if (command === "list_document_roots") await gate;
      return invoke<T>(command, args);
    },
  });
  r.control("sources-add")!.click();
  assert.ok(r.dialogOpen());
  r.page.destroy();
  assert.equal(r.page.element.isConnected, false);
  assert.equal(r.page.element.childElementCount, 0);
  assert.equal(r.doc.querySelector('[data-ui2-dialog="add-folder"]'), null, "the dialog is gone");
  releaseList();
  await r.settle();
  assert.equal(r.page.element.childElementCount, 0, "a late answer paints nothing");
  r.i18n.setLocale("id");
  assert.equal(r.page.element.childElementCount, 0, "no locale listener left");
});

test("Indonesian copy, and the shell mounts /sources", async () => {
  const r = rig({ locale: "id" });
  await r.settle();
  const text = r.page.element.textContent ?? "";
  assert.match(text, /Folder dan file yang boleh dibaca Mind Place/);
  assert.match(text, /Menunggu persetujuanmu/);
  assert.match(text, /Status indeks belum diketahui/);
  assert.match(text, /Tambah file \(segera hadir\)/);
  r.i18n.setLocale("en");
  assert.match(r.page.element.textContent ?? "", /Waiting for your OK/);
  r.page.destroy();

  const dom = new JSDOM('<!doctype html><body><div id="root"></div></body>', { pretendToBeVisual: true, url: "http://localhost/#ui2=%2Fsources" });
  const doc = dom.window.document;
  Object.assign(globalThis, { document: doc, window: dom.window });
  const i18n = createI18nController({ initialLocale: "en", storage: { getItem: () => null, setItem: () => {} } });
  const seen: string[] = [];
  const invoke: Invoke = async <T>(command: string) => { seen.push(command); return [] as T; };
  const shell = mountUi2Shell(doc.getElementById("root")!, { onLock: () => {}, i18n, pages: createUi2Pages({ invoke }) });
  await new Promise((resolve) => setTimeout(resolve, 0));
  assert.match(doc.body.textContent ?? "", /No folders yet/);
  assert.deepEqual(seen, ["list_document_roots"]);
  shell.destroy();
});
