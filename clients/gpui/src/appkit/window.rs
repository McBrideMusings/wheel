//! Where a GPUI window sits on screen, in AppKit (WindowManager.swift's moves, DragChipWindow,
//! DesktopDropOverlay and the menu bar popover's fit). Every frame is [x, y, w, h] in points with
//! the origin at the main screen's top left, y growing down, as the client measures. A view is the
//! window's content view (the GPUI view `raw_window_handle` names); a null one is a window the
//! client has not attached yet, and every call on it does nothing.
//!
//! A call that resizes or moves a window does so after it returns, from the main queue: GPUI's
//! resize callback borrows the app, which the caller holds while it runs.
use dispatch2::{DispatchQueue, MainThreadBound};
use objc2::{MainThreadMarker, MainThreadOnly as _, rc::Retained};
use objc2_app_kit::{NSAnimatablePropertyContainer as _, NSAnimationContext, NSApplication, NSColor, NSScreen, NSView, NSWindow, NSFloatingWindowLevel, NSNormalWindowLevel, NSPopUpMenuWindowLevel, NSWindowCollectionBehavior, NSWindowStyleMask};
use objc2_foundation::{NSPoint, NSRect, NSSize};
use std::ffi::c_void;

/// A window's content frame and its place among the app's windows front to back (-1 off screen).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placed {
    pub frame: [f64; 4],
    pub order: isize,
    pub visible: bool,
}

/// The view behind `ptr`, retained, when it is in a window. The pointer is a live content view
/// GPUI owns (its window's raw handle), or null.
fn view(ptr: *mut c_void) -> Option<Retained<NSView>> {
    // SAFETY: a non-null `ptr` is the NSView of a window GPUI holds open.
    let view = unsafe { Retained::retain(ptr.cast::<NSView>()) }?;
    view.window().is_some().then_some(view)
}

/// The main screen's top edge in AppKit's screen coordinates (0 on a host with no screen).
fn main_top(mtm: MainThreadMarker) -> f64 {
    NSScreen::screens(mtm).firstObject().map_or(0., |s| s.frame().origin.y + s.frame().size.height)
}

/// `r` (AppKit screen coordinates, y up) as a top-left frame.
fn top_left(r: NSRect, top: f64) -> [f64; 4] {
    [r.origin.x, top - (r.origin.y + r.size.height), r.size.width, r.size.height]
}

/// A top-left frame as an AppKit screen rectangle.
fn appkit_rect([x, y, w, h]: [f64; 4], top: f64) -> NSRect {
    NSRect::new(NSPoint::new(x, top - y - h), NSSize::new(w, h))
}

/// `view`'s rectangle on screen.
fn screen_rect(view: &NSView, window: &NSWindow) -> NSRect {
    window.convertRectToScreen(view.convertRect_toView(view.bounds(), None))
}

/// Run `f` with `view` and its window on the main queue, once the caller has returned.
fn later(view: Retained<NSView>, f: impl FnOnce(&NSView, &NSWindow, MainThreadMarker) + Send + 'static) {
    let mtm = view.mtm();
    let bound = MainThreadBound::new(view, mtm);
    DispatchQueue::main().exec_async(move || {
        // SAFETY: the main queue runs on the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        let view = bound.get(mtm);
        if let Some(window) = view.window() {
            f(view, &window, mtm);
        }
    });
}

/// The lights are AppKit's own in every state. The window carries one empty compact toolbar for
/// its whole life, so AppKit lays the lights out the same way before, during and after full
/// screen, and the theme frame's `customTitlebarHeight` (undocumented) makes the title bar the
/// title row's height. In full screen the title bar is a window of its own over the content: its
/// background draws nothing, its lights stay revealed and it lets the pointer through except over
/// the lights.
pub fn watch_lights() {
    pin_lights_revealed();
    use objc2_foundation::{NSNotificationCenter, NSOperationQueue};
    let queue = NSOperationQueue::mainQueue();
    let center = NSNotificationCenter::defaultCenter();
    let on_update = block2::RcBlock::new(|_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
        // SAFETY: the main queue runs on the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        for window in NSApplication::sharedApplication(mtm).windows().iter() {
            if window.class().name().to_str().is_ok_and(|n| n.contains("FullScreenWindow")) {
                later_on(&window, tuck_bar);
            } else if is_gpui_window(&window) && window.frame().size.height > 100. && window.standardWindowButton(objc2_app_kit::NSWindowButton::CloseButton).is_some() {
                later_on(&window, place_lights);
            }
        }
    });
    // SAFETY: AppKit's notification-name constants; the block only touches windows, on the main queue.
    unsafe {
        for name in [objc2_app_kit::NSWindowDidUpdateNotification, objc2_app_kit::NSApplicationDidUpdateNotification] {
            std::mem::forget(center.addObserverForName_object_queue_usingBlock(Some(name), None, Some(&queue), &on_update));
        }
    }
}

/// Only GPUI's own windows hold a title row: AppKit's colour panel has a close button too.
fn is_gpui_window(window: &NSWindow) -> bool {
    use objc2::runtime::{AnyClass, NSObjectProtocol as _};
    AnyClass::get(c"GPUIWindow").is_some_and(|class| window.isKindOfClass(class))
}

/// Run `f` on `window` from the main queue after the caller returns: changing a window calls
/// GPUI's resize callback, which borrows the app the caller may already hold.
fn later_on(window: &NSWindow, f: impl FnOnce(&NSWindow) + Send + 'static) {
    let mtm = window.mtm();
    let bound = MainThreadBound::new(objc2::Message::retain(window), mtm);
    DispatchQueue::main().exec_async(move || {
        // SAFETY: the main queue runs on the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        f(bound.get(mtm));
    });
}

/// The window's empty compact toolbar and the title row's height on the theme frame, each set only
/// when it differs, and the title bar's background cleared.
fn place_lights(window: &NSWindow) {
    use objc2_app_kit::{NSToolbar, NSToolbarDisplayMode, NSWindowToolbarStyle};
    use objc2::runtime::NSObjectProtocol as _;
    use objc2_foundation::{NSNumber, NSObjectNSKeyValueCoding as _, NSString};
    if window.toolbar().is_none() {
        let toolbar = NSToolbar::initWithIdentifier(NSToolbar::alloc(window.mtm()), &NSString::from_str(TITLE_ROW));
        toolbar.setDisplayMode(NSToolbarDisplayMode::IconOnly);
        toolbar.setAllowsUserCustomization(false);
        window.setToolbarStyle(NSWindowToolbarStyle::UnifiedCompact);
        window.setToolbar(Some(&toolbar));
    }
    // SAFETY: `superview` of the content view is AppKit's theme frame.
    let Some(frame) = window.contentView().and_then(|v| unsafe { v.superview() }) else { return };
    let key_h = NSString::from_str("customTitlebarHeight");
    let height = wheel_gpui_core::header::HEIGHT as f64;
    clear_bar(&frame);
    // An unknown key raises, so a macOS without this private one keeps its own title bar height.
    if !frame.respondsToSelector(objc2::sel!(setCustomTitlebarHeight:)) {
        return;
    }
    // SAFETY: `customTitlebarHeight` is a number key of the theme frame (measured on macOS 27.2.1).
    unsafe {
        if frame.valueForKey(&key_h).and_then(|v| v.downcast::<NSNumber>().ok()).is_none_or(|n| n.doubleValue() != height) {
            frame.setValue_forKey(Some(&NSNumber::new_f64(height)), &key_h);
        }
    }
}

/// AppKit fades the lights out of a full-screen title bar by the theme frame's reveal amount
/// (`-[NSThemeFrame setButtonRevealAmount:]`, undocumented, read on macOS 27.2.1): 0 at the start
/// of the enter animation and again on each frame of the reveal animation after it. A window with
/// the title row's toolbar always gets 1, so its lights never fade and nothing brings them back.
fn pin_lights_revealed() {
    use objc2::runtime::{AnyClass, AnyObject, Imp, Sel};
    type Set = unsafe extern "C-unwind" fn(&AnyObject, Sel, f64);
    static ORIGINAL: std::sync::OnceLock<Set> = std::sync::OnceLock::new();
    unsafe extern "C-unwind" fn set(this: &AnyObject, cmd: Sel, amount: f64) {
        // SAFETY: the receiver is a theme frame, an NSView.
        let view = unsafe { &*(this as *const AnyObject).cast::<NSView>() };
        let ours = view.window().and_then(|w| w.toolbar()).is_some_and(|t| t.identifier().to_string() == TITLE_ROW);
        if let Some(original) = ORIGINAL.get() {
            // SAFETY: AppKit's own implementation, called with its own receiver and selector.
            unsafe { original(this, cmd, if ours { 1. } else { amount }) }
        }
    }
    let Some(method) = AnyClass::get(c"NSThemeFrame").and_then(|c| c.instance_method(objc2::sel!(setButtonRevealAmount:))) else { return };
    // SAFETY: the method takes one double and returns nothing, as `Set` says; the replacement has
    // the same signature and calls the implementation it replaces.
    unsafe {
        if ORIGINAL.set(std::mem::transmute::<Imp, Set>(method.implementation())).is_ok() {
            method.set_implementation(std::mem::transmute::<Set, Imp>(set));
        }
    }
}

/// The toolbar identifier that marks a window whose lights sit in the title row.
const TITLE_ROW: &str = "wheel.titleRow";

/// Make the title bar's background views under `view` draw nothing. They move with the title bar
/// into its full-screen window, and AppKit shows and hides them but leaves their alpha alone.
fn clear_bar(view: &NSView) {
    let name = view.class().name().to_string_lossy();
    if (name.contains("TitlebarBackground") || name.contains("TitlebarDecoration")) && view.alphaValue() != 0. {
        view.setAlphaValue(0.);
    }
    for child in view.subviews().iter() {
        clear_bar(&child);
    }
}

/// The full-screen title bar window: no background, and the pointer goes through it except over
/// the lights.
fn tuck_bar(bar: &NSWindow) {
    if bar.frame().size.height >= 100. {
        return;
    }
    // SAFETY: `superview` of the content view is the bar window's frame view.
    if let Some(frame) = bar.contentView().and_then(|v| unsafe { v.superview() }) {
        clear_bar(&frame);
    }
    let at = objc2_app_kit::NSEvent::mouseLocation();
    let f = bar.frame();
    let over_lights = at.x >= f.origin.x && at.x <= f.origin.x + wheel_gpui_core::header::LIGHTS_W as f64 && at.y >= f.origin.y && at.y <= f.origin.y + f.size.height;
    if bar.ignoresMouseEvents() == over_lights {
        bar.setIgnoresMouseEvents(!over_lights);
    }
}

/// Where the window holding `view` shows its content, and its place front to back.
pub fn frame(ptr: *mut c_void) -> Option<Placed> {
    let view = view(ptr)?;
    let window = view.window()?;
    let mtm = view.mtm();
    let order = NSApplication::sharedApplication(mtm).orderedWindows().iter().position(|w| *w == *window).map_or(-1, |i| i as isize);
    Some(Placed { frame: top_left(screen_rect(&view, &window), main_top(mtm)), order, visible: window.isVisible() })
}

/// `view`'s own rectangle on screen (the popover's, which a space drag meets).
pub fn view_frame(ptr: *mut c_void) -> Option<[f64; 4]> {
    let view = view(ptr)?;
    let window = view.window()?;
    Some(top_left(screen_rect(&view, &window), main_top(view.mtm())))
}

/// The frame that puts the content's top left at (`x`, `y`), keeping the window's size.
fn moved(view: &NSView, window: &NSWindow, [x, y]: [f64; 2], top: f64) -> NSRect {
    let content = screen_rect(view, window);
    let mut frame = window.frame();
    let (left, above) = (frame.origin.x - content.origin.x, (frame.origin.y + frame.size.height) - (content.origin.y + content.size.height));
    frame.origin.x = x + left;
    frame.origin.y = top - y + above - frame.size.height;
    frame
}

/// Put the content's top left corner at `point`. Whether the window was there to move.
pub fn move_to(ptr: *mut c_void, point: [f64; 2]) -> bool {
    let Some(view) = view(ptr) else { return false };
    later(view, move |view, window, mtm| window.setFrame_display(moved(view, window, point, main_top(mtm)), true));
    true
}

/// Size the window to `width` by `height` points of content (None keeps that side), keeping its
/// top edge: the menu bar popover grows down from under the item.
pub fn fit(ptr: *mut c_void, width: Option<f64>, height: Option<f64>) -> bool {
    let Some(view) = view(ptr) else { return false };
    later(view, move |_, window, _| {
        let mut frame = window.frame();
        let top = frame.origin.y + frame.size.height;
        let now = window.contentLayoutRect().size;
        let content = NSRect::new(NSPoint::ZERO, NSSize::new(width.unwrap_or(now.width), height.unwrap_or(now.height)));
        frame.size = window.frameRectForContentRect(content).size;
        frame.origin.y = top - frame.size.height;
        window.setFrame_display(frame, true);
    });
    true
}

/// Set `window`'s frame to `to`, over `seconds` (0 replaces an animation still running).
fn animate(window: &NSWindow, to: NSRect, seconds: f64) {
    let block = block2::RcBlock::new(move |context: std::ptr::NonNull<NSAnimationContext>| {
        // SAFETY: AppKit hands the block the current animation context.
        unsafe { context.as_ref() }.setDuration(seconds);
        window.animator().setFrame_display(to, true);
    });
    NSAnimationContext::runAnimationGroup(&block);
}

/// What a space drag's own window shows: the chip under the pointer or the desktop's preview card.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Float {
    pub frame: [f64; 4],
    pub show: bool,
    pub card: bool,
    /// Grow in from 1.6 times its size: the card's first showing, unless `still`.
    pub grow: bool,
    /// Reduce Motion is on, or the hidden check runs: no animation, and the window never comes front.
    pub still: bool,
    pub hidden: bool,
}

/// Make the window holding `view` a space drag's own window, as DragChipWindow and
/// DesktopDropOverlay make theirs (clear, deaf to the pointer, on every Space), and put its
/// content on `float.frame`, shown or ordered out.
pub fn float(ptr: *mut c_void, float: Float) -> bool {
    let Some(view) = view(ptr) else { return false };
    later(view, move |_, window, mtm| {
        window.setIgnoresMouseEvents(true);
        window.setOpaque(false);
        window.setBackgroundColor(Some(&NSColor::clearColor()));
        window.setHasShadow(true);
        window.setCollectionBehavior(NSWindowCollectionBehavior::CanJoinAllSpaces | NSWindowCollectionBehavior::Stationary | NSWindowCollectionBehavior::IgnoresCycle);
        window.setLevel(if float.card { NSFloatingWindowLevel } else { NSPopUpMenuWindowLevel });
        let target = appkit_rect(float.frame, main_top(mtm));
        if float.grow && float.show && !float.still && !float.hidden {
            let [_, _, w, h] = float.frame;
            let from = NSRect::new(NSPoint::new(target.origin.x - w * 0.3, target.origin.y - h * 0.3), NSSize::new(w * 1.6, h * 1.6));
            window.setFrame_display(from, false);
            if !window.isVisible() {
                window.orderFrontRegardless();
            }
            // The animator never holds the main thread, so the drag's moves keep coming.
            animate(window, target, 0.18);
        } else {
            // A zero-length animation replaces a grow still running, so the card stays on the pointer.
            animate(window, target, 0.);
        }
        if !float.show {
            window.orderOut(None);
        } else if !float.hidden && !window.isVisible() {
            window.orderFrontRegardless();
        }
    });
    true
}

/// The visible frame of the screen holding `point` (the main screen's when none does): where a
/// drag's chip window stays. None on a host with no screen.
pub fn screen_at([x, y]: [f64; 2]) -> Option<[f64; 4]> {
    let mtm = MainThreadMarker::new()?;
    let top = main_top(mtm);
    let at = NSPoint::new(x, top - y);
    let screens = NSScreen::screens(mtm);
    let inside = |r: NSRect| at.x >= r.origin.x && at.x < r.origin.x + r.size.width && at.y >= r.origin.y && at.y < r.origin.y + r.size.height;
    let screen = screens.iter().find(|s| inside(s.frame())).or_else(|| screens.firstObject())?;
    Some(top_left(screen.visibleFrame(), top))
}

/// A little window grows from `from` (a preview card's content frame) to its own size with its
/// content's top left at `point` (WindowManager.openLittle); with `still`, it jumps there.
pub fn grow(ptr: *mut c_void, from: [f64; 4], point: [f64; 2], still: bool) -> bool {
    let Some(view) = view(ptr) else { return false };
    later(view, move |view, window, mtm| {
        let top = main_top(mtm);
        let to = moved(view, window, point, top);
        if still {
            window.setFrame_display(to, true);
        } else {
            // `from` is the card's content rectangle; the window's frame round it holds its chrome.
            window.setFrame_display(window.frameRectForContentRect(appkit_rect(from, top)), false);
            animate(window, to, 0.25);
        }
    });
    true
}

/// Seconds since the app last took an event from its queue: a press, a key, a scroll or a pointer move.
/// None while a mouse button is held: a drag held still sends nothing.
pub fn seconds_since_input() -> f64 {
    let Some(mtm) = objc2::MainThreadMarker::new() else { return 0. };
    if objc2_app_kit::NSEvent::pressedMouseButtons() != 0 {
        return 0.;
    }
    let event = objc2_app_kit::NSApplication::sharedApplication(mtm).currentEvent();
    event.map_or(f64::INFINITY, |e| objc2_foundation::NSProcessInfo::processInfo().systemUptime() - e.timestamp())
}

/// Put the window holding `view` on screen where nobody sees it or reaches it, as WebKit's test
/// runner puts its pages: fully clear, deaf to the pointer, out of the window cycle and Mission
/// Control, behind every window, past every screen's right edge, and never key or the app active.
/// WebKit counts a page in a window never ordered on screen as hidden and gives it no animation
/// frames, so a WebGL or canvas page drawn alone for a shot would draw nothing. False with no window.
pub fn run_unseen(ptr: *mut c_void) -> bool {
    let Some(view) = view(ptr) else { return false };
    later(view, |_, window, mtm| {
        // A titled window is clamped to its screen's visible frame, so a pane taller than the screen never reached its size.
        window.setStyleMask(NSWindowStyleMask::Borderless);
        window.setAlphaValue(0.);
        window.setIgnoresMouseEvents(true);
        window.setHasShadow(false);
        window.setExcludedFromWindowsMenu(true);
        // Transient: hidden by Mission Control (NSWindow.h allows one of Managed, Transient and Stationary).
        window.setCollectionBehavior(NSWindowCollectionBehavior::Transient | NSWindowCollectionBehavior::IgnoresCycle);
        let right = NSScreen::screens(mtm).iter().map(|s| s.frame().origin.x + s.frame().size.width).fold(0., f64::max);
        let far = NSPoint::new(right + 10_000., 0.);
        window.setFrameOrigin(far);
        window.orderBack(None);
        // Ordering in may pull a titled window back onto a screen; a move afterwards is never constrained.
        window.setFrameOrigin(far);
    });
    true
}

/// The title row's pin: the window floats over every other while it is on. Whether it floats now.
pub fn pin(ptr: *mut c_void, on: bool) -> bool {
    let Some(view) = view(ptr) else { return false };
    let Some(window) = view.window() else { return false };
    window.setLevel(if on { NSFloatingWindowLevel } else { NSNormalWindowLevel });
    window.level() == NSFloatingWindowLevel
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_flip_between_top_left_and_appkit() {
        let top = 1000.;
        let r = appkit_rect([10., 20., 300., 200.], top);
        assert_eq!((r.origin.x, r.origin.y, r.size.width, r.size.height), (10., 780., 300., 200.));
        assert_eq!(top_left(r, top), [10., 20., 300., 200.]);
    }

    #[test]
    fn a_null_view_does_nothing() {
        let null = std::ptr::null_mut();
        assert_eq!(frame(null), None);
        assert!(!move_to(null, [0., 0.]) && !fit(null, None, None) && !pin(null, true) && !run_unseen(null) && !grow(null, [0.; 4], [0., 0.], true));
    }
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGSGetRegionBounds(region: *const CGSRegionObject, bounds: *mut NSRect) -> i32;
}

/// CoreGraphics' opaque region. Declared so a `msg_send!` that returns a pointer to it carries the
/// encoding AppKit's selector has (`^{CGSRegionObject=}`); a debug build checks it and `*const c_void` fails the check.
#[repr(C)]
struct CGSRegionObject {
    _opaque: [u8; 0],
}
// SAFETY: matches the CGSRegionObject struct AppKit's `_regionForOpaqueViewsBlockingDraggableFrame:` returns a pointer to.
unsafe impl objc2::RefEncode for CGSRegionObject {
    const ENCODING_REF: objc2::Encoding = objc2::Encoding::Pointer(&objc2::Encoding::Struct("CGSRegionObject", &[]));
}

/// The strip AppKit would drag the window from (window points, y up; empty for a window it never
/// drags) and whether it leaves every press there to the app: the region of content AppKit treats
/// as app-owned covers the strip. None when the window is gone or AppKit no longer answers the
/// private selectors this asks, which a check counts as a failure, never a pass.
pub fn title_bar_left_to_app(ptr: *mut c_void) -> Option<(bool, [f64; 4])> {
    use objc2::{msg_send, runtime::{NSObjectProtocol as _, Sel}, sel};
    let view = view(ptr)?;
    let window = view.window()?;
    let (frame_sel, region_sel): (Sel, Sel) = (sel!(_draggableFrame), sel!(_regionForOpaqueViewsBlockingDraggableFrame:));
    if !window.respondsToSelector(frame_sel) || !window.respondsToSelector(region_sel) {
        return None;
    }
    // SAFETY: both selectors exist on this NSWindow (checked above) with these signatures
    // (`-(NSRect)_draggableFrame`, `-(CGSRegionObj)_regionForOpaqueViewsBlockingDraggableFrame:(NSRect)`).
    let strip: NSRect = unsafe { msg_send![&*window, _draggableFrame] };
    let at = [strip.origin.x, strip.origin.y, strip.size.width, strip.size.height];
    if strip.size.width <= 0. || strip.size.height <= 0. {
        // A window AppKit never drags (not movable, or full screen) leaves the strip to the app.
        return Some((true, at));
    }
    let region: *const CGSRegionObject = unsafe { msg_send![&*window, _regionForOpaqueViewsBlockingDraggableFrame: strip] };
    if region.is_null() {
        return Some((false, at));
    }
    let mut owned = NSRect::ZERO;
    // SAFETY: `region` is the CGSRegion AppKit just returned, alive in the current autorelease pool.
    if unsafe { CGSGetRegionBounds(region, &mut owned) } != 0 {
        return None;
    }
    let (s, o) = (strip, owned);
    Some((o.origin.x <= s.origin.x && o.origin.y <= s.origin.y && o.origin.x + o.size.width >= s.origin.x + s.size.width && o.origin.y + o.size.height >= s.origin.y + s.size.height, at))
}
