//! Code mode: a persistent QuickJS session exposing the `cua` API. One model turn
//! can run any number of actions, which is what makes the loop fast.

use crate::mac::cursor;
use crate::mac::desktop::{Desktop, Point, StateOpts};
use crate::mac::input::{self, Button};
use rquickjs::{Context, Ctx, Exception, Function, Runtime, Value};
use serde_json::{Value as J, json};
use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

pub const DOCS: &str = include_str!("docs.md");
const PRELUDE: &str = include_str!("prelude.js");
/// Hard cap per call so a runaway loop can't hang the server.
const CALL_TIMEOUT: Duration = Duration::from_secs(300);

pub enum Item {
    Text(String),
    Image { data: Vec<u8>, mime: &'static str },
}

pub struct Output {
    pub items: Vec<Item>,
    pub is_error: bool,
}

struct Shared {
    desktop: Desktop,
    browser: crate::browser::Browser,
    out: Vec<Item>,
}

pub struct Repl {
    rt: Runtime,
    ctx: Context,
    shared: Rc<RefCell<Shared>>,
    docs_sent: bool,
    deadline: Arc<AtomicU64>,
    epoch: Instant,
}

impl Repl {
    pub fn new(cancel: Arc<AtomicBool>) -> Repl {
        let rt = Runtime::new().expect("quickjs runtime");
        rt.set_memory_limit(512 << 20);
        let epoch = Instant::now();
        let deadline = Arc::new(AtomicU64::new(u64::MAX));
        {
            let deadline = deadline.clone();
            rt.set_interrupt_handler(Some(Box::new(move || {
                cancel.load(Ordering::Relaxed) || epoch.elapsed().as_millis() as u64 > deadline.load(Ordering::Relaxed)
            })));
        }
        let shared = Rc::new(RefCell::new(Shared { desktop: Desktop::default(), browser: Default::default(), out: vec![] }));
        let ctx = Self::make_context(&rt, &shared);
        Repl { rt, ctx, shared, docs_sent: false, deadline, epoch }
    }

    fn make_context(rt: &Runtime, shared: &Rc<RefCell<Shared>>) -> Context {
        let ctx = Context::full(rt).expect("quickjs context");
        ctx.with(|ctx| {
            let sh = shared.clone();
            let f = Function::new(ctx.clone(), move |ctx: Ctx<'_>, method: String, args: String| -> rquickjs::Result<String> {
                let args: J = serde_json::from_str(&args).unwrap_or(J::Null);
                let r = dispatch(&mut sh.borrow_mut(), &method, &args);
                match r {
                    Ok(J::Null) => Ok(String::new()),
                    Ok(v) => Ok(v.to_string()),
                    Err(msg) => Err(Exception::throw_message(&ctx, &msg)),
                }
            })
            .expect("native fn");
            ctx.globals().set("__call", f).expect("set __call");
            ctx.eval::<(), _>(PRELUDE).expect("prelude");
        });
        ctx
    }

    /// Discard all JS bindings (apps and sessions stay open).
    pub fn reset(&mut self) {
        self.ctx = Self::make_context(&self.rt, &self.shared);
    }

    pub fn run(&mut self, code: &str) -> Output {
        self.deadline.store(self.epoch.elapsed().as_millis() as u64 + CALL_TIMEOUT.as_millis() as u64, Ordering::Relaxed);
        self.shared.borrow_mut().out.clear();
        let mut is_error = false;
        let mut tail = None;
        let code = top_level_vars(code);
        self.ctx.with(|ctx| {
            let result = ctx.eval_promise(code).and_then(|p| p.finish::<Value>());
            match result {
                Ok(v) => {
                    let inner: Value = v.as_object().and_then(|o| o.get("value").ok()).unwrap_or(v);
                    if !inner.is_undefined() {
                        tail = Some(match inner.as_string() {
                            Some(s) => s.to_string().unwrap_or_default(),
                            None => ctx
                                .json_stringify(inner)
                                .ok()
                                .flatten()
                                .and_then(|s| s.to_string().ok())
                                .unwrap_or_else(|| "[unserializable value]".into()),
                        });
                    }
                }
                Err(e) => {
                    is_error = true;
                    tail = Some(describe_error(&ctx, e));
                }
            }
        });
        let mut items = std::mem::take(&mut self.shared.borrow_mut().out);
        // A trailing `tab.getState()` returns the text it already printed; don't print it twice.
        if let Some(t) = tail.filter(|t| !matches!(items.last(), Some(Item::Text(l)) if l == t)) {
            items.push(Item::Text(t));
        }
        cap_output(&mut items);
        if !self.docs_sent {
            self.docs_sent = true;
            items.insert(0, Item::Text(DOCS.to_string()));
        }
        cursor::hide_after(Duration::from_millis(1200));
        // Drop this call's garbage (snapshot strings, JSON) now, not at some later threshold.
        self.rt.run_gc();
        Output { items, is_error }
    }

    pub fn desktop(&self) -> std::cell::RefMut<'_, Desktop> {
        std::cell::RefMut::map(self.shared.borrow_mut(), |s| &mut s.desktop)
    }
}

/// Keep one call's text output within a model-friendly budget.
const MAX_OUTPUT_CHARS: usize = 100_000;

fn cap_output(items: &mut [Item]) {
    let mut left = MAX_OUTPUT_CHARS;
    for it in items.iter_mut() {
        if let Item::Text(t) = it {
            if t.len() > left {
                let cut = (0..=left.min(t.len())).rev().find(|i| t.is_char_boundary(*i)).unwrap_or(0);
                let total = t.len();
                t.truncate(cut);
                t.push_str(&format!(
                    "\n[output truncated: {} of {total} characters shown. Narrow the request, scroll, or use write() on a slice.]",
                    cut
                ));
            }
            left = left.saturating_sub(t.len());
        }
    }
}

/// Top-level `let`/`const` make permanent global bindings in this persistent session,
/// so declaring the same name in a later call fails ("redeclaration of 'tab'"). Turn
/// them into `var`, which may be redeclared, as a REPL does. Same length, so error
/// columns still match. ponytail: regex literals are detected by the previous token,
/// which misreads the rare `return /re/`; a real tokenizer fixes that if it bites.
fn top_level_vars(code: &str) -> String {
    let b = code.as_bytes();
    let mut out = b.to_vec();
    let (mut i, mut depth, mut prev) = (0, 0usize, b';');
    let mut tmpl: Vec<usize> = Vec::new(); // depth at which each open `${` returns into its template
    let ident = |c: u8| c.is_ascii_alphanumeric() || c == b'_' || c == b'$' || c >= 0x80;
    while i < b.len() {
        let c = b[i];
        let close_tmpl = c == b'}' && tmpl.last() == Some(&depth);
        if c == b'`' || close_tmpl {
            if close_tmpl {
                tmpl.pop();
            }
            i += 1;
            while i < b.len() {
                match b[i] {
                    b'\\' => i += 2,
                    b'`' => {
                        i += 1;
                        break;
                    }
                    b'$' if b.get(i + 1) == Some(&b'{') => {
                        tmpl.push(depth);
                        i += 2;
                        break;
                    }
                    _ => i += 1,
                }
            }
            prev = b'`';
        } else if c == b'\'' || c == b'"' {
            i += 1;
            while i < b.len() && b[i] != c && b[i] != b'\n' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i += 1;
            prev = c;
        } else if c == b'/' && b.get(i + 1) == Some(&b'/') {
            while i < b.len() && b[i] != b'\n' {
                i += 1;
            }
        } else if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = code[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 2);
        } else if c == b'/' && b"(,=:[!&|?{};+-*%<>~^".contains(&prev) {
            let mut class = false;
            i += 1;
            while i < b.len() && b[i] != b'\n' {
                match b[i] {
                    b'\\' => i += 1,
                    b'[' => class = true,
                    b']' => class = false,
                    b'/' if !class => break,
                    _ => {}
                }
                i += 1;
            }
            i += 1;
            prev = b'/';
        } else if ident(c) {
            let start = i;
            while i < b.len() && ident(b[i]) {
                i += 1;
            }
            let word = &b[start..i];
            let next = b.get(i).copied().unwrap_or(b' ');
            if depth == 0
                && prev != b'.'
                && (word == b"let" || word == b"const")
                && (next.is_ascii_whitespace() || next == b'{' || next == b'[')
            {
                out[start..start + 3].copy_from_slice(b"var");
                out[start + 3..i].fill(b' ');
            }
            prev = b'a';
        } else {
            match c {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => depth = depth.saturating_sub(1),
                _ => {}
            }
            if !c.is_ascii_whitespace() {
                prev = c;
            }
            i += 1;
        }
    }
    String::from_utf8(out).unwrap_or_else(|_| code.to_string())
}

fn describe_error(ctx: &Ctx<'_>, e: rquickjs::Error) -> String {
    if let rquickjs::Error::Exception = e {
        let v = ctx.catch();
        if let Some(ex) = v.as_exception() {
            let msg = ex.message().unwrap_or_default();
            if msg == "interrupted" {
                return "Error: execution was cancelled or exceeded the time limit.".into();
            }
            let stack = ex.stack().unwrap_or_default();
            let stack: String =
                stack.lines().filter(|l| l.contains("<eval>") || l.contains("<input>")).take(3).collect::<Vec<_>>().join("\n");
            return if stack.is_empty() { format!("Error: {msg}") } else { format!("Error: {msg}\n{stack}") };
        }
        if let Some(s) = v.as_string() {
            return format!("Error: {}", s.to_string().unwrap_or_default());
        }
        return "Error: (non-Error value thrown)".into();
    }
    if matches!(e, rquickjs::Error::WouldBlock) {
        return "Error: the code awaited a promise that can never resolve (all cua calls are synchronous; no timers or I/O exist).".into();
    }
    let s = e.to_string();
    if s.contains("interrupted") {
        return "Error: execution was cancelled or exceeded the time limit.".into();
    }
    format!("Error: {s}")
}

fn s<'a>(a: &'a J, k: &str) -> &'a str {
    a.get(k).and_then(J::as_str).unwrap_or("")
}

fn pid(a: &J) -> Result<i32, String> {
    a.get("pid").and_then(J::as_i64).map(|p| p as i32).ok_or_else(|| "missing app pid".to_string())
}

fn point(t: &J) -> Result<Point, String> {
    if let Some(id) = t.get("element").and_then(J::as_u64) {
        return Ok(Point::Element(u32::try_from(id).map_err(|_| format!("element ID {id} is out of range"))?));
    }
    match (t.get("x").and_then(J::as_f64), t.get("y").and_then(J::as_f64)) {
        (Some(x), Some(y)) => Ok(Point::Coord(x, y)),
        _ => Err("target must be an element ID or [x, y]".into()),
    }
}

fn modifiers(k: Option<&str>) -> Result<u64, String> {
    let Some(k) = k.filter(|k| !k.is_empty()) else {
        return Ok(0);
    };
    // "cmd+shift" -> parse with a dummy key.
    input::parse_combo(&format!("{k}+a")).map(|(_, f)| f)
}

/// Writes only under the temp folders and THUNDER_WRITE_DIRS, so a prompt injection
/// can't overwrite dotfiles. Symlinks and `..` are resolved before the check.
fn write_file(path: &str, data: &[u8]) -> Result<(), String> {
    use std::path::{Path, PathBuf};
    let p = Path::new(path);
    let (Some(dir), Some(name)) = (p.parent().filter(|_| p.is_absolute()), p.file_name()) else {
        return Err("needs an absolute file path".into());
    };
    let target = std::fs::canonicalize(dir).map_err(|e| e.to_string())?.join(name);
    // An existing file may be a symlink pointing elsewhere; check where it lands.
    let real = if target.symlink_metadata().is_ok() { std::fs::canonicalize(&target).map_err(|e| e.to_string())? } else { target };
    let extra = std::env::var("THUNDER_WRITE_DIRS").unwrap_or_default();
    let roots: Vec<PathBuf> = ["/tmp".into(), std::env::temp_dir()]
        .into_iter()
        .chain(extra.split(':').filter(|d| !d.is_empty()).map(PathBuf::from))
        .filter_map(|r| std::fs::canonicalize(r).ok())
        .collect();
    if !roots.iter().any(|r| real.starts_with(r)) {
        let list: Vec<_> = roots.iter().map(|r| r.display().to_string()).collect();
        return Err(format!("only files under {} can be written; set THUNDER_WRITE_DIRS to allow more folders", list.join(", ")));
    }
    std::fs::write(&real, data).map_err(|e| e.to_string())
}

fn dispatch(sh: &mut Shared, method: &str, a: &J) -> Result<J, String> {
    if let Some(m) = method.strip_prefix("tab.") {
        if m == "show" {
            return dispatch_tab(sh, m, a);
        }
        // Popups and native browser dialogs activate the browser; give the foreground back.
        let front = crate::mac::apps::frontmost_pid();
        let r = dispatch_tab(sh, m, a);
        if let Some(bp) = sh.browser.browser_pid() {
            crate::mac::desktop::keep_front(front, bp);
        }
        return r;
    }
    let d = &mut sh.desktop;
    match method {
        "write" => {
            sh.out.push(Item::Text(s(a, "text").to_string()));
            Ok(J::Null)
        }
        "readFile" => std::fs::read_to_string(s(a, "path")).map(J::String).map_err(|e| format!("readFile {}: {e}", s(a, "path"))),
        "writeFile" => {
            let data = if a["base64"].as_bool() == Some(true) {
                crate::browser::data_url(s(a, "text"))
                    .map(|(b, _)| b)
                    .or_else(|| crate::browser::base64_decode(s(a, "text")))
                    .ok_or("writeFile: data is not valid base64")?
            } else {
                s(a, "text").as_bytes().to_vec()
            };
            write_file(s(a, "path"), &data).map(|_| J::Null).map_err(|e| format!("writeFile {}: {e}", s(a, "path")))
        }
        "help" => {
            sh.out.push(Item::Text(DOCS.to_string()));
            Ok(J::Null)
        }
        "sleep" => {
            let ms = a.get("ms").and_then(J::as_f64).unwrap_or(0.0).clamp(0.0, 30_000.0);
            std::thread::sleep(Duration::from_millis(ms as u64));
            Ok(J::Null)
        }
        "listApps" => Ok(serde_json::to_value(d.list_apps()).unwrap()),
        "getState" => {
            let apps = d.list_apps();
            let wins = d.windows(None);
            let mut text = String::from("Running apps (frontmost first):\n");
            for a in &apps {
                text.push_str(&format!(
                    "- {} ({}){}\n",
                    a.name,
                    a.bundle_id.as_deref().unwrap_or("-"),
                    if a.active { " [frontmost]" } else { "" }
                ));
            }
            text.push_str("Windows:\n");
            for w in wins.iter().take(40) {
                text.push_str(&format!("- {}: \"{}\" {:?}\n", w.app, w.title, w.bounds.map(|v| v as i64)));
            }
            sh.out.push(Item::Text(text));
            Ok(J::Null)
        }
        "getApp" => {
            let pid = d.get_app(s(a, "query"))?;
            let name = d.app_name(pid);
            if a.get("emit").and_then(J::as_bool).unwrap_or(true) {
                let text = d.state(pid, StateOpts { full: true })?;
                sh.out.push(Item::Text(text));
            }
            Ok(json!({"pid": pid, "name": name}))
        }
        "state" => {
            let pid = pid(a)?;
            let window = a.get("window").filter(|w| !w.is_null());
            if let Some(w) = window {
                d.choose_window(pid, w.as_u64().map(|n| n.to_string()).unwrap_or_else(|| w.as_str().unwrap_or("").to_string()))?;
            }
            let text = d.state(pid, StateOpts { full: a.get("full").and_then(J::as_bool).unwrap_or(false) || window.is_some() })?;
            if a.get("emit").and_then(J::as_bool).unwrap_or(true) {
                sh.out.push(Item::Text(text.clone()));
            }
            Ok(J::String(text))
        }
        "screenshot" => {
            let pid = pid(a)?;
            let shot = d.screenshot(pid, a.get("maxEdge").and_then(J::as_u64).map(|v| v as usize))?;
            let meta = json!({"width": shot.width, "height": shot.height, "scale": shot.scale});
            sh.out.push(Item::Image { data: shot.jpeg, mime: "image/jpeg" });
            Ok(meta)
        }
        "click" => {
            let pid = pid(a)?;
            let button = match s(a, "button") {
                "right" => Button::Right,
                "middle" => Button::Middle,
                _ => Button::Left,
            };
            let count = a.get("count").and_then(J::as_u64).unwrap_or(1).clamp(1, 3) as u32;
            let flags = modifiers(a.get("key").and_then(J::as_str))?;
            let hold = Duration::from_millis(a.get("durationMs").and_then(J::as_u64).unwrap_or(50).min(30_000));
            d.click(pid, point(&a["target"])?, button, count, flags, hold)?;
            Ok(J::Null)
        }
        "drag" => {
            d.drag(pid(a)?, point(&a["from"])?, point(&a["to"])?)?;
            Ok(J::Null)
        }
        "open" => d.open_file(pid(a)?, s(a, "path")).map(|_| J::Null),
        "scroll" => {
            let pages = a.get("pages").and_then(J::as_f64).unwrap_or(1.0).clamp(0.1, 50.0);
            d.scroll(pid(a)?, point(&a["target"])?, s(a, "direction"), pages)?;
            Ok(J::Null)
        }
        "setValue" => {
            d.set_value(pid(a)?, id(a)?, s(a, "value"), a.get("submit").and_then(J::as_bool).unwrap_or(false))?;
            Ok(J::Null)
        }
        "selectText" => {
            d.select_text(pid(a)?, id(a)?, s(a, "text"), a.get("prefix").and_then(J::as_str), a.get("suffix").and_then(J::as_str))?;
            Ok(J::Null)
        }
        "secondaryAction" => {
            d.secondary_action(pid(a)?, id(a)?, s(a, "action"))?;
            Ok(J::Null)
        }
        "pressKey" => {
            let hold = Duration::from_millis(a.get("durationMs").and_then(J::as_u64).unwrap_or(30).min(30_000));
            d.press_key(pid(a)?, s(a, "key"), hold)?;
            Ok(J::Null)
        }
        "typeText" => {
            d.type_text(pid(a)?, s(a, "text"))?;
            Ok(J::Null)
        }
        "paste" => {
            d.paste(pid(a)?, s(a, "text"))?;
            Ok(J::Null)
        }
        "windows" => match a.get("pid").and_then(J::as_i64) {
            Some(p) => d.app_windows(p as i32),
            None => Ok(serde_json::to_value(d.windows(None)).unwrap()),
        },
        m => Err(format!("unknown method {m}")),
    }
}

fn id(a: &J) -> Result<u32, String> {
    a.get("id").and_then(J::as_u64).and_then(|v| u32::try_from(v).ok()).ok_or_else(|| "missing or invalid element id".to_string())
}

/// Wait for a browser download to finish. If the browser stops at its own Save
/// panel ("ask where to save"), confirm it with the suggested name and folder,
/// then give back the tab and app the user had in front.
fn finish_download(sh: &mut Shared, tab: i64, id: i64, timeout: Duration, before: (Option<i64>, Option<i32>)) -> Result<J, String> {
    let deadline = Instant::now() + timeout;
    let started = Instant::now();
    let mut confirmed_at: Option<Instant> = None;
    loop {
        let st = sh.browser.download_status(id)?;
        match st["state"].as_str() {
            Some("complete") => break,
            Some("interrupted") => return Err(format!("Download failed: {}", st["error"].as_str().unwrap_or("interrupted"))),
            _ => {}
        }
        let waiting_for_name = st["path"].as_str().is_none_or(str::is_empty);
        if std::env::var_os("THUNDER_DEBUG").is_some() {
            eprintln!(
                "[download] {:>5} ms state={} bytes={} named={}",
                started.elapsed().as_millis(),
                st["state"],
                st["bytes"],
                !waiting_for_name
            );
        }
        // The Save panel is confirmed through accessibility; without it, waiting is pointless.
        if waiting_for_name && started.elapsed() > Duration::from_millis(500) && !crate::mac::desktop::permissions().0 {
            return Err("The browser is waiting for a Save location, which needs Accessibility permission to answer. \
                 Grant it to the app that launched this server (System Settings > Privacy & Security > Accessibility), \
                 or turn off \"Ask where to save each file\" in the browser's download settings. \
                 To save data you already have, use writeFile(\"/tmp/name.png\", base64, \"base64\")."
                .into());
        }
        if waiting_for_name
            && started.elapsed() > Duration::from_millis(150)
            && confirmed_at.is_none_or(|t| t.elapsed() > Duration::from_millis(1500))
            && let Some(pid) = sh.browser.browser_pid()
            && sh.desktop.confirm_save_panel(pid).unwrap_or(false)
        {
            confirmed_at = Some(Instant::now());
        }
        if Instant::now() > deadline {
            let hint = if waiting_for_name { " The browser is waiting for a Save location." } else { "" };
            return Err(format!("Download not finished ({}/{} bytes).{hint}", st["bytes"], st["total"]));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let st = sh.browser.download_status(id)?;
    // A Save panel makes the browser show the tab (and itself); undo that.
    if confirmed_at.is_some() {
        if let Some(prev) = before.0
            && prev != tab
        {
            sh.browser.restore_tab(prev);
        }
        if let (Some(prev), Some(bp)) = (before.1, sh.browser.browser_pid())
            && prev != bp
            && crate::mac::apps::frontmost_pid() == Some(bp)
        {
            crate::mac::focus::set_front(prev);
        }
    }
    Ok(json!({"path": st["path"], "bytes": st["bytes"], "url": st["url"], "mime": st["mime"]}))
}

fn tab_target(t: &J) -> Result<crate::browser::Target, String> {
    Ok(match point(t)? {
        Point::Element(i) => crate::browser::Target::Element(i),
        Point::Coord(x, y) => crate::browser::Target::Coord(x, y),
    })
}

fn dispatch_tab(sh: &mut Shared, m: &str, a: &J) -> Result<J, String> {
    let b = &mut sh.browser;
    let tab = || a.get("tab").and_then(J::as_i64).ok_or_else(|| "missing tab id".to_string());
    let emit_state = |sh: &mut Shared, tab: i64| -> Result<(), String> {
        if a.get("emit").and_then(J::as_bool).unwrap_or(true) {
            let t = sh.browser.state(tab, true)?;
            sh.out.push(Item::Text(t));
        }
        Ok(())
    };
    match m {
        "list" => b.list_tabs(),
        "get" => {
            let tabs = b.list_tabs()?;
            let arr = tabs.as_array().cloned().unwrap_or_default();
            let found = if let Some(id) = a.get("id").and_then(J::as_i64) {
                arr.into_iter().find(|t| t["id"].as_i64() == Some(id))
            } else {
                let q = a.get("text").or(a.get("url")).or(a.get("title")).and_then(J::as_str).unwrap_or("").to_lowercase();
                arr.into_iter().find(|t| {
                    t["url"].as_str().unwrap_or("").to_lowercase().contains(&q)
                        || t["title"].as_str().unwrap_or("").to_lowercase().contains(&q)
                })
            };
            let t = found.ok_or("No tab matches. Use cua.listTabs() to see open tabs, or cua.createTab(url).")?;
            emit_state(sh, t["id"].as_i64().unwrap_or(0))?;
            Ok(t)
        }
        "create" => {
            let t = b.create_tab(s(a, "url"))?;
            emit_state(sh, t["id"].as_i64().unwrap_or(0))?;
            Ok(t)
        }
        "state" => {
            let t = b.state(tab()?, a.get("full").and_then(J::as_bool).unwrap_or(false))?;
            if a.get("emit").and_then(J::as_bool).unwrap_or(true) {
                sh.out.push(Item::Text(t.clone()));
            }
            Ok(J::String(t))
        }
        "click" => {
            let mods = modifiers(a.get("key").and_then(J::as_str))?;
            // mac flags -> CDP modifier bits (Alt=1, Ctrl=2, Meta=4, Shift=8)
            let cdp = (if mods & input::OPTION != 0 { 1 } else { 0 })
                | (if mods & input::CONTROL != 0 { 2 } else { 0 })
                | (if mods & input::COMMAND != 0 { 4 } else { 0 })
                | (if mods & input::SHIFT != 0 { 8 } else { 0 });
            let button = match s(a, "button") {
                "right" => "right",
                "middle" => "middle",
                _ => "left",
            };
            b.click(tab()?, tab_target(&a["target"])?, button, a.get("count").and_then(J::as_u64).unwrap_or(1).clamp(1, 3) as u32, cdp)?;
            Ok(J::Null)
        }
        "type" => b.type_text(tab()?, s(a, "text")).map(|_| J::Null),
        "fill" => b.fill(tab()?, id(a)?, s(a, "value")).map(|_| J::Null),
        "select" => b.select_option(tab()?, id(a)?, s(a, "option")).map(J::String),
        "key" => b.press_key(tab()?, s(a, "key")).map(|_| J::Null),
        "scroll" => {
            let t = match a.get("target") {
                Some(t) if !t.is_null() => Some(tab_target(t)?),
                _ => None,
            };
            b.scroll(tab()?, t, s(a, "direction"), a.get("pages").and_then(J::as_f64).unwrap_or(1.0)).map(|_| J::Null)
        }
        "goto" => b.goto(tab()?, s(a, "url")).map(|_| J::Null),
        "history" => b.history(tab()?, s(a, "js")).map(|_| J::Null),
        "eval" => b.evaluate(tab()?, s(a, "code")),
        "screenshot" => {
            let clip = match (a.get("element").and_then(J::as_u64), a.get("clip").filter(|c| c.is_object())) {
                (Some(id), _) => Some(crate::browser::Clip::Element(id as u32)),
                (None, Some(c)) => Some(crate::browser::Clip::Rect(
                    c["x"].as_f64().unwrap_or(0.0),
                    c["y"].as_f64().unwrap_or(0.0),
                    c["width"].as_f64().unwrap_or(0.0),
                    c["height"].as_f64().unwrap_or(0.0),
                )),
                _ => None,
            };
            let (data, rect) = b.screenshot(tab()?, clip)?;
            sh.out.push(Item::Image { data, mime: "image/jpeg" });
            Ok(rect)
        }
        "drag" => {
            let steps = a.get("steps").and_then(J::as_u64).unwrap_or(10).clamp(1, 100) as u32;
            b.drag(tab()?, tab_target(&a["from"])?, tab_target(&a["to"])?, steps).map(|_| J::Null)
        }
        "setFiles" => {
            let paths: Vec<String> =
                a["paths"].as_array().map(|v| v.iter().filter_map(|p| p.as_str().map(str::to_string)).collect()).unwrap_or_default();
            if paths.is_empty() {
                return Err("setFiles needs at least one file path".into());
            }
            b.set_files(tab()?, id(a)?, &paths).map(|names| json!(names))
        }
        "download" => {
            let tab = tab()?;
            let timeout = Duration::from_millis(a["timeoutMs"].as_u64().unwrap_or(60_000));
            let dir = match a.get("dir").and_then(J::as_str) {
                Some(d) => std::path::PathBuf::from(d),
                None => std::path::PathBuf::from(std::env::var("HOME").unwrap_or_default()).join("Downloads"),
            };
            if !dir.is_dir() {
                return Err(format!("Download folder {} does not exist.", dir.display()));
            }
            // Fast path: fetch inside the page. Fallback: the browser's download manager.
            let (url, suggested) = b.link_target(tab, &a["target"])?;
            match b.fetch_download(tab, &url, &suggested, &dir) {
                Ok(v) => Ok(v),
                Err(e) => {
                    if std::env::var_os("THUNDER_DEBUG").is_some() {
                        eprintln!("[download] in-page fetch failed ({e}); using the download manager");
                    }
                    let before = (b.active_tab(tab), crate::mac::apps::frontmost_pid());
                    let id = b.start_download(tab, &a["target"])?;
                    finish_download(sh, tab, id, timeout, before)
                }
            }
        }
        "waitDownload" => {
            let tab = tab()?;
            let timeout = Duration::from_millis(a["timeoutMs"].as_u64().unwrap_or(30_000));
            let deadline = Instant::now() + timeout;
            let id = loop {
                if let Some(id) = sh.browser.find_download()? {
                    break id;
                }
                if Instant::now() > deadline {
                    return Err("No download started. For a link, tab.download(id) starts and saves it directly.".into());
                }
                std::thread::sleep(Duration::from_millis(40));
            };
            finish_download(sh, tab, id, deadline.saturating_duration_since(Instant::now()), (None, None))
        }
        "cdp" => b.raw_cdp(tab()?, s(a, "method"), a.get("params").cloned().unwrap_or(json!({}))),
        "dialog" => b.handle_dialog(tab()?, a["accept"].as_bool().unwrap_or(true), a["text"].as_str()).map(|_| J::Null),
        "show" => b.show(tab()?).map(|_| J::Null),
        "close" => b.close(tab()?).map(|_| J::Null),
        m => Err(format!("unknown tab method {m}")),
    }
}

#[cfg(test)]
mod tests {
    use super::top_level_vars as t;

    #[test]
    fn top_level_let_const_become_var() {
        assert_eq!(t("const tab = cua.getTab(1); let {a, b} = x"), "var   tab = cua.getTab(1); var {a, b} = x");
        assert_eq!(t("for (let i of xs) { const y = i }"), "for (let i of xs) { const y = i }");
        assert_eq!(t("f(() => { let a = 1 }); let b"), "f(() => { let a = 1 }); var b");
        assert_eq!(t("'const x'; `a ${ {b:1}.b } const c`; const d"), "'const x'; `a ${ {b:1}.b } const c`; var   d");
        assert_eq!(
            t("// let a\n/* const b */ x = /[/]let c/; letter = constant; o.let"),
            "// let a\n/* const b */ x = /[/]let c/; letter = constant; o.let"
        );
        assert_eq!(t("const 名 = 1"), "var   名 = 1");
    }

    use super::{Item, Output, Repl};
    use serde_json::json;

    fn texts(o: &Output) -> Vec<&str> {
        o.items.iter().filter_map(|i| if let Item::Text(t) = i { Some(t.as_str()) } else { None }).collect()
    }

    /// A session past its one-time docs message.
    fn repl() -> Repl {
        let mut r = Repl::new(Default::default());
        let first = r.run("1");
        assert_eq!(texts(&first), vec![super::DOCS, "1"], "docs come once, first");
        r
    }

    #[test]
    fn session_values_and_output() {
        let mut r = repl();
        assert_eq!(texts(&r.run("1 + 1")), vec!["2"]);
        assert_eq!(texts(&r.run("'hi'")), vec!["hi"]);
        assert_eq!(texts(&r.run("({a: [1, null]})")), vec![r#"{"a":[1,null]}"#]);
        assert!(texts(&r.run("undefined")).is_empty());
        assert_eq!(texts(&r.run("console.log('a', {b: 1}); write(2); 3")), vec!["a {\n  \"b\": 1\n}", "2", "3"]);
        assert_eq!(texts(&r.run("await Promise.resolve(6)")), vec!["6"]);
    }

    #[test]
    fn read_file_and_require_fs() {
        let mut r = repl();
        let p = std::env::temp_dir().join("thunder_readfile_test.txt");
        std::fs::write(&p, "héllo").unwrap();
        let p = p.display();
        assert_eq!(texts(&r.run(&format!("readFile('{p}')"))), vec!["héllo"]);
        assert_eq!(texts(&r.run(&format!("require('fs').readFileSync('{p}', 'utf8')"))), vec!["héllo"]);
        assert!(r.run("readFile('/nonexistent/x')").is_error);
        let w = std::env::temp_dir().join("thunder_writefile_test.json");
        let w = w.display();
        assert!(!r.run(&format!("require('fs').writeFileSync('{w}', {{a: 1}})")).is_error);
        assert_eq!(texts(&r.run(&format!("readFile('{w}')"))), vec![r#"{"a":1}"#]);
        assert!(!r.run(&format!("writeFile('{w}', 'é')")).is_error);
        assert_eq!(texts(&r.run(&format!("readFile('{w}')"))), vec!["é"]);
        assert!(!r.run(&format!("writeFile('{w}', 'aGk=', 'base64')")).is_error);
        assert_eq!(texts(&r.run(&format!("readFile('{w}')"))), vec!["hi"]);
        assert!(!r.run(&format!("require('fs').writeFileSync('{w}', 'data:text/plain;base64,b2s=', {{encoding: 'base64'}})")).is_error);
        assert_eq!(texts(&r.run(&format!("readFile('{w}')"))), vec!["ok"]);
        assert!(r.run(&format!("writeFile('{w}', '%%%', 'base64')")).is_error);
        assert!(r.run("writeFile('/nonexistent/x', 'y')").is_error);
        // Outside the allowed folders, including via `..` and symlinks.
        let home = std::env::var("HOME").unwrap();
        let tmp = std::env::temp_dir();
        assert!(r.run(&format!("writeFile('{home}/thunder_should_not_exist', 'y')")).is_error);
        assert!(r.run(&format!("writeFile('{}/../../thunder_should_not_exist', 'y')", tmp.display())).is_error);
        let link = tmp.join("thunder_writefile_link");
        let _ = std::fs::remove_file(&link);
        std::os::unix::fs::symlink(format!("{home}/thunder_should_not_exist"), &link).unwrap();
        assert!(r.run(&format!("writeFile('{}', 'y')", link.display())).is_error);
        assert!(!std::path::Path::new(&format!("{home}/thunder_should_not_exist")).exists());
        // Unshimmed fs methods name themselves instead of "not a function".
        let e = r.run("require('fs').appendFileSync('/tmp/x', 'y')");
        assert!(e.is_error && texts(&e).concat().contains("fs.appendFileSync is not available"), "{:?}", texts(&e));
        assert!(r.run("require('child_process')").is_error);
        // A trailing value equal to the last printed text is not printed twice.
        assert_eq!(texts(&r.run("write('x'); 'x'")), vec!["x"]);
    }

    #[test]
    fn session_state_persists_and_redeclares() {
        let mut r = repl();
        r.run("const x = 41; function inc(v) { return v + 1 }");
        assert_eq!(texts(&r.run("inc(x)")), vec!["42"]);
        let o = r.run("const x = 'again'; x");
        assert!(!o.is_error, "{:?}", texts(&o));
        assert_eq!(texts(&o), vec!["again"]);
        r.reset();
        let o = r.run("typeof x");
        assert_eq!(texts(&o), vec!["undefined"], "reset drops bindings");
    }

    #[test]
    fn session_errors() {
        let mut r = repl();
        let o = r.run("throw new Error('boom')");
        assert!(o.is_error);
        assert!(texts(&o)[0].starts_with("Error: boom"), "{:?}", texts(&o));
        let o = r.run("throw 'plain'");
        assert!(o.is_error && texts(&o) == vec!["Error: plain"]);
        let o = r.run("cua.getApp('x').click('nope')");
        assert!(o.is_error);
        let o = r.run("new App()");
        assert!(o.is_error, "App is not a global");
        let o = r.run("await new Promise(() => {})");
        assert!(o.is_error && texts(&o)[0].contains("never resolve"), "{:?}", texts(&o));
        let o = r.run("syntax error here");
        assert!(o.is_error);
        assert_eq!(texts(&r.run("'still alive'")), vec!["still alive"]);
    }

    #[test]
    fn output_is_capped() {
        let mut r = repl();
        let o = r.run("'x'.repeat(150000)");
        let t = texts(&o)[0];
        assert!(t.starts_with(&"x".repeat(100_000)) && t.contains("[output truncated: 100000 of 150000"), "{}", &t[t.len() - 120..]);
        let mut items = vec![Item::Text("é".repeat(60_000)), Item::Text("y".repeat(10))];
        super::cap_output(&mut items);
        let Item::Text(a) = &items[0] else { panic!() };
        assert!(a.contains("truncated"));
        let Item::Text(b) = &items[1] else { panic!() };
        assert!(b.contains("truncated: 0 of 10"), "{b}");
    }

    #[test]
    fn argument_helpers() {
        use crate::mac::desktop::Point;
        use crate::mac::input::{COMMAND, SHIFT};
        assert!(matches!(super::point(&json!({"element": 3})), Ok(Point::Element(3))));
        assert!(matches!(super::point(&json!({"x": 1, "y": 2.5})), Ok(Point::Coord(x, y)) if x == 1.0 && y == 2.5));
        assert!(super::point(&json!({"element": 1u64 << 40})).err().unwrap().contains("out of range"));
        assert!(super::point(&json!({"x": 1})).is_err());
        assert_eq!(super::modifiers(None).unwrap(), 0);
        assert_eq!(super::modifiers(Some("")).unwrap(), 0);
        assert_eq!(super::modifiers(Some("cmd+shift")).unwrap(), COMMAND | SHIFT);
        assert!(super::modifiers(Some("hyper")).is_err());
        assert_eq!(super::pid(&json!({"pid": 7})).unwrap(), 7);
        assert!(super::pid(&json!({})).is_err());
        assert_eq!(super::s(&json!({"k": "v"}), "k"), "v");
        assert_eq!(super::s(&json!({}), "k"), "");
    }

    #[test]
    fn top_level_vars_edge_cases() {
        // Same length, so error columns still line up.
        for src in ["const a=1", "let\n[a]=b", "x; const{a}=o", "`${`${1}`}` ; let z"] {
            assert_eq!(t(src).len(), src.len(), "{src}");
        }
        assert_eq!(t("let\n[a]=b"), "var\n[a]=b");
        assert_eq!(t("if (x) { let y }"), "if (x) { let y }");
        assert_eq!(t("constant = 1; letx = 2"), "constant = 1; letx = 2");
        assert_eq!(t("a = \"let b\"; const c"), "a = \"let b\"; var   c");
        assert_eq!(t("x = 4 / 2; const y = 1 / 2"), "x = 4 / 2; var   y = 1 / 2");
    }
}
