//! Give the foreground back to the user's app if an action made the target steal it.

use super::cf::*;
use std::sync::OnceLock;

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

pub fn set_front(pid: Pid) {
    type F = unsafe extern "C" fn(*const Psn, u32, u32) -> i32;
    static F_: OnceLock<usize> = OnceLock::new();
    let f = *F_.get_or_init(|| dlsym(Some(SKYLIGHT), "_SLPSSetFrontProcessWithOptions") as usize);
    let mut psn = Psn::default();
    if f != 0 && unsafe { GetProcessForPID(pid, &mut psn) } == 0 {
        let f: F = unsafe { std::mem::transmute(f) };
        // 0x200 = kCPSUserGenerated: treated like the user switching back.
        if unsafe { f(&psn, 0, 0x200) } == 0 {
            return;
        }
    }
    if let Some(app) = super::apps::running_app(pid) {
        app.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::empty());
    }
}
