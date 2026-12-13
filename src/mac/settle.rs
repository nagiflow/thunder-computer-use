//! Event-driven settle: wait until the app has posted no accessibility
//! notifications for a quiet window, instead of sleeping a fixed time.

use super::cf::*;
use std::sync::atomic::{AtomicU64, Ordering};

const NOTIFICATIONS: &[&str] = &[
    "AXFocusedUIElementChanged",
    "AXFocusedWindowChanged",
    "AXMainWindowChanged",
    "AXValueChanged",
    "AXUIElementDestroyed",
    "AXCreated",
    "AXLayoutChanged",
    "AXTitleChanged",
    "AXWindowCreated",
    "AXMenuOpened",
    "AXMenuClosed",
    "AXSelectedChildrenChanged",
    "AXSelectedTextChanged",
    "AXSelectedRowsChanged",
    "AXRowCountChanged",
    "AXElementBusyChanged",
    "AXLoadComplete",
];

pub struct Watcher {
    observer: Obj,
    last: Box<AtomicU64>,
    run_loop: CFTypeRef,
}

extern "C" fn on_notification(_obs: CFTypeRef, _el: CFTypeRef, name: CFTypeRef, _info: CFTypeRef, refcon: *mut std::ffi::c_void) {
    if std::env::var_os("THUNDER_DEBUG_NOTIF").is_some() {
        eprintln!("[notif] {:.3} {}", now() % 100.0, string_of(name).unwrap_or_default());
    }
    let last = unsafe { &*(refcon as *const AtomicU64) };
    last.store(now().to_bits(), Ordering::Relaxed);
}

impl Watcher {
    /// Observe `app` (the application element). Must be used on the thread that created it.
    pub fn new(pid: Pid, app: &Obj) -> Option<Watcher> {
        let mut obs: CFTypeRef = std::ptr::null();
        if unsafe { AXObserverCreateWithInfoCallback(pid, on_notification, &mut obs) } != kAXErrorSuccess {
            return None;
        }
        let observer = Obj::owned(obs)?;
        let last = Box::new(AtomicU64::new(0f64.to_bits()));
        for n in NOTIFICATIONS {
            let name = cfstr(n);
            unsafe { AXObserverAddNotification(observer.ptr(), app.ptr(), name.ptr(), &*last as *const AtomicU64 as *mut _) };
        }
        let run_loop = unsafe { CFRunLoopGetCurrent() };
        unsafe { CFRunLoopAddSource(run_loop, AXObserverGetRunLoopSource(observer.ptr()), kCFRunLoopDefaultMode) };
        Some(Watcher { observer, last, run_loop })
    }

    fn last(&self) -> f64 {
        f64::from_bits(self.last.load(Ordering::Relaxed))
    }

    /// Deliver queued notifications now, so stale ones don't extend the next wait.
    pub fn drain(&self) {
        unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.0, 0) };
    }

    /// Wait until no notification arrived for `quiet` seconds since `since`
    /// (the end of the last action), capped at `cap` seconds. Returns seconds waited.
    pub fn settle(&self, since: f64, quiet: f64, cap: f64) -> f64 {
        let start = now();
        loop {
            let t = now();
            let last = self.last().max(since);
            if t - last >= quiet || t - since >= cap {
                return t - start;
            }
            let wait = (quiet - (t - last)).clamp(0.005, 0.05);
            unsafe { CFRunLoopRunInMode(kCFRunLoopDefaultMode, wait, 0) };
        }
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        unsafe { CFRunLoopRemoveSource(self.run_loop, AXObserverGetRunLoopSource(self.observer.ptr()), kCFRunLoopDefaultMode) };
    }
}
