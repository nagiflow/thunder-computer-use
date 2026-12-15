//! The desktop engine: per-app sessions, state capture with diffs, and actions.

use super::apps::{self, AppInfo};
use super::ax::{self, Elem};
use super::cf::*;
use super::input::{self, Button, Target};
use super::settle::Watcher;
use super::{capture, cursor};
use crate::tree::{self, IdMap, Line, Node};
use std::collections::HashMap;
use std::fmt::Write as _;
use std::time::Duration;

/// How long after the user's last real input in the target app we keep our hands off.
const USER_DEBOUNCE: f64 = 5.0;
const SETTLE_CAP: f64 = 5.0;

pub type Result<T> = std::result::Result<T, String>;

pub enum Point {
    Element(u32),
    Coord(f64, f64),
}

struct Session {
    info: AppInfo,
    app: Elem,
    watcher: Option<Watcher>,
    ids: IdMap<Elem>,
    last_lines: Option<Vec<Line>>,
    /// Lines by ID from the last render, to re-find elements that went stale.
    bodies: HashMap<u32, String>,
    window: Option<Elem>,
    window_id: Option<u32>,
    window_frame: Option<CGRect>,
    quiet: f64,
    chromium: bool,
    /// Window chosen by the model (ID or title text); None = the focused window.
    window_choice: Option<String>,
    /// Input events were posted since the last settle.
    pending_events: bool,
    needs_settle: bool,
    last_action_end: f64,
    last_state_at: f64,
    requery_required: bool,
}

#[derive(Default)]
pub struct Desktop {
    sessions: HashMap<Pid, Session>,
}

pub struct StateOpts {
    pub full: bool,
}

pub fn permissions() -> (bool, bool) {
    (unsafe { AXIsProcessTrusted() } != 0, capture::has_permission())
}

pub fn request_accessibility() -> bool {
    let k = unsafe { kAXTrustedCheckOptionPrompt };
    let d = cfdict(&[(k, unsafe { kCFBooleanTrue })]);
    unsafe { AXIsProcessTrustedWithOptions(d.ptr()) != 0 }
}

impl Desktop {
    pub fn list_apps(&self) -> Vec<AppInfo> {
        apps::running_apps()
    }

    /// Find (or launch, in the background) an app and open a session on it.
    pub fn get_app(&mut self, query: &str) -> Result<Pid> {
        if unsafe { AXIsProcessTrusted() } == 0 {
            request_accessibility();
            return Err(ACCESSIBILITY_HELP.into());
        }
        // Process-wide cap on every AX message, so a hung app can't stall us for long.
        static TIMEOUT: std::sync::Once = std::sync::Once::new();
        TIMEOUT.call_once(|| {
            if let Some(sw) = Obj::owned(unsafe { AXUIElementCreateSystemWide() }) {
                unsafe { AXUIElementSetMessagingTimeout(sw.ptr(), 2.0) };
            }
        });
        let mut launched = false;
        let info = match apps::find_running(query) {
            Some(i) => i,
            None => {
                let path = apps::find_installed(query).ok_or_else(|| {
                    format!("No running or installed app matches {query:?}. Use cua.listApps() to see what is available.")
                })?;
                launched = true;
                apps::launch(&path)?
            }
        };
        check_allowed(&info)?;
        let pid = info.pid;
        if let std::collections::hash_map::Entry::Vacant(e) = self.sessions.entry(pid) {
            let app = ax::app_element(pid);
            let chromium = apps::is_chromium_like(info.path.as_deref(), info.bundle_id.as_deref());
            if chromium {
                ax::enable_web_accessibility(&app);
            }
            let quiet = if chromium || apps::is_browser(info.bundle_id.as_deref()) { 0.25 } else { 0.1 };
            let watcher = Watcher::new(pid, &app);
            e.insert(Session {
                info,
                app,
                watcher,
                ids: IdMap::default(),
                last_lines: None,
                bodies: HashMap::new(),
                window: None,
                window_id: None,
                window_frame: None,
                quiet,
                chromium,
                window_choice: None,
                pending_events: false,
                needs_settle: false,
                last_action_end: now(),
                last_state_at: 0.0,
                requery_required: false,
            });
        }
        if launched {
            // A just-launched app needs a moment to open its first window.
            let app = &self.sessions[&pid].app;
            let deadline = now() + 5.0;
            while now() < deadline && ax::attr_elems(app, "AXWindows").is_empty() {
                std::thread::sleep(Duration::from_millis(50));
            }
            if let Some(s) = self.sessions.get_mut(&pid) {
                s.needs_settle = true;
                s.last_action_end = now();
            }
        }
        Ok(pid)
    }

    fn session(&mut self, pid: Pid) -> Result<&mut Session> {
        if apps::running_app(pid).is_none_or(|a| a.isTerminated()) {
            self.sessions.remove(&pid);
            return Err(format!("App with pid {pid} is no longer running. Call cua.getApp() again."));
        }
        self.sessions.get_mut(&pid).ok_or_else(|| format!("No session for pid {pid}; call cua.getApp() first."))
    }

    /// Open a file in the app without bringing it to the front: no Open dialog,
    /// which sandboxed apps run in another process that our input can't reach.
    pub fn open_file(&mut self, pid: Pid, file: &str) -> Result<()> {
        if !std::path::Path::new(file).exists() {
            return Err(format!("No such file: {file}"));
        }
        let s = self.session(pid)?;
        let app = s.info.path.clone().ok_or("The app's location is unknown, so it can't open files.")?;
        let out =
            std::process::Command::new("/usr/bin/open").args(["-g", "-a", &app, "--", file]).output().map_err(|e| format!("open: {e}"))?;
        if !out.status.success() {
            return Err(format!("open failed: {}", String::from_utf8_lossy(&out.stderr).trim()));
        }
        // `open` returns before the window exists; wait for one named after the file.
        let name = std::path::Path::new(file).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let deadline = now() + 3.0;
        while now() < deadline
            && !ax::attr_elems(&s.app, "AXWindows").iter().any(|w| ax::attr_string(w, "AXTitle").is_some_and(|t| t.contains(&name)))
        {
            std::thread::sleep(Duration::from_millis(30));
        }
        s.needs_settle = true;
        s.last_action_end = now();
        Ok(())
    }

    pub fn app_name(&self, pid: Pid) -> String {
        self.sessions.get(&pid).map(|s| s.info.name.clone()).unwrap_or_default()
    }

    /// Accessibility state of the app's current window: a full tree the first
    /// time (or when `full`), a diff afterwards.
    pub fn state(&mut self, pid: Pid, opts: StateOpts) -> Result<String> {
        let s = self.session(pid)?;
        let t0 = now();
        let mut settle_ms = 0.0;
        if s.needs_settle {
            if let Some(w) = &s.watcher {
                settle_ms = w.settle(s.last_action_end, s.quiet, SETTLE_CAP) * 1000.0;
            }
            s.needs_settle = false;
        }
        let t1 = now();
        let (window, title) = pick_window_for(&s.app, s.window_choice.as_deref());
        let mut root: Node<Elem>;
        let mut elements = 0;
        let mut used_hierarchy = false;
        if let Some(win) = &window {
            let frame = ax::frame(win);
            let f = ax::capture(win, frame, one_call());
            elements += f.elements;
            used_hierarchy = f.used_hierarchy;
            root = f.tree;
            s.window_id = ax::window_id(win);
            s.window_frame = frame;
            if let Some(n) = root.handle.as_ref() {
                root.actions = ax::secondary_actions(n);
            }
            if root.url.is_none() {
                root.url = ax::attr_string(win, "AXDocument").filter(|d| d.contains("://"));
            }
        } else {
            root = Node {
                raw_role: "AXApplication".into(),
                role: "application".into(),
                title: s.info.name.clone(),
                handle: Some(s.app.clone()),
                ..Default::default()
            };
            s.window_id = None;
            s.window_frame = None;
        }
        s.window = window;
        // Open context menus live directly under the application element.
        for child in ax::attr_elems(&s.app, "AXChildren") {
            if ax::attr_string(&child, "AXRole").as_deref() == Some("AXMenu") {
                let f = ax::capture(&child, None, true);
                elements += f.elements;
                root.children.push(f.tree);
            }
        }
        let t_cap = now();
        let mut tree = root.prune_root();
        let mut budget = 0;
        decorate_actions(&mut tree, &mut budget);
        let t_act = now();
        // Menu bar last: top-level items, plus the contents of an open menu.
        if let Some(bar) = ax::attr_elem(&s.app, "AXMenuBar") {
            let mut bar_node =
                Node { handle: Some(bar.clone()), raw_role: "AXMenuBar".into(), role: "menu bar".into(), ..Default::default() };
            for item in ax::attr_elems(&bar, "AXChildren") {
                let open = ax::attr(&item, "AXSelected").and_then(|v| bool_of(v.ptr())) == Some(true);
                let node = if open {
                    let f = ax::capture(&item, None, true);
                    elements += f.elements;
                    Some(f.tree.prune_root())
                } else {
                    let t = ax::attr_string(&item, "AXTitle").unwrap_or_default();
                    (!t.is_empty()).then(|| Node {
                        handle: Some(item.clone()),
                        raw_role: "AXMenuBarItem".into(),
                        role: "menu bar item".into(),
                        title: t,
                        ..Default::default()
                    })
                };
                bar_node.children.extend(node);
            }
            tree.children.push(bar_node);
        }

        let t_menu = now();
        let lines = s.ids.render(&tree);
        let header = format!("Window: \"{}\", App: {}.", title, s.info.name);
        let footer = focus_footer(s, &lines);
        let full = opts.full || s.last_lines.is_none();
        let text = if full {
            tree::render_full(&header, &lines, &footer)
        } else {
            match tree::diff(s.last_lines.as_deref().unwrap_or(&[]), &lines) {
                None => format!("There has been no change in the accessibility tree for {header}\n{footer}"),
                Some(d) if d.len() * 2 > lines.iter().map(|l| l.body.len() + 4).sum::<usize>() => {
                    tree::render_full(&header, &lines, &footer)
                }
                Some(d) => format!("{header}\n{}\n{d}{footer}", tree::DIFF_HEADER),
            }
        };
        s.bodies = lines.iter().map(|l| (l.id, l.body.clone())).collect();
        s.last_lines = Some(lines);
        s.last_state_at = now();
        s.requery_required = false;
        let capture_ms = (now() - t1) * 1000.0;
        if std::env::var_os("THUNDER_DEBUG").is_some() {
            eprintln!(
                "[state] window+menus capture {:.0} ms, prune+actions({budget}) {:.0} ms, menubar {:.0} ms, render+footer {:.0} ms",
                (t_cap - t1) * 1000.0,
                (t_act - t_cap) * 1000.0,
                (t_menu - t_act) * 1000.0,
                (now() - t_menu) * 1000.0
            );
            eprintln!(
                "[state] {} elements, {} lines, hierarchy={used_hierarchy}, settle {settle_ms:.0} ms, capture {capture_ms:.0} ms, total {:.0} ms",
                elements,
                s.last_lines.as_ref().map_or(0, |l| l.len()),
                (now() - t0) * 1000.0
            );
        }
        Ok(text)
    }

    /// Pin later reads and actions to one window: a window ID from listWindows(),
    /// or text in its title. An empty choice goes back to the focused window.
    pub fn choose_window(&mut self, pid: Pid, choice: String) -> Result<()> {
        let s = self.session(pid)?;
        if choice.is_empty() || choice == "focused" {
            s.window_choice = None;
            return Ok(());
        }
        if pick_window_for(&s.app, Some(&choice)).0.is_none() {
            let titles: Vec<String> = ax::attr_elems(&s.app, "AXWindows")
                .iter()
                .map(|w| format!("{:?} (id {})", ax::attr_string(w, "AXTitle").unwrap_or_default(), ax::window_id(w).unwrap_or(0)))
                .collect();
            return Err(format!("No window matches {choice:?}. Windows: {}", titles.join(", ")));
        }
        s.window_choice = Some(choice);
        s.last_lines = None;
        Ok(())
    }

    pub fn screenshot(&mut self, pid: Pid, max_edge: Option<usize>) -> Result<capture::Shot> {
        let s = self.session(pid)?;
        if s.needs_settle
            && let Some(w) = &s.watcher
        {
            w.settle(s.last_action_end, s.quiet, SETTLE_CAP);
        }
        let (win, _) = pick_window_for(&s.app, s.window_choice.as_deref());
        let wid = win
            .as_ref()
            .and_then(ax::window_id)
            .or_else(|| apps::windows(Some(pid)).into_iter().find(|w| w.layer == 0).map(|w| w.window_id))
            .ok_or("The app has no window to capture.")?;
        capture::window(wid, 0.8, max_edge)
    }

    /// Refuse to act while the user is using the target app, and after they did,
    /// until the model has looked at the app again.
    fn guard(&mut self, pid: Pid) -> Result<()> {
        let s = self.session(pid)?;
        let name = s.info.name.clone();
        let idle = input::seconds_since_user_input();
        if apps::frontmost_pid() == Some(pid) {
            if idle < USER_DEBOUNCE {
                s.requery_required = true;
                return Err(format!(
                    "The user is still interacting with '{name}'. Wait {:.0} seconds and retry, then re-query the state with getAXState() before acting.",
                    (USER_DEBOUNCE - idle).ceil()
                ));
            }
            if s.last_state_at > 0.0 && idle < now() - s.last_state_at {
                s.requery_required = true;
            }
        }
        if s.requery_required {
            return Err(format!("The user changed '{name}'. Re-query the latest state with getAXState() before sending more actions."));
        }
        if let Some(w) = &s.watcher {
            w.drain();
        }
        Ok(())
    }

    /// Accessibility calls run immediately, while posted input is queued and
    /// processed later. Before an AX-based action, let earlier queued input land,
    /// or e.g. a selection made mid-typing scrambles the text.
    fn sync(&mut self, pid: Pid) {
        if let Some(s) = self.sessions.get_mut(&pid)
            && s.needs_settle
            && s.pending_events
        {
            if let Some(w) = &s.watcher {
                w.settle(s.last_action_end, s.quiet, SETTLE_CAP);
            }
            s.pending_events = false;
        }
    }

    /// Mark that queued input events were posted (see `sync`).
    fn posted(&mut self, pid: Pid) {
        if let Some(s) = self.sessions.get_mut(&pid) {
            s.pending_events = true;
        }
    }

    fn done(&mut self, pid: Pid) {
        if let Some(s) = self.sessions.get_mut(&pid) {
            s.needs_settle = true;
            s.last_action_end = now();
        }
    }

    /// Resolve an element ID from the last render; re-find it if it went stale.
    fn element(&mut self, pid: Pid, id: u32) -> Result<Elem> {
        if self.session(pid)?.last_lines.is_none() {
            // IDs come from a render; make one if the caller skipped it.
            self.state(pid, StateOpts { full: true })?;
        }
        let s = self.session(pid)?;
        let el = s
            .ids
            .handles
            .get(&id)
            .cloned()
            .ok_or_else(|| format!("Unknown element ID {id}. Use an ID from the latest getAXState() output."))?;
        if ax::is_alive(&el) {
            return Ok(el);
        }
        let body = s.bodies.get(&id).cloned().unwrap_or_default();
        let (win, _) = pick_window_for(&s.app, s.window_choice.as_deref());
        let win = win.ok_or("The app has no window.")?;
        let f = ax::capture(&win, ax::frame(&win), one_call());
        let mut found = Vec::new();
        find_by_body(&f.tree.prune_root(), &body, &mut found);
        match found.len() {
            1 => Ok(found.pop().unwrap()),
            0 => Err(format!("Element {id} no longer exists. Re-query the state with getAXState().")),
            _ => Err(format!("Element {id} went stale and multiple elements match it. Re-query the state with getAXState().")),
        }
    }

    fn target(&self, pid: Pid, at: CGPoint) -> Target {
        let s = self.sessions.get(&pid);
        let skylight = s.is_some_and(|s| s.chromium);
        // Fast path: the point is inside the window we last captured.
        if let (Some(w), Some(f)) = (s.and_then(|s| s.window_id), s.and_then(|s| s.window_frame))
            && f.contains(at)
        {
            return Target { pid, window_id: Some(w), window_origin: Some(f.origin), skylight };
        }
        match apps::window_at(pid, at) {
            Some(w) => {
                Target { pid, window_id: Some(w.window_id), window_origin: Some(CGPoint { x: w.bounds[0], y: w.bounds[1] }), skylight }
            }
            None => Target {
                pid,
                window_id: s.and_then(|s| s.window_id),
                window_origin: s.and_then(|s| s.window_frame).map(|f| f.origin),
                skylight,
            },
        }
    }

    fn point_of(&mut self, pid: Pid, p: &Point) -> Result<(CGPoint, Option<Elem>)> {
        match p {
            Point::Coord(x, y) => {
                let s = self.session(pid)?;
                // Coordinates are window-relative points, matching screenshots. Read the
                // frame fresh: the window may have moved, or no state was read yet.
                let (win, _) = pick_window_for(&s.app, s.window_choice.as_deref());
                let win = win.ok_or("The app has no window for coordinates.")?;
                let f = ax::frame(&win).ok_or("Could not read the window position.")?;
                s.window_frame = Some(f);
                s.window_id = ax::window_id(&win).or(s.window_id);
                Ok((CGPoint { x: f.origin.x + x, y: f.origin.y + y }, None))
            }
            Point::Element(id) => {
                let el = self.element(pid, *id)?;
                let f = ax::frame(&el)
                    .ok_or_else(|| format!("Element {id} has no on-screen position; try performSecondaryAction or scroll it into view."))?;
                let vis = self.sessions.get(&pid).and_then(|s| s.window_frame).and_then(|w| f.intersection(&w)).unwrap_or(f);
                Ok((vis.center(), Some(el)))
            }
        }
    }

    pub fn click(&mut self, pid: Pid, at: Point, button: Button, count: u32, flags: u64, hold: Duration) -> Result<()> {
        self.guard(pid)?;
        let t0 = now();
        let (p, el) = self.point_of(pid, &at)?;
        let t1 = now();
        let t = self.target(pid, p);
        let t2 = now();
        cursor::move_to(p.x, p.y, t.window_id);
        let front = apps::frontmost_pid();
        if std::env::var_os("THUNDER_DEBUG").is_some() {
            eprintln!(
                "[click] resolve {:.0} ms, target {:.0} ms, front {:.0} ms",
                (t1 - t0) * 1000.0,
                (t2 - t1) * 1000.0,
                (now() - t2) * 1000.0
            );
        }
        let pressed = match (&el, button, count, flags) {
            (Some(el), Button::Left, 1, 0) if prefers_press(el) => {
                self.sync(pid);
                ax::perform(el, "AXPress").is_ok()
            }
            (Some(el), Button::Right, 1, 0) => ax::resolve_action(el, "ShowMenu").is_some_and(|a| ax::perform(el, &a).is_ok()),
            _ => false,
        };
        if !pressed {
            input::click(&t, p, button, count, flags, hold, front != Some(pid));
            self.posted(pid);
        }
        cursor::press();
        keep_front(front, pid);
        self.done(pid);
        Ok(())
    }

    pub fn scroll(&mut self, pid: Pid, at: Point, direction: &str, pages: f64) -> Result<()> {
        self.guard(pid)?;
        let (p, el) = self.point_of(pid, &at)?;
        let t = self.target(pid, p);
        cursor::move_to(p.x, p.y, t.window_id);
        // A page is the visible viewport: the nearest scroll area, clipped to the window.
        let win = self.sessions.get(&pid).and_then(|s| s.window_frame);
        let viewport = el.as_ref().and_then(scroll_area_frame).or(win);
        let page =
            viewport.map(|f| win.and_then(|w| f.intersection(&w)).unwrap_or(f).size).unwrap_or(CGSize { width: 600.0, height: 600.0 });
        let (dx, dy) = match direction.to_lowercase().as_str() {
            "down" => (0.0, page.height * 0.85 * pages),
            "up" => (0.0, -page.height * 0.85 * pages),
            "right" => (page.width * 0.85 * pages, 0.0),
            "left" => (-page.width * 0.85 * pages, 0.0),
            d => {
                return Err(format!("Unknown scroll direction {d:?}; use up, down, left or right."));
            }
        };
        let background = apps::frontmost_pid() != Some(pid);
        if let (true, Some(w)) = (background, t.window_id) {
            input::synthetic_focus(pid, w, true);
        }
        input::scroll(&t, p, dx, dy);
        self.posted(pid);
        if let (true, Some(w)) = (background, t.window_id) {
            std::thread::sleep(Duration::from_millis(15));
            input::synthetic_focus(pid, w, false);
        }
        self.done(pid);
        Ok(())
    }

    pub fn drag(&mut self, pid: Pid, from: Point, to: Point) -> Result<()> {
        self.guard(pid)?;
        let (a, _) = self.point_of(pid, &from)?;
        let (b, _) = self.point_of(pid, &to)?;
        let t = self.target(pid, a);
        cursor::move_to(a.x, a.y, t.window_id);
        let front = apps::frontmost_pid();
        input::drag(&t, a, b, front != Some(pid));
        self.posted(pid);
        cursor::move_to(b.x, b.y, t.window_id);
        keep_front(front, pid);
        self.done(pid);
        Ok(())
    }

    fn key_target(&mut self, pid: Pid) -> Result<Target> {
        let s = self.session(pid)?;
        // A pinned window must be the app's main window, or keys and menu commands go elsewhere.
        if s.window_choice.is_some()
            && let Some(w) = &s.window
        {
            let t = Obj::retained(unsafe { kCFBooleanTrue }).unwrap();
            let _ = ax::set_attr(w, "AXMain", &t);
        }
        let wid = s.window_id.or_else(|| pick_window(&s.app).0.as_ref().and_then(ax::window_id));
        Ok(Target { pid, window_id: wid, window_origin: s.window_frame.map(|f| f.origin), skylight: s.chromium })
    }

    /// Run keyboard input with the app believing it is active and its window key,
    /// so menus validate and key equivalents work, without touching the real focus.
    fn with_keyboard_focus<R>(&mut self, pid: Pid, f: impl FnOnce(&Target) -> R) -> Result<R> {
        let t = self.key_target(pid)?;
        let front = apps::frontmost_pid();
        let background = front != Some(pid);
        if let (true, Some(w)) = (background, t.window_id) {
            input::synthetic_focus(pid, w, true);
            input::make_key_window(pid, w);
        }
        let r = f(&t);
        if let (true, Some(w)) = (background, t.window_id) {
            // Let the app consume the events before it is told it is inactive again.
            std::thread::sleep(Duration::from_millis(15));
            input::synthetic_focus(pid, w, false);
        }
        keep_front(front, pid);
        Ok(r)
    }

    pub fn type_text(&mut self, pid: Pid, text: &str) -> Result<()> {
        self.guard(pid)?;
        self.with_keyboard_focus(pid, |t| input::type_text(t, text, Duration::from_millis(2)))?;
        self.posted(pid);
        self.done(pid);
        Ok(())
    }

    pub fn press_key(&mut self, pid: Pid, combo: &str, hold: Duration) -> Result<()> {
        self.guard(pid)?;
        let (code, flags) = input::parse_combo(combo)?;
        // Menu shortcuts are most reliable through the menu item itself.
        if flags & input::COMMAND != 0 && {
            self.sync(pid);
            self.press_menu_shortcut(pid, code, flags)
        } {
            self.done(pid);
            return Ok(());
        }
        self.with_keyboard_focus(pid, |t| input::press(t, code, flags, hold))?;
        self.posted(pid);
        self.done(pid);
        Ok(())
    }

    fn press_menu_shortcut(&mut self, pid: Pid, code: u16, flags: u64) -> bool {
        let _ = self.key_target(pid);
        let Some(s) = self.sessions.get(&pid) else {
            return false;
        };
        let Some(bar) = ax::attr_elem(&s.app, "AXMenuBar") else {
            return false;
        };
        let want_char = key_char(code);
        let Some(want_char) = want_char else {
            return false;
        };
        // AXMenuItemCmdModifiers: bit0 shift, bit1 option, bit2 control, bit3 = no command.
        let want_mods = (if flags & input::SHIFT != 0 { 1 } else { 0 })
            | (if flags & input::OPTION != 0 { 2 } else { 0 })
            | (if flags & input::CONTROL != 0 { 4 } else { 0 });
        for top in ax::attr_elems(&bar, "AXChildren").into_iter().skip(1) {
            for menu in ax::attr_elems(&top, "AXChildren") {
                for item in ax::attr_elems(&menu, "AXChildren") {
                    let c = ax::attr_string(&item, "AXMenuItemCmdChar").unwrap_or_default();
                    if !c.eq_ignore_ascii_case(&want_char) || c.is_empty() {
                        continue;
                    }
                    let m = ax::attr(&item, "AXMenuItemCmdModifiers").and_then(|v| i64_of(v.ptr())).unwrap_or(0);
                    let enabled = ax::attr(&item, "AXEnabled").and_then(|v| bool_of(v.ptr())).unwrap_or(true);
                    if std::env::var_os("THUNDER_DEBUG").is_some() {
                        eprintln!("[menu] {:?} char={c:?} mods={m} want={want_mods} enabled={enabled}", ax::attr_string(&item, "AXTitle"));
                    }
                    if m == want_mods && enabled {
                        return ax::perform(&item, "AXPress").is_ok();
                    }
                }
            }
        }
        false
    }

    pub fn set_value(&mut self, pid: Pid, id: u32, value: &str, submit: bool) -> Result<()> {
        self.guard(pid)?;
        self.sync(pid);
        let el = self.element(pid, id)?;
        if let Some(f) = ax::frame(&el) {
            cursor::move_to(f.center().x, f.center().y, self.sessions.get(&pid).and_then(|s| s.window_id));
        }
        let role = ax::attr_string(&el, "AXRole").unwrap_or_default();
        let v: Obj = if matches!(role.as_str(), "AXSlider" | "AXIncrementor" | "AXLevelIndicator") {
            value.parse::<f64>().map(cfnum_f64).unwrap_or_else(|_| cfstr(value))
        } else {
            cfstr(value)
        };
        ax::set_attr(&el, "AXValue", &v)
            .map_err(|e| format!("Element {id} does not accept a value (AX error {e}). Click it and use typeText instead."))?;
        // Browser address bars: a value alone does nothing, so submit it like the user would.
        let label = format!(
            "{} {}",
            ax::attr_string(&el, "AXDescription").unwrap_or_default(),
            ax::attr_string(&el, "AXPlaceholderValue").unwrap_or_default()
        )
        .to_lowercase();
        let address_bar = role == "AXTextField"
            && (label.contains("address") || label.contains("type a url") || label.contains("search or enter website"));
        if submit || address_bar {
            let t = ax::set_attr(&el, "AXFocused", &Obj::retained(unsafe { kCFBooleanTrue }).unwrap());
            let _ = t;
            self.with_keyboard_focus(pid, |t| input::press(t, 36, 0, Duration::from_millis(10)))?;
        }
        self.done(pid);
        Ok(())
    }

    pub fn select_text(&mut self, pid: Pid, id: u32, text: &str, prefix: Option<&str>, suffix: Option<&str>) -> Result<()> {
        self.guard(pid)?;
        self.sync(pid);
        let el = self.element(pid, id)?;
        if text.is_empty() {
            return Err("selectText needs non-empty text.".into());
        }
        let value = ax::attr_string(&el, "AXValue").ok_or_else(|| format!("Element {id} has no text value."))?;
        let start = find_text(&value, text, prefix, suffix).ok_or_else(|| format!("Text {text:?} not found in element {id}."))?;
        let u16_start = value[..start].encode_utf16().count();
        let u16_len = text.encode_utf16().count();
        ax::set_attr(&el, "AXSelectedTextRange", &ax_range(u16_start, u16_len))
            .map_err(|e| format!("Could not select text (AX error {e})."))?;
        self.done(pid);
        Ok(())
    }

    pub fn secondary_action(&mut self, pid: Pid, id: u32, action: &str) -> Result<()> {
        self.guard(pid)?;
        self.sync(pid);
        let el = self.element(pid, id)?;
        let name = ax::resolve_action(&el, action).ok_or_else(|| {
            let avail: Vec<String> = ax::action_names(&el).iter().map(|a| ax::humanize_action(a)).collect();
            format!("Element {id} has no action {action:?}. Available: {}", avail.join(", "))
        })?;
        let front = apps::frontmost_pid();
        ax::perform(&el, &name).map_err(|e| format!("Action {action:?} failed (AX error {e})."))?;
        keep_front(front, pid);
        self.done(pid);
        Ok(())
    }

    pub fn paste(&mut self, pid: Pid, text: &str) -> Result<()> {
        self.guard(pid)?;
        self.sync(pid);
        super::clipboard::with_text(text, || {
            if !self.press_menu_shortcut(pid, 9 /* v */, input::COMMAND) {
                let _ = self.with_keyboard_focus(pid, |t| input::press(t, 9, input::COMMAND, Duration::from_millis(20)));
                self.posted(pid);
            }
        });
        self.done(pid);
        Ok(())
    }

    /// Press Save on a standard macOS save panel shown by `pid` (as a window or a
    /// sheet), keeping its suggested name and folder. Needs no focus. Returns
    /// whether a panel was found and confirmed.
    pub fn confirm_save_panel(&mut self, pid: Pid) -> Result<bool> {
        let app = ax::app_element(pid);
        let mut panels = Vec::new();
        for w in ax::attr_elems(&app, "AXWindows") {
            if ax::attr_string(&w, "AXIdentifier").as_deref() == Some("save-panel") {
                panels.push(w.clone());
            }
            for c in ax::attr_elems(&w, "AXChildren") {
                if ax::attr_string(&c, "AXRole").as_deref() == Some("AXSheet")
                    && ax::attr_string(&c, "AXIdentifier").as_deref() == Some("save-panel")
                {
                    panels.push(c);
                }
            }
        }
        for p in panels {
            if let Some(ok) = find_identifier(&p, "OKButton", 600) {
                return Ok(ax::perform(&ok, "AXPress").is_ok());
            }
        }
        Ok(false)
    }

    /// The app's own windows as accessibility sees them: what getAXState({window}) accepts.
    pub fn app_windows(&mut self, pid: Pid) -> Result<serde_json::Value> {
        let s = self.session(pid)?;
        let focused = ax::attr_elem(&s.app, "AXFocusedWindow");
        let list: Vec<serde_json::Value> = ax::attr_elems(&s.app, "AXWindows")
            .iter()
            .map(|w| {
                let f = ax::frame(w).unwrap_or_default();
                let flag = |a: &str| ax::attr(w, a).and_then(|v| bool_of(v.ptr())).unwrap_or(false);
                serde_json::json!({
                    "window_id": ax::window_id(w),
                    "title": ax::attr_string(w, "AXTitle").unwrap_or_default(),
                    "bounds": [f.origin.x, f.origin.y, f.size.width, f.size.height],
                    "focused": focused.as_ref() == Some(w),
                    "main": flag("AXMain"),
                    "minimized": flag("AXMinimized"),
                })
            })
            .collect();
        Ok(serde_json::Value::Array(list))
    }

    pub fn windows(&self, pid: Option<Pid>) -> Vec<apps::WindowInfo> {
        apps::windows(pid).into_iter().filter(|w| w.layer == 0 && w.bounds[2] > 1.0).collect()
    }
}

const TERMINALS: &[&str] = &[
    "com.apple.Terminal",
    "com.googlecode.iterm2",
    "dev.warp.Warp-Stable",
    "com.mitchellh.ghostty",
    "net.kovidgoyal.kitty",
    "org.alacritty",
    "io.alacritty",
    "com.github.wez.wezterm",
    "co.zeit.hyper",
];

/// Terminals are refused by default: typing into the agent's own terminal runs
/// commands. THUNDER_ALLOW_TERMINALS=1 lifts that; THUNDER_DENY_APPS adds more
/// (comma-separated names or bundle IDs).
fn check_allowed(info: &AppInfo) -> Result<()> {
    let id = info.bundle_id.as_deref().unwrap_or("");
    let terminal = TERMINALS.contains(&id) && std::env::var("THUNDER_ALLOW_TERMINALS").map_or(true, |v| v != "1");
    let denied = std::env::var("THUNDER_DENY_APPS")
        .unwrap_or_default()
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .any(|d| d.eq_ignore_ascii_case(id) || d.eq_ignore_ascii_case(&info.name));
    if terminal || denied || id == "com.thunder.computer-use" {
        return Err(format!(
            "Controlling '{}' is not allowed{}.",
            info.name,
            if terminal { " (terminal apps are blocked by default; set THUNDER_ALLOW_TERMINALS=1 to allow)" } else { "" }
        ));
    }
    Ok(())
}

const ACCESSIBILITY_HELP: &str = "Accessibility permission is required. Grant it to the app that launched this server (your terminal or MCP client) in System Settings > Privacy & Security > Accessibility, then restart the MCP client.";

/// ponytail: the one-call subtree copy (AXUIElementCopyHierarchy) can't cull
/// offscreen content and measured 1.5-4x slower than the culled walk on WebKit,
/// Chromium and SwiftUI apps. Opt in with THUNDER_ONE_CALL=1 for apps with huge,
/// fully visible trees.
fn one_call() -> bool {
    std::env::var("THUNDER_ONE_CALL").is_ok_and(|v| v == "1")
}

fn pick_window_for(app: &Elem, choice: Option<&str>) -> (Option<Elem>, String) {
    if let Some(c) = choice {
        let id: Option<u32> = c.parse().ok();
        let lc = c.to_lowercase();
        let w = ax::attr_elems(app, "AXWindows").into_iter().find(|w| match id {
            Some(id) => ax::window_id(w) == Some(id),
            None => ax::attr_string(w, "AXTitle").is_some_and(|t| t.to_lowercase().contains(&lc)),
        });
        let title = w.as_ref().and_then(|w| ax::attr_string(w, "AXTitle")).unwrap_or_default();
        return (w, title);
    }
    pick_window(app)
}

fn pick_window(app: &Elem) -> (Option<Elem>, String) {
    let w = ax::attr_elem(app, "AXFocusedWindow")
        .or_else(|| ax::attr_elem(app, "AXMainWindow"))
        .or_else(|| ax::attr_elems(app, "AXWindows").into_iter().next());
    let title = w.as_ref().and_then(|w| ax::attr_string(w, "AXTitle")).unwrap_or_default();
    (w, title)
}

fn focus_footer(s: &Session, lines: &[Line]) -> String {
    let mut out = String::new();
    if let Some(f) = ax::attr_elem(&s.app, "AXFocusedUIElement") {
        if let Some(id) = s.ids.find(&f)
            && let Some(l) = lines.iter().find(|l| l.id == id)
        {
            let _ = write!(out, "The focused UI element is {id} {}", l.body);
        }
        if let Some(sel) = ax::attr_string(&f, "AXSelectedText").filter(|t| !t.trim().is_empty()) {
            let sel: String = sel.chars().take(2000).collect();
            let _ = write!(out, "\nSelected text: ```{sel}```");
        }
    }
    out
}

fn find_by_body(n: &Node<Elem>, body: &str, out: &mut Vec<Elem>) {
    let mut probe = n.clone();
    probe.children.clear();
    let mut ids: IdMap<Elem> = IdMap::default();
    if let Some(l) = ids.render(&probe).first()
        && l.body == body
        && let Some(h) = &n.handle
    {
        out.push(h.clone());
    }
    for c in &n.children {
        find_by_body(c, body, out);
    }
}

/// Fill secondary actions for elements where they matter, with a cap on calls.
fn decorate_actions(n: &mut Node<Elem>, budget: &mut usize) {
    const ROLES: &[&str] = &[
        "AXRow",
        "AXCell",
        "AXOutlineRow",
        "AXDisclosureTriangle",
        "AXMenuButton",
        "AXComboBox",
        "AXIncrementor",
        "AXSlider",
        "AXStaticText",
        "AXImage",
        "AXGroup",
    ];
    if *budget < 250
        && ROLES.contains(&n.raw_role.as_str())
        && let Some(h) = &n.handle
    {
        *budget += 1;
        n.actions = ax::secondary_actions(h);
        // Every web element can show a context menu; listing it everywhere is noise.
        if matches!(n.raw_role.as_str(), "AXGroup" | "AXStaticText" | "AXImage") {
            n.actions.retain(|a| a != "Show Menu");
        }
    }
    for c in &mut n.children {
        decorate_actions(c, budget);
    }
}

/// Roles where AXPress is the faithful, focus-free equivalent of a click.
fn prefers_press(el: &Elem) -> bool {
    let role = ax::attr_string(el, "AXRole").unwrap_or_default();
    matches!(
        role.as_str(),
        "AXButton"
            | "AXCheckBox"
            | "AXRadioButton"
            | "AXMenuItem"
            | "AXMenuBarItem"
            | "AXMenuButton"
            | "AXPopUpButton"
            | "AXLink"
            | "AXTab"
            | "AXDisclosureTriangle"
            | "AXSwitch"
            | "AXToggle"
    ) && ax::action_names(el).iter().any(|a| a == "AXPress")
}

/// If acting made the target app steal the foreground, give it back to the user's app.
/// Activation happens asynchronously, so watch briefly off the hot path.
pub fn keep_front(before: Option<Pid>, target: Pid) {
    let Some(prev) = before else { return };
    if prev == target {
        return;
    }
    std::thread::spawn(move || {
        for _ in 0..8 {
            if apps::frontmost_pid() == Some(target) {
                // Within this short window the activation is almost surely ours:
                // never leave the user's focus taken.
                super::focus::set_front(prev);
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });
}

/// Breadth-first search for a descendant with an AXIdentifier, visiting at most `cap` elements.
fn find_identifier(root: &Elem, id: &str, cap: usize) -> Option<Elem> {
    let mut queue = std::collections::VecDeque::from([root.clone()]);
    let mut seen = 0;
    while let Some(el) = queue.pop_front() {
        seen += 1;
        if seen > cap {
            return None;
        }
        if ax::attr_string(&el, "AXIdentifier").as_deref() == Some(id) {
            return Some(el);
        }
        queue.extend(ax::attr_elems(&el, "AXChildren"));
    }
    None
}

/// Byte offset of the first `text` in `value` with the given neighbours.
fn find_text(value: &str, text: &str, prefix: Option<&str>, suffix: Option<&str>) -> Option<usize> {
    if text.is_empty() {
        return None;
    }
    value
        .match_indices(text)
        .map(|(at, _)| at)
        .find(|&at| prefix.is_none_or(|p| value[..at].ends_with(p)) && suffix.is_none_or(|s| value[at + text.len()..].starts_with(s)))
}

/// Frame of the element itself if it is a scroll area, else of its nearest scroll-area ancestor.
fn scroll_area_frame(el: &Elem) -> Option<CGRect> {
    let mut cur = el.clone();
    for _ in 0..8 {
        if ax::attr_string(&cur, "AXRole").as_deref() == Some("AXScrollArea") {
            return ax::frame(&cur);
        }
        cur = ax::attr_elem(&cur, "AXParent")?;
    }
    None
}

fn key_char(code: u16) -> Option<String> {
    const LOWER: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`";
    LOWER.chars().nth(code as usize).filter(|c| *c != '\0').map(|c| c.to_string())
}

#[cfg(test)]
mod tests {
    #[test]
    fn find_text() {
        let v = "é one é two one";
        assert_eq!(super::find_text(v, "one", None, None), Some(3));
        assert_eq!(super::find_text(v, "one", None, Some("")), Some(3));
        assert_eq!(super::find_text(v, "one", Some("two "), None), Some(v.rfind("one").unwrap()));
        assert_eq!(super::find_text(v, "", Some("x"), None), None);
        assert_eq!(super::find_text(v, "zzz", None, None), None);
        assert_eq!(super::find_text("ab", "b", Some("x"), None), None);
        assert_eq!(super::find_text("ab", "a", None, Some("b")), Some(0));
    }

    #[test]
    fn key_chars() {
        assert_eq!(super::key_char(0).as_deref(), Some("a"));
        assert_eq!(super::key_char(50).as_deref(), Some("`"));
        assert_eq!(super::key_char(10), None, "unused slot");
        assert_eq!(super::key_char(500), None);
        // Inverse of the input module's table.
        for c in ('a'..='z').chain('0'..='9') {
            let (code, _) = crate::mac::input::keycode_for_char(c).unwrap();
            assert_eq!(super::key_char(code), Some(c.to_string()));
        }
    }

    #[test]
    fn allowed_apps() {
        use crate::mac::apps::AppInfo;
        let app = |name: &str, id: &str| AppInfo {
            name: name.into(),
            bundle_id: Some(id.into()),
            pid: 1,
            active: false,
            hidden: false,
            path: None,
        };
        assert!(super::check_allowed(&app("TextEdit", "com.apple.TextEdit")).is_ok());
        assert!(super::check_allowed(&app("thunder", "com.thunder.computer-use")).is_err());
        if std::env::var_os("THUNDER_ALLOW_TERMINALS").is_none() {
            let e = super::check_allowed(&app("Terminal", "com.apple.Terminal")).unwrap_err();
            assert!(e.contains("THUNDER_ALLOW_TERMINALS"), "{e}");
        }
    }
}
