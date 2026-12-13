//! Paste through the clipboard and put the user's clipboard back afterwards.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString};

type Saved = Vec<Vec<(Retained<NSString>, Retained<NSData>)>>;

fn save(pb: &NSPasteboard) -> Saved {
    pb.pasteboardItems()
        .map(|items| {
            items.iter().map(|it| it.types().iter().filter_map(|t| it.dataForType(&t).map(|d| (t.clone(), d))).collect()).collect()
        })
        .unwrap_or_default()
}

fn restore(pb: &NSPasteboard, saved: Saved) {
    pb.clearContents();
    if saved.is_empty() {
        return;
    }
    let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
        .into_iter()
        .map(|entries| {
            let item = NSPasteboardItem::new();
            for (t, d) in entries {
                item.setData_forType(&d, &t);
            }
            ProtocolObject::from_retained(item)
        })
        .collect();
    pb.writeObjects(&NSArray::from_retained_slice(&items));
}

/// Put `text` on the clipboard, run `paste`, then restore the previous contents.
pub fn with_text<R>(text: &str, paste: impl FnOnce() -> R) -> R {
    let pb = NSPasteboard::generalPasteboard();
    let saved = save(&pb);
    pb.clearContents();
    pb.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
    let r = paste();
    // Give the target app time to read the clipboard before restoring it.
    std::thread::sleep(std::time::Duration::from_millis(250));
    restore(&pb, saved);
    r
}
