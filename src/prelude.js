// thunder-computer-use JS API. One native entry point: __call(method, jsonArgs) -> jsonResult.
(() => {
  const call = (method, args) => {
    const out = __call(method, JSON.stringify(args ?? {}));
    return out === "" ? undefined : JSON.parse(out);
  };
  const target = (t) => {
    if (typeof t === "number") return { element: t };
    if (Array.isArray(t) && t.length === 2) return { x: Number(t[0]), y: Number(t[1]) };
    if (t && typeof t === "object" && "x" in t && "y" in t) return { x: Number(t.x), y: Number(t.y) };
    throw new TypeError("target must be an element ID (number) or [x, y] window coordinates");
  };

  class App {
    constructor(info) {
      this.pid = info.pid;
      this.name = info.name;
      this.bundleId = info.bundleId;
    }
    getAXState(opts = {}) {
      return call("state", { pid: this.pid, full: !!(opts.full || opts.disableDiffing), emit: opts.emit !== false, window: opts.window ?? null });
    }
    getScreenshot(opts = {}) {
      return call("screenshot", { pid: this.pid, maxEdge: opts.maxEdge ?? null });
    }
    getAXStateAndScreenshot(opts = {}) {
      this.getAXState(opts);
      return this.getScreenshot(opts);
    }
    click(t, opts = {}) {
      call("click", { pid: this.pid, target: target(t), button: opts.mouseButton ?? opts.button ?? "left", count: opts.clickCount ?? 1, key: opts.key ?? opts.modifiers ?? null, durationMs: opts.durationMs ?? 30 });
    }
    doubleClick(t, opts = {}) { this.click(t, { ...opts, clickCount: 2 }); }
    rightClick(t, opts = {}) { this.click(t, { ...opts, mouseButton: "right" }); }
    drag(from, to) { call("drag", { pid: this.pid, from: target(from), to: target(to) }); }
    open(path) { call("open", { pid: this.pid, path: String(path) }); }
    scroll(t, direction = "down", pages = 1) { call("scroll", { pid: this.pid, target: target(t), direction, pages }); }
    setValue(id, value, opts = {}) { call("setValue", { pid: this.pid, id, value: String(value), submit: !!opts.submit }); }
    selectText(id, text, opts = {}) { call("selectText", { pid: this.pid, id, text, prefix: opts.prefix ?? null, suffix: opts.suffix ?? null }); }
    performSecondaryAction(id, action) { call("secondaryAction", { pid: this.pid, id, action }); }
    pressKey(key, opts = {}) { call("pressKey", { pid: this.pid, key, durationMs: opts.durationMs ?? 30 }); }
    typeText(text) { call("typeText", { pid: this.pid, text: String(text) }); }
    paste(text) { call("paste", { pid: this.pid, text: String(text) }); }
    windows() { return call("windows", { pid: this.pid }); }
    toString() { return `App(${this.name}, pid ${this.pid})`; }
  }

  class Tab {
    constructor(info) {
      this.id = info.id;
      this.title = info.title;
      this.url = info.url;
    }
    getState(opts = {}) {
      return call("tab.state", { tab: this.id, full: !!(opts.full || opts.disableDiffing), emit: opts.emit !== false });
    }
    getAXState(opts) { return this.getState(opts); }
    click(t, opts = {}) {
      call("tab.click", { tab: this.id, target: target(t), button: opts.mouseButton ?? opts.button ?? "left", count: opts.clickCount ?? 1, key: opts.key ?? null });
    }
    doubleClick(t, opts = {}) { this.click(t, { ...opts, clickCount: 2 }); }
    rightClick(t, opts = {}) { this.click(t, { ...opts, mouseButton: "right" }); }
    typeText(text) { call("tab.type", { tab: this.id, text: String(text) }); }
    fill(id, value) { call("tab.fill", { tab: this.id, id, value: String(value) }); }
    setValue(id, value) { this.fill(id, value); }
    selectOption(id, option) { return call("tab.select", { tab: this.id, id, option: String(option) }); }
    pressKey(key) { call("tab.key", { tab: this.id, key }); }
    scroll(t, direction = "down", pages = 1) {
      if (typeof t === "string") { pages = typeof direction === "number" ? direction : 1; direction = t; t = null; }
      call("tab.scroll", { tab: this.id, target: t == null ? null : target(t), direction, pages });
    }
    goto(url) { call("tab.goto", { tab: this.id, url: String(url) }); }
    back() { call("tab.history", { tab: this.id, js: "history.back()" }); }
    forward() { call("tab.history", { tab: this.id, js: "history.forward()" }); }
    reload() { call("tab.history", { tab: this.id, js: "location.reload()" }); }
    evaluate(code) { return call("tab.eval", { tab: this.id, code: typeof code === "function" ? `(${code})()` : String(code) }); }
    getScreenshot(opts = {}) {
      const element = typeof opts === "number" ? opts : opts.element;
      return call("tab.screenshot", { tab: this.id, element: element ?? null, clip: opts.clip ?? null });
    }
    drag(from, to, opts = {}) { call("tab.drag", { tab: this.id, from: target(from), to: target(to), steps: opts.steps ?? 10 }); }
    setFiles(id, paths) { return call("tab.setFiles", { tab: this.id, id, paths: [].concat(paths).map(String) }); }
    download(target, opts = {}) { return call("tab.download", { tab: this.id, target, timeoutMs: opts.timeoutMs ?? 60000, dir: opts.dir ?? null }); }
    waitForDownload(opts = {}) { return call("tab.waitDownload", { tab: this.id, timeoutMs: opts.timeoutMs ?? 30000 }); }
    handleDialog(accept = true, promptText) { call("tab.dialog", { tab: this.id, accept: !!accept, text: promptText == null ? null : String(promptText) }); }
    show() { call("tab.show", { tab: this.id }); }
    cdp(method, params = {}) { return call("tab.cdp", { tab: this.id, method: String(method), params }); }
    close() { call("tab.close", { tab: this.id }); }
    toString() { return `Tab(${this.id}, ${this.url})`; }
  }

  globalThis.cua = {
    listTabs() { return call("tab.list", {}); },
    getTab(q, opts = {}) {
      const query = typeof q === "number" ? { id: q } : typeof q === "string" ? { text: q } : (q || {});
      return new Tab(call("tab.get", { ...query, emit: opts.emit !== false }));
    },
    createTab(url = "about:blank", opts = {}) { return new Tab(call("tab.create", { url: String(url), emit: opts.emit !== false })); },
    getApp(query, opts = {}) {
      const info = call("getApp", { query: String(query), emit: opts.emit !== false });
      return new App(info);
    },
    listApps() { return call("listApps", {}); },
    listWindows() { return call("windows", { pid: null }); },
    getState() { return call("getState", {}); },
    help() { call("help", {}); },
    rewriteDocumentation() { call("help", {}); },
  };
  const fmt = (v) => (typeof v === "string" ? v : JSON.stringify(v, null, 2));
  globalThis.write = (...v) => call("write", { text: v.map(fmt).join(" ") });
  globalThis.console = { log: globalThis.write, info: globalThis.write, warn: globalThis.write, error: globalThis.write };
  globalThis.nodeRepl = { write: globalThis.write };
  globalThis.readFile = (path) => call("readFile", { path: String(path) });
  // Non-strings are saved as compact JSON; "base64" (or {encoding: "base64"}) writes bytes, e.g. a screenshot.
  globalThis.writeFile = (path, data, enc) =>
    call("writeFile", {
      path: String(path),
      text: typeof data === "string" ? data : JSON.stringify(data),
      base64: (enc && typeof enc === "object" ? enc.encoding : enc) === "base64",
    });
  // ponytail: agents reach for Node's fs; only readFileSync/writeFileSync are shimmed.
  globalThis.require = (m) => {
    if (m === "fs" || m === "node:fs") {
      const fs = { readFileSync: (p) => readFile(p), writeFileSync: (p, d, e) => writeFile(p, d, e) };
      return new Proxy(fs, {
        get(t, k) {
          if (k in t || typeof k === "symbol" || k === "then" || k === "toJSON") return t[k];
          throw new Error(`fs.${k} is not available; use readFile(path) / writeFile(path, data)`);
        },
      });
    }
    throw new Error(`require("${m}") is not available; use readFile(path) / writeFile(path, data) for local files`);
  };
  globalThis.sleep = (ms) => call("sleep", { ms: Number(ms) });
  globalThis.setTimeout = (fn, ms) => { sleep(ms); fn(); return 0; };
})();
