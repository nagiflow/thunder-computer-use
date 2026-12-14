//! MCP server over stdio (newline-delimited JSON-RPC 2.0).
//!
//! Tools: `js` (code mode, many actions per call) plus Codex-compatible classic
//! tools. Classic actions return the post-action state diff, so a model using
//! them still saves the extra `get_app_state` round trip.

use crate::mac::desktop::{Point, StateOpts};
use crate::mac::input::Button;
use crate::repl::{Item, Output, Repl};
use serde_json::{Value as J, json};
use std::io::{BufRead, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

const JS_DESCRIPTION: &str = "Control macOS apps in the background by running JavaScript against the `cua` API, in a persistent session (variables survive between calls). \
Start with `const app = cua.getApp(\"App Name\")`, which also prints the app's accessibility tree with element IDs. \
Then run as many actions as you can predict in ONE call and end with `app.getAXState()`, which waits for the UI to settle and prints a diff, for example: \
`app.click(12); app.typeText(\"hello\"); app.pressKey(\"Return\"); app.getAXState()`. \
Other methods: setValue(id, text), selectText(id, text), scroll(id|[x,y], dir, pages), drag(from, to), pressKey(\"cmd+s\"), paste(text), performSecondaryAction(id, name), getScreenshot(), cua.listApps(). \
The full API reference comes back with the first call. Don't sleep or poll: reads already wait for the UI. The user's mouse, keyboard and focus are never touched.";

const INSTRUCTIONS: &str = "thunder-computer-use drives macOS apps in the background through the accessibility tree. \
Prefer the `js` tool: one call can run many actions and return a single state diff, which is the fastest loop. \
Element IDs come from the latest state. Prefer setValue and element IDs over typing and coordinates. Request screenshots only for visual content. \
Ask the user before destructive or externally visible actions (sending, deleting, purchasing).";

pub fn tools() -> J {
    let app = json!({"type": "string", "description": "App name or bundle identifier"});
    let idx = json!({"type": "string", "description": "Element index from the latest state"});
    json!([
        {"name": "js", "description": JS_DESCRIPTION, "inputSchema": {"type": "object", "properties": {
            "code": {"type": "string", "description": "JavaScript to run. The value of the last expression is printed."},
            "title": {"type": "string", "description": "Short user-facing description of what this code does"}
        }, "required": ["code"], "additionalProperties": false}},
        {"name": "js_reset", "description": "Reset the JavaScript session (drops variables; apps and their state stay as they are).", "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}},
        {"name": "list_apps", "description": "List running apps.", "inputSchema": {"type": "object", "properties": {}, "additionalProperties": false}},
        {"name": "list_windows", "description": "List an app's windows (or all windows) with IDs and bounds.", "inputSchema": {"type": "object", "properties": {"app": app}, "additionalProperties": false}},
        {"name": "get_app_state", "description": "Launch the app in the background if needed and return the accessibility tree of its key window (and optionally a screenshot). Element indexes are valid until the next state.", "inputSchema": {"type": "object", "properties": {
            "app": app, "include_screenshot": {"type": "boolean", "default": false, "description": "Also attach a JPEG of the window (pixels = window points)."}
        }, "required": ["app"], "additionalProperties": false}},
        {"name": "click", "description": "Click an element by index, or window coordinates from a screenshot. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {
            "app": app, "element_index": idx, "x": {"type": "number"}, "y": {"type": "number"},
            "click_count": {"type": "integer", "description": "Defaults to 1"}, "mouse_button": {"type": "string", "enum": ["left", "right", "middle"]}
        }, "required": ["app"], "additionalProperties": false}},
        {"name": "perform_secondary_action", "description": "Invoke a secondary accessibility action listed on an element. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {"app": app, "element_index": idx, "action": {"type": "string"}}, "required": ["app", "element_index", "action"], "additionalProperties": false}},
        {"name": "scroll", "description": "Scroll an element, coordinates, or the window center. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {
            "app": app, "direction": {"type": "string", "enum": ["up", "down", "left", "right"]}, "element_index": idx, "x": {"type": "number"}, "y": {"type": "number"}, "pages": {"type": "number", "description": "Defaults to 1"}
        }, "required": ["app", "direction"], "additionalProperties": false}},
        {"name": "drag", "description": "Drag between two window coordinates. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {
            "app": app, "from_x": {"type": "number"}, "from_y": {"type": "number"}, "to_x": {"type": "number"}, "to_y": {"type": "number"}
        }, "required": ["app", "from_x", "from_y", "to_x", "to_y"], "additionalProperties": false}},
        {"name": "type_text", "description": "Type literal text into the focused element. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {"app": app, "text": {"type": "string"}}, "required": ["app", "text"], "additionalProperties": false}},
        {"name": "press_key", "description": "Press a key or combination in xdotool syntax, e.g. \"Return\", \"Tab\", \"super+c\", \"Up\". Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {"app": app, "key": {"type": "string"}}, "required": ["app", "key"], "additionalProperties": false}},
        {"name": "set_value", "description": "Set the value of a settable element (fast and reliable for text fields). Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {"app": app, "element_index": idx, "value": {"type": "string"}}, "required": ["app", "element_index", "value"], "additionalProperties": false}},
        {"name": "select_text", "description": "Select text inside a text element; use prefix/suffix to disambiguate. Returns the updated state diff.", "inputSchema": {"type": "object", "properties": {
            "app": app, "element_index": idx, "text": {"type": "string"}, "prefix": {"type": "string"}, "suffix": {"type": "string"}
        }, "required": ["app", "element_index", "text"], "additionalProperties": false}}
    ])
}

struct Out(Mutex<std::io::Stdout>);

impl Out {
    fn send(&self, v: &J) {
        let mut o = self.0.lock().unwrap();
        let _ = writeln!(o, "{v}");
        let _ = o.flush();
    }
}

pub fn serve() -> ! {
    crate::mac::cursor::run_main_loop(|| {
        let out = Arc::new(Out(Mutex::new(std::io::stdout())));
        let cancel = Arc::new(AtomicBool::new(false));
        let current: Arc<Mutex<Option<J>>> = Arc::new(Mutex::new(None));
        // Cancelled before they started: dropped when dequeued.
        let cancelled: Arc<Mutex<std::collections::HashSet<String>>> = Arc::default();
        let (tx, rx) = mpsc::channel::<J>();
        {
            let (out, cancel, current, cancelled) = (out.clone(), cancel.clone(), current.clone(), cancelled.clone());
            std::thread::Builder::new()
                .name("thunder-stdin".into())
                .spawn(move || {
                    for line in std::io::stdin().lock().lines() {
                        let Ok(line) = line else { break };
                        if line.trim().is_empty() {
                            continue;
                        }
                        let msg: J = match serde_json::from_str(&line) {
                            Ok(m) => m,
                            Err(e) => {
                                out.send(&json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": format!("parse error: {e}")}}));
                                continue;
                            }
                        };
                        match msg.get("method").and_then(J::as_str) {
                            Some("notifications/cancelled") => {
                                let id = msg.pointer("/params/requestId").cloned();
                                let cur = current.lock().unwrap();
                                if id.is_some() && *cur == id {
                                    cancel.store(true, Ordering::Relaxed);
                                } else if let Some(id) = id {
                                    cancelled.lock().unwrap().insert(id.to_string());
                                }
                            }
                            // Answered here so a long tool call never blocks liveness checks.
                            Some("ping") => out.send(&json!({"jsonrpc": "2.0", "id": msg["id"], "result": {}})),
                            _ => {
                                if tx.send(msg).is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    // EOF: dropping the sender lets the worker finish queued requests, then exit.
                })
                .expect("spawn stdin");
        }
        let mut repl = Repl::new(cancel.clone());
        for msg in rx {
            let id = msg.get("id").cloned();
            let method = msg.get("method").and_then(J::as_str).unwrap_or("");
            let params = msg.get("params").cloned().unwrap_or(J::Null);
            let result = match method {
                "initialize" => {
                    let asked = params.get("protocolVersion").and_then(J::as_str).unwrap_or(PROTOCOLS[1]);
                    let version = if PROTOCOLS.contains(&asked) { asked } else { PROTOCOLS[1] };
                    Ok(json!({
                        "protocolVersion": version,
                        "capabilities": {"tools": {"listChanged": false}},
                        "serverInfo": {"name": "thunder-computer-use", "version": env!("CARGO_PKG_VERSION")},
                        "instructions": INSTRUCTIONS
                    }))
                }
                "tools/list" => Ok(json!({"tools": tools()})),
                "resources/list" => Ok(json!({"resources": []})),
                "prompts/list" => Ok(json!({"prompts": []})),
                "tools/call" => {
                    if id.as_ref().is_some_and(|i| cancelled.lock().unwrap().remove(&i.to_string())) {
                        continue; // cancelled while queued: no response, per MCP
                    }
                    {
                        // Reset under the lock so a cancel arriving now is not lost.
                        let mut cur = current.lock().unwrap();
                        cancel.store(false, Ordering::Relaxed);
                        *cur = id.clone();
                    }
                    let name = params.get("name").and_then(J::as_str).unwrap_or("");
                    let args = params.get("arguments").cloned().unwrap_or(json!({}));
                    let o = call_tool(&mut repl, name, &args);
                    *current.lock().unwrap() = None;
                    Ok(render(o))
                }
                m if m.starts_with("notifications/") => continue,
                m => Err(json!({"code": -32601, "message": format!("method not found: {m}")})),
            };
            let Some(id) = id else { continue };
            match result {
                Ok(r) => out.send(&json!({"jsonrpc": "2.0", "id": id, "result": r})),
                Err(e) => out.send(&json!({"jsonrpc": "2.0", "id": id, "error": e})),
            }
        }
        std::process::exit(0);
    })
}

fn render(o: Output) -> J {
    let content: Vec<J> = o
        .items
        .into_iter()
        .map(|it| match it {
            Item::Text(t) => json!({"type": "text", "text": t}),
            Item::Image { data, mime } => {
                json!({"type": "image", "data": base64(&data), "mimeType": mime})
            }
        })
        .collect();
    json!({"content": content, "isError": o.is_error})
}

fn text(t: impl Into<String>, is_error: bool) -> Output {
    Output { items: vec![Item::Text(t.into())], is_error }
}

pub fn call_tool(repl: &mut Repl, name: &str, a: &J) -> Output {
    match name {
        "js" => {
            let code = a.get("code").and_then(J::as_str).unwrap_or("");
            repl.run(code)
        }
        "js_reset" => {
            repl.reset();
            text("JavaScript session reset.", false)
        }
        _ => {
            let r = classic(repl, name, a);
            crate::mac::cursor::hide_after(Duration::from_millis(1200));
            match r {
                Ok(items) => Output { items, is_error: false },
                Err(e) => text(e, true),
            }
        }
    }
}

fn str_arg<'a>(a: &'a J, k: &str) -> Option<&'a str> {
    a.get(k).and_then(J::as_str)
}

/// Element indexes arrive as strings (Codex schema) or numbers.
fn idx(a: &J) -> Option<u32> {
    match a.get("element_index")? {
        J::String(s) => s.trim().parse().ok(),
        J::Number(n) => n.as_u64().and_then(|v| u32::try_from(v).ok()),
        _ => None,
    }
}

fn at(a: &J) -> Result<Option<Point>, String> {
    if let Some(i) = idx(a) {
        return Ok(Some(Point::Element(i)));
    }
    match (a.get("x").and_then(J::as_f64), a.get("y").and_then(J::as_f64)) {
        (Some(x), Some(y)) => Ok(Some(Point::Coord(x, y))),
        (None, None) => Ok(None),
        _ => Err("x and y must be given together".into()),
    }
}

fn classic(repl: &mut Repl, name: &str, a: &J) -> Result<Vec<Item>, String> {
    let mut d = repl.desktop();
    if name == "list_apps" {
        let apps = d.list_apps();
        let lines: Vec<String> = apps
            .iter()
            .map(|x| format!("{} — {}{}", x.name, x.bundle_id.as_deref().unwrap_or("-"), if x.active { " [frontmost]" } else { "" }))
            .collect();
        return Ok(vec![Item::Text(lines.join("\n"))]);
    }
    if name == "list_windows" {
        let v = match str_arg(a, "app") {
            Some(app) => {
                let pid = d.get_app(app)?;
                d.app_windows(pid)?
            }
            None => serde_json::to_value(d.windows(None)).unwrap(),
        };
        return Ok(vec![Item::Text(serde_json::to_string_pretty(&v).unwrap())]);
    }
    let app = str_arg(a, "app").ok_or("missing required argument: app")?;
    let pid = d.get_app(app)?;
    if name == "get_app_state" {
        let t = d.state(pid, StateOpts { full: true })?;
        let mut items = vec![Item::Text(t)];
        if a.get("include_screenshot").and_then(J::as_bool).unwrap_or(false) {
            let shot = d.screenshot(pid, None)?;
            items.push(Item::Image { data: shot.jpeg, mime: "image/jpeg" });
        }
        return Ok(items);
    }
    match name {
        "click" => {
            let p = at(a)?.ok_or("click needs element_index or x and y")?;
            let button = match str_arg(a, "mouse_button") {
                Some("right") => Button::Right,
                Some("middle") => Button::Middle,
                _ => Button::Left,
            };
            let count = a.get("click_count").and_then(J::as_u64).unwrap_or(1).clamp(1, 3) as u32;
            d.click(pid, p, button, count, 0, Duration::from_millis(30))?
        }
        "perform_secondary_action" => {
            d.secondary_action(pid, idx(a).ok_or("missing element_index")?, str_arg(a, "action").unwrap_or(""))?
        }
        "scroll" => {
            let p = match at(a)? {
                Some(p) => p,
                None => {
                    // Window center.
                    let w = d.windows(Some(pid)).into_iter().next().ok_or("app has no window")?;
                    Point::Coord(w.bounds[2] / 2.0, w.bounds[3] / 2.0)
                }
            };
            d.scroll(pid, p, str_arg(a, "direction").unwrap_or("down"), a.get("pages").and_then(J::as_f64).unwrap_or(1.0))?
        }
        "drag" => {
            let f = |k: &str| a.get(k).and_then(J::as_f64).ok_or_else(|| format!("missing {k}"));
            d.drag(pid, Point::Coord(f("from_x")?, f("from_y")?), Point::Coord(f("to_x")?, f("to_y")?))?
        }
        "type_text" => d.type_text(pid, str_arg(a, "text").unwrap_or(""))?,
        "press_key" => d.press_key(pid, str_arg(a, "key").unwrap_or(""), Duration::from_millis(30))?,
        "set_value" => d.set_value(pid, idx(a).ok_or("missing element_index")?, str_arg(a, "value").unwrap_or(""), false)?,
        "select_text" => d.select_text(
            pid,
            idx(a).ok_or("missing element_index")?,
            str_arg(a, "text").unwrap_or(""),
            str_arg(a, "prefix"),
            str_arg(a, "suffix"),
        )?,
        other => return Err(format!("unknown tool: {other}")),
    }
    let t = d.state(pid, StateOpts { full: false })?;
    Ok(vec![Item::Text(t)])
}

pub fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= c.len() {
                s.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                s.push('=');
            }
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn b64() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(super::base64(&[0xff, 0xfe]), "//4=");
    }

    #[test]
    fn tool_schemas_are_well_formed() {
        let tools = super::tools();
        let tools = tools.as_array().unwrap();
        let mut names = std::collections::HashSet::new();
        for t in tools {
            let name = t["name"].as_str().unwrap();
            assert!(names.insert(name), "duplicate tool {name}");
            assert!(!t["description"].as_str().unwrap().is_empty(), "{name} has no description");
            let s = &t["inputSchema"];
            assert_eq!(s["type"], "object", "{name}");
            let props = s["properties"].as_object().unwrap();
            for r in s["required"].as_array().into_iter().flatten() {
                assert!(props.contains_key(r.as_str().unwrap()), "{name} requires unknown {r}");
            }
        }
        for n in ["js", "js_reset", "click", "get_app_state", "type_text", "press_key", "list_apps"] {
            assert!(names.contains(n), "missing tool {n}");
        }
    }

    #[test]
    fn arguments() {
        use crate::mac::desktop::Point;
        use serde_json::json;
        assert_eq!(super::idx(&json!({"element_index": " 12 "})), Some(12));
        assert_eq!(super::idx(&json!({"element_index": 3})), Some(3));
        assert_eq!(super::idx(&json!({"element_index": -1})), None);
        assert_eq!(super::idx(&json!({"element_index": "x"})), None);
        assert_eq!(super::idx(&json!({})), None);
        assert!(matches!(super::at(&json!({"element_index": "4", "x": 1})), Ok(Some(Point::Element(4)))));
        assert!(matches!(super::at(&json!({"x": 1.5, "y": 2})), Ok(Some(Point::Coord(x, y))) if x == 1.5 && y == 2.0));
        assert!(matches!(super::at(&json!({})), Ok(None)));
        assert!(super::at(&json!({"x": 1})).is_err());
        assert_eq!(super::str_arg(&json!({"app": "Notes"}), "app"), Some("Notes"));
        assert_eq!(super::str_arg(&json!({"app": 1}), "app"), None);
    }

    #[test]
    fn render_output() {
        use crate::repl::{Item, Output};
        let o = Output { items: vec![Item::Text("hi".into()), Item::Image { data: b"img".to_vec(), mime: "image/jpeg" }], is_error: true };
        assert_eq!(
            super::render(o),
            serde_json::json!({"content": [
                {"type": "text", "text": "hi"},
                {"type": "image", "data": "aW1n", "mimeType": "image/jpeg"}
            ], "isError": true})
        );
    }
}
