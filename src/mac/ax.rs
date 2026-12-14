//! Accessibility reads: one-call subtree fetch with a per-element fallback,
//! conversion to the neutral tree, and element helpers.
#![allow(non_upper_case_globals)]

use super::cf::*;
use crate::tree::Node;
use std::collections::HashMap;
use std::sync::OnceLock;

pub type Elem = Obj;

/// Attributes read for every element. Element-valued attributes other than
/// AXChildren are deliberately absent: the hierarchy call would follow them.
const ATTRS: &[&str] = &[
    "AXRole",
    "AXSubrole",
    "AXRoleDescription",
    "AXTitle",
    "AXDescription",
    "AXValue",
    "AXPlaceholderValue",
    "AXIdentifier",
    "AXURL",
    "AXEnabled",
    "AXSelected",
    "AXExpanded",
    "AXPosition",
    "AXSize",
    "AXChildren",
];
const I_ROLE: usize = 0;
const I_SUBROLE: usize = 1;
const I_ROLEDESC: usize = 2;
const I_TITLE: usize = 3;
const I_DESC: usize = 4;
const I_VALUE: usize = 5;
const I_PLACEHOLDER: usize = 6;
const I_ID: usize = 7;
const I_URL: usize = 8;
const I_ENABLED: usize = 9;
const I_SELECTED: usize = 10;
const I_EXPANDED: usize = 11;
const I_POS: usize = 12;
const I_SIZE: usize = 13;
const I_CHILDREN: usize = 14;

const MAX_NODES: usize = 4000;
const MAX_DEPTH: usize = 64;
/// Children beyond this are filtered to the visible ones.
const MAX_CHILDREN: usize = 60;

pub fn attr(el: &Elem, name: &str) -> Option<Obj> {
    let n = cfstr(name);
    let mut out: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyAttributeValue(el.ptr(), n.ptr(), &mut out) };
    if err == kAXErrorSuccess { Obj::owned(out) } else { None }
}

pub fn attr_err(el: &Elem, name: &str) -> Result<Option<Obj>, AXError> {
    let n = cfstr(name);
    let mut out: CFTypeRef = std::ptr::null();
    match unsafe { AXUIElementCopyAttributeValue(el.ptr(), n.ptr(), &mut out) } {
        kAXErrorSuccess => Ok(Obj::owned(out)),
        -25212 /* no value */ | -25205 /* unsupported attribute */ => Ok(None),
        e => Err(e),
    }
}

pub fn attr_string(el: &Elem, name: &str) -> Option<String> {
    attr(el, name).and_then(|v| text_of(v.ptr()))
}

pub fn attr_elem(el: &Elem, name: &str) -> Option<Elem> {
    attr(el, name).filter(|v| is_ax_element(v.ptr()))
}

pub fn attr_elems(el: &Elem, name: &str) -> Vec<Elem> {
    attr(el, name).map(|v| array_items(v.ptr()).into_iter().filter(|e| is_ax_element(e.ptr())).collect()).unwrap_or_default()
}

pub fn set_attr(el: &Elem, name: &str, value: &Obj) -> Result<(), AXError> {
    let n = cfstr(name);
    match unsafe { AXUIElementSetAttributeValue(el.ptr(), n.ptr(), value.ptr()) } {
        kAXErrorSuccess => Ok(()),
        e => Err(e),
    }
}

pub fn perform(el: &Elem, action: &str) -> Result<(), AXError> {
    let n = cfstr(action);
    match unsafe { AXUIElementPerformAction(el.ptr(), n.ptr()) } {
        kAXErrorSuccess => Ok(()),
        e => Err(e),
    }
}

pub fn action_names(el: &Elem) -> Vec<String> {
    let mut out: CFTypeRef = std::ptr::null();
    if unsafe { AXUIElementCopyActionNames(el.ptr(), &mut out) } != kAXErrorSuccess {
        return vec![];
    }
    Obj::owned(out).map(|a| array_items(a.ptr()).iter().filter_map(|s| string_of(s.ptr())).collect()).unwrap_or_default()
}

pub fn frame(el: &Elem) -> Option<CGRect> {
    let p = attr(el, "AXPosition").and_then(|v| point_of(v.ptr()))?;
    let s = attr(el, "AXSize").and_then(|v| size_of(v.ptr()))?;
    Some(CGRect { origin: p, size: s })
}

pub fn is_alive(el: &Elem) -> bool {
    !matches!(attr_err(el, "AXRole"), Err(kAXErrorInvalidUIElement))
}

pub fn app_element(pid: Pid) -> Elem {
    let el = Obj::owned(unsafe { AXUIElementCreateApplication(pid) }).expect("AXUIElementCreateApplication");
    // A hung app must not hang us: cap every message to this app.
    unsafe { AXUIElementSetMessagingTimeout(el.ptr(), 3.0) };
    el
}

/// Window ID (CGWindowID) of an AX window, via the private `_AXUIElementGetWindow`.
pub fn window_id(win: &Elem) -> Option<u32> {
    type F = unsafe extern "C" fn(CFTypeRef, *mut u32) -> AXError;
    static F_: OnceLock<usize> = OnceLock::new();
    let f = *F_.get_or_init(|| dlsym(None, "_AXUIElementGetWindow") as usize);
    if f == 0 {
        return None;
    }
    let f: F = unsafe { std::mem::transmute(f) };
    let mut wid = 0u32;
    (unsafe { f(win.ptr(), &mut wid) } == kAXErrorSuccess && wid != 0).then_some(wid)
}

/// Ask Chromium/Electron apps to expose their full web accessibility tree.
pub fn enable_web_accessibility(app: &Elem) {
    let t = Obj::retained(unsafe { kCFBooleanTrue }).unwrap();
    if set_attr(app, "AXManualAccessibility", &t).is_err() {
        let _ = set_attr(app, "AXEnhancedUserInterface", &t);
    }
}

type HierarchyFn = unsafe extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, *mut CFTypeRef) -> AXError;

struct Hierarchy {
    f: HierarchyFn,
    options: Obj,
}
unsafe impl Send for Hierarchy {}
unsafe impl Sync for Hierarchy {}

fn hierarchy_api() -> Option<&'static Hierarchy> {
    static H: OnceLock<Option<Hierarchy>> = OnceLock::new();
    H.get_or_init(|| {
        if std::env::var("THUNDER_NO_HIERARCHY").is_ok_and(|v| v == "1") {
            return None;
        }
        let f = dlsym(None, "AXUIElementCopyHierarchy");
        if f.is_null() {
            return None;
        }
        let key = |name: &str| -> Option<CFTypeRef> {
            let p = dlsym(None, name) as *const CFTypeRef;
            (!p.is_null()).then(|| unsafe { *p })
        };
        let arr_attrs = cfarray(&[cfstr("AXChildren").ptr()]);
        let skip = cfarray(&[cfstr("AXParent").ptr(), cfstr("AXTopLevelUIElement").ptr(), cfstr("AXWindow").ptr()]);
        let max = cfnum(MAX_CHILDREN as i64 * 4);
        let f_ = unsafe { kCFBooleanFalse };
        let options = cfdict(&[
            (key("kAXUIElementCopyHierarchyArrayAttributesKey")?, arr_attrs.ptr()),
            (key("kAXUIElementCopyHierarchySkipInspectionForAttributesKey")?, skip.ptr()),
            (key("kAXUIElementCopyHierarchyMaxArrayCountKey")?, max.ptr()),
            (key("kAXUIElementCopyHierarchyReturnAttributeErrorsKey")?, f_),
            (key("kAXUIElementCopyHierarchyTruncateStringsKey")?, unsafe { kCFBooleanTrue }),
        ]);
        Some(Hierarchy { f: unsafe { std::mem::transmute::<*mut std::ffi::c_void, HierarchyFn>(f) }, options })
    })
    .as_ref()
}

fn attr_names() -> &'static Obj {
    static A: OnceLock<Obj> = OnceLock::new();
    A.get_or_init(|| {
        let names: Vec<Obj> = ATTRS.iter().map(|a| cfstr(a)).collect();
        cfarray(&names.iter().map(|n| n.ptr()).collect::<Vec<_>>())
    })
}

type Values = Vec<Option<Obj>>;

/// Read all of ATTRS for every element under `root` in one cross-process call.
fn fetch_hierarchy(root: &Elem) -> Option<HashMap<Elem, Values>> {
    let h = hierarchy_api()?;
    let mut out: CFTypeRef = std::ptr::null();
    let err = unsafe { (h.f)(root.ptr(), attr_names().ptr(), h.options.ptr(), &mut out) };
    // -25238: partial result, still usable.
    if err != kAXErrorSuccess && err != -25238 {
        return None;
    }
    let dict = Obj::owned(out)?;
    if dict.type_id() != unsafe { CFDictionaryGetTypeID() } {
        return None;
    }
    let names: Vec<Obj> = ATTRS.iter().map(|a| cfstr(a)).collect();
    let mut map = HashMap::new();
    for (k, v) in dict_entries(dict.ptr()) {
        if !is_ax_element(k) || v.is_null() || unsafe { CFGetTypeID(v) != CFDictionaryGetTypeID() } {
            continue;
        }
        let vals: Values = names
            .iter()
            .map(|n| {
                let wrapped = unsafe { CFDictionaryGetValue(v, n.ptr()) };
                if wrapped.is_null() || unsafe { CFGetTypeID(wrapped) != CFDictionaryGetTypeID() } {
                    return None;
                }
                let val = dict_get(wrapped, "value");
                if val.is_null() || unsafe { CFGetTypeID(val) == CFNullGetTypeID() } {
                    return None;
                }
                if unsafe { CFGetTypeID(val) == AXValueGetTypeID() && AXValueGetType(val) == kAXValueAXErrorType } {
                    return None;
                }
                Obj::retained(val)
            })
            .collect();
        map.insert(Obj::retained(k).unwrap(), vals);
    }
    Some(map)
}

/// Per-element fallback: one batched read of ATTRS.
fn fetch_one(el: &Elem) -> Values {
    let mut out: CFTypeRef = std::ptr::null();
    let err = unsafe { AXUIElementCopyMultipleAttributeValues(el.ptr(), attr_names().ptr(), 0, &mut out) };
    let arr = if err == kAXErrorSuccess { Obj::owned(out) } else { None };
    let Some(arr) = arr else {
        return vec![None; ATTRS.len()];
    };
    let n = unsafe { CFArrayGetCount(arr.ptr()) } as usize;
    (0..ATTRS.len())
        .map(|i| {
            if i >= n {
                return None;
            }
            let v = unsafe { CFArrayGetValueAtIndex(arr.ptr(), i as CFIndex) };
            if v.is_null() || unsafe { CFGetTypeID(v) == CFNullGetTypeID() } {
                return None;
            }
            if unsafe { CFGetTypeID(v) == AXValueGetTypeID() && AXValueGetType(v) == kAXValueAXErrorType } {
                return None;
            }
            Obj::retained(v)
        })
        .collect()
}

pub struct Fetch {
    pub tree: Node<Elem>,
    pub elements: usize,
    pub used_hierarchy: bool,
}

/// Capture the subtree under `root` (usually a window), clipped to `visible`.
/// `one_call`: use the one-call subtree copy (fast for native apps; Chromium serves it
/// slowly and without culling, so a culled walk is faster there).
pub fn capture(root: &Elem, visible: Option<CGRect>, one_call: bool) -> Fetch {
    let t0 = now();
    let map = if one_call { fetch_hierarchy(root) } else { None };
    let t_h = now() - t0;
    let used_hierarchy = map.is_some();
    let mut b = Builder {
        map: map.unwrap_or_default(),
        count: 0,
        visible,
        hierarchy_calls: 1,
        single_reads: 0,
        one_call,
        culled: 0,
        deadline: now() + 6.0,
    };
    let tree = b.build(root, 0).unwrap_or_default();
    if std::env::var_os("THUNDER_DEBUG").is_some() {
        eprintln!(
            "[capture] {} elements, {} hierarchy calls, {} single reads, {} culled, visible {:?}, first fetch {:.0} ms, total {:.0} ms",
            b.count,
            b.hierarchy_calls,
            b.single_reads,
            b.culled,
            b.visible.map(|v| (v.origin.x, v.origin.y, v.size.width, v.size.height)),
            t_h * 1000.0,
            (now() - t0) * 1000.0
        );
    }
    Fetch { tree, elements: b.count, used_hierarchy }
}

struct Builder {
    map: HashMap<Elem, Values>,
    count: usize,
    visible: Option<CGRect>,
    hierarchy_calls: usize,
    single_reads: usize,
    one_call: bool,
    culled: usize,
    /// Stop descending past this time: a slow app gets a partial tree, not a hang.
    deadline: f64,
}

impl Builder {
    fn values(&mut self, el: &Elem) -> Values {
        match self.map.remove(el) {
            Some(v) => v,
            None => {
                // Not reached by the one-call copy (e.g. a web view's page): read this
                // element directly, and try the one-call copy again from here.
                if !self.one_call {
                    self.single_reads += 1;
                    return fetch_one(el);
                }
                self.hierarchy_calls += 1;
                if let Some(sub) = fetch_hierarchy(el)
                    && !sub.is_empty()
                {
                    self.map.extend(sub);
                    if let Some(v) = self.map.remove(el) {
                        return v;
                    }
                }
                self.single_reads += 1;
                fetch_one(el)
            }
        }
    }

    fn build(&mut self, el: &Elem, depth: usize) -> Option<Node<Elem>> {
        self.count += 1;
        let v = self.values(el);
        let s = |i: usize| v[i].as_ref().and_then(|o| text_of(o.ptr())).unwrap_or_default();
        let raw_role = s(I_ROLE);
        let subrole = s(I_SUBROLE);
        let mut role = s(I_ROLEDESC);
        if role.is_empty() {
            role = raw_role.trim_start_matches("AX").to_lowercase();
        }
        let pos = v[I_POS].as_ref().and_then(|o| point_of(o.ptr()));
        let size = v[I_SIZE].as_ref().and_then(|o| size_of(o.ptr()));
        let frame = pos.zip(size).map(|(p, s)| CGRect { origin: p, size: s });
        // Offscreen subtrees (scrolled-away content) can't be acted on; skip them.
        if depth > 0
            && let (Some(f), Some(vis)) = (frame, self.visible)
        {
            // WebKit clamps scrolled-away elements to a 1-point sliver at the edge.
            let sliver = depth > 2 && (f.size.width <= 1.0 || f.size.height <= 1.0) && raw_role != "AXSplitter";
            if sliver || f.size.width > 0.0 && f.size.height > 0.0 && f.intersection(&vis).is_none() {
                self.culled += 1;
                return None;
            }
        }

        let mut flags = Vec::new();
        let container = matches!(
            raw_role.as_str(),
            "AXGroup"
                | "AXScrollArea"
                | "AXSplitGroup"
                | "AXStaticText"
                | "AXImage"
                | "AXWindow"
                | "AXList"
                | "AXTable"
                | "AXOutline"
                | "AXWebArea"
                | "AXLayoutArea"
                | "AXUnknown"
                | "AXSheet"
                | "AXToolbar"
                | "AXTabGroup"
        );
        if !container && v[I_ENABLED].as_ref().and_then(|o| bool_of(o.ptr())) == Some(false) {
            flags.push("disabled");
        }
        if v[I_SELECTED].as_ref().and_then(|o| bool_of(o.ptr())) == Some(true) {
            flags.push("selected");
        }
        let expandable = matches!(
            raw_role.as_str(),
            "AXRow"
                | "AXOutlineRow"
                | "AXDisclosureTriangle"
                | "AXComboBox"
                | "AXPopUpButton"
                | "AXMenuButton"
                | "AXButton"
                | "AXTreeItem"
                | "AXDisclosure"
        );
        match v[I_EXPANDED].as_ref().and_then(|o| bool_of(o.ptr())) {
            Some(true) if expandable => flags.push("expanded"),
            Some(false)
                if matches!(raw_role.as_str(), "AXRow" | "AXOutlineRow" | "AXDisclosureTriangle" | "AXTreeItem" | "AXDisclosure") =>
            {
                flags.push("collapsed")
            }
            _ => {}
        }
        let text_input =
            matches!(raw_role.as_str(), "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField") || subrole == "AXSearchField";
        if text_input && !flags.contains(&"disabled") {
            flags.push("settable");
        }

        // Values: show text-ish values; checkbox/radio state as on/off; skip huge non-text.
        let value = v[I_VALUE].as_ref().and_then(|o| {
            if matches!(raw_role.as_str(), "AXCheckBox" | "AXRadioButton" | "AXSwitch" | "AXToggle") || subrole == "AXSwitch" {
                return bool_of(o.ptr()).map(|b| if b { "on".to_string() } else { "off".to_string() });
            }
            text_of(o.ptr())
        });
        let (title, value) =
            if raw_role == "AXStaticText" && s(I_TITLE).is_empty() { (value.unwrap_or_default(), None) } else { (s(I_TITLE), value) };

        let url = v[I_URL].as_ref().and_then(|o| string_of(o.ptr())).filter(|u| !u.is_empty());
        let identifier = Some(s(I_ID)).filter(|i| !i.is_empty() && !looks_generated(i));

        let mut node = Node {
            handle: Some(el.clone()),
            raw_role: raw_role.clone(),
            role,
            title,
            description: s(I_DESC),
            value,
            placeholder: Some(s(I_PLACEHOLDER)).filter(|p| !p.is_empty()),
            url,
            identifier,
            flags,
            actions: vec![],
            children: vec![],
        };

        if depth >= MAX_DEPTH || self.count >= MAX_NODES || now() > self.deadline {
            return Some(node);
        }
        let mut kids: Vec<Elem> = v[I_CHILDREN].as_ref().map(|o| array_items(o.ptr())).unwrap_or_default();
        kids.retain(|k| is_ax_element(k.ptr()));
        // The one-call copy shortens long arrays; read the full list for big containers.
        if kids.len() >= MAX_CHILDREN {
            let all = attr_elems(el, "AXChildren");
            if all.len() > kids.len() {
                kids = all;
            }
        }
        if kids.len() > MAX_CHILDREN {
            kids = self.visible_children(kids);
        }
        // Children of a scroll area are only visible inside it.
        let saved = self.visible;
        if raw_role == "AXScrollArea"
            && let (Some(f), Some(v)) = (frame, self.visible)
        {
            self.visible = Some(f.intersection(&v).unwrap_or(f));
        }
        for k in kids {
            if self.count >= MAX_NODES {
                break;
            }
            node.children.extend(self.build(&k, depth + 1));
        }
        self.visible = saved;
        Some(node)
    }

    /// Long lists: keep only children whose frames intersect the visible area.
    fn visible_children(&mut self, kids: Vec<Elem>) -> Vec<Elem> {
        let Some(vis) = self.visible else {
            return kids.into_iter().take(MAX_CHILDREN * 2).collect();
        };
        kids.into_iter()
            .filter(|k| {
                let f = self.map.get(k).and_then(|v| {
                    let p = v[I_POS].as_ref().and_then(|o| point_of(o.ptr()))?;
                    let s = v[I_SIZE].as_ref().and_then(|o| size_of(o.ptr()))?;
                    Some(CGRect { origin: p, size: s })
                });
                f.or_else(|| frame(k)).is_none_or(|f| f.intersection(&vis).is_some())
            })
            .take(MAX_CHILDREN * 4)
            .collect()
    }
}

/// Auto-generated identifiers (`_NS:123`, UUIDs) are noise to the model.
fn looks_generated(id: &str) -> bool {
    id.starts_with("_NS:")
        || id.starts_with("NS") && id.chars().any(|c| c.is_ascii_digit())
        || id.len() >= 32 && id.chars().filter(|c| *c == '-').count() >= 4
}

/// Secondary actions shown to the model: everything except the primary press and noise.
pub fn secondary_actions(el: &Elem) -> Vec<String> {
    action_names(el)
        .into_iter()
        .filter(|a| !matches!(a.as_str(), "AXPress" | "AXScrollToVisible" | "AXShowDefaultUI" | "AXShowAlternateUI" | "AXZoomWindow"))
        .filter(|a| !a.starts_with("AXScroll") && !a.contains(':') && !a.starts_with("Name:"))
        .map(|a| humanize_action(&a))
        .collect()
}

/// `AXShowMenu` -> `Show Menu`.
pub fn humanize_action(a: &str) -> String {
    let a = a.strip_prefix("AX").unwrap_or(a);
    let mut out = String::new();
    for (i, c) in a.chars().enumerate() {
        if i > 0 && c.is_uppercase() {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

/// Inverse of humanize_action, matched against what the element supports.
pub fn resolve_action(el: &Elem, wanted: &str) -> Option<String> {
    let norm = |s: &str| s.to_lowercase().replace([' ', '_', '-'], "");
    let w = norm(wanted.strip_prefix("AX").unwrap_or(wanted));
    action_names(el).into_iter().find(|a| norm(a.strip_prefix("AX").unwrap_or(a)) == w || norm(&humanize_action(a)) == w)
}

#[cfg(test)]
mod tests {
    #[test]
    fn humanize() {
        assert_eq!(super::humanize_action("AXShowMenu"), "Show Menu");
        assert_eq!(super::humanize_action("AXRaise"), "Raise");
        assert_eq!(super::humanize_action("Copy"), "Copy");
        assert_eq!(super::humanize_action(""), "");
    }

    #[test]
    fn generated_identifiers() {
        assert!(super::looks_generated("_NS:123"));
        assert!(super::looks_generated("NSView42"));
        assert!(super::looks_generated("4F2A1C3B-1111-2222-3333-444455556666"));
        assert!(!super::looks_generated("saveButton"));
        assert!(!super::looks_generated("NSWindow"));
        assert!(!super::looks_generated("a-b-c-d-e"));
    }
}
