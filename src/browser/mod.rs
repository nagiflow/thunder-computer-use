//! Background browser tabs over CDP, through the Thunder extension.
//! Tabs are never activated: input goes through `Input.dispatch*` with focus
//! emulation on, so the user keeps using whatever tab they are on.

pub mod host;

use crate::tree::{self, Line};
use serde_json::{Value as J, json};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::{Duration, Instant};

pub type Result<T> = std::result::Result<T, String>;

const PAGE_JS_SRC: &str = include_str!("page.js");

/// The page helper, tagged with a hash of its source so a new build replaces
/// an older helper still living in an open page.
fn page_js() -> &'static (String, String) {
    static P: std::sync::OnceLock<(String, String)> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let mut h: u64 = 0xcbf29ce484222325;
        for b in PAGE_JS_SRC.bytes() {
            h = (h ^ b as u64).wrapping_mul(0x100000001b3);
        }
        let v = format!("{h:016x}");
        (PAGE_JS_SRC.replace("__THUNDER_V__", &v), v)
    })
}
/// DOM quiet time that counts as settled, once requests, timers and navigations are done.
const QUIET_MS: u64 = 40;

fn quiet_ms() -> u64 {
    static Q: std::sync::OnceLock<u64> = std::sync::OnceLock::new();
    *Q.get_or_init(|| std::env::var("THUNDER_QUIET_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(QUIET_MS))
}

/// Start of the error for commands refused while a JavaScript dialog is open.
const DIALOG_OPEN: &str = "A JavaScript ";

/// The extension reports dialogs as errors: `dialog-opened:` when the command ran and
/// opened one (the command counts as done), `dialog-blocked:` when one was already open.
fn dialog_result(tab: i64, r: Result<J>) -> Result<J> {
    match r {
        Err(e) if e.starts_with("dialog-opened:") => Ok(J::Null),
        Err(e) if e.starts_with("dialog-blocked:") => {
            let d: J = serde_json::from_str(&e["dialog-blocked:".len()..]).unwrap_or(J::Null);
            let kind = d["type"].as_str().unwrap_or("alert");
            let answer = match kind {
                "prompt" => "tab.handleDialog(true, \"reply\") to answer it or tab.handleDialog(false) to cancel",
                "confirm" | "beforeunload" => "tab.handleDialog(true) to accept it or tab.handleDialog(false) to cancel",
                _ => "tab.handleDialog() to dismiss it",
            };
            let default = d["defaultPrompt"].as_str().filter(|s| !s.is_empty()).map(|p| format!(" (default: {p:?})")).unwrap_or_default();
            Err(format!(
                "{DIALOG_OPEN}{kind} dialog is open on tab {tab}: {:?}{default}. The page is paused until it is answered: use {answer}.",
                d["message"].as_str().unwrap_or("")
            ))
        }
        r => r,
    }
}

const NOT_CONNECTED: &str = "No browser connection. Install the bridge with `thunder-cu install-browser`, load the extension from the `extension/` folder (chrome://extensions > Developer mode > Load unpacked), and keep the browser running.";

struct Conn {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
    browser: String,
    browser_pid: i32,
}

#[derive(Default)]
struct TabState {
    last_lines: Option<Vec<Line>>,
    doc: String,
    needs_settle: bool,
    /// A navigation was started from this document: settle waits for a new one.
    expect_new_doc: Option<String>,
}

#[derive(Default)]
pub struct Browser {
    conn: Option<Conn>,
    tabs: HashMap<i64, TabState>,
    next_id: u64,
    /// Wall-clock ms of the last input, for matching downloads it started.
    last_input_ms: u64,
}

pub enum Clip {
    Element(u32),
    /// x, y, width, height in viewport CSS pixels.
    Rect(f64, f64, f64, f64),
}

pub enum Target {
    Element(u32),
    Coord(f64, f64),
}

fn sockets() -> Vec<std::path::PathBuf> {
    let mut v: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(host::socket_dir())
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_name().to_string_lossy().ends_with(".sock"))
                .map(|e| (e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH), e.path()))
                .collect()
        })
        .unwrap_or_default();
    v.sort_by_key(|x| std::cmp::Reverse(x.0));
    v.into_iter().map(|x| x.1).collect()
}

impl Browser {
    fn connect(&mut self) -> Result<&mut Conn> {
        if self.conn.is_none() {
            let want = std::env::var("THUNDER_BROWSER").ok().map(|s| s.to_lowercase());
            // An explicit bridge socket wins (several profiles of one browser look alike).
            let paths = match std::env::var("THUNDER_BROWSER_SOCKET") {
                Ok(p) => vec![std::path::PathBuf::from(p)],
                Err(_) => sockets(),
            };
            for path in paths {
                let Ok(s) = UnixStream::connect(&path) else {
                    let _ = std::fs::remove_file(&path); // stale
                    continue;
                };
                let _ = s.set_read_timeout(Some(Duration::from_secs(60)));
                let mut c = Conn {
                    reader: BufReader::new(s.try_clone().map_err(|e| e.to_string())?),
                    writer: s,
                    browser: String::new(),
                    browser_pid: 0,
                };
                if let Ok(info) = raw_call(&mut c, 0, "info", J::Null) {
                    c.browser = info["browser"].as_str().unwrap_or("").to_string();
                    c.browser_pid = info["browserPid"].as_i64().unwrap_or(0) as i32;
                }
                if want.as_ref().is_some_and(|w| !c.browser.to_lowercase().contains(w)) {
                    continue;
                }
                self.conn = Some(c);
                break;
            }
        }
        self.conn.as_mut().ok_or_else(|| NOT_CONNECTED.to_string())
    }

    fn call(&mut self, method: &str, params: J) -> Result<J> {
        self.next_id += 1;
        let id = self.next_id;
        let c = self.connect()?;
        match raw_call(c, id, method, params.clone()) {
            Ok(v) => Ok(v),
            Err(e) if e.starts_with("io:") => {
                // Host went away (browser restarted): reconnect once.
                self.conn = None;
                let c = self.connect()?;
                raw_call(c, id, method, params).map_err(|e| e.trim_start_matches("io:").to_string())
            }
            Err(e) => Err(e),
        }
    }

    fn cdp(&mut self, tab: i64, method: &str, params: J) -> Result<J> {
        let t = Instant::now();
        let what = if method == "Runtime.evaluate" {
            params["expression"]
                .as_str()
                .map(|e| e.chars().rev().take(40).collect::<String>().chars().rev().collect::<String>())
                .unwrap_or_default()
        } else {
            String::new()
        };
        let r = dialog_result(tab, self.call("cdp", json!({"tabId": tab, "method": method, "params": params})));
        if std::env::var_os("THUNDER_DEBUG").is_some() {
            eprintln!("[cdp] {:>6.1} ms {method} {what}", t.elapsed().as_secs_f64() * 1000.0);
        }
        r
    }

    /// Evaluate `expr` in the page with the helper script available.
    fn eval(&mut self, tab: i64, expr: &str) -> Result<J> {
        let run = |b: &mut Browser, src: String| -> Result<std::result::Result<J, String>> {
            let r = b.cdp(
                tab,
                "Runtime.evaluate",
                json!({"expression": src, "returnByValue": true, "awaitPromise": true, "userGesture": true}),
            )?;
            if let Some(ex) = r.get("exceptionDetails") {
                let msg = ex
                    .pointer("/exception/description")
                    .and_then(J::as_str)
                    .or_else(|| ex.get("text").and_then(J::as_str))
                    .unwrap_or("evaluation failed");
                return Ok(Err(msg.lines().next().unwrap_or(msg).to_string()));
            }
            Ok(Ok(r.pointer("/result/value").cloned().unwrap_or(J::Null)))
        };
        let (js, v) = page_js();
        match run(
            self,
            format!("(()=>{{if(!window.__thunder||window.__thunder.v!==\"{v}\")throw new Error(\"__thunder missing\");return {expr}}})()"),
        )? {
            Ok(v) => Ok(v),
            // New document (or older helper): inject the helper and retry.
            Err(e) if e.contains("__thunder") => run(self, format!("{js};(()=>{{return {expr}}})()"))?.map_err(|e| strip_error(&e)),
            Err(e) => Err(strip_error(&e)),
        }
    }

    pub fn list_tabs(&mut self) -> Result<J> {
        self.call("listTabs", J::Null)
    }

    pub fn create_tab(&mut self, url: &str) -> Result<J> {
        // Open blank, then navigate: navigating is what settle can reliably wait on.
        let t = self.call("createTab", json!({"url": "about:blank"}))?;
        let id = t["id"].as_i64().ok_or("createTab returned no id")?;
        if !url.is_empty() && url != "about:blank" {
            self.goto(id, url)?;
        }
        self.call("getTab", json!({"tabId": id}))
    }

    /// Wait for the page to settle after input, in as few round trips as possible:
    /// the page itself reports pending requests, short timers, navigations and the
    /// time since the last DOM change. With `snapshot`, the settled poll also returns
    /// the snapshot, so a state read is usually one round trip.
    fn settle(&mut self, tab: i64, cap: Duration, snapshot: bool) -> Result<Option<J>> {
        let st = self.tabs.entry(tab).or_default();
        let needs = std::mem::take(&mut st.needs_settle);
        let old_doc = st.expect_new_doc.take();
        let snap_arg = if snapshot { "{maxLines:400}" } else { "null" };
        if !needs {
            return if snapshot { self.eval(tab, &format!("__thunder.snapshot({snap_arg})")).map(Some) } else { Ok(None) };
        }
        let old = old_doc.map(J::String).unwrap_or(J::Null);
        let start = Instant::now();
        while start.elapsed() < cap {
            let elapsed = start.elapsed().as_millis();
            // Pages that never stop mutating (tickers, carousels) are accepted after 1.5 s.
            let quiet = if elapsed > 1500 { 0 } else { quiet_ms() };
            match self.eval(tab, &format!("__thunder.poll({quiet},{elapsed},{old},{snap_arg})")) {
                Ok(v) if v["done"].as_bool() == Some(true) => return Ok(v.get("snap").cloned()),
                Ok(v) => {
                    if std::env::var_os("THUNDER_DEBUG").is_some() {
                        eprintln!("[settle] {elapsed} ms waiting: {}", v["why"]);
                    }
                }
                Err(e) if e.starts_with(DIALOG_OPEN) => return Err(e),
                Err(_) => {} // between documents while navigating
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        if snapshot { self.eval(tab, &format!("__thunder.snapshot({snap_arg})")).map(Some) } else { Ok(None) }
    }

    pub fn state(&mut self, tab: i64, full: bool) -> Result<String> {
        let snap = match self.settle(tab, Duration::from_secs(8), true) {
            // A paused page has no state to read; the dialog is the state.
            Err(e) if e.starts_with(DIALOG_OPEN) => return Ok(e),
            r => r?.ok_or("no snapshot")?,
        };
        let doc = snap["doc"].as_str().unwrap_or("").to_string();
        let lines: Vec<Line> = snap["lines"]
            .as_array()
            .map(|a| {
                a.iter()
                    .map(|l| Line {
                        id: l["id"].as_u64().unwrap_or(0) as u32,
                        depth: 0,
                        body: l["body"].as_str().unwrap_or("").to_string(),
                    })
                    .collect()
            })
            .unwrap_or_default();
        let header = format!("Tab {tab}: \"{}\", URL: {}", snap["title"].as_str().unwrap_or(""), snap["url"].as_str().unwrap_or(""));
        let mut footer = String::new();
        let (above, below) = (snap["above"].as_u64().unwrap_or(0), snap["below"].as_u64().unwrap_or(0));
        if above + below > 0 || snap["truncated"].as_bool() == Some(true) {
            footer.push_str(&format!(
                "Scroll {}/{} px; {above} controls above and {below} below not listed.\n",
                snap["scrollY"], snap["scrollMax"]
            ));
        }
        if let Some(f) = snap["focus"].as_u64()
            && let Some(l) = lines.iter().find(|l| l.id as u64 == f)
        {
            footer.push_str(&format!("The focused element is {} {}\n", l.id, l.body));
        }
        if let Some(sel) = snap["selection"].as_str().filter(|s| !s.trim().is_empty()) {
            footer.push_str(&format!("Selected text: ```{sel}```\n"));
        }
        let st = self.tabs.entry(tab).or_default();
        let new_doc = st.doc != doc;
        let text = match (&st.last_lines, full || new_doc) {
            (Some(prev), false) => match tree::diff(prev, &lines) {
                None => format!("No change on {header}\n{footer}"),
                Some(d) if d.len() * 2 > lines.iter().map(|l| l.body.len() + 6).sum::<usize>() => {
                    tree::render_full(&header, &lines, &footer)
                }
                Some(d) => format!("{header}\n{}\n{d}{footer}", tree::DIFF_HEADER),
            },
            _ => tree::render_full(&header, &lines, &footer),
        };
        st.doc = doc;
        st.last_lines = Some(lines);
        Ok(text.trim_end().to_string())
    }

    fn acted(&mut self, tab: i64) {
        self.tabs.entry(tab).or_default().needs_settle = true;
        self.last_input_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    }

    /// Several CDP commands in one bridge round trip, run in order.
    fn cdp_batch(&mut self, tab: i64, commands: Vec<J>) -> Result<J> {
        let t = Instant::now();
        let n = commands.len();
        let r = dialog_result(tab, self.call("cdpBatch", json!({"tabId": tab, "commands": commands})));
        if std::env::var_os("THUNDER_DEBUG").is_some() {
            eprintln!("[cdp] {:>6.1} ms batch of {n}", t.elapsed().as_secs_f64() * 1000.0);
        }
        r
    }

    fn point(&mut self, tab: i64, t: &Target) -> Result<(f64, f64)> {
        let p = match t {
            Target::Element(id) => self.eval(tab, &format!("__thunder.point({id})"))?,
            Target::Coord(x, y) => self.eval(tab, &format!("(__thunder.arm(),__thunder.cursor({x},{y}),{{x:{x},y:{y}}})"))?,
        };
        Ok((p["x"].as_f64().unwrap_or(0.0), p["y"].as_f64().unwrap_or(0.0)))
    }

    pub fn click(&mut self, tab: i64, t: Target, button: &str, count: u32, modifiers: u32) -> Result<()> {
        let (x, y) = self.point(tab, &t)?;
        let mut cmds = vec![json!({"method": "Input.dispatchMouseEvent", "params": {"type": "mouseMoved", "x": x, "y": y}})];
        for i in 1..=count.max(1) {
            for kind in ["mousePressed", "mouseReleased"] {
                cmds.push(json!({"method": "Input.dispatchMouseEvent", "params": {"type": kind, "x": x, "y": y, "button": button, "clickCount": i, "modifiers": modifiers}}));
            }
        }
        self.cdp_batch(tab, cmds)?;
        self.acted(tab);
        Ok(())
    }

    /// insertText in pieces: messages to the browser are capped at 1 MB.
    fn insert_text(&mut self, tab: i64, text: &str) -> Result<()> {
        let chars: Vec<char> = text.chars().collect();
        for chunk in chars.chunks(100_000) {
            self.cdp(tab, "Input.insertText", json!({"text": chunk.iter().collect::<String>()}))?;
        }
        Ok(())
    }

    pub fn type_text(&mut self, tab: i64, text: &str) -> Result<()> {
        self.eval(tab, "__thunder.arm()")?;
        self.insert_text(tab, text)?;
        self.acted(tab);
        Ok(())
    }

    pub fn fill(&mut self, tab: i64, id: u32, value: &str) -> Result<()> {
        self.eval(tab, &format!("__thunder.focus({id},true)"))?;
        if value.is_empty() {
            self.key(tab, "Backspace", 0)?;
        } else {
            self.insert_text(tab, value)?;
        }
        self.acted(tab);
        Ok(())
    }

    pub fn select_option(&mut self, tab: i64, id: u32, option: &str) -> Result<String> {
        let r = self.eval(tab, &format!("__thunder.selectOption({id},{})", J::String(option.into())))?;
        self.acted(tab);
        Ok(r.as_str().unwrap_or("").to_string())
    }

    pub fn press_key(&mut self, tab: i64, combo: &str) -> Result<()> {
        let mut mods = 0u32;
        let parts: Vec<&str> = combo.split('+').map(str::trim).filter(|s| !s.is_empty()).collect();
        let (key, ms) = parts.split_last().ok_or("empty key")?;
        for m in ms {
            mods |= match m.to_lowercase().as_str() {
                "alt" | "option" | "opt" => 1,
                "ctrl" | "control" => 2,
                "cmd" | "command" | "super" | "meta" | "win" => 4,
                "shift" => 8,
                o => return Err(format!("unknown modifier {o:?}")),
            };
        }
        self.eval(tab, "__thunder.arm()")?;
        self.key(tab, key, mods)?;
        self.acted(tab);
        Ok(())
    }

    fn key(&mut self, tab: i64, key: &str, mods: u32) -> Result<()> {
        let (k, code, vk, text) = cdp_key(key)?;
        // macOS editing shortcuts are commands in Chrome, not key handlers.
        let command = if mods == 4 {
            match k.to_lowercase().as_str() {
                "a" => Some("selectAll"),
                "c" => Some("copy"),
                "v" => Some("paste"),
                "x" => Some("cut"),
                "z" => Some("undo"),
                _ => None,
            }
        } else if mods == 12 && k.eq_ignore_ascii_case("z") {
            Some("redo")
        } else {
            None
        };
        let mut down = json!({"type": if text.is_some() && mods & !8 == 0 { "keyDown" } else { "rawKeyDown" }, "key": k, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": mods});
        if mods & !8 == 0
            && let Some(t) = &text
        {
            down["text"] = J::String(if mods & 8 != 0 { t.to_uppercase() } else { t.clone() });
        }
        if let Some(c) = command {
            down["commands"] = json!([c]);
        }
        let up =
            json!({"type": "keyUp", "key": k, "code": code, "windowsVirtualKeyCode": vk, "nativeVirtualKeyCode": vk, "modifiers": mods});
        self.cdp_batch(
            tab,
            vec![json!({"method": "Input.dispatchKeyEvent", "params": down}), json!({"method": "Input.dispatchKeyEvent", "params": up})],
        )?;
        Ok(())
    }

    pub fn scroll(&mut self, tab: i64, t: Option<Target>, direction: &str, pages: f64) -> Result<()> {
        let vp = self.eval(tab, "(__thunder.arm(),{w:innerWidth,h:innerHeight})")?;
        let (w, h) = (vp["w"].as_f64().unwrap_or(800.0), vp["h"].as_f64().unwrap_or(600.0));
        let (x, y) = match t {
            Some(t) => self.point(tab, &t)?,
            None => (w / 2.0, h / 2.0),
        };
        let (dx, dy) = match direction {
            "down" => (0.0, h * 0.85 * pages),
            "up" => (0.0, -h * 0.85 * pages),
            "right" => (w * 0.85 * pages, 0.0),
            "left" => (-w * 0.85 * pages, 0.0),
            d => return Err(format!("unknown direction {d:?}")),
        };
        self.cdp(tab, "Input.dispatchMouseEvent", json!({"type": "mouseWheel", "x": x, "y": y, "deltaX": dx, "deltaY": dy}))?;
        self.acted(tab);
        Ok(())
    }

    pub fn goto(&mut self, tab: i64, url: &str) -> Result<()> {
        let url = normalize_url(url)?;
        let old = self.eval(tab, "__thunder.state()").ok().and_then(|s| s["doc"].as_str().map(str::to_string));
        let r = match self.cdp(tab, "Page.navigate", json!({"url": url})) {
            // The debugger can't attach to browser pages (chrome://, new tab): load the URL with the tabs API.
            Err(e) if e.contains("Cannot access") || e.contains("Cannot attach") => {
                self.call("navigate", json!({"tabId": tab, "url": url})).map_err(|e| {
                    if e.contains("unknown method") {
                        "This tab shows a browser page the extension can't control. Reload the Thunder extension at chrome://extensions to enable navigating away from it, or use cua.createTab(url).".into()
                    } else {
                        e
                    }
                })?;
                json!({})
            }
            r => r?,
        };
        if let Some(e) = r.get("errorText").and_then(J::as_str) {
            return Err(format!("Navigation failed: {e}"));
        }
        self.acted(tab);
        // Same-document navigations (#hash) keep the document; don't wait for a new one.
        if r.get("loaderId").is_some_and(|l| !l.is_null()) {
            self.tabs.entry(tab).or_default().expect_new_doc = old;
        }
        self.settle(tab, Duration::from_secs(15), false)?;
        Ok(())
    }

    /// Answer the open alert/confirm/prompt/beforeunload dialog.
    pub fn handle_dialog(&mut self, tab: i64, accept: bool, prompt_text: Option<&str>) -> Result<()> {
        let mut p = json!({"accept": accept});
        if let Some(t) = prompt_text {
            p["promptText"] = J::String(t.into());
        }
        self.cdp(tab, "Page.handleJavaScriptDialog", p)
            .map_err(|e| if e.contains("No dialog") { format!("No dialog is open on tab {tab}.") } else { e })?;
        self.acted(tab);
        Ok(())
    }

    /// Raw DevTools protocol command on the tab (escape hatch for anything not wrapped).
    pub fn raw_cdp(&mut self, tab: i64, method: &str, params: J) -> Result<J> {
        let r = self.cdp(tab, method, params)?;
        self.acted(tab);
        Ok(r)
    }

    /// Attach local files to a file input (or the input behind a label/button).
    pub fn set_files(&mut self, tab: i64, id: u32, paths: &[String]) -> Result<Vec<String>> {
        let home = std::env::var("HOME").unwrap_or_default();
        let files: Vec<String> = paths
            .iter()
            .map(|p| if let Some(rest) = p.strip_prefix("~/") { format!("{home}/{rest}") } else { p.clone() })
            .map(|p| std::fs::canonicalize(&p).map(|c| c.to_string_lossy().into_owned()).map_err(|e| format!("Cannot read {p}: {e}")))
            .collect::<Result<_>>()?;
        let object_id = self.eval_object(tab, &format!("__thunder.fileInput({id})"))?;
        self.cdp(tab, "DOM.setFileInputFiles", json!({"files": files, "objectId": object_id}))?;
        let _ = self.cdp(tab, "Runtime.releaseObject", json!({"objectId": object_id}));
        self.acted(tab);
        let names = self.eval(tab, &format!("__thunder.fileNames({id})"))?;
        Ok(names.as_array().map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect()).unwrap_or_default())
    }

    /// Start downloading a link (element ID) or URL through the browser's download
    /// manager. Returns the download ID; see `download_status`.
    pub fn start_download(&mut self, tab: i64, target: &J) -> Result<i64> {
        let (url, filename) = match target {
            J::Number(n) => {
                let l = self.eval(tab, &format!("__thunder.link({})", n.as_u64().unwrap_or(u64::MAX)))?;
                (l["url"].as_str().unwrap_or("").to_string(), l["filename"].as_str().unwrap_or("").to_string())
            }
            J::String(u) => (u.clone(), String::new()),
            _ => return Err("download needs an element ID or a URL".into()),
        };
        // A download attribute is only a name; never let it pick a directory.
        let filename = filename.rsplit(['/', '\\']).next().unwrap_or("").trim_start_matches('.').to_string();
        self.acted(tab);
        let r = self.call("download", json!({"url": url, "filename": filename}))?;
        r["id"].as_i64().ok_or_else(|| "the browser did not start the download".into())
    }

    /// Download `url` inside the page (its cookies apply) and write it to `dir`.
    /// Fast and dialog-free; fails on cross-origin files the page may not read.
    pub fn fetch_download(&mut self, tab: i64, url: &str, suggested: &str, dir: &std::path::Path) -> Result<J> {
        const MAX: u64 = 512 << 20;
        const CHUNK: u64 = 8 << 20;
        // A data: URL needs no page (and pages' CSP may block fetching it).
        if let Some((bytes, mime)) = data_url(url) {
            let ext = mime.split('/').nth(1).unwrap_or("bin").split(['+', ';']).next().unwrap_or("bin");
            let name = Some(safe_filename(suggested)).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("download.{ext}"));
            let path = unique_path(dir, &name);
            std::fs::write(&path, &bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
            return Ok(json!({"path": path, "bytes": bytes.len(), "url": "data:", "mime": mime}));
        }
        let meta = self.eval(tab, &format!("__thunder.fetchFile({},{MAX})", J::String(url.into())))?;
        let size = meta["size"].as_u64().unwrap_or(0);
        let mut bytes = Vec::with_capacity(size as usize);
        let mut off = 0;
        while off < size {
            let b64 = self.eval(tab, &format!("__thunder.fileChunk({off},{CHUNK})"))?;
            bytes.extend(base64_decode(b64.as_str().unwrap_or("")).ok_or("bad download data")?);
            off += CHUNK;
        }
        let name =
            [meta["name"].as_str().unwrap_or(""), suggested, url.split(['?', '#']).next().unwrap_or("").rsplit('/').next().unwrap_or("")]
                .into_iter()
                .map(safe_filename)
                .find(|n| !n.is_empty())
                .unwrap_or_else(|| "download".into());
        let path = unique_path(dir, &name);
        std::fs::write(&path, &bytes).map_err(|e| format!("Cannot write {}: {e}", path.display()))?;
        Ok(json!({"path": path, "bytes": bytes.len(), "url": meta["url"], "mime": meta["mime"]}))
    }

    /// The link (or URL) a download target points to, and its suggested file name.
    pub fn link_target(&mut self, tab: i64, target: &J) -> Result<(String, String)> {
        match target {
            J::Number(n) => {
                let l = self.eval(tab, &format!("__thunder.link({})", n.as_u64().unwrap_or(u64::MAX)))?;
                Ok((l["url"].as_str().unwrap_or("").to_string(), l["filename"].as_str().unwrap_or("").to_string()))
            }
            J::String(u) => Ok((u.clone(), String::new())),
            _ => Err("download needs an element ID or a URL".into()),
        }
    }

    pub fn download_status(&mut self, id: i64) -> Result<J> {
        self.call("downloadStatus", json!({"id": id}))
    }

    /// The newest download started since the last input, if any.
    pub fn find_download(&mut self) -> Result<Option<i64>> {
        let since = self.last_input_ms.saturating_sub(2000);
        Ok(self.call("findDownload", json!({"since": since}))?.get("id").and_then(J::as_i64))
    }

    pub fn active_tab(&mut self, tab: i64) -> Option<i64> {
        self.call("activeTab", json!({"tabId": tab})).ok().and_then(|v| v.as_i64())
    }

    pub fn restore_tab(&mut self, tab: i64) {
        let _ = self.call("restoreTab", json!({"tabId": tab}));
    }

    pub fn browser_pid(&mut self) -> Option<i32> {
        self.connect().ok().map(|c| c.browser_pid).filter(|p| *p > 0)
    }

    /// Evaluate `expr` (helper available) and return a remote object ID for its result.
    fn eval_object(&mut self, tab: i64, expr: &str) -> Result<String> {
        self.eval(tab, "0")?; // make sure the helper is injected
        let r = self.cdp(tab, "Runtime.evaluate", json!({"expression": expr, "returnByValue": false}))?;
        if let Some(ex) = r.get("exceptionDetails") {
            let msg = ex.pointer("/exception/description").and_then(J::as_str).unwrap_or("evaluation failed");
            return Err(strip_error(msg.lines().next().unwrap_or(msg)));
        }
        r.pointer("/result/objectId").and_then(J::as_str).map(str::to_string).ok_or_else(|| "no such element".to_string())
    }

    pub fn history(&mut self, tab: i64, js: &str) -> Result<()> {
        self.eval(tab, js)?;
        self.acted(tab);
        Ok(())
    }

    pub fn evaluate(&mut self, tab: i64, code: &str) -> Result<J> {
        let r = self.cdp(
            tab,
            "Runtime.evaluate",
            json!({"expression": code, "returnByValue": true, "awaitPromise": true, "userGesture": true, "replMode": true}),
        )?;
        if let Some(ex) = r.get("exceptionDetails") {
            return Err(ex.pointer("/exception/description").and_then(J::as_str).unwrap_or("evaluation failed").to_string());
        }
        self.acted(tab);
        Ok(r.pointer("/result/value").cloned().unwrap_or(J::Null))
    }

    /// JPEG of the viewport in CSS pixels, so its coordinates work with click([x, y]).
    /// JPEG of the viewport, or of one element or viewport rectangle. Returns the
    /// captured rectangle in viewport CSS pixels, so a point in the image plus its
    /// x/y is a click coordinate.
    pub fn screenshot(&mut self, tab: i64, clip: Option<Clip>) -> Result<(Vec<u8>, J)> {
        self.settle(tab, Duration::from_secs(5), false)?;
        let r = match clip {
            None => self.eval(tab, "({x:0,y:0,width:innerWidth,height:innerHeight})")?,
            Some(Clip::Rect(x, y, w, h)) => json!({"x": x, "y": y, "width": w, "height": h}),
            Some(Clip::Element(id)) => self.eval(
                tab,
                &format!(
                    "(()=>{{const e=__thunder.get({id});e.scrollIntoView({{block:'nearest',inline:'nearest',behavior:'instant'}});\
                     const r=e.getBoundingClientRect();return {{x:r.left,y:r.top,width:r.width,height:r.height}}}})()"
                ),
            )?,
        };
        let m = self.eval(tab, "({x:scrollX,y:scrollY,dpr:devicePixelRatio})")?;
        let dpr = m["dpr"].as_f64().unwrap_or(1.0).max(0.1);
        let f = |k: &str| r[k].as_f64().unwrap_or(0.0);
        if f("width") < 1.0 || f("height") < 1.0 {
            return Err("Nothing to capture: the area is empty.".into());
        }
        let shot = self.cdp(
            tab,
            "Page.captureScreenshot",
            json!({"format": "jpeg", "quality": 80, "clip": {"x": f("x") + m["x"].as_f64().unwrap_or(0.0), "y": f("y") + m["y"].as_f64().unwrap_or(0.0), "width": f("width"), "height": f("height"), "scale": 1.0 / dpr}}),
        )?;
        let data = shot["data"].as_str().ok_or("no screenshot data")?;
        let jpeg = base64_decode(data).ok_or_else(|| "bad screenshot data".to_string())?;
        Ok((jpeg, json!({"x": f("x").round(), "y": f("y").round(), "width": f("width").round(), "height": f("height").round()})))
    }

    /// Press at `from`, move in `steps` to `to`, release: enough for canvases,
    /// sliders and drag-and-drop that listen to pointer events.
    pub fn drag(&mut self, tab: i64, from: Target, to: Target, steps: u32) -> Result<()> {
        let (x0, y0) = self.point(tab, &from)?;
        let (x1, y1) = self.point(tab, &to)?;
        let ev = |kind: &str, x: f64, y: f64, buttons: u32| json!({"method": "Input.dispatchMouseEvent", "params": {"type": kind, "x": x, "y": y, "button": "left", "buttons": buttons, "clickCount": 1}});
        let mut cmds = vec![ev("mouseMoved", x0, y0, 0), ev("mousePressed", x0, y0, 1)];
        for i in 1..=steps {
            let t = f64::from(i) / f64::from(steps);
            cmds.push(ev("mouseMoved", x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, 1));
        }
        cmds.push(ev("mouseReleased", x1, y1, 0));
        self.cdp_batch(tab, cmds)?;
        self.acted(tab);
        Ok(())
    }

    pub fn close(&mut self, tab: i64) -> Result<()> {
        self.tabs.remove(&tab);
        self.call("closeTab", json!({"tabId": tab}))?;
        Ok(())
    }

    pub fn show(&mut self, tab: i64) -> Result<()> {
        self.call("showTab", json!({"tabId": tab}))?;
        Ok(())
    }
}

fn raw_call(c: &mut Conn, id: u64, method: &str, params: J) -> Result<J> {
    writeln!(c.writer, "{}", json!({"id": id, "method": method, "params": params})).map_err(|e| format!("io:{e}"))?;
    loop {
        let mut line = String::new();
        let n = c.reader.read_line(&mut line).map_err(|e| match e.kind() {
            // A slow command is not a dead bridge: keep the connection, don't resend.
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => "Browser command timed out after 60 s.".to_string(),
            _ => format!("io:{e}"),
        })?;
        if n == 0 {
            return Err("io:browser bridge closed".into());
        }
        let Ok(msg) = serde_json::from_str::<J>(&line) else {
            continue;
        };
        if msg.get("id").and_then(J::as_u64) != Some(id) {
            continue; // stale reply from a timed-out request
        }
        if let Some(e) = msg.get("error").filter(|e| !e.is_null()) {
            return Err(e.as_str().map(str::to_string).unwrap_or_else(|| e.to_string()));
        }
        return Ok(msg.get("result").cloned().unwrap_or(J::Null));
    }
}

/// CDP key description: (key, code, windowsVirtualKeyCode, text).
fn cdp_key(name: &str) -> Result<(String, String, u32, Option<String>)> {
    let named = |k: &str, code: &str, vk: u32, text: Option<&str>| Ok((k.to_string(), code.to_string(), vk, text.map(str::to_string)));
    match name.to_lowercase().as_str() {
        "return" | "enter" | "kp_enter" => named("Enter", "Enter", 13, Some("\r")),
        "tab" => named("Tab", "Tab", 9, None),
        "space" => named(" ", "Space", 32, Some(" ")),
        "backspace" | "back_space" => named("Backspace", "Backspace", 8, None),
        "delete" => named("Delete", "Delete", 46, None),
        "escape" | "esc" => named("Escape", "Escape", 27, None),
        "up" => named("ArrowUp", "ArrowUp", 38, None),
        "down" => named("ArrowDown", "ArrowDown", 40, None),
        "left" => named("ArrowLeft", "ArrowLeft", 37, None),
        "right" => named("ArrowRight", "ArrowRight", 39, None),
        "home" => named("Home", "Home", 36, None),
        "end" => named("End", "End", 35, None),
        "page_up" | "pageup" | "prior" => named("PageUp", "PageUp", 33, None),
        "page_down" | "pagedown" | "next" => named("PageDown", "PageDown", 34, None),
        n if n.len() >= 2 && n.starts_with('f') && n[1..].parse::<u32>().is_ok_and(|v| (1..=12).contains(&v)) => {
            let v: u32 = n[1..].parse().unwrap();
            Ok((format!("F{v}"), format!("F{v}"), 111 + v, None))
        }
        _ => {
            let mut cs = name.chars();
            match (cs.next(), cs.next()) {
                (Some(c), None) if c.is_ascii_alphabetic() => {
                    Ok((c.to_string(), format!("Key{}", c.to_ascii_uppercase()), c.to_ascii_uppercase() as u32, Some(c.to_string())))
                }
                (Some(c), None) if c.is_ascii_digit() => Ok((c.to_string(), format!("Digit{c}"), c as u32, Some(c.to_string()))),
                (Some(c), None) => Ok((c.to_string(), String::new(), 0, Some(c.to_string()))),
                _ => Err(format!("unknown key {name:?}")),
            }
        }
    }
}

/// Drop a leading "Error: " from a JS exception message (keep "TypeError: …").
fn strip_error(e: &str) -> String {
    e.strip_prefix("Error: ").unwrap_or(e).to_string()
}

/// A bare file name: no directories, no leading dots, no control characters.
fn safe_filename(n: &str) -> String {
    let n = n.rsplit(['/', '\\']).next().unwrap_or("");
    let n: String = n.chars().filter(|c| !c.is_control() && *c != ':').collect();
    n.trim().trim_start_matches('.').chars().take(200).collect()
}

/// `dir/name`, or `dir/name (2).ext` etc. if it exists.
fn unique_path(dir: &std::path::Path, name: &str) -> std::path::PathBuf {
    let p = dir.join(name);
    if !p.exists() {
        return p;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..).map(|i| dir.join(format!("{stem} ({i}){ext}"))).find(|p| !p.exists()).unwrap()
}

/// The bytes and MIME type of a base64 `data:` URL. ponytail: percent-encoded
/// data: URLs return None and go through the page's fetch instead.
/// Bare hosts get https://. Anything that can't be a host (an app name like
/// "Brave Browser") is refused instead of loading https://brave%20browser/.
fn normalize_url(url: &str) -> Result<String> {
    let url = url.trim();
    if url.contains("://") || url.starts_with("about:") || url.starts_with("data:") {
        return Ok(url.to_string());
    }
    let host = url.split(['/', '?', '#']).next().unwrap_or("");
    if host.is_empty() || host.contains(char::is_whitespace) || !(host.contains('.') || host.starts_with("localhost")) {
        return Err(format!(
            "{url:?} is not a URL. createTab/goto take a web address like \"https://example.com\"; the browser is chosen by the Thunder extension (THUNDER_BROWSER), not by name here."
        ));
    }
    Ok(format!("https://{url}"))
}

pub fn data_url(url: &str) -> Option<(Vec<u8>, String)> {
    let (head, body) = url.strip_prefix("data:")?.split_once(',')?;
    let mime = head.strip_suffix(";base64")?;
    Some((base64_decode(body)?, if mime.is_empty() { "text/plain".into() } else { mime.into() }))
}

pub fn base64_decode(s: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return None,
        } as u32)
    };
    let bytes: Vec<u8> = s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=').collect();
    let mut out = Vec::with_capacity(bytes.len() * 3 / 4);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        out.push((n >> 16) as u8);
        if chunk.len() > 2 {
            out.push((n >> 8) as u8);
        }
        if chunk.len() > 3 {
            out.push(n as u8);
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64_roundtrip() {
        for s in [&b""[..], b"f", b"fo", b"foo", b"foobar", &[0u8, 255, 128, 7]] {
            assert_eq!(super::base64_decode(&crate::mcp::base64(s)).unwrap(), s);
        }
    }
    #[test]
    fn urls() {
        assert_eq!(super::normalize_url("example.com/a b").unwrap(), "https://example.com/a b");
        assert_eq!(super::normalize_url("localhost:3000").unwrap(), "https://localhost:3000");
        assert_eq!(super::normalize_url("http://x").unwrap(), "http://x");
        assert!(super::normalize_url("Brave Browser").is_err());
        assert!(super::normalize_url("google").is_err());
    }
    #[test]
    fn data_urls() {
        assert_eq!(super::data_url("data:image/png;base64,AP8="), Some((vec![0, 255], "image/png".into())));
        assert_eq!(super::data_url("data:;base64,Zm9v").unwrap().1, "text/plain");
        assert_eq!(super::data_url("data:text/plain,hi%20there"), None);
        assert_eq!(super::data_url("https://x/a.png"), None);
    }
    #[test]
    fn filenames() {
        assert_eq!(super::safe_filename("../../etc/passwd"), "passwd");
        assert_eq!(super::safe_filename(".bashrc"), "bashrc");
        assert_eq!(super::safe_filename("a:b.csv"), "ab.csv");
        let d = std::env::temp_dir().join(format!("thunder-unique-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("x.csv"), b"1").unwrap();
        assert_eq!(super::unique_path(&d, "x.csv"), d.join("x (2).csv"));
        assert_eq!(super::unique_path(&d, "y.csv"), d.join("y.csv"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn keys() {
        assert_eq!(super::cdp_key("Return").unwrap().2, 13);
        assert_eq!(super::cdp_key("a").unwrap().1, "KeyA");
        assert_eq!(super::cdp_key("F5").unwrap().2, 116);
        assert!(super::cdp_key("nope").is_err());
        assert_eq!(super::cdp_key("esc").unwrap(), ("Escape".into(), "Escape".into(), 27, None));
        assert_eq!(super::cdp_key("Page_Down").unwrap().0, "PageDown");
        assert_eq!(super::cdp_key("space").unwrap().3.as_deref(), Some(" "));
        assert_eq!(super::cdp_key("7").unwrap().1, "Digit7");
        assert_eq!(super::cdp_key("/").unwrap(), ("/".into(), String::new(), 0, Some("/".into())));
        assert!(super::cdp_key("F13").is_err());
        assert!(super::cdp_key("").is_err());
    }
    #[test]
    fn b64_decode_edges() {
        assert_eq!(super::base64_decode("Zm9v\nYmFy").unwrap(), b"foobar");
        assert_eq!(super::base64_decode("Zg").unwrap(), b"f", "padding is optional");
        assert!(super::base64_decode("Zm9v!").is_none());
    }
    #[test]
    fn filename_edges() {
        assert_eq!(super::safe_filename("C:\\Users\\me\\report.pdf"), "report.pdf");
        assert_eq!(super::safe_filename("a\u{0}b\n.txt"), "ab.txt");
        assert_eq!(super::safe_filename("../"), "");
        assert_eq!(super::safe_filename(&"x".repeat(300)).len(), 200);
        let d = std::env::temp_dir().join(format!("thunder-unique2-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        for f in ["README", "README (2)", ".env"] {
            std::fs::write(d.join(f), b"1").unwrap();
        }
        assert_eq!(super::unique_path(&d, "README"), d.join("README (3)"));
        assert_eq!(super::unique_path(&d, ".env"), d.join(".env (2)"));
        std::fs::remove_dir_all(&d).unwrap();
    }
    #[test]
    fn dialog_errors() {
        use serde_json::json;
        assert_eq!(super::dialog_result(1, Err("dialog-opened:{}".into())).unwrap(), json!(null));
        assert_eq!(super::dialog_result(1, Ok(json!(5))).unwrap(), json!(5));
        assert_eq!(super::dialog_result(1, Err("other".into())).unwrap_err(), "other");
        let e =
            super::dialog_result(9, Err(r#"dialog-blocked:{"type":"prompt","message":"Name?","defaultPrompt":"Ann"}"#.into())).unwrap_err();
        assert!(e.starts_with(super::DIALOG_OPEN), "{e}");
        assert!(e.contains("prompt dialog is open on tab 9: \"Name?\" (default: \"Ann\")"), "{e}");
        assert!(e.contains("tab.handleDialog(true, \"reply\")"), "{e}");
        let e = super::dialog_result(1, Err("dialog-blocked:{\"type\":\"confirm\",\"message\":\"Sure?\"}".into())).unwrap_err();
        assert!(e.contains("tab.handleDialog(true) to accept"), "{e}");
        let e = super::dialog_result(1, Err("dialog-blocked:garbage".into())).unwrap_err();
        assert!(e.contains("alert dialog") && e.contains("tab.handleDialog() to dismiss"), "{e}");
    }
    #[test]
    fn misc_helpers() {
        assert_eq!(super::strip_error("Error: boom"), "boom");
        assert_eq!(super::strip_error("TypeError: x"), "TypeError: x");
        let (src, v) = super::page_js();
        assert_eq!(v.len(), 16);
        assert!(!src.contains("__THUNDER_V__") && src.contains(v.as_str()));
    }
}
