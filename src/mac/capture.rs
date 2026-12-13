//! Single-window screenshots via ScreenCaptureKit (works for covered and background
//! windows), encoded as JPEG at point resolution so pixels map 1:1 to AX coordinates.

use super::cf::*;
use block2::RcBlock;
use objc2::AnyThread;
use objc2::rc::Retained;
use objc2_screen_capture_kit::{SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration, SCWindow};
use std::sync::mpsc;
use std::time::Duration;

pub struct Shot {
    pub jpeg: Vec<u8>,
    pub width: usize,
    pub height: usize,
    /// Image pixels per window point (1.0 unless downscaled with max_edge).
    pub scale: f64,
}

fn shareable_window(window_id: u32) -> Result<Retained<SCWindow>, String> {
    let (tx, rx) = mpsc::channel::<Result<Retained<SCShareableContent>, String>>();
    let block = RcBlock::new(move |content: *mut SCShareableContent, err: *mut objc2_foundation::NSError| {
        let r = if content.is_null() {
            let msg =
                unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "no shareable content".into());
            Err(msg)
        } else {
            Ok(unsafe { Retained::retain(content) }.unwrap())
        };
        let _ = tx.send(r);
    });
    unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, false, &block) };
    let content = rx
        .recv_timeout(Duration::from_secs(5))
        .map_err(|_| "timed out listing windows (is Screen Recording permission granted?)".to_string())??;
    let windows = unsafe { content.windows() };
    windows.iter().find(|w| unsafe { w.windowID() } == window_id).ok_or_else(|| format!("window {window_id} is not capturable"))
}

/// Capture one window. `max_edge` caps the longer side in pixels.
pub fn window(window_id: u32, quality: f64, max_edge: Option<usize>) -> Result<Shot, String> {
    if !unsafe { CGPreflightScreenCaptureAccess() } {
        unsafe { CGRequestScreenCaptureAccess() };
        return Err("Screen Recording permission is required for screenshots. Grant it in System Settings > Privacy & Security > Screen Recording, then restart the MCP client.".into());
    }
    let win = shareable_window(window_id)?;
    let frame = unsafe { win.frame() };
    let (mut w, mut h) = (frame.size.width.max(1.0), frame.size.height.max(1.0));
    let mut scale = 1.0;
    if let Some(m) = max_edge {
        scale = (m as f64 / w.max(h)).min(1.0);
        w *= scale;
        h *= scale;
    }
    let filter = unsafe { SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &win) };
    let cfg = unsafe { SCStreamConfiguration::new() };
    unsafe {
        cfg.setWidth(w.round() as usize);
        cfg.setHeight(h.round() as usize);
        cfg.setShowsCursor(false);
        cfg.setScalesToFit(true);
        cfg.setIgnoreShadowsSingleWindow(true);
    }
    let (tx, rx) = mpsc::channel::<Result<Obj, String>>();
    let block = RcBlock::new(move |img: *mut objc2_core_graphics::CGImage, err: *mut objc2_foundation::NSError| {
        let r = Obj::retained(img as CFTypeRef).ok_or_else(|| {
            unsafe { err.as_ref() }.map(|e| e.localizedDescription().to_string()).unwrap_or_else(|| "capture failed".into())
        });
        let _ = tx.send(r);
    });
    unsafe { SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(&filter, &cfg, Some(&block)) };
    let img = rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "screenshot timed out".to_string())??;
    let jpeg = encode_jpeg(&img, quality)?;
    Ok(Shot { jpeg, width: unsafe { CGImageGetWidth(img.ptr()) }, height: unsafe { CGImageGetHeight(img.ptr()) }, scale })
}

pub fn encode_jpeg(img: &Obj, quality: f64) -> Result<Vec<u8>, String> {
    let data = Obj::owned(unsafe { CFDataCreateMutable(std::ptr::null(), 0) }).ok_or("CFData")?;
    let uti = cfstr("public.jpeg");
    let dst =
        Obj::owned(unsafe { CGImageDestinationCreateWithData(data.ptr(), uti.ptr(), 1, std::ptr::null()) }).ok_or("image destination")?;
    let q = Obj::owned(unsafe { CFNumberCreate(std::ptr::null(), kCFNumberFloat64Type, &quality as *const f64 as *const _) }).unwrap();
    let props = cfdict(&[(unsafe { kCGImageDestinationLossyCompressionQuality }, q.ptr())]);
    unsafe {
        CGImageDestinationAddImage(dst.ptr(), img.ptr(), props.ptr());
        if !CGImageDestinationFinalize(dst.ptr()) {
            return Err("JPEG encoding failed".into());
        }
        let len = CFDataGetLength(data.ptr()) as usize;
        Ok(std::slice::from_raw_parts(CFDataGetBytePtr(data.ptr()), len).to_vec())
    }
}

pub fn has_permission() -> bool {
    unsafe { CGPreflightScreenCaptureAccess() }
}
