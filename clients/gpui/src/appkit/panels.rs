//! The shared colour panel a plugin page's ColorPicker opens and the share picker its ShareLink
//! opens, as SwiftUI's ColorPicker and ShareLink do on the Mac. A hidden app shows neither: the
//! panel is still pointed at the well, and a colour set on it reaches the well through the panel's
//! own target and action, as a person's pick does; the picker is only built.
use dispatch2::{DispatchQueue, MainThreadBound};
use futures::channel::mpsc::UnboundedSender;
use objc2::{AnyThread as _, DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::{AnyObject, NSObject}, sel};
use objc2_app_kit::{NSColor, NSColorPanel, NSColorSpace, NSSharingServicePicker, NSView};
use objc2_foundation::{NSArray, NSPoint, NSRect, NSRectEdge, NSSize, NSString, NSURL};
use serde_json::{Value, json};
use std::ffi::c_void;

/// `#RRGGBB` (either case) as its red, green and blue bytes.
pub fn hex_rgb(s: &str) -> Option<[u8; 3]> {
    let h = s.strip_prefix('#').unwrap_or(s);
    let v = (h.len() == 6).then(|| u32::from_str_radix(h, 16).ok()).flatten()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

/// sRGB components (0 to 1) as uppercase `#RRGGBB`, each rounded and clamped as WheelUI's `hexString`.
pub fn rgb_hex(r: f64, g: f64, b: f64) -> String {
    let byte = |x: f64| (x * 255.).round().clamp(0., 255.) as u8;
    format!("#{:02X}{:02X}{:02X}", byte(r), byte(g), byte(b))
}

/// `color` in sRGB as `#RRGGBB`; None for a colour with no sRGB form (a pattern).
fn color_hex(color: &NSColor) -> Option<String> {
    let c = color.colorUsingColorSpace(&NSColorSpace::sRGBColorSpace())?;
    Some(rgb_hex(c.redComponent(), c.greenComponent(), c.blueComponent()))
}

fn hex_color(s: &str) -> Option<Retained<NSColor>> {
    let [r, g, b] = hex_rgb(s)?;
    Some(NSColor::colorWithSRGBRed_green_blue_alpha(f64::from(r) / 255., f64::from(g) / 255., f64::from(b) / 255., 1.))
}

pub struct ColorIvars {
    colors: UnboundedSender<String>,
}

define_class!(
    /// The colour panel's target while one of this window's wells owns it: each colour the panel
    /// sends goes to the window as `#RRGGBB`.
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WheelColorPanelTarget"]
    #[ivars = ColorIvars]
    struct ColorTarget;

    impl ColorTarget {
        #[unsafe(method(wheelColorChanged:))]
        fn changed(&self, sender: &NSColorPanel) {
            if let Some(hex) = color_hex(&sender.color()) {
                let _ = self.ivars().colors.unbounded_send(hex);
            }
        }
    }
);

/// A window's hold on the app's one NSColorPanel: the panel answers to the last well opened in any window.
pub struct ColorPanel {
    target: Retained<ColorTarget>,
    hidden: bool,
}

impl ColorPanel {
    pub fn new(hidden: bool, colors: UnboundedSender<String>) -> Self {
        let mtm = super::main_thread();
        let target: Retained<ColorTarget> = unsafe { msg_send![super(ColorTarget::alloc(mtm).set_ivars(ColorIvars { colors })), init] };
        Self { target, hidden }
    }

    /// The panel, when the app has made it and its target is this window's.
    fn ours(&self) -> Option<Retained<NSColorPanel>> {
        let mtm = super::main_thread();
        if !NSColorPanel::sharedColorPanelExists(mtm) {
            return None;
        }
        let panel = NSColorPanel::sharedColorPanel(mtm);
        // SAFETY: NSColorPanel answers `target` (its key-value coded property) with an object or nil.
        let target: Option<Retained<AnyObject>> = unsafe { msg_send![&*panel, valueForKey: &*NSString::from_str("target")] };
        let mine: *const AnyObject = Retained::as_ptr(&self.target).cast();
        target.is_some_and(|t| std::ptr::eq(Retained::as_ptr(&t), mine)).then_some(panel)
    }

    /// Points the panel at this window showing `hex`, with its opacity slider when `alpha`, and
    /// brings it front unless the app is hidden. The panel is detached while it changes, since
    /// setting its colour sends its action, which would write the colour to the well it served.
    pub fn open(&self, hex: &str, alpha: bool) {
        let panel = NSColorPanel::sharedColorPanel(super::main_thread());
        // SAFETY: nil detaches; the target lives as long as this struct, whose drop detaches it again.
        unsafe {
            panel.setAction(None);
            panel.setTarget(None);
        }
        panel.setShowsAlpha(alpha);
        if let Some(c) = hex_color(hex) {
            panel.setColor(&c);
        }
        unsafe {
            panel.setTarget(Some(&self.target));
            panel.setAction(Some(sel!(wheelColorChanged:)));
        }
        if !self.hidden {
            panel.orderFront(None);
        }
    }

    /// Sets the panel's colour to `hex`, which sends its action to its target as a person's pick
    /// does (the check's stand-in). False when the panel is not this window's or `hex` is no colour.
    pub fn pick(&self, hex: &str) -> bool {
        let (Some(panel), Some(c)) = (self.ours(), hex_color(hex)) else { return false };
        panel.setColor(&c);
        true
    }

    /// Whether the panel serves this window (and, unless hidden, is on screen), whether it shows
    /// opacity, and its colour.
    pub fn state(&self) -> Value {
        match self.ours() {
            Some(p) => json!({"open": self.hidden || p.isVisible(), "shows_alpha": p.showsAlpha(), "color": color_hex(&p.color())}),
            None => json!({"open": false}),
        }
    }
}

impl Drop for ColorPanel {
    fn drop(&mut self) {
        if let Some(panel) = self.ours() {
            // SAFETY: nil detaches the panel from the target about to be freed.
            unsafe {
                panel.setAction(None);
                panel.setTarget(None);
            }
        }
    }
}

/// The share picker last opened and the items it was given.
#[derive(Default)]
pub struct Share {
    picker: Option<Retained<NSSharingServicePicker>>,
    items: Vec<Value>,
    shown: bool,
}

impl Share {
    /// Opens the share picker for `item` under `rect` ([x, y, w, h] in the window's points, top
    /// left) of content view `view`, after this call returns; a hidden app only builds it. The
    /// item goes as a URL when it is an http(s) one, else as text.
    pub fn open(&mut self, view: *mut c_void, rect: [f64; 4], item: &str, hidden: bool) {
        let url = (item.starts_with("http://") || item.starts_with("https://")).then(|| NSURL::URLWithString(&NSString::from_str(item))).flatten();
        let object: Retained<NSObject> = match url {
            Some(u) => Retained::into_super(u),
            None => Retained::into_super(NSString::from_str(item)),
        };
        let items = NSArray::from_retained_slice(&[object]);
        self.items = items.iter().map(|o| match o.downcast_ref::<NSURL>() {
            Some(u) => json!({"url": u.absoluteString().map(|s| s.to_string())}),
            None => json!({"text": o.downcast_ref::<NSString>().map(|s| s.to_string())}),
        }).collect();
        // SAFETY: every item is an NSURL or an NSString, both NSPasteboardWriting as the picker asks.
        let picker = unsafe { NSSharingServicePicker::initWithItems(NSSharingServicePicker::alloc(), &Retained::cast_unchecked::<NSArray>(items)) };
        self.picker = Some(picker.clone());
        self.shown = !hidden;
        if hidden {
            return;
        }
        // SAFETY: a non-null `view` is the content view of a window GPUI holds open.
        let Some(view) = (unsafe { Retained::retain(view.cast::<NSView>()) }) else { return };
        let mtm = super::main_thread();
        let bound = MainThreadBound::new((picker, view), mtm);
        // The picker runs AppKit's menu loop, which must not run inside the client's update.
        DispatchQueue::main().exec_async(move || {
            // SAFETY: the main queue runs on the main thread.
            let mtm = unsafe { objc2::MainThreadMarker::new_unchecked() };
            let (picker, view) = bound.get(mtm);
            let [x, y, w, h] = rect;
            let y = if view.isFlipped() { y } else { view.bounds().size.height - y - h };
            picker.showRelativeToRect_ofView_preferredEdge(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)), view, NSRectEdge::MinY);
        });
    }

    /// The items the last picker was given, each `{"url": …}` or `{"text": …}`, and whether it was
    /// put on screen (never in a hidden app); null before any.
    pub fn state(&self) -> Value {
        self.picker.as_ref().map_or(Value::Null, |_| json!({"items": self.items, "shown": self.shown}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_read_and_write_as_uppercase_hex() {
        assert_eq!(hex_rgb("#3478f6"), Some([0x34, 0x78, 0xf6]));
        assert_eq!(hex_rgb("3478F6"), Some([0x34, 0x78, 0xf6]));
        assert_eq!(hex_rgb("#3478f"), None);
        assert_eq!(hex_rgb("#GG0000"), None);
        assert_eq!(rgb_hex(52. / 255., 120. / 255., 246. / 255.), "#3478F6");
        assert_eq!(rgb_hex(-0.1, 1.2, 0.5), "#00FF80");
    }
}
