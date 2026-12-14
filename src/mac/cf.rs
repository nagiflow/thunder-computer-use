//! Minimal CoreFoundation / Accessibility / CoreGraphics FFI.
//! Raw C is simpler and more predictable than the generic wrappers for this hot path.
#![allow(non_upper_case_globals, dead_code)]

use std::ffi::{CStr, CString, c_char, c_void};
use std::hash::{Hash, Hasher};

pub type CFTypeRef = *const c_void;
pub type CFIndex = isize;
pub type AXError = i32;
pub type Pid = i32;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGPoint {
    pub x: f64,
    pub y: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGSize {
    pub width: f64,
    pub height: f64,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct CGRect {
    pub origin: CGPoint,
    pub size: CGSize,
}
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub struct CFRange {
    pub location: CFIndex,
    pub length: CFIndex,
}

impl CGRect {
    pub fn contains(&self, p: CGPoint) -> bool {
        p.x >= self.origin.x && p.y >= self.origin.y && p.x < self.origin.x + self.size.width && p.y < self.origin.y + self.size.height
    }
    pub fn center(&self) -> CGPoint {
        CGPoint { x: self.origin.x + self.size.width / 2.0, y: self.origin.y + self.size.height / 2.0 }
    }
    pub fn intersection(&self, o: &CGRect) -> Option<CGRect> {
        let x0 = self.origin.x.max(o.origin.x);
        let y0 = self.origin.y.max(o.origin.y);
        let x1 = (self.origin.x + self.size.width).min(o.origin.x + o.size.width);
        let y1 = (self.origin.y + self.size.height).min(o.origin.y + o.size.height);
        (x1 > x0 && y1 > y0).then_some(CGRect { origin: CGPoint { x: x0, y: y0 }, size: CGSize { width: x1 - x0, height: y1 - y0 } })
    }
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    pub fn CFRetain(cf: CFTypeRef) -> CFTypeRef;
    pub fn CFRelease(cf: CFTypeRef);
    pub fn CFEqual(a: CFTypeRef, b: CFTypeRef) -> u8;
    pub fn CFHash(cf: CFTypeRef) -> usize;
    pub fn CFGetTypeID(cf: CFTypeRef) -> usize;
    pub fn CFStringGetTypeID() -> usize;
    pub fn CFNumberGetTypeID() -> usize;
    pub fn CFBooleanGetTypeID() -> usize;
    pub fn CFArrayGetTypeID() -> usize;
    pub fn CFDictionaryGetTypeID() -> usize;
    pub fn CFURLGetTypeID() -> usize;
    pub fn CFNullGetTypeID() -> usize;
    pub fn CFAttributedStringGetTypeID() -> usize;
    pub fn CFAttributedStringGetString(s: CFTypeRef) -> CFTypeRef;
    pub fn CFStringCreateWithBytes(alloc: CFTypeRef, bytes: *const u8, len: CFIndex, enc: u32, external: u8) -> CFTypeRef;
    pub fn CFStringGetLength(s: CFTypeRef) -> CFIndex;
    pub fn CFStringGetCString(s: CFTypeRef, buf: *mut c_char, size: CFIndex, enc: u32) -> u8;
    pub fn CFStringGetCStringPtr(s: CFTypeRef, enc: u32) -> *const c_char;
    pub fn CFStringGetMaximumSizeForEncoding(len: CFIndex, enc: u32) -> CFIndex;
    pub fn CFNumberGetValue(n: CFTypeRef, kind: CFIndex, out: *mut c_void) -> u8;
    pub fn CFNumberCreate(alloc: CFTypeRef, kind: CFIndex, val: *const c_void) -> CFTypeRef;
    pub fn CFBooleanGetValue(b: CFTypeRef) -> u8;
    pub fn CFArrayGetCount(a: CFTypeRef) -> CFIndex;
    pub fn CFArrayGetValueAtIndex(a: CFTypeRef, i: CFIndex) -> CFTypeRef;
    pub fn CFArrayCreate(alloc: CFTypeRef, vals: *const CFTypeRef, n: CFIndex, cb: *const c_void) -> CFTypeRef;
    pub fn CFDictionaryCreate(
        alloc: CFTypeRef,
        keys: *const CFTypeRef,
        vals: *const CFTypeRef,
        n: CFIndex,
        kcb: *const c_void,
        vcb: *const c_void,
    ) -> CFTypeRef;
    pub fn CFDictionaryGetValue(d: CFTypeRef, k: CFTypeRef) -> CFTypeRef;
    pub fn CFDictionaryGetCount(d: CFTypeRef) -> CFIndex;
    pub fn CFDictionaryGetKeysAndValues(d: CFTypeRef, keys: *mut CFTypeRef, vals: *mut CFTypeRef);
    pub fn CFURLGetString(u: CFTypeRef) -> CFTypeRef;
    pub fn CFRunLoopRunInMode(mode: CFTypeRef, secs: f64, return_after_source: u8) -> i32;
    pub fn CFRunLoopGetCurrent() -> CFTypeRef;
    pub fn CFRunLoopAddSource(rl: CFTypeRef, src: CFTypeRef, mode: CFTypeRef);
    pub fn CFRunLoopRemoveSource(rl: CFTypeRef, src: CFTypeRef, mode: CFTypeRef);
    pub fn CFDataCreateMutable(alloc: CFTypeRef, cap: CFIndex) -> CFTypeRef;
    pub fn CFDataGetLength(d: CFTypeRef) -> CFIndex;
    pub fn CFDataGetBytePtr(d: CFTypeRef) -> *const u8;
    pub fn CFAbsoluteTimeGetCurrent() -> f64;
    pub static kCFRunLoopDefaultMode: CFTypeRef;
    pub static kCFBooleanTrue: CFTypeRef;
    pub static kCFBooleanFalse: CFTypeRef;
    pub static kCFTypeArrayCallBacks: c_void;
    pub static kCFTypeDictionaryKeyCallBacks: c_void;
    pub static kCFTypeDictionaryValueCallBacks: c_void;
}

pub const kCFStringEncodingUTF8: u32 = 0x0800_0100;
pub const kCFNumberSInt64Type: CFIndex = 4;
pub const kCFNumberFloat64Type: CFIndex = 6;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    pub fn AXIsProcessTrusted() -> u8;
    pub fn AXIsProcessTrustedWithOptions(opts: CFTypeRef) -> u8;
    pub static kAXTrustedCheckOptionPrompt: CFTypeRef;
    pub fn AXUIElementCreateApplication(pid: Pid) -> CFTypeRef;
    pub fn AXUIElementCreateSystemWide() -> CFTypeRef;
    pub fn AXUIElementGetTypeID() -> usize;
    pub fn AXUIElementCopyAttributeValue(el: CFTypeRef, attr: CFTypeRef, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementCopyAttributeValues(el: CFTypeRef, attr: CFTypeRef, index: CFIndex, max: CFIndex, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementGetAttributeValueCount(el: CFTypeRef, attr: CFTypeRef, out: *mut CFIndex) -> AXError;
    pub fn AXUIElementCopyMultipleAttributeValues(el: CFTypeRef, attrs: CFTypeRef, opts: u32, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementSetAttributeValue(el: CFTypeRef, attr: CFTypeRef, val: CFTypeRef) -> AXError;
    pub fn AXUIElementIsAttributeSettable(el: CFTypeRef, attr: CFTypeRef, out: *mut u8) -> AXError;
    pub fn AXUIElementPerformAction(el: CFTypeRef, action: CFTypeRef) -> AXError;
    pub fn AXUIElementCopyActionNames(el: CFTypeRef, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementCopyParameterizedAttributeValue(el: CFTypeRef, attr: CFTypeRef, param: CFTypeRef, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementCopyElementAtPosition(el: CFTypeRef, x: f32, y: f32, out: *mut CFTypeRef) -> AXError;
    pub fn AXUIElementGetPid(el: CFTypeRef, pid: *mut Pid) -> AXError;
    pub fn AXUIElementSetMessagingTimeout(el: CFTypeRef, secs: f32) -> AXError;
    pub fn AXValueGetTypeID() -> usize;
    pub fn AXValueGetType(v: CFTypeRef) -> u32;
    pub fn AXValueGetValue(v: CFTypeRef, kind: u32, out: *mut c_void) -> u8;
    pub fn AXValueCreate(kind: u32, val: *const c_void) -> CFTypeRef;
    pub fn AXObserverCreateWithInfoCallback(pid: Pid, cb: AXObserverCallbackWithInfo, out: *mut CFTypeRef) -> AXError;
    pub fn AXObserverAddNotification(obs: CFTypeRef, el: CFTypeRef, name: CFTypeRef, refcon: *mut c_void) -> AXError;
    pub fn AXObserverGetRunLoopSource(obs: CFTypeRef) -> CFTypeRef;
}

pub type AXObserverCallbackWithInfo = extern "C" fn(CFTypeRef, CFTypeRef, CFTypeRef, CFTypeRef, *mut c_void);

pub const kAXValueCGPointType: u32 = 1;
pub const kAXValueCGSizeType: u32 = 2;
pub const kAXValueCGRectType: u32 = 3;
pub const kAXValueCFRangeType: u32 = 4;
pub const kAXValueAXErrorType: u32 = 5;
pub const kAXErrorSuccess: AXError = 0;
pub const kAXErrorInvalidUIElement: AXError = -25202;
pub const kAXErrorCannotComplete: AXError = -25204;
pub const kAXErrorAPIDisabled: AXError = -25211;

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    pub fn CGEventCreateMouseEvent(src: CFTypeRef, kind: u32, at: CGPoint, button: u32) -> CFTypeRef;
    pub fn CGEventCreateKeyboardEvent(src: CFTypeRef, key: u16, down: bool) -> CFTypeRef;
    pub fn CGEventCreateScrollWheelEvent2(src: CFTypeRef, units: u32, count: u32, w1: i32, w2: i32, w3: i32) -> CFTypeRef;
    pub fn CGEventKeyboardSetUnicodeString(ev: CFTypeRef, len: usize, chars: *const u16);
    pub fn CGEventSetFlags(ev: CFTypeRef, flags: u64);
    pub fn CGEventSetIntegerValueField(ev: CFTypeRef, field: u32, v: i64);
    pub fn CGEventSetDoubleValueField(ev: CFTypeRef, field: u32, v: f64);
    pub fn CGEventSetLocation(ev: CFTypeRef, at: CGPoint);
    pub fn CGEventSetTimestamp(ev: CFTypeRef, t: u64);
    pub fn CGEventSetType(ev: CFTypeRef, t: u32);
    pub fn CGEventPostToPid(pid: Pid, ev: CFTypeRef);
    pub fn CGEventPost(tap: u32, ev: CFTypeRef);
    pub fn CGEventSourceCreate(state: i32) -> CFTypeRef;
    pub fn CGEventSourceSecondsSinceLastEventType(state: i32, kind: u32) -> f64;
    pub fn CGWindowListCopyWindowInfo(opts: u32, rel: u32) -> CFTypeRef;
    pub fn CGPreflightScreenCaptureAccess() -> bool;
    pub fn CGRequestScreenCaptureAccess() -> bool;
    pub fn CGMainDisplayID() -> u32;
    pub fn CGDisplayBounds(d: u32) -> CGRect;
    pub fn CGImageGetWidth(img: CFTypeRef) -> usize;
    pub fn CGImageGetHeight(img: CFTypeRef) -> usize;
    pub fn CGImageCreateWithImageInRect(img: CFTypeRef, r: CGRect) -> CFTypeRef;
}

#[link(name = "ImageIO", kind = "framework")]
unsafe extern "C" {
    pub fn CGImageDestinationCreateWithData(data: CFTypeRef, uti: CFTypeRef, count: usize, opts: CFTypeRef) -> CFTypeRef;
    pub fn CGImageDestinationAddImage(dst: CFTypeRef, img: CFTypeRef, props: CFTypeRef);
    pub fn CGImageDestinationFinalize(dst: CFTypeRef) -> bool;
    pub static kCGImageDestinationLossyCompressionQuality: CFTypeRef;
    pub static kCGImageDestinationImageMaxPixelSize: CFTypeRef;
}

/// An owned (+1) CoreFoundation object. Hash/Eq use CFHash/CFEqual, so two
/// AXUIElements for the same live element compare equal.
pub struct Obj(CFTypeRef);

impl Obj {
    /// Take ownership of a +1 reference. Returns None for NULL.
    pub fn owned(p: CFTypeRef) -> Option<Obj> {
        (!p.is_null()).then_some(Obj(p))
    }
    /// Retain a +0 reference.
    pub fn retained(p: CFTypeRef) -> Option<Obj> {
        (!p.is_null()).then(|| Obj(unsafe { CFRetain(p) }))
    }
    pub fn ptr(&self) -> CFTypeRef {
        self.0
    }
    pub fn type_id(&self) -> usize {
        unsafe { CFGetTypeID(self.0) }
    }
}
impl Clone for Obj {
    fn clone(&self) -> Self {
        Obj(unsafe { CFRetain(self.0) })
    }
}
impl Drop for Obj {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}
impl PartialEq for Obj {
    fn eq(&self, o: &Self) -> bool {
        unsafe { CFEqual(self.0, o.0) != 0 }
    }
}
impl Eq for Obj {}
impl Hash for Obj {
    fn hash<S: Hasher>(&self, s: &mut S) {
        unsafe { CFHash(self.0) }.hash(s)
    }
}
impl std::fmt::Debug for Obj {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Obj({:p})", self.0)
    }
}
// CF objects used here (AX elements, strings, numbers) are immutable and
// thread-safe to retain/release.
unsafe impl Send for Obj {}
unsafe impl Sync for Obj {}

pub fn cfstr(s: &str) -> Obj {
    Obj::owned(unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), s.len() as CFIndex, kCFStringEncodingUTF8, 0) })
        .expect("CFString")
}

pub fn cfnum(v: i64) -> Obj {
    Obj::owned(unsafe { CFNumberCreate(std::ptr::null(), kCFNumberSInt64Type, &v as *const i64 as *const c_void) }).expect("CFNumber")
}

pub fn cfnum_f64(v: f64) -> Obj {
    Obj::owned(unsafe { CFNumberCreate(std::ptr::null(), kCFNumberFloat64Type, &v as *const f64 as *const c_void) }).expect("CFNumber")
}

pub fn cfarray(items: &[CFTypeRef]) -> Obj {
    Obj::owned(unsafe { CFArrayCreate(std::ptr::null(), items.as_ptr(), items.len() as CFIndex, &kCFTypeArrayCallBacks) }).expect("CFArray")
}

pub fn cfdict(pairs: &[(CFTypeRef, CFTypeRef)]) -> Obj {
    let k: Vec<CFTypeRef> = pairs.iter().map(|p| p.0).collect();
    let v: Vec<CFTypeRef> = pairs.iter().map(|p| p.1).collect();
    Obj::owned(unsafe {
        CFDictionaryCreate(
            std::ptr::null(),
            k.as_ptr(),
            v.as_ptr(),
            k.len() as CFIndex,
            &kCFTypeDictionaryKeyCallBacks,
            &kCFTypeDictionaryValueCallBacks,
        )
    })
    .expect("CFDictionary")
}

/// Convert a CFString (+0) to a Rust string.
pub fn string_of(p: CFTypeRef) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let tid = CFGetTypeID(p);
        if tid == CFAttributedStringGetTypeID() {
            return string_of(CFAttributedStringGetString(p));
        }
        if tid == CFURLGetTypeID() {
            return string_of(CFURLGetString(p));
        }
        if tid != CFStringGetTypeID() {
            return None;
        }
        let fast = CFStringGetCStringPtr(p, kCFStringEncodingUTF8);
        if !fast.is_null() {
            return Some(CStr::from_ptr(fast).to_string_lossy().into_owned());
        }
        let len = CFStringGetLength(p);
        let cap = CFStringGetMaximumSizeForEncoding(len, kCFStringEncodingUTF8) + 1;
        let mut buf = vec![0u8; cap as usize];
        if CFStringGetCString(p, buf.as_mut_ptr() as *mut c_char, cap, kCFStringEncodingUTF8) == 0 {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr() as *const c_char).to_string_lossy().into_owned())
    }
}

/// Best-effort text for any CF value (string, number, bool, URL).
pub fn text_of(p: CFTypeRef) -> Option<String> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let tid = CFGetTypeID(p);
        if tid == CFNumberGetTypeID() {
            let mut f = 0f64;
            CFNumberGetValue(p, kCFNumberFloat64Type, &mut f as *mut f64 as *mut c_void);
            return Some(if f.fract() == 0.0 && f.abs() < 1e15 { format!("{}", f as i64) } else { format!("{f}") });
        }
        if tid == CFBooleanGetTypeID() {
            return Some(if CFBooleanGetValue(p) != 0 { "1".into() } else { "0".into() });
        }
    }
    string_of(p)
}

pub fn bool_of(p: CFTypeRef) -> Option<bool> {
    if p.is_null() {
        return None;
    }
    unsafe {
        let tid = CFGetTypeID(p);
        if tid == CFBooleanGetTypeID() {
            return Some(CFBooleanGetValue(p) != 0);
        }
        if tid == CFNumberGetTypeID() {
            let mut v = 0i64;
            CFNumberGetValue(p, kCFNumberSInt64Type, &mut v as *mut i64 as *mut c_void);
            return Some(v != 0);
        }
    }
    None
}

pub fn i64_of(p: CFTypeRef) -> Option<i64> {
    if p.is_null() || unsafe { CFGetTypeID(p) != CFNumberGetTypeID() } {
        return None;
    }
    let mut v = 0i64;
    unsafe { CFNumberGetValue(p, kCFNumberSInt64Type, &mut v as *mut i64 as *mut c_void) };
    Some(v)
}

pub fn point_of(p: CFTypeRef) -> Option<CGPoint> {
    axvalue(p, kAXValueCGPointType)
}
pub fn size_of(p: CFTypeRef) -> Option<CGSize> {
    axvalue(p, kAXValueCGSizeType)
}
pub fn range_of(p: CFTypeRef) -> Option<CFRange> {
    axvalue(p, kAXValueCFRangeType)
}

fn axvalue<T: Default>(p: CFTypeRef, kind: u32) -> Option<T> {
    if p.is_null() || unsafe { CFGetTypeID(p) != AXValueGetTypeID() || AXValueGetType(p) != kind } {
        return None;
    }
    let mut out = T::default();
    (unsafe { AXValueGetValue(p, kind, &mut out as *mut T as *mut c_void) } != 0).then_some(out)
}

pub fn ax_range(loc: usize, len: usize) -> Obj {
    let r = CFRange { location: loc as CFIndex, length: len as CFIndex };
    Obj::owned(unsafe { AXValueCreate(kAXValueCFRangeType, &r as *const CFRange as *const c_void) }).expect("AXValue")
}

pub fn ax_point(p: CGPoint) -> Obj {
    Obj::owned(unsafe { AXValueCreate(kAXValueCGPointType, &p as *const CGPoint as *const c_void) }).expect("AXValue")
}

/// Elements of a CFArray (+0), each retained.
pub fn array_items(p: CFTypeRef) -> Vec<Obj> {
    if p.is_null() || unsafe { CFGetTypeID(p) != CFArrayGetTypeID() } {
        return vec![];
    }
    let n = unsafe { CFArrayGetCount(p) };
    (0..n).filter_map(|i| Obj::retained(unsafe { CFArrayGetValueAtIndex(p, i) })).collect()
}

pub fn dict_get(d: CFTypeRef, key: &str) -> CFTypeRef {
    let k = cfstr(key);
    unsafe { CFDictionaryGetValue(d, k.ptr()) }
}

pub fn dict_entries(d: CFTypeRef) -> Vec<(CFTypeRef, CFTypeRef)> {
    let n = unsafe { CFDictionaryGetCount(d) } as usize;
    let mut k = vec![std::ptr::null(); n];
    let mut v = vec![std::ptr::null(); n];
    unsafe { CFDictionaryGetKeysAndValues(d, k.as_mut_ptr(), v.as_mut_ptr()) };
    k.into_iter().zip(v).collect()
}

pub fn is_ax_element(p: CFTypeRef) -> bool {
    !p.is_null() && unsafe { CFGetTypeID(p) == AXUIElementGetTypeID() }
}

pub fn now() -> f64 {
    unsafe { CFAbsoluteTimeGetCurrent() }
}

/// Look up a symbol in already-loaded images, optionally loading a framework first.
pub fn dlsym(lib: Option<&str>, name: &str) -> *mut c_void {
    unsafe {
        let handle = match lib {
            Some(path) => {
                let p = CString::new(path).unwrap();
                let h = libc::dlopen(p.as_ptr(), libc::RTLD_LAZY | libc::RTLD_GLOBAL);
                if h.is_null() {
                    return std::ptr::null_mut();
                }
                h
            }
            None => libc::RTLD_DEFAULT,
        };
        let n = CString::new(name).unwrap();
        libc::dlsym(handle, n.as_ptr())
    }
}

pub const SKYLIGHT: &str = "/System/Library/PrivateFrameworks/SkyLight.framework/SkyLight";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rects() {
        let r = CGRect { origin: CGPoint { x: 10.0, y: 20.0 }, size: CGSize { width: 100.0, height: 50.0 } };
        assert!(r.contains(CGPoint { x: 10.0, y: 20.0 }));
        assert!(!r.contains(CGPoint { x: 110.0, y: 30.0 }), "right edge is exclusive");
        assert_eq!(r.center(), CGPoint { x: 60.0, y: 45.0 });
        let o = CGRect { origin: CGPoint { x: 100.0, y: 0.0 }, size: CGSize { width: 50.0, height: 30.0 } };
        assert_eq!(r.intersection(&o), Some(CGRect { origin: CGPoint { x: 100.0, y: 20.0 }, size: CGSize { width: 10.0, height: 10.0 } }));
        let touching = CGRect { origin: CGPoint { x: 110.0, y: 20.0 }, ..o };
        assert_eq!(r.intersection(&touching), None);
    }

    #[test]
    fn core_foundation_roundtrips() {
        for s in ["", "plain", "ünïcødé 名前 😀", &"long".repeat(1000)] {
            assert_eq!(string_of(cfstr(s).ptr()).as_deref(), Some(s));
        }
        assert_eq!(i64_of(cfnum(-42).ptr()), Some(-42));
        assert_eq!(i64_of(cfnum(i64::MAX).ptr()), Some(i64::MAX));
        assert_eq!(string_of(cfnum(1).ptr()), None, "type-checked");
        assert_eq!(i64_of(cfstr("1").ptr()), None);
        let (a, b) = (cfstr("a"), cfnum(2));
        let arr = cfarray(&[a.ptr(), b.ptr()]);
        let items = array_items(arr.ptr());
        assert_eq!(items.len(), 2);
        assert_eq!(string_of(items[0].ptr()).as_deref(), Some("a"));
        assert!(array_items(cfstr("x").ptr()).is_empty());
        let (k1, k2) = (cfstr("one"), cfstr("two"));
        let d = cfdict(&[(k1.ptr(), b.ptr()), (k2.ptr(), a.ptr())]);
        assert_eq!(i64_of(dict_get(d.ptr(), "one")), Some(2));
        assert_eq!(string_of(dict_get(d.ptr(), "two")).as_deref(), Some("a"));
        assert!(dict_get(d.ptr(), "three").is_null());
        assert_eq!(dict_entries(d.ptr()).len(), 2);
        let p = CGPoint { x: 1.5, y: -2.0 };
        assert_eq!(point_of(ax_point(p).ptr()), Some(p));
        assert_eq!(point_of(cfnum(1).ptr()), None);
        assert_eq!(cfstr("same"), cfstr("same"), "Obj equality is CFEqual");
        assert!(!dlsym(None, "CFRetain").is_null());
        assert!(dlsym(None, "thunder_no_such_symbol").is_null());
    }
}
