//! Background input: events go straight to the target process (CGEventPostToPid)
//! with window routing fields set, so the user's pointer and focus are untouched.

use super::cf::*;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

// CGEventType
const LEFT_DOWN: u32 = 1;
const LEFT_UP: u32 = 2;
const RIGHT_DOWN: u32 = 3;
const RIGHT_UP: u32 = 4;
const MOUSE_MOVED: u32 = 5;
const LEFT_DRAGGED: u32 = 6;
const OTHER_DOWN: u32 = 25;
const OTHER_UP: u32 = 26;

// CGEventField (some are private but stable WindowServer routing fields)
const F_PHASE: u32 = 0;
const F_CLICK_STATE: u32 = 1;
const F_BUTTON: u32 = 3;
const F_SUBTYPE: u32 = 7;
const F_TARGET_PID: u32 = 40;
const F_WINDOW_NUMBER: u32 = 51;
const F_CLICK_GROUP: u32 = 58;
const F_WINDOW_UNDER_POINTER: u32 = 91;
const F_WINDOW_THAT_CAN_HANDLE: u32 = 92;

pub const SHIFT: u64 = 0x0002_0000;
pub const CONTROL: u64 = 0x0004_0000;
pub const OPTION: u64 = 0x0008_0000;
pub const COMMAND: u64 = 0x0010_0000;
pub const FN: u64 = 0x0080_0000;

/// A private event source: our events don't pick up the user's held modifier
/// keys. They still reset the system idle time, so `mark` records when we post.
fn source() -> CFTypeRef {
    static S: OnceLock<usize> = OnceLock::new();
    *S.get_or_init(|| unsafe { CGEventSourceCreate(-1) } as usize) as CFTypeRef
}

fn set_window_location(ev: CFTypeRef, p: CGPoint) {
    type F = unsafe extern "C" fn(CFTypeRef, CGPoint);
    static F_: OnceLock<usize> = OnceLock::new();
    let f = *F_.get_or_init(|| dlsym(None, "CGEventSetWindowLocation") as usize);
    if f != 0 {
        let f: F = unsafe { std::mem::transmute(f) };
        unsafe { f(ev, p) };
    }
}

pub struct Target {
    pub pid: Pid,
    pub window_id: Option<u32>,
    /// Window origin (top-left, global coordinates) for window-local event locations.
    pub window_origin: Option<CGPoint>,
    /// Chromium/Electron/Catalyst: also deliver through SkyLight, which they need.
    pub skylight: bool,
}

fn mouse_event(t: &Target, kind: u32, at: CGPoint, button: u32, clicks: i64, flags: u64) -> Obj {
    let ev = Obj::owned(unsafe { CGEventCreateMouseEvent(source(), kind, at, button) }).expect("mouse event");
    unsafe {
        CGEventSetIntegerValueField(ev.ptr(), F_CLICK_STATE, clicks);
        CGEventSetIntegerValueField(ev.ptr(), F_BUTTON, button as i64);
        CGEventSetIntegerValueField(ev.ptr(), F_SUBTYPE, 3);
        CGEventSetIntegerValueField(ev.ptr(), F_TARGET_PID, t.pid as i64);
        if let Some(w) = t.window_id {
            CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_NUMBER, w as i64);
            CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_UNDER_POINTER, w as i64);
            CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_THAT_CAN_HANDLE, w as i64);
        }
        CGEventSetFlags(ev.ptr(), flags);
    }
    if let Some(o) = t.window_origin {
        set_window_location(ev.ptr(), CGPoint { x: at.x - o.x, y: at.y - o.y });
    }
    ev
}

fn sl_post_to_pid() -> usize {
    static F_: OnceLock<usize> = OnceLock::new();
    *F_.get_or_init(|| dlsym(Some(SKYLIGHT), "SLEventPostToPid") as usize)
}

/// Deliver to the process. SkyLight's variant reaches Chromium and Catalyst apps;
/// the public one is what plain AppKit apps read. Posting both to AppKit apps
/// duplicates events (breaks drags), so SkyLight is used only where needed.
static LAST_POST_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Note that we just posted input, so `seconds_since_user_input` can tell it from the user's.
fn mark() {
    LAST_POST_MS.store(now_ms(), Ordering::Relaxed);
}

fn post(t: &Target, ev: &Obj) {
    mark();
    let f = sl_post_to_pid();
    if t.skylight && f != 0 {
        let f: unsafe extern "C" fn(Pid, CFTypeRef) = unsafe { std::mem::transmute(f) };
        unsafe { f(t.pid, ev.ptr()) };
    }
    unsafe { CGEventPostToPid(t.pid, ev.ptr()) };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

fn phase(ev: &Obj, p: i64, group: i64) {
    unsafe {
        CGEventSetIntegerValueField(ev.ptr(), F_PHASE, p);
        CGEventSetIntegerValueField(ev.ptr(), F_CLICK_GROUP, group);
    }
}

/// Click inside a (possibly background, covered) window. A background window
/// swallows its first click to activate, so a primer click outside any content
/// goes first, all while the app is made to believe it is active.
pub fn click(t: &Target, at: CGPoint, button: Button, count: u32, flags: u64, hold: Duration, background: bool) {
    let (down, up, b) = match button {
        Button::Left => (LEFT_DOWN, LEFT_UP, 0),
        Button::Right => (RIGHT_DOWN, RIGHT_UP, 1),
        Button::Middle => (OTHER_DOWN, OTHER_UP, 2),
    };
    let group = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos()) as i64;
    let wid = t.window_id.unwrap_or(0);
    if background && wid != 0 {
        synthetic_focus(t.pid, wid, true);
    }
    let mv = mouse_event(t, MOUSE_MOVED, at, 0, 0, flags);
    phase(&mv, 2, group);
    post(t, &mv);
    std::thread::sleep(Duration::from_millis(3));
    if background && wid != 0 {
        let off = CGPoint { x: -1.0, y: -1.0 };
        let primer = Target { pid: t.pid, window_id: t.window_id, window_origin: Some(CGPoint { x: 0.0, y: 0.0 }), skylight: t.skylight };
        for (k, ph) in [(LEFT_DOWN, 1), (LEFT_UP, 2)] {
            let ev = mouse_event(&primer, k, off, 0, 1, 0);
            phase(&ev, ph, group);
            post(t, &ev);
        }
        std::thread::sleep(Duration::from_millis(primer_gap()));
    }
    for i in 1..=count.max(1) {
        let d = mouse_event(t, down, at, b, i as i64, flags);
        phase(&d, 3, group);
        post(t, &d);
        std::thread::sleep(if i == count.max(1) { hold } else { Duration::from_millis(1) });
        let u = mouse_event(t, up, at, b, i as i64, flags);
        phase(&u, 3, group);
        post(t, &u);
        if i < count {
            std::thread::sleep(Duration::from_millis(80));
        }
    }
    if background && wid != 0 {
        // Delivery is asynchronous: keep the synthetic active state until the app consumed the click.
        std::thread::sleep(Duration::from_millis(
            std::env::var("THUNDER_RELEASE_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(RELEASE_GAP_MS),
        ));
        synthetic_focus(t.pid, wid, false);
    }
}

// Measured on AppKit (TextEdit): 0 ms works for both. Chromium needs time for the
// renderer hop before the app is told it is inactive again.
const PRIMER_GAP_MS: u64 = 0;
const RELEASE_GAP_MS: u64 = 0;

fn primer_gap() -> u64 {
    std::env::var("THUNDER_PRIMER_MS").ok().and_then(|v| v.parse().ok()).unwrap_or(PRIMER_GAP_MS)
}

pub fn drag(t: &Target, from: CGPoint, to: CGPoint, background: bool) {
    let group = (std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().subsec_nanos()) as i64;
    let wid = t.window_id.unwrap_or(0);
    if background && wid != 0 {
        synthetic_focus(t.pid, wid, true);
        {
            let off = CGPoint { x: -1.0, y: -1.0 };
            let primer =
                Target { pid: t.pid, window_id: t.window_id, window_origin: Some(CGPoint { x: 0.0, y: 0.0 }), skylight: t.skylight };
            for (k, ph) in [(LEFT_DOWN, 1), (LEFT_UP, 2)] {
                let ev = mouse_event(&primer, k, off, 0, 1, 0);
                phase(&ev, ph, group);
                post(t, &ev);
            }
        }
    }
    let send = |kind: u32, p: CGPoint, ph: i64| {
        let ev = mouse_event(t, kind, p, 0, 1, 0);
        phase(&ev, ph, group);
        post(t, &ev);
    };
    send(MOUSE_MOVED, from, 2);
    send(LEFT_DOWN, from, 3);
    std::thread::sleep(Duration::from_millis(40));
    let steps = 10;
    for i in 1..=steps {
        let f = i as f64 / steps as f64;
        send(LEFT_DRAGGED, CGPoint { x: from.x + (to.x - from.x) * f, y: from.y + (to.y - from.y) * f }, 3);
        std::thread::sleep(Duration::from_millis(10));
    }
    std::thread::sleep(Duration::from_millis(30));
    send(LEFT_UP, to, 3);
    if background && wid != 0 {
        std::thread::sleep(Duration::from_millis(15));
        synthetic_focus(t.pid, wid, false);
    }
}

/// Scroll by pixels; positive dy scrolls content down (reveals what is below).
/// Sent as one continuous (trackpad-style) gesture: began, changed, ended.
pub fn scroll(t: &Target, at: CGPoint, dx: f64, dy: f64) {
    const F_IS_CONTINUOUS: u32 = 88;
    const F_SCROLL_PHASE: u32 = 99;
    // Big moves are split so apps that clamp per-event deltas still travel the whole way.
    let chunks = ((dx.abs().max(dy.abs())) / 800.0).ceil().clamp(1.0, 50.0) as i32;
    let mut phases = vec![(1i64, 0i32, 0i32)];
    for _ in 0..chunks {
        phases.push((2, (-dy / chunks as f64).round() as i32, (-dx / chunks as f64).round() as i32));
    }
    phases.push((4, 0, 0));
    for (phase, w1, w2) in phases {
        let ev = Obj::owned(unsafe {
            CGEventCreateScrollWheelEvent2(std::ptr::null(), 0 /* pixel */, 2, w1, w2, 0)
        })
        .expect("scroll event");
        unsafe {
            CGEventSetLocation(ev.ptr(), at);
            CGEventSetIntegerValueField(ev.ptr(), F_IS_CONTINUOUS, 1);
            CGEventSetIntegerValueField(ev.ptr(), F_SCROLL_PHASE, phase);
            CGEventSetIntegerValueField(ev.ptr(), F_TARGET_PID, t.pid as i64);
            if let Some(w) = t.window_id {
                CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_NUMBER, w as i64);
                CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_UNDER_POINTER, w as i64);
                CGEventSetIntegerValueField(ev.ptr(), F_WINDOW_THAT_CAN_HANDLE, w as i64);
            }
        }
        if let Some(o) = t.window_origin {
            set_window_location(ev.ptr(), CGPoint { x: at.x - o.x, y: at.y - o.y });
        }
        // One channel: deltas posted through both are applied twice.
        mark();
        unsafe { CGEventPostToPid(t.pid, ev.ptr()) };
        std::thread::sleep(Duration::from_millis(4));
    }
}

fn key_event(t: &Target, code: u16, down: bool, flags: u64, text: Option<&[u16]>) {
    let ev = Obj::owned(unsafe { CGEventCreateKeyboardEvent(source(), code, down) }).expect("key event");
    unsafe {
        CGEventSetFlags(ev.ptr(), flags);
        if let Some(u) = text {
            CGEventKeyboardSetUnicodeString(ev.ptr(), u.len(), u.as_ptr());
        }
        // One channel only: keys posted through both arrive twice.
        mark();
        CGEventPostToPid(t.pid, ev.ptr());
    }
}

/// Press one key with modifiers.
pub fn press(t: &Target, code: u16, flags: u64, hold: Duration) {
    // Modifier keys first, like a keyboard would, so apps that track them see them.
    let mods: Vec<(u64, u16)> =
        [(COMMAND, 55), (SHIFT, 56), (OPTION, 58), (CONTROL, 59), (FN, 63)].into_iter().filter(|(m, _)| flags & m != 0).collect();
    let mut cur = 0;
    for (m, c) in &mods {
        cur |= m;
        key_event(t, *c, true, cur, None);
    }
    key_event(t, code, true, flags, None);
    std::thread::sleep(hold);
    key_event(t, code, false, flags, None);
    for (m, c) in mods.iter().rev() {
        cur &= !m;
        key_event(t, *c, false, cur, None);
    }
}

/// Type text into the focused element of the target app.
pub fn type_text(t: &Target, text: &str, pace: Duration) {
    for ch in text.chars() {
        let mut buf = [0u16; 2];
        let u = ch.encode_utf16(&mut buf);
        match ch {
            '\n' | '\r' => press(t, 36, 0, Duration::from_millis(2)),
            '\t' => press(t, 48, 0, Duration::from_millis(2)),
            _ => {
                let (code, shift) = keycode_for_char(ch).unwrap_or((0, false));
                let flags = if shift { SHIFT } else { 0 };
                key_event(t, code, true, flags, Some(u));
                key_event(t, code, false, flags, Some(u));
            }
        }
        if !pace.is_zero() {
            std::thread::sleep(pace);
        }
    }
}

/// US-ANSI keycode for a character; layout-independent apps rely on the unicode string anyway.
pub fn keycode_for_char(c: char) -> Option<(u16, bool)> {
    const LOWER: &str = "asdfhgzxcv\0bqweryt123465=97-80]ou[ip\0lj'k;\\,/nm.\0\0`";
    const SHIFTED: &[(char, char)] = &[
        ('!', '1'),
        ('@', '2'),
        ('#', '3'),
        ('$', '4'),
        ('%', '5'),
        ('^', '6'),
        ('&', '7'),
        ('*', '8'),
        ('(', '9'),
        (')', '0'),
        ('_', '-'),
        ('+', '='),
        ('{', '['),
        ('}', ']'),
        ('|', '\\'),
        (':', ';'),
        ('"', '\''),
        ('<', ','),
        ('>', '.'),
        ('?', '/'),
        ('~', '`'),
    ];
    if c == ' ' {
        return Some((49, false));
    }
    let (base, shift) = if c.is_ascii_uppercase() {
        (c.to_ascii_lowercase(), true)
    } else if let Some((_, b)) = SHIFTED.iter().find(|(s, _)| *s == c) {
        (*b, true)
    } else {
        (c, false)
    };
    LOWER.chars().position(|x| x == base && x != '\0').map(|i| (i as u16, shift))
}

/// Parse xdotool-style combos: `cmd+shift+t`, `Return`, `ctrl+a`, `Page_Down`.
pub fn parse_combo(s: &str) -> Result<(u16, u64), String> {
    let mut flags = 0;
    let parts: Vec<&str> = s.split('+').map(str::trim).filter(|p| !p.is_empty()).collect();
    let Some((key, mods)) = parts.split_last() else {
        return Err(format!("empty key: {s:?}"));
    };
    for m in mods {
        flags |= match m.to_lowercase().as_str() {
            "cmd" | "command" | "super" | "meta" | "win" => COMMAND,
            "shift" => SHIFT,
            "alt" | "option" | "opt" => OPTION,
            "ctrl" | "control" => CONTROL,
            "fn" => FN,
            other => return Err(format!("unknown modifier {other:?} in {s:?}")),
        };
    }
    let k = key.to_lowercase();
    let code = match k.as_str() {
        "return" | "enter" | "kp_enter" => 36,
        "tab" => 48,
        "space" => 49,
        "backspace" | "back_space" => 51,
        "delete" | "forwarddelete" | "forward_delete" => 117,
        "escape" | "esc" => 53,
        "left" => 123,
        "right" => 124,
        "down" => 125,
        "up" => 126,
        "home" => 115,
        "end" => 119,
        "page_up" | "pageup" | "prior" => 116,
        "page_down" | "pagedown" | "next" => 121,
        "f1" => 122,
        "f2" => 120,
        "f3" => 99,
        "f4" => 118,
        "f5" => 96,
        "f6" => 97,
        "f7" => 98,
        "f8" => 100,
        "f9" => 101,
        "f10" => 109,
        "f11" => 103,
        "f12" => 111,
        "minus" => 27,
        "equal" | "plus" => 24,
        "comma" => 43,
        "period" => 47,
        "slash" => 44,
        "backslash" => 42,
        "semicolon" => 41,
        "apostrophe" | "quote" => 39,
        "grave" => 50,
        "bracketleft" => 33,
        "bracketright" => 30,
        _ => {
            let mut chars = key.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => {
                    let (code, shift) = keycode_for_char(c).ok_or_else(|| format!("no key code for {c:?}"))?;
                    if shift {
                        flags |= SHIFT;
                    }
                    code
                }
                _ => return Err(format!("unknown key {key:?}")),
            }
        }
    };
    Ok((code, flags))
}

#[repr(C)]
#[derive(Default)]
struct Psn {
    hi: u32,
    lo: u32,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn GetProcessForPID(pid: Pid, psn: *mut Psn) -> i32;
}

fn post_record(pid: Pid, rec: &[u8; 0xf8]) -> bool {
    mark();
    type F = unsafe extern "C" fn(*const Psn, *const u8) -> i32;
    static F_: OnceLock<usize> = OnceLock::new();
    let f = *F_.get_or_init(|| dlsym(Some(SKYLIGHT), "SLPSPostEventRecordTo") as usize);
    if f == 0 {
        return false;
    }
    let f: F = unsafe { std::mem::transmute(f) };
    let mut psn = Psn::default();
    if unsafe { GetProcessForPID(pid, &mut psn) } != 0 {
        return false;
    }
    unsafe { f(&psn, rec.as_ptr()) == 0 }
}

/// Make a background app believe it is (or no longer is) the active app, without
/// changing the real frontmost app. This is an AppKit-defined (type 13) event record.
pub fn synthetic_focus(pid: Pid, window_id: u32, focused: bool) {
    let mut b = [0u8; 0xf8];
    b[0x04] = 0xf8;
    b[0x08] = 0x0d;
    b[0x3c..0x40].copy_from_slice(&window_id.to_le_bytes());
    b[0x8a] = if focused { 0x01 } else { 0x02 };
    post_record(pid, &b);
}

/// Make `window_id` the key window of its background app (after `synthetic_focus`),
/// without raising it. Chromium/Electron only accept keys in the key window.
pub fn make_key_window(pid: Pid, window_id: u32) {
    for kind in [1u8, 2u8] {
        let mut b = [0u8; 0xf8];
        b[0x04] = 0xf8;
        b[0x08] = kind;
        b[0x3a] = 0x10;
        b[0x20..0x30].fill(0xff);
        b[0x3c..0x40].copy_from_slice(&window_id.to_le_bytes());
        post_record(pid, &b);
    }
}

/// Seconds since the user last touched a real input device, or infinity when
/// the latest input was our own.
pub fn seconds_since_user_input() -> f64 {
    // kCGEventSourceStateHIDSystemState = 1, kCGAnyInputEventType = !0
    let idle = unsafe { CGEventSourceSecondsSinceLastEventType(1, u32::MAX) };
    let ours = now_ms().saturating_sub(LAST_POST_MS.load(Ordering::Relaxed)) as f64 / 1000.0;
    if is_ours(idle, ours) { f64::INFINITY } else { idle }
}

// ponytail: user input within 0.5 s of our last event reads as ours; per-event
// tagging (an event field the HID system keeps) would be exact if that ever matters.
fn is_ours(idle: f64, since_our_post: f64) -> bool {
    (idle - since_our_post).abs() < 0.5
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn our_own_input_is_not_the_users() {
        assert!(is_ours(2.1, 2.0)); // idle reset by our key press 2 s ago
        assert!(!is_ours(0.3, 2.0)); // the user typed after our press
        assert!(!is_ours(19.0, 2.0)); // user idle; our post didn't register as input
    }
    #[test]
    fn combos() {
        assert_eq!(parse_combo("cmd+c").unwrap(), (8, COMMAND));
        assert_eq!(parse_combo("super+shift+t").unwrap(), (17, COMMAND | SHIFT));
        assert_eq!(parse_combo("Return").unwrap(), (36, 0));
        assert_eq!(parse_combo("A").unwrap(), (0, SHIFT));
        assert_eq!(keycode_for_char('?'), Some((44, true)));
        assert_eq!(keycode_for_char('m'), Some((46, false)));
        assert!(parse_combo("hyper+x").is_err());
    }

    #[test]
    fn combo_aliases() {
        assert_eq!(parse_combo("ctrl+alt+Delete").unwrap(), (117, CONTROL | OPTION));
        assert_eq!(parse_combo("Command + Page_Down").unwrap(), (121, COMMAND));
        assert_eq!(parse_combo("fn+f12").unwrap(), (111, FN));
        assert_eq!(parse_combo("opt+esc").unwrap().0, 53);
        assert_eq!(parse_combo("shift+Tab").unwrap(), (48, SHIFT));
        assert_eq!(parse_combo("cmd+plus").unwrap(), (24, COMMAND));
        assert!(parse_combo("").is_err());
        assert!(parse_combo("+").is_err());
        assert!(parse_combo("cmd+nope").is_err());
        assert!(parse_combo("cmd+😀").is_err());
    }

    #[test]
    fn chars_to_keycodes() {
        assert_eq!(keycode_for_char('a'), Some((0, false)));
        assert_eq!(keycode_for_char('A'), Some((0, true)));
        assert_eq!(keycode_for_char('1'), Some((18, false)));
        assert_eq!(keycode_for_char('!'), Some((18, true)));
        assert_eq!(keycode_for_char('é'), None);
        // Every ASCII letter, digit and US punctuation key has a code.
        for c in ('a'..='z').chain('0'..='9').chain("-=[]\\;',./`".chars()) {
            assert!(keycode_for_char(c).is_some_and(|(_, s)| !s), "{c:?}");
        }
    }
}
