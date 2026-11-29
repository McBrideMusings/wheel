//! The Dock icon's click. AppKit tells the app delegate whether any window is visible, and GPUI's
//! delegate runs the app's reopen callback only when none is (gpui_macos `should_handle_reopen`).
//! A visible little window counts there, yet it is no main window, so this hands GPUI's delegate
//! every click as if none were visible, and `view::reopen` decides from the windows it knows.
use objc2::{
    runtime::{AnyClass, AnyObject, Bool, Imp, Sel},
    sel,
};
use std::sync::OnceLock;

type ShouldHandleReopen = unsafe extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject, Bool);

/// GPUI's own `applicationShouldHandleReopen:hasVisibleWindows:`, once replaced.
static GPUI: OnceLock<Imp> = OnceLock::new();

/// Replace GPUI's delegate method, once per app. Does nothing when GPUI's delegate class is not
/// registered (a test platform).
pub fn install() {
    let Some(class) = AnyClass::get(c"GPUIApplicationDelegate") else { return };
    let Some(method) = class.instance_method(sel!(applicationShouldHandleReopen:hasVisibleWindows:)) else { return };
    GPUI.get_or_init(|| {
        let ours: ShouldHandleReopen = should_handle_reopen;
        // SAFETY: the replacement has GPUI's signature for the selector (`- (void)…:(NSApplication *)…:(BOOL)`).
        unsafe { method.set_implementation(std::mem::transmute::<ShouldHandleReopen, Imp>(ours)) }
    });
}

/// Whether GPUI's delegate answers a Dock click with this file's method: what the hidden check
/// reads, since a headless GPUI app sets no delegate for AppKit to send the click to.
pub fn installed() -> bool {
    let ours: ShouldHandleReopen = should_handle_reopen;
    // SAFETY: only compared, never called.
    let ours = unsafe { std::mem::transmute::<ShouldHandleReopen, Imp>(ours) };
    AnyClass::get(c"GPUIApplicationDelegate")
        .and_then(|c| c.instance_method(sel!(applicationShouldHandleReopen:hasVisibleWindows:)))
        .is_some_and(|m| std::ptr::fn_addr_eq(m.implementation(), ours))
}

unsafe extern "C-unwind" fn should_handle_reopen(this: *mut AnyObject, sel: Sel, app: *mut AnyObject, _visible: Bool) {
    let Some(&gpui) = GPUI.get() else { return };
    // SAFETY: `gpui` is the implementation `install` replaced, with this signature.
    unsafe { std::mem::transmute::<Imp, ShouldHandleReopen>(gpui)(this, sel, app, Bool::NO) }
}
