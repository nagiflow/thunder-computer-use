//! The agent cursor: a click-through overlay window ordered just above the target
//! window. It never moves the real pointer and fades out when the agent is done.

use dispatch2::{DispatchQueue, DispatchTime};
use objc2::MainThreadMarker;
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2_app_kit::{
    NSAnimatablePropertyContainer, NSAnimationContext, NSApplication, NSApplicationActivationPolicy, NSBackingStoreType, NSBezierPath,
    NSColor, NSImage, NSImageView, NSScreen, NSWindow, NSWindowCollectionBehavior, NSWindowStyleMask,
};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

const SIZE: f64 = 34.0;
/// Cursor tip position inside the image.
const TIP_X: f64 = 5.0;
const TIP_Y: f64 = 4.0;
/// The bolt cursor from assets/mark.svg (64-unit grid, tip at 15,5).
const MARK: [(f64, f64); 7] = [(15.0, 5.0), (15.0, 43.0), (23.0, 36.0), (17.5, 59.0), (38.0, 33.5), (29.5, 33.5), (40.0, 29.0)];

static ENABLED: AtomicBool = AtomicBool::new(false);
static GENERATION: AtomicU64 = AtomicU64::new(0);

thread_local! {
    static UI: RefCell<Option<Retained<NSWindow>>> = const { RefCell::new(None) };
}

/// Run the AppKit main loop on the main thread. `work` runs on a background thread.
pub fn run_main_loop(work: impl FnOnce() + Send + 'static) -> ! {
    let mtm = MainThreadMarker::new().expect("main thread");
    let app = NSApplication::sharedApplication(mtm);
    app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    ENABLED.store(std::env::var_os("THUNDER_NO_CURSOR").is_none(), Ordering::Relaxed);
    std::thread::Builder::new().name("thunder-worker".into()).spawn(work).expect("spawn");
    app.run();
    std::process::exit(0)
}

fn screen_height(mtm: MainThreadMarker) -> f64 {
    NSScreen::screens(mtm).firstObject().map(|s| s.frame().size.height).unwrap_or(1000.0)
}

fn arrow_image() -> Retained<NSImage> {
    let block = block2::RcBlock::new(|_r: NSRect| -> Bool {
        // Brand mark: Ultraviolet and Ion echoes behind a Chalk body with an Ink edge.
        let path = |dx: f64, dy: f64| {
            let p = NSBezierPath::bezierPath();
            for (i, (x, y)) in MARK.iter().enumerate() {
                let pt = NSPoint::new(TIP_X + (x - 15.0) * 0.5 + dx, TIP_Y + (y - 5.0) * 0.5 + dy);
                if i == 0 { p.moveToPoint(pt) } else { p.lineToPoint(pt) }
            }
            p.closePath();
            p
        };
        NSColor::colorWithSRGBRed_green_blue_alpha(0.478, 0.361, 1.0, 1.0).setFill();
        path(-1.7, 1.1).fill();
        NSColor::colorWithSRGBRed_green_blue_alpha(0.169, 0.910, 1.0, 1.0).setFill();
        path(1.7, -0.7).fill();
        let body = path(0.0, 0.0);
        body.setLineWidth(1.2);
        body.setLineJoinStyle(objc2_app_kit::NSLineJoinStyle::Round);
        NSColor::colorWithSRGBRed_green_blue_alpha(0.965, 0.957, 1.0, 1.0).setFill();
        body.fill();
        NSColor::colorWithSRGBRed_green_blue_alpha(0.043, 0.039, 0.078, 1.0).setStroke();
        body.stroke();
        Bool::YES
    });
    NSImage::imageWithSize_flipped_drawingHandler(NSSize::new(SIZE, SIZE), true, &block)
}

fn window(mtm: MainThreadMarker) -> Retained<NSWindow> {
    UI.with(|ui| {
        if let Some(w) = ui.borrow().as_ref() {
            return w.clone();
        }
        let w = unsafe {
            NSWindow::initWithContentRect_styleMask_backing_defer(
                mtm.alloc::<NSWindow>(),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(SIZE, SIZE)),
                NSWindowStyleMask::Borderless,
                NSBackingStoreType::Buffered,
                false,
            )
        };
        unsafe { w.setReleasedWhenClosed(false) };
        w.setOpaque(false);
        w.setHasShadow(true);
        w.setBackgroundColor(Some(&NSColor::clearColor()));
        w.setIgnoresMouseEvents(true);
        w.setCollectionBehavior(
            NSWindowCollectionBehavior::Transient
                | NSWindowCollectionBehavior::IgnoresCycle
                | NSWindowCollectionBehavior::CanJoinAllApplications
                | NSWindowCollectionBehavior::FullScreenAuxiliary,
        );
        let view = NSImageView::imageViewWithImage(&arrow_image(), mtm);
        w.setContentView(Some(&view));
        *ui.borrow_mut() = Some(w.clone());
        w
    })
}

/// Glide the cursor to `(x, y)` (global, top-left origin), above `window_id`.
pub fn move_to(x: f64, y: f64, window_id: Option<u32>) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    GENERATION.fetch_add(1, Ordering::Relaxed);
    let covered = window_id.is_some_and(|id| covered(x, y, id));
    DispatchQueue::main().exec_async(move || {
        let mtm = MainThreadMarker::new().unwrap();
        let w = window(mtm);
        if covered {
            w.orderOut(None);
            return;
        }
        let origin = NSPoint::new(x - TIP_X, screen_height(mtm) - y - SIZE + TIP_Y);
        let frame = NSRect::new(origin, NSSize::new(SIZE, SIZE));
        let visible = w.isVisible();
        if visible {
            let w2 = w.clone();
            let changes = block2::RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
                unsafe { ctx.as_ref() }.setDuration(0.16);
                w2.animator().setFrame_display(frame, true);
            });
            NSAnimationContext::runAnimationGroup(&changes);
        } else {
            w.setFrame_display(frame, true);
        }
        w.setAlphaValue(1.0);
        // A background app can't order a normal-level window above another app's windows
        // (both AppKit and SkyLight ordering get overridden), so float it and hide it
        // where the target is covered instead.
        w.setLevel(102);
        w.orderFrontRegardless();
    });
}

/// Is another window in front of `target` at `(x, y)`?
fn covered(x: f64, y: f64, target: u32) -> bool {
    let me = std::process::id() as i32;
    super::apps::windows(None)
        .into_iter()
        .find(|w| {
            let [wx, wy, ww, wh] = w.bounds;
            w.on_screen && w.layer == 0 && w.pid != me && x >= wx && x < wx + ww && y >= wy && y < wy + wh
        })
        .is_some_and(|w| w.window_id != target)
}

/// Brief press feedback.
pub fn press() {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    DispatchQueue::main().exec_async(|| {
        UI.with(|ui| {
            if let Some(w) = ui.borrow().as_ref() {
                w.setAlphaValue(0.55);
            }
        });
    });
    let _ = DispatchQueue::main().after(DispatchTime::NOW.time(90_000_000), || {
        UI.with(|ui| {
            if let Some(w) = ui.borrow().as_ref() {
                w.setAlphaValue(1.0);
            }
        });
    });
}

/// Fade the cursor out after `delay` unless it moves again in the meantime.
pub fn hide_after(delay: Duration) {
    if !ENABLED.load(Ordering::Relaxed) {
        return;
    }
    let g = GENERATION.load(Ordering::Relaxed);
    let _ = DispatchQueue::main().after(DispatchTime::NOW.time(delay.as_nanos() as i64), move || {
        if GENERATION.load(Ordering::Relaxed) != g {
            return;
        }
        UI.with(|ui| {
            if let Some(w) = ui.borrow().as_ref() {
                let w2 = w.clone();
                let changes = block2::RcBlock::new(move |ctx: std::ptr::NonNull<NSAnimationContext>| {
                    unsafe { ctx.as_ref() }.setDuration(0.25);
                    w2.animator().setAlphaValue(0.0);
                });
                let w3 = w.clone();
                let done = block2::RcBlock::new(move || {
                    if GENERATION.load(Ordering::Relaxed) == g {
                        w3.orderOut(None);
                    }
                });
                NSAnimationContext::runAnimationGroup_completionHandler(&changes, Some(&done));
            }
        });
    });
}
