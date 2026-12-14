// Thunder Computer Use: a thin relay between the local thunder-cu native host and
// Chrome's DevTools protocol. All automation logic lives in thunder-cu; this only
// manages tabs and forwards CDP commands, so agent tabs work in the background.

const HOST = "com.thunder.computer_use";
const GROUP_TITLE = "⚡ Agent";
const IDLE_DETACH_MS = 60_000;

let port = null;
const attached = new Set();
const attaching = new Map(); // tabId -> in-flight attach promise
let lastUse = 0;
// Open JavaScript dialogs (alert/confirm/prompt/beforeunload) per tab. The page is
// paused while one is open, so commands would hang until it is answered.
const dialogs = new Map();
const dialogWaiters = new Map(); // tabId -> Set of resolve functions
let agentGroup = null;

// Passkey/FedCM requests fail as if the user cancelled, until tab.show() hands the tab over.
// Conditional (autofill) requests stay pending instead: some sites retry those on failure.
const NO_PASSKEYS = `(() => {
  const c = navigator.credentials;
  if (!c || c.__thunder) return;
  c.__thunder = true;
  for (const m of ["get", "create"]) {
    const orig = c[m].bind(c);
    c[m] = (o) => {
      if (window.__thunderPasskeys || !(o && (o.publicKey || o.identity))) return orig(o);
      if (o.mediation === "conditional") return new Promise((_, rej) => o.signal?.addEventListener("abort", () => rej(o.signal.reason)));
      return Promise.reject(new DOMException("The operation either timed out or was not allowed.", "NotAllowedError"));
    };
  }
})()`;

function connect() {
  if (port) return;
  try {
    port = chrome.runtime.connectNative(HOST);
  } catch (e) {
    port = null;
    return;
  }
  port.onMessage.addListener(onMessage);
  port.onDisconnect.addListener(() => {
    port = null;
    detachAll();
  });
}

async function onMessage(msg) {
  const { id, method, params } = msg || {};
  try {
    const result = await handle(method, params || {});
    port?.postMessage({ id, result: result ?? null });
  } catch (e) {
    port?.postMessage({ id, error: String(e?.message || e) });
  }
}

const tabInfo = (t) => ({ id: t.id, windowId: t.windowId, title: t.title || "", url: t.url || t.pendingUrl || "", active: t.active, agent: t.groupId !== -1 && t.groupId === agentGroup });

function ensureAttached(tabId) {
  if (attached.has(tabId)) return Promise.resolve();
  // Concurrent callers share one attach; a second attach would fail.
  if (!attaching.has(tabId)) {
    attaching.set(tabId, (async () => {
      try {
        await chrome.debugger.attach({ tabId }, "1.3");
        attached.add(tabId);
        // Background tabs otherwise behave as unfocused (no focus events, throttled input).
        await chrome.debugger.sendCommand({ tabId }, "Emulation.setFocusEmulationEnabled", { enabled: true });
        // Page events report dialogs.
        await chrome.debugger.sendCommand({ tabId }, "Page.enable");
        // Focus emulation lets passkey requests through, and Chrome then activates the
        // browser to show its passkey dialog, taking the foreground from the user.
        await chrome.debugger.sendCommand({ tabId }, "Page.addScriptToEvaluateOnNewDocument", { source: NO_PASSKEYS, runImmediately: true });
      } finally {
        attaching.delete(tabId);
      }
    })());
  }
  return attaching.get(tabId);
}

// Send a command, but return early if it opens a dialog (it would block until answered)
// and refuse commands while one is open. The host turns these errors into dialog state.
function send(tabId, method, params) {
  const d = dialogs.get(tabId);
  if (d && method !== "Page.handleJavaScriptDialog") return Promise.reject(new Error("dialog-blocked:" + JSON.stringify(d)));
  if (method === "Page.handleJavaScriptDialog") return chrome.debugger.sendCommand({ tabId }, method, params);
  let done;
  const opened = new Promise((_, reject) => {
    done = (d) => reject(new Error("dialog-opened:" + JSON.stringify(d)));
    if (!dialogWaiters.has(tabId)) dialogWaiters.set(tabId, new Set());
    dialogWaiters.get(tabId).add(done);
  });
  return Promise.race([chrome.debugger.sendCommand({ tabId }, method, params), opened]).finally(() => dialogWaiters.get(tabId)?.delete(done));
}

async function detachAll() {
  for (const tabId of [...attached]) {
    attached.delete(tabId);
    try { await chrome.debugger.detach({ tabId }); } catch (_) {}
  }
}

async function addToAgentGroup(tabId) {
  try {
    if (agentGroup !== null) {
      try { await chrome.tabGroups.get(agentGroup); } catch (_) { agentGroup = null; }
    }
    if (agentGroup === null) {
      agentGroup = await chrome.tabs.group({ tabIds: [tabId] });
      await chrome.tabGroups.update(agentGroup, { title: GROUP_TITLE, color: "purple", collapsed: false });
    } else {
      await chrome.tabs.group({ tabIds: [tabId], groupId: agentGroup });
    }
  } catch (_) {
    // Tab groups are cosmetic; never fail the call over them.
  }
}

async function handle(method, p) {
  lastUse = Date.now();
  switch (method) {
    case "hello":
      return { version: chrome.runtime.getManifest().version, userAgent: navigator.userAgent };
    case "listTabs":
      return (await chrome.tabs.query({})).filter((t) => t.id !== undefined).map(tabInfo);
    case "getTab":
      return tabInfo(await chrome.tabs.get(p.tabId));
    case "createTab": {
      const win = await chrome.windows.getLastFocused({ windowTypes: ["normal"] }).catch(() => null);
      const tab = win
        ? await chrome.tabs.create({ url: p.url || "about:blank", active: false, windowId: win.id })
        : (await chrome.windows.create({ url: p.url || "about:blank", focused: false })).tabs[0];
      await chrome.tabs.update(tab.id, { muted: true }).catch(() => {});
      await addToAgentGroup(tab.id);
      return tabInfo(await chrome.tabs.get(tab.id));
    }
    case "navigate": {
      // For tabs the debugger can't attach to (chrome:// pages, the new tab page).
      await chrome.tabs.update(p.tabId, { url: p.url });
      for (const end = Date.now() + 15_000; Date.now() < end; await sleep(100)) {
        const t = await chrome.tabs.get(p.tabId);
        if (t.status === "complete" && !t.pendingUrl) break;
      }
      return null;
    }
    case "closeTab":
      attached.delete(p.tabId);
      await chrome.tabs.remove(p.tabId);
      return null;
    case "showTab": {
      // Only for explicit hand-off to the user, who may need passkeys.
      if (attached.has(p.tabId)) {
        await chrome.debugger.sendCommand({ tabId: p.tabId }, "Runtime.evaluate", { expression: "window.__thunderPasskeys = true" }).catch(() => {});
        attached.delete(p.tabId);
        await chrome.debugger.detach({ tabId: p.tabId }).catch(() => {});
      }
      const t = await chrome.tabs.update(p.tabId, { active: true });
      await chrome.windows.update(t.windowId, { focused: true });
      return tabInfo(t);
    }
    case "cdp":
      await ensureAttached(p.tabId);
      try {
        return await send(p.tabId, p.method, p.params || {});
      } catch (e) {
        // Re-attach once if the debugger was detached under us (navigation to a new process, user cancel).
        if (String(e?.message || e).includes("not attached")) {
          attached.delete(p.tabId);
          await ensureAttached(p.tabId);
          return await send(p.tabId, p.method, p.params || {});
        }
        throw e;
      }
    case "cdpBatch": {
      // Several commands in one native-messaging round trip, in order.
      await ensureAttached(p.tabId);
      const out = [];
      for (const c of p.commands || []) out.push(await send(p.tabId, c.method, c.params || {}));
      return out;
    }
    case "download": {
      const opts = { url: p.url, saveAs: false, conflictAction: "uniquify" };
      if (p.filename) opts.filename = p.filename;
      return { id: await chrome.downloads.download(opts) };
    }
    case "downloadStatus": {
      const [d] = await chrome.downloads.search({ id: p.id });
      if (!d) throw new Error("The download was removed.");
      return { state: d.state, path: d.filename, bytes: d.bytesReceived, total: d.totalBytes, error: d.error || null, url: d.finalUrl || d.url, mime: d.mime };
    }
    case "findDownload": {
      const [d] = await chrome.downloads.search({ startedAfter: new Date(p.since || 0).toISOString(), orderBy: ["-startTime"], limit: 1 });
      return d ? { id: d.id } : null;
    }
    case "activeTab": {
      const t = await chrome.tabs.get(p.tabId);
      const [a] = await chrome.tabs.query({ windowId: t.windowId, active: true });
      return a ? a.id : null;
    }
    case "restoreTab":
      // Re-select the user's tab without focusing the window.
      await chrome.tabs.update(p.tabId, { active: true });
      return null;
    case "detachAll":
      await detachAll();
      return null;
    default:
      throw new Error(`unknown method ${method}`);
  }
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

chrome.debugger.onDetach.addListener(({ tabId }) => { attached.delete(tabId); dialogs.delete(tabId); });
chrome.tabs.onRemoved.addListener((tabId) => { attached.delete(tabId); dialogs.delete(tabId); });
chrome.debugger.onEvent.addListener(({ tabId }, method, params) => {
  if (method === "Page.javascriptDialogOpening") {
    const d = { type: params.type, message: params.message, defaultPrompt: params.defaultPrompt || "", url: params.url };
    dialogs.set(tabId, d);
    for (const w of dialogWaiters.get(tabId) || []) w(d);
  } else if (method === "Page.javascriptDialogClosed") {
    dialogs.delete(tabId);
  }
});

// Keep a connection to the host and drop the "debugging this browser" bar when idle.
chrome.alarms.create("thunder-keepalive", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener(() => {
  connect();
  if (attached.size && Date.now() - lastUse > IDLE_DETACH_MS) detachAll();
});
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();
