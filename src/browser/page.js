// Injected into pages by thunder-cu through CDP Runtime.evaluate. Idempotent.
(() => {
  if (window.__thunder && window.__thunder.v === "__THUNDER_V__") return;
  const now = () => performance.now();
  const T = {
    v: "__THUNDER_V__", doc: Math.random().toString(36).slice(2, 10), next: 0, ids: new WeakMap(), els: new Map(),
    mut: 0, lastMut: now(), navPending: false, requests: new Map(), timers: new Set(), armedUntil: 0,
  };

  // --- Settle signals: DOM changes, network, navigations, short timers ---------------
  new MutationObserver(() => { T.mut++; T.lastMut = now(); }).observe(document, { subtree: true, childList: true, attributes: true, characterData: true });
  let reqSeq = 0;
  const track = () => { const id = ++reqSeq; T.requests.set(id, now()); return () => T.requests.delete(id); };
  const origFetch = window.fetch;
  if (origFetch) {
    window.fetch = function (...a) {
      const done = track();
      try { return origFetch.apply(this, a).finally(done); } catch (e) { done(); throw e; }
    };
  }
  const XO = XMLHttpRequest.prototype, origSend = XO.send;
  XO.send = function (...a) {
    const done = track();
    this.addEventListener("loadend", done, { once: true });
    try { return origSend.apply(this, a); } catch (e) { done(); throw e; }
  };
  // Short timers scheduled right after our input are part of its effect (common in
  // UI code); in background tabs they can be delayed, so wait for them explicitly.
  const origSetTimeout = window.setTimeout, origClear = window.clearTimeout;
  window.setTimeout = function (fn, ms, ...rest) {
    // Up to 1 s covers debounced UIs (typeahead, autosave) that react to our input.
    if (now() > T.armedUntil || !(Number(ms) <= 1000) || typeof fn !== "function") return origSetTimeout.call(this, fn, ms, ...rest);
    let id;
    const wrapped = function () { T.timers.delete(id); return fn.apply(this, arguments); };
    id = origSetTimeout.call(this, wrapped, ms, ...rest);
    T.timers.add(id);
    return id;
  };
  window.clearTimeout = function (id) { T.timers.delete(id); return origClear.call(this, id); };
  if (window.navigation) {
    navigation.addEventListener("navigate", (e) => { if (!e.destination.sameDocument && !e.downloadRequest) T.navPending = now(); });
    navigation.addEventListener("navigateerror", () => { T.navPending = false; });
  }
  addEventListener("beforeunload", () => { T.navPending = T.navPending || now(); });

  // Called by thunder-cu right before it sends input to the page.
  T.arm = () => { T.armedUntil = now() + 300; };

  // One round trip: are we settled? If so, optionally return the snapshot too.
  T.poll = (quietMs, elapsedMs, oldDoc, snap) => {
    const t = now();
    for (const [id, at] of T.requests) if (t - at > 3000) T.requests.delete(id); // long-poll/streams
    const nav = T.navPending && t - T.navPending < 2500; // a navigation that never commits (e.g. 204) expires
    const ready = document.readyState !== "loading" && !nav && T.doc !== oldDoc
      && T.requests.size === 0 && T.timers.size === 0 && t - T.lastMut >= quietMs;
    if (!ready) return { done: false, doc: T.doc, why: [document.readyState, nav ? "nav" : "", T.requests.size, T.timers.size, Math.round(t - T.lastMut)].join(" ") };
    return snap ? { done: true, snap: T.snapshot(snap) } : { done: true, doc: T.doc };
  };
  T.state = () => ({ doc: T.doc, mut: T.mut, ready: document.readyState });

  // --- Snapshot ---------------------------------------------------------------------
  const INTERACTIVE_ROLES = new Set(["button", "link", "checkbox", "radio", "switch", "tab", "menuitem", "menuitemcheckbox", "menuitemradio", "option", "combobox", "textbox", "searchbox", "slider", "spinbutton", "treeitem", "gridcell", "row"]);
  const SKIP = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "HEAD", "META", "LINK", "BR", "WBR", "SVG", "svg"]);
  const MAX_NAME = 120, MAX_VALUE = 300, MAX_TEXT = 700;

  const idOf = (el) => {
    let id = T.ids.get(el);
    if (id === undefined) { id = T.next++; T.ids.set(el, id); }
    T.els.set(id, new WeakRef(el));
    return id;
  };
  const clean = (s, n) => {
    s = (s || "").replace(/\s+/g, " ").trim();
    return s.length > n ? s.slice(0, n) + "…" : s;
  };
  const shortUrl = (u) => {
    try {
      const x = new URL(u, location.href);
      if (x.protocol === "javascript:") return "";
      const host = x.host.replace(/^www\./, "");
      return host === location.host.replace(/^www\./, "") ? (x.pathname + x.search + x.hash) : host + x.pathname + x.search;
    } catch (_) { return ""; }
  };
  // Footnote markers like [12] cost tokens and carry nothing for an agent.
  const isCitation = (el) => /^\[?\s*(\d+|[a-z]|note \d+|citation needed)\s*\]?$/i.test((el.textContent || "").trim()) && !!el.closest("sup, .reference");

  const KEEP_ROLES = new Set(["heading", "img", "dialog", "alertdialog", "alert"]);
  function roleOf(el) {
    const ar = el.getAttribute("role");
    if (ar) {
      const r = ar.split(" ")[0];
      if (INTERACTIVE_ROLES.has(r)) return r;
      if (KEEP_ROLES.has(r)) return r === "img" ? (el.getAttribute("aria-label") ? "image" : null) : r;
      if (r === "presentation" || r === "none" || r === "generic") return null;
    }
    const t = el.tagName;
    if (t === "A") return el.hasAttribute("href") ? "link" : null;
    if (t === "BUTTON" || t === "SUMMARY") return "button";
    if (t === "SELECT") return "combobox";
    if (t === "TEXTAREA") return "textbox";
    if (t === "INPUT") {
      const ty = (el.type || "text").toLowerCase();
      if (ty === "hidden") return null;
      if (ty === "checkbox") return "checkbox";
      if (ty === "radio") return "radio";
      if (ty === "range") return "slider";
      if (["button", "submit", "reset", "image"].includes(ty)) return "button";
      if (ty === "search") return "searchbox";
      if (ty === "file") return "file upload";
      return "textbox";
    }
    if (/^H[1-6]$/.test(t)) return "heading";
    if (t === "IMG") return el.alt ? "image" : null;
    if (t === "IFRAME") return "frame";
    if (el.isContentEditable && (!el.parentElement || !el.parentElement.isContentEditable)) return "textbox";
    return null;
  }

  function nameOf(el) {
    const aria = el.getAttribute("aria-label");
    if (aria) return clean(aria, MAX_NAME);
    const lb = el.getAttribute("aria-labelledby");
    if (lb) {
      const s = lb.split(/\s+/).map((i) => document.getElementById(i)?.innerText || "").join(" ");
      if (s.trim()) return clean(s, MAX_NAME);
    }
    if (el.tagName === "INPUT" || el.tagName === "TEXTAREA" || el.tagName === "SELECT") {
      const l = el.labels && el.labels[0];
      if (l) return clean(l.innerText, MAX_NAME);
      if (["button", "submit", "reset"].includes(el.type)) return clean(el.value, MAX_NAME);
      return clean(el.title || el.name || "", MAX_NAME);
    }
    if (el.tagName === "IMG") return clean(el.alt, MAX_NAME);
    if (el.tagName === "IFRAME") return clean(el.title || el.src, MAX_NAME);
    return clean(el.innerText || el.textContent || el.title || "", MAX_NAME);
  }

  function visible(el, r) {
    if (r.width < 1 && r.height < 1) return false;
    const st = getComputedStyle(el);
    return st.visibility !== "hidden" && st.display !== "none" && Number(st.opacity) > 0.05;
  }
  const isInlineEl = (el) => (getComputedStyle(el).display || "").startsWith("inline");

  // Paragraph text in reading order, with links and buttons inline as [text](id).
  // Elements serialized here are not listed again on their own line.
  function inlineText(el, consumed) {
    let out = "";
    for (const n of el.childNodes) {
      if (out.length > MAX_TEXT) break;
      if (n.nodeType === 3) { out += n.nodeValue; continue; }
      if (n.nodeType !== 1 || SKIP.has(n.tagName) || n.getAttribute("aria-hidden") === "true") continue;
      if (!isInlineEl(n)) { out += " "; continue; } // block child: listed on its own line
      const role = roleOf(n);
      if (role === "link" || role === "button") {
        consumed.add(n);
        if (isCitation(n)) continue;
        const name = clean(n.innerText || n.getAttribute("aria-label") || "", MAX_NAME);
        out += name ? `[${name}](${idOf(n)})` : "";
        continue;
      }
      if (role) continue; // inline controls (inputs, images) get their own lines
      out += inlineText(n, consumed);
    }
    return out;
  }
  const hasDirectText = (el) => { for (const n of el.childNodes) if (n.nodeType === 3 && n.nodeValue.trim()) return true; return false; };

  T.snapshot = (opts) => {
    const maxLines = (opts && opts.maxLines) || 400;
    T.els.clear();
    const vw = innerWidth, vh = innerHeight;
    const lines = [];
    const consumed = new WeakSet();
    let above = 0, below = 0, visited = 0;
    const emit = (el, body) => { lines.push({ id: idOf(el), body }); };
    const walk = (root, inInteractive, pointerParent) => {
      for (const el of root.children) {
        if (++visited > 30000 || lines.length >= maxLines) return;
        if (SKIP.has(el.tagName) || consumed.has(el) || el.getAttribute("aria-hidden") === "true") continue;
        const r = el.getBoundingClientRect();
        const offTop = r.bottom < 0, offBottom = r.top > vh, offSide = r.right < 0 || r.left > vw;
        const onScreen = !(offTop || offBottom || offSide);
        let role = roleOf(el);
        const fileInput = role === "file upload";
        let isInter = role && (INTERACTIVE_ROLES.has(role) || fileInput);
        let pointer = false;
        if (!role && !inInteractive && onScreen && r.width > 0) {
          // Clickable divs: the outermost element with a pointer cursor.
          pointer = getComputedStyle(el).cursor === "pointer";
          if (pointer && !pointerParent && el.innerText && el.innerText.trim()) { role = "clickable"; isInter = true; }
        }
        if (role === "link" && isCitation(el)) continue;
        // File inputs are often visually hidden behind a styled button: list them anyway.
        if (role && (fileInput || (onScreen && visible(el, r))) && !(inInteractive && !isInter && role !== "image")) {
          const flags = [];
          if (el.disabled || el.getAttribute("aria-disabled") === "true") flags.push("disabled");
          if (el.checked || el.getAttribute("aria-checked") === "true") flags.push("checked");
          if (el.getAttribute("aria-selected") === "true") flags.push("selected");
          const ex = el.getAttribute("aria-expanded");
          if (ex === "true") flags.push("expanded"); else if (ex === "false") flags.push("collapsed");
          if (role === "heading") flags.push("h" + (el.tagName[1] || el.getAttribute("aria-level") || ""));
          if (fileInput && !(onScreen && visible(el, r))) flags.push("hidden");
          const name = nameOf(el);
          let body = role + (flags.length ? ` (${flags.join(", ")})` : "") + (name ? " " + name : "");
          if (fileInput) {
            const files = [...(el.files || [])].map((f) => f.name);
            body += files.length ? ", Value: " + files.join(", ") : "";
            if (el.accept) body += ", Accept: " + clean(el.accept, 60);
          } else if (el.tagName === "INPUT" || el.tagName === "TEXTAREA") {
            const v = el.type === "password" ? (el.value ? "••••" : "") : clean(el.value, MAX_VALUE);
            if (v && !["button", "submit", "reset", "checkbox", "radio"].includes(el.type)) body += ", Value: " + v;
            if (el.placeholder && !el.value) body += ", Placeholder: " + clean(el.placeholder, MAX_NAME);
          } else if (el.tagName === "SELECT") {
            body += ", Value: " + clean(el.selectedOptions[0]?.text || "", MAX_NAME);
          } else if (el.isContentEditable && role === "textbox") {
            const v = clean(el.innerText, MAX_VALUE);
            if (v) body = role + (flags.length ? ` (${flags.join(", ")})` : "") + (el.getAttribute("aria-label") ? " " + clean(el.getAttribute("aria-label"), MAX_NAME) : "") + ", Value: " + v;
          }
          if (role === "link") { const u = shortUrl(el.getAttribute("href")); if (u) body += ", URL: " + u; }
          emit(el, body);
        } else if (!role && !inInteractive && onScreen && !(el.tagName === "LABEL" && el.control) && hasDirectText(el) && visible(el, r)) {
          const t = clean(inlineText(el, consumed), MAX_TEXT);
          if (t.length > 1) emit(el, "text " + t);
        } else if (role && isInter && !onScreen) {
          if (offTop) above++; else if (offBottom) below++;
        }
        if (el.tagName !== "IFRAME") {
          walk(el, inInteractive || (isInter && role !== "frame"), pointer || pointerParent);
          if (el.shadowRoot) walk(el.shadowRoot, inInteractive || isInter, pointer || pointerParent);
        }
      }
    };
    if (document.body) walk(document.body, false, false);
    const a = document.activeElement;
    const focus = a && a !== document.body ? T.ids.get(a) : undefined;
    return {
      doc: T.doc, title: document.title, url: location.href, lines, focus,
      above, below, truncated: lines.length >= maxLines,
      scrollY: Math.round(scrollY), scrollMax: Math.max(0, Math.round(document.documentElement.scrollHeight - vh)),
      selection: String(getSelection() || "").slice(0, 2000),
    };
  };

  const get = (id) => {
    const el = T.els.get(id)?.deref();
    if (!el || !el.isConnected) throw new Error(`Element ${id} is gone. Re-read the tab state.`);
    return el;
  };
  T.get = get;

  // Center of the element in viewport CSS pixels, scrolling it into view if needed.
  T.point = (id) => {
    const el = get(id);
    let r = el.getBoundingClientRect();
    if (r.bottom < 0 || r.top > innerHeight || r.right < 0 || r.left > innerWidth) {
      el.scrollIntoView({ block: "center", inline: "center", behavior: "instant" });
      r = el.getBoundingClientRect();
    }
    const x = Math.min(Math.max(r.left + r.width / 2, 1), innerWidth - 1);
    const y = Math.min(Math.max(r.top + Math.min(r.height / 2, 20), 1), innerHeight - 1);
    T.arm();
    T.cursor(x, y);
    return { x, y };
  };

  T.focus = (id, selectAll) => {
    const el = get(id);
    el.scrollIntoView({ block: "center", behavior: "instant" });
    el.focus();
    if (selectAll) {
      if (typeof el.select === "function") el.select();
      else if (el.isContentEditable) {
        const r = document.createRange(); r.selectNodeContents(el);
        const s = getSelection(); s.removeAllRanges(); s.addRange(r);
      }
    }
    T.arm();
    const r = el.getBoundingClientRect();
    T.cursor(r.left + Math.min(r.width / 2, 40), r.top + r.height / 2);
    return true;
  };

  T.selectOption = (id, text) => {
    const el = get(id);
    if (el.tagName !== "SELECT") throw new Error(`Element ${id} is not a <select>.`);
    const opt = [...el.options].find((o) => o.text.trim() === text || o.value === text) || [...el.options].find((o) => o.text.toLowerCase().includes(String(text).toLowerCase()));
    if (!opt) throw new Error(`No option ${JSON.stringify(text)}. Options: ${[...el.options].map((o) => o.text.trim()).join(", ")}`);
    T.arm();
    el.value = opt.value;
    el.dispatchEvent(new Event("input", { bubbles: true }));
    el.dispatchEvent(new Event("change", { bubbles: true }));
    return opt.text;
  };

  // The <input type=file> behind an element: itself, its label's control, one inside
  // it, or the only file input on the page.
  T.fileInput = (id) => {
    const el = get(id);
    const isFile = (e) => e && e.tagName === "INPUT" && e.type === "file";
    const found = isFile(el) ? el
      : isFile(el.control) ? el.control
      : el.querySelector?.("input[type=file]") || el.closest?.("label")?.querySelector("input[type=file]")
      || (document.querySelectorAll("input[type=file]").length === 1 ? document.querySelector("input[type=file]") : null);
    if (!found) throw new Error(`Element ${id} is not a file input and none is associated with it.`);
    T.arm();
    return found;
  };
  T.fileNames = (id) => [...(T.fileInput(id).files || [])].map((f) => f.name);

  T.link = (id) => {
    const el = get(id);
    const a = el.closest("a[href]") || el.querySelector?.("a[href]");
    if (!a) throw new Error(`Element ${id} is not a link.`);
    return { url: a.href, filename: a.getAttribute("download") || "" };
  };

  // In-page download: fetch with the page's cookies, then hand the bytes over in
  // base64 chunks (no Save dialog, no browser download UI).
  T.fetchFile = async (url, maxBytes) => {
    T.file = null;
    const res = await origFetch.call(window, url, { credentials: "include" });
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const len = Number(res.headers.get("content-length") || 0);
    if (len > maxBytes) throw new Error("too large for in-page download");
    const buf = new Uint8Array(await res.arrayBuffer());
    if (buf.length > maxBytes) throw new Error("too large for in-page download");
    T.file = buf;
    const cd = res.headers.get("content-disposition") || "";
    const m = cd.match(/filename\*=UTF-8''([^;]+)/i) || cd.match(/filename="?([^";]+)"?/i);
    return { size: buf.length, name: m ? decodeURIComponent(m[1]) : "", mime: res.headers.get("content-type") || "", url: res.url };
  };
  T.fileChunk = (offset, len) => {
    const part = T.file.subarray(offset, offset + len);
    let bin = "";
    for (let i = 0; i < part.length; i += 0x8000) bin += String.fromCharCode.apply(null, part.subarray(i, i + 0x8000));
    if (offset + len >= T.file.length) T.file = null;
    return btoa(bin);
  };

  // Agent cursor: closed shadow DOM, never intercepts input.
  let cursorHost = null, cursorEl = null, hideTimer = 0;
  T.cursor = (x, y) => {
    if (!cursorHost || !cursorHost.isConnected) {
      cursorHost = document.createElement("thunder-cursor");
      cursorHost.style.cssText = "position:fixed;inset:0;pointer-events:none;z-index:2147483647;";
      const sh = cursorHost.attachShadow({ mode: "closed" });
      // The bolt cursor (assets/mark.svg); tip at (8, 2.7) in this 34 px box.
      const b = "M15 5 L15 43 L23 36 L17.5 59 L38 33.5 L29.5 33.5 L40 29 Z";
      // Built with DOM calls, not innerHTML: Trusted Types pages (Google) reject string HTML.
      const svg = (tag, attrs) => {
        const e = document.createElementNS("http://www.w3.org/2000/svg", tag);
        for (const k in attrs) e.setAttribute(k, attrs[k]);
        return e;
      };
      cursorEl = svg("svg", { width: 34, height: 34, viewBox: "0 0 64 64", style: "position:fixed;left:0;top:0;transition:transform .16s ease-out,opacity .25s" });
      cursorEl.append(
        svg("path", { d: b, fill: "#7A5CFF", transform: "translate(-3.4 2.2)" }),
        svg("path", { d: b, fill: "#2BE8FF", transform: "translate(3.4 -1.4)" }),
        svg("path", { d: b, fill: "#F6F4FF", stroke: "#0B0A14", "stroke-width": 2.2, "stroke-linejoin": "round" }),
      );
      sh.appendChild(cursorEl);
      document.documentElement.appendChild(cursorHost);
    }
    cursorEl.style.opacity = "1";
    cursorEl.style.transform = `translate(${x - 8}px, ${y - 2.7}px)`;
    origClear(hideTimer);
    hideTimer = origSetTimeout(() => { if (cursorEl) cursorEl.style.opacity = "0"; }, 1500);
    return true;
  };

  window.__thunder = T;
})();
