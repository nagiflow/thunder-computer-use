//! Running apps, launching without activation, and window lists.

use super::cf::*;
use objc2::rc::Retained;
use objc2_app_kit::{NSApplicationActivationPolicy, NSRunningApplication, NSWorkspace, NSWorkspaceOpenConfiguration};
use objc2_foundation::{NSString, NSURL};
use serde::Serialize;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub name: String,
    pub bundle_id: Option<String>,
    pub pid: i32,
    pub active: bool,
    pub hidden: bool,
    #[serde(skip)]
    pub path: Option<String>,
}

fn info(app: &NSRunningApplication) -> AppInfo {
    AppInfo {
        name: app.localizedName().map(|s| s.to_string()).unwrap_or_default(),
        bundle_id: app.bundleIdentifier().map(|s| s.to_string()),
        pid: app.processIdentifier(),
        active: app.isActive(),
        hidden: app.isHidden(),
        path: app.bundleURL().and_then(|u| u.path()).map(|p| p.to_string()),
    }
}

/// Regular (dock) apps, frontmost first.
pub fn running_apps() -> Vec<AppInfo> {
    let ws = NSWorkspace::sharedWorkspace();
    let mut out: Vec<AppInfo> = ws
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() == NSApplicationActivationPolicy::Regular && !a.isTerminated())
        .map(|a| info(&a))
        .collect();
    out.sort_by_key(|a| !a.active);
    out
}

pub fn frontmost_pid() -> Option<i32> {
    NSWorkspace::sharedWorkspace().frontmostApplication().map(|a| a.processIdentifier())
}

pub fn running_app(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

fn norm(s: &str) -> String {
    s.trim().trim_end_matches(".app").to_lowercase()
}

/// Find a running app by name, bundle id, or path.
pub fn find_running(query: &str) -> Option<AppInfo> {
    let q = norm(query);
    let apps = running_apps_all();
    // "pid:1234" picks one instance when several copies of an app run.
    if let Some(pid) = q.strip_prefix("pid:").and_then(|p| p.trim().parse::<i32>().ok()) {
        return apps.into_iter().find(|a| a.pid == pid);
    }
    apps.iter()
        .find(|a| a.bundle_id.as_deref().map(norm).as_deref() == Some(q.as_str()))
        .or_else(|| apps.iter().find(|a| norm(&a.name) == q))
        .or_else(|| apps.iter().find(|a| a.path.as_deref().is_some_and(|p| norm(p) == q || norm(p).ends_with(&format!("/{q}")))))
        .cloned()
}

fn running_apps_all() -> Vec<AppInfo> {
    NSWorkspace::sharedWorkspace()
        .runningApplications()
        .iter()
        .filter(|a| a.activationPolicy() != NSApplicationActivationPolicy::Prohibited && !a.isTerminated())
        .map(|a| info(&a))
        .collect()
}

/// Locate an installed app bundle by bundle id, path, or name.
pub fn find_installed(query: &str) -> Option<String> {
    let q = query.trim();
    if q.starts_with('/') && std::path::Path::new(q).exists() {
        return Some(q.to_string());
    }
    let ws = NSWorkspace::sharedWorkspace();
    if q.contains('.')
        && !q.contains(' ')
        && let Some(url) = ws.URLForApplicationWithBundleIdentifier(&NSString::from_str(q))
        && let Some(p) = url.path()
    {
        return Some(p.to_string());
    }
    let name = format!("{}.app", q.trim_end_matches(".app"));
    let home = std::env::var("HOME").unwrap_or_default();
    let dirs = [
        "/Applications".to_string(),
        "/System/Applications".to_string(),
        "/System/Applications/Utilities".to_string(),
        "/Applications/Utilities".to_string(),
        format!("{home}/Applications"),
        "/System/Library/CoreServices".to_string(),
    ];
    for d in &dirs {
        let p = format!("{d}/{name}");
        if std::path::Path::new(&p).exists() {
            return Some(p);
        }
    }
    // Case-insensitive scan of the main folders.
    let lname = name.to_lowercase();
    for d in &dirs {
        if let Ok(rd) = std::fs::read_dir(d) {
            for e in rd.flatten() {
                if e.file_name().to_string_lossy().to_lowercase() == lname {
                    return Some(e.path().to_string_lossy().into_owned());
                }
            }
        }
    }
    None
}

/// Launch an app in the background (no activation) and wait for its pid.
pub fn launch(path: &str) -> Result<AppInfo, String> {
    let ws = NSWorkspace::sharedWorkspace();
    let url = NSURL::fileURLWithPath(&NSString::from_str(path));
    let cfg = NSWorkspaceOpenConfiguration::configuration();
    cfg.setActivates(false);
    ws.openApplicationAtURL_configuration_completionHandler(&url, &cfg, None);
    let deadline = Instant::now() + Duration::from_secs(15);
    let bundle_name = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    while Instant::now() < deadline {
        if let Some(a) = running_apps_all().into_iter().find(|a| a.path.as_deref() == Some(path) || a.name == bundle_name) {
            return Ok(a);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(format!("timed out launching {path}"))
}

#[derive(Debug, Clone, Serialize)]
pub struct WindowInfo {
    pub window_id: u32,
    pub pid: i32,
    pub app: String,
    pub title: String,
    pub bounds: [f64; 4],
    pub on_screen: bool,
    pub layer: i64,
}

/// All windows, front to back. Titles need Screen Recording permission.
pub fn windows(pid: Option<i32>) -> Vec<WindowInfo> {
    // kCGWindowListOptionAll(0) | kCGWindowListExcludeDesktopElements(16)
    let Some(list) = Obj::owned(unsafe { CGWindowListCopyWindowInfo(16, 0) }) else {
        return vec![];
    };
    let mut out = Vec::new();
    for d in array_items(list.ptr()) {
        let d = d.ptr();
        let wpid = i64_of(dict_get(d, "kCGWindowOwnerPID")).unwrap_or(-1) as i32;
        if pid.is_some_and(|p| p != wpid) {
            continue;
        }
        let b = dict_get(d, "kCGWindowBounds");
        let num = |k: &str| {
            if b.is_null() { 0.0 } else { text_of(dict_get(b, k)).and_then(|s| s.parse().ok()).unwrap_or(0.0) }
        };
        out.push(WindowInfo {
            window_id: i64_of(dict_get(d, "kCGWindowNumber")).unwrap_or(0) as u32,
            pid: wpid,
            app: string_of(dict_get(d, "kCGWindowOwnerName")).unwrap_or_default(),
            title: string_of(dict_get(d, "kCGWindowName")).unwrap_or_default(),
            bounds: [num("X"), num("Y"), num("Width"), num("Height")],
            on_screen: bool_of(dict_get(d, "kCGWindowIsOnscreen")).unwrap_or(false),
            layer: i64_of(dict_get(d, "kCGWindowLayer")).unwrap_or(0),
        });
    }
    out
}

/// The app's topmost normal-layer window containing `p`, if any.
pub fn window_at(pid: i32, p: CGPoint) -> Option<WindowInfo> {
    windows(Some(pid)).into_iter().find(|w| {
        let r = CGRect { origin: CGPoint { x: w.bounds[0], y: w.bounds[1] }, size: CGSize { width: w.bounds[2], height: w.bounds[3] } };
        w.layer >= 0 && w.bounds[2] > 1.0 && r.contains(p)
    })
}

/// Is this a Chromium- or Electron-based app (slower AX, needs web accessibility on)?
pub fn is_chromium_like(path: Option<&str>, bundle_id: Option<&str>) -> bool {
    const IDS: &[&str] = &[
        "com.google.Chrome",
        "com.microsoft.edgemac",
        "com.brave.Browser",
        "company.thebrowser.Browser",
        "com.vivaldi.Vivaldi",
        "com.operasoftware.Opera",
        "org.chromium.Chromium",
    ];
    if bundle_id.is_some_and(|b| IDS.iter().any(|i| b.starts_with(i))) {
        return true;
    }
    let Some(p) = path else { return false };
    let fw = format!("{p}/Contents/Frameworks");
    std::fs::read_dir(fw)
        .map(|rd| {
            rd.flatten().any(|e| {
                let n = e.file_name().to_string_lossy().to_string();
                n.starts_with("Electron Framework") || n.contains("Chromium") || n.ends_with("Framework.framework") && n.contains("Chrome")
            })
        })
        .unwrap_or(false)
}

pub fn is_browser(bundle_id: Option<&str>) -> bool {
    bundle_id.is_some_and(|b| {
        [
            "com.apple.Safari",
            "com.google.Chrome",
            "org.mozilla.firefox",
            "com.microsoft.edgemac",
            "com.brave.Browser",
            "company.thebrowser.Browser",
            "com.vivaldi.Vivaldi",
            "com.operasoftware.Opera",
        ]
        .iter()
        .any(|i| b.starts_with(i))
    })
}
