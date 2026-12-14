//! AppKit from Rust through objc2 (ADR-0056): what the app holds outside every GPUI window, and
//! where its windows sit on screen. Each piece is a typed Rust call on the main thread, never an op of a JSON ABI.
pub mod clipboard;
pub mod dialogs;
pub mod film;
pub mod images;
pub mod keys;
pub mod live_resize;
pub mod motion;
pub mod page_scheme;
pub mod pane_host;
pub mod panels;
pub mod popup;
pub mod quick_look;
pub mod reopen;
pub mod status_item;
pub mod video;
pub mod video_stream;
pub mod web;
pub mod window;
pub mod workspace;

pub use dialogs::{Alert, Answer, Dialogs, MenuItem};
pub use status_item::{ItemEvent, MenuEntry, StatusItem};

use objc2::{AnyThread as _, MainThreadMarker, rc::Retained};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep, NSCompositingOperation, NSDeviceRGBColorSpace, NSGraphicsContext, NSImage};
use objc2_foundation::{NSDictionary, NSPoint, NSRect, NSSize};

/// The main thread's marker. Every caller runs on GPUI's main thread, where AppKit lives.
pub fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("AppKit is called from the main thread")
}

/// `image` drawn into a bitmap `scale` pixels per point, as a PNG.
pub fn png(image: &NSImage, scale: f64) -> Option<Vec<u8>> {
    png_in(image, image.size(), scale)
}

/// `image` drawn to fill `size` points at `scale` pixels per point, as a PNG.
pub fn png_in(image: &NSImage, size: NSSize, scale: f64) -> Option<Vec<u8>> {
    let (w, h) = ((size.width * scale).ceil() as isize, (size.height * scale).ceil() as isize);
    if w <= 0 || h <= 0 {
        return None;
    }
    // SAFETY: a fresh 8-bit RGBA bitmap that allocates its own planes (a null plane pointer).
    let rep: Retained<NSBitmapImageRep> = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(), std::ptr::null_mut(), w, h, 8, 4, true, false, NSDeviceRGBColorSpace, 0, 0,
        )
    }?;
    rep.setSize(size);
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(NSRect::new(NSPoint::ZERO, size), NSRect::ZERO, NSCompositingOperation::SourceOver, 1.);
    NSGraphicsContext::restoreGraphicsState_class();
    // SAFETY: an empty properties dictionary is what the PNG encoder accepts.
    let data = unsafe { rep.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()) }?;
    Some(data.to_vec())
}

/// The menu bar as AppKit holds it, for the check: each menu's title and its items, an item as its
/// title and key equivalent ("New Session\t⌘N"), a separator as "-".
pub fn main_menu() -> serde_json::Value {
    use objc2_app_kit::NSEventModifierFlags as F;
    // The view tests read the state off the main thread, where there is no menu bar to read.
    let Some(bar) = MainThreadMarker::new().and_then(|mtm| objc2_app_kit::NSApplication::sharedApplication(mtm).mainMenu()) else { return serde_json::Value::Null };
    let menus = bar.itemArray().iter().filter_map(|top| top.submenu()).map(|menu| {
        let items = menu.itemArray().iter().map(|item| {
            if item.isSeparatorItem() {
                return "-".to_owned();
            }
            let key = item.keyEquivalent().to_string();
            if key.is_empty() {
                return item.title().to_string();
            }
            let mask = item.keyEquivalentModifierMask();
            let mods: String = [(F::Control, "⌃"), (F::Option, "⌥"), (F::Shift, "⇧"), (F::Command, "⌘")].iter().filter(|(f, _)| mask.contains(*f)).map(|(_, s)| *s).collect();
            format!("{}\t{mods}{}", item.title(), key.to_uppercase())
        }).collect::<Vec<_>>();
        serde_json::json!({"title": menu.title().to_string(), "items": items})
    }).collect::<Vec<_>>();
    serde_json::Value::Array(menus)
}

static HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test mode, from `--hidden` or `WHEEL_HIDDEN=1`: no window this app makes is ever shown or key.
pub fn set_hidden(hidden: bool) {
    HIDDEN.store(hidden, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the app runs in test mode (`set_hidden`).
pub fn is_hidden() -> bool {
    HIDDEN.load(std::sync::atomic::Ordering::Relaxed)
}
