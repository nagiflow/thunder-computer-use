// Unit tests for extension/background.js. Run: node --test tests/
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import vm from "node:vm";

// Load the service worker against a chrome.* stub that records calls.
function load() {
  const calls = [];
  const any = (path) =>
    new Proxy(function () {}, {
      get: (_, k) => (k === "then" ? undefined : any(`${path}.${String(k)}`)),
      apply: (_, __, args) => {
        calls.push([path, ...args]);
        if (path.endsWith("connectNative")) return any("port");
        if (path.endsWith("tabs.update")) return Promise.resolve({ id: args[0], windowId: 1 });
        return Promise.resolve(undefined);
      },
    });
  const ctx = vm.createContext({ chrome: any("chrome"), console, setTimeout, Date, Promise, JSON, Error, Map, Set, String });
  vm.runInContext(readFileSync(new URL("../extension/background.js", import.meta.url), "utf8"), ctx);
  return { ctx, calls };
}

// A page with a fake navigator.credentials, with NO_PASSKEYS run in it.
function page(script) {
  const seen = [];
  const credentials = { get: async (o) => (seen.push(["get", o]), "real"), create: async (o) => (seen.push(["create", o]), "real") };
  const win = vm.createContext({ navigator: { credentials }, DOMException, Promise });
  win.window = win;
  vm.runInContext(script, win);
  return { win, seen, credentials };
}

test("passkey and FedCM requests fail as cancelled", async () => {
  const { ctx } = load();
  const { win, seen, credentials } = page(vm.runInContext("NO_PASSKEYS", ctx));
  for (const o of [{ publicKey: {} }, { identity: {} }]) {
    await assert.rejects(credentials.get(o), { name: "NotAllowedError" });
    await assert.rejects(credentials.create(o), { name: "NotAllowedError" });
  }
  assert.equal(await credentials.get({ password: true }), "real", "passwords pass through");
  assert.equal(await credentials.get(), "real");
  assert.equal(seen.length, 2);
  win.__thunderPasskeys = true;
  assert.equal(await credentials.get({ publicKey: {} }), "real", "tab.show() opt-out");
});

test("conditional requests stay pending until aborted", async () => {
  const { ctx } = load();
  const { credentials } = page(vm.runInContext("NO_PASSKEYS", ctx));
  const ac = new AbortController();
  const p = credentials.get({ publicKey: {}, mediation: "conditional", signal: ac.signal });
  const pending = Symbol();
  assert.equal(await Promise.race([p, new Promise((r) => setTimeout(r, 20, pending))]), pending);
  ac.abort(new Error("stop"));
  await assert.rejects(p, /stop/);
});

test("the blocker installs once", async () => {
  const { ctx } = load();
  const src = vm.runInContext("NO_PASSKEYS", ctx);
  const { win, credentials } = page(src);
  const get = credentials.get;
  vm.runInContext(src, win);
  assert.equal(credentials.get, get);
});

test("attaching a tab installs the blocker and focus emulation", async () => {
  const { ctx, calls } = load();
  await vm.runInContext("ensureAttached(7)", ctx);
  const sent = calls.filter((c) => c[0] === "chrome.debugger.sendCommand").map((c) => c[2]);
  assert.deepEqual(sent, ["Emulation.setFocusEmulationEnabled", "Page.enable", "Page.addScriptToEvaluateOnNewDocument"]);
  const add = calls.find((c) => c[2] === "Page.addScriptToEvaluateOnNewDocument")[3];
  assert.equal(add.runImmediately, true);
  assert.equal(add.source, vm.runInContext("NO_PASSKEYS", ctx));
});

test("showTab re-enables passkeys and detaches", async () => {
  const { ctx, calls } = load();
  await vm.runInContext("ensureAttached(7)", ctx);
  await vm.runInContext("handle('showTab', {tabId: 7})", ctx);
  const names = calls.map((c) => c[0] + (c[2] && typeof c[2] === "string" ? ":" + c[2] : ""));
  const i = names.indexOf("chrome.debugger.sendCommand:Runtime.evaluate");
  assert.ok(i >= 0 && calls[i][3].expression.includes("__thunderPasskeys = true"));
  assert.ok(names.indexOf("chrome.debugger.detach") > i);
  assert.ok(names.includes("chrome.windows.update"));
  assert.equal(vm.runInContext("attached.has(7)", ctx), false);
});

test("dialogs block commands until answered", async () => {
  const { ctx } = load();
  vm.runInContext("dialogs.set(3, {type: 'alert', message: 'hi'})", ctx);
  await assert.rejects(vm.runInContext("send(3, 'Runtime.evaluate', {})", ctx), /^Error: dialog-blocked:/);
  await vm.runInContext("send(3, 'Page.handleJavaScriptDialog', {accept: true})", ctx);
});
