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
use objc2_app_kit::{NSAnimatablePropertyContainer as _, NSAnimationContext, NSApplication, NSButton, NSColor, NSScreen, NSView, NSWindow, NSWindowButton, NSFloatingWindowLevel, NSNormalWindowLevel, NSPopUpMenuWindowLevel, NSWindowCollectionBehavior, NSWindowStyleMask};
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

/// In full screen macOS puts its title bar in a separate opaque 32 pt window over the top of the
/// content, lays nothing out around it (the layout rect stays the whole window) and re-shows it
/// on its own reveals, which covers the title row and the grid's top controls. The client draws
/// the lights itself in full screen (`title::full_screen_lights`), so after each window update
/// that bar is made invisible and click-through.
pub fn watch_full_screen_title_bar() {
    let queue = objc2_foundation::NSOperationQueue::mainQueue();
    let block = block2::RcBlock::new(|_: std::ptr::NonNull<objc2_foundation::NSNotification>| {
        // SAFETY: the main queue runs on the main thread.
        let mtm = unsafe { MainThreadMarker::new_unchecked() };
        for bar in NSApplication::sharedApplication(mtm).windows().iter() {
            let is_bar = bar.frame().size.height < 100. && bar.class().name().to_str().is_ok_and(|n| n.contains("FullScreenWindow"));
            if is_bar && (bar.alphaValue() > 0. || !bar.ignoresMouseEvents()) {
                bar.setAlphaValue(0.);
                bar.setIgnoresMouseEvents(true);
            }
        }
        keep_lights_in_content();
    });
    // The bar's own reveal on a pointer move raises no window update, so the app's update after
    // each event hides it too.
    // SAFETY: both are AppKit's notification-name constants.
    let names = unsafe { [objc2_app_kit::NSWindowDidUpdateNotification, objc2_app_kit::NSApplicationDidUpdateNotification] };
    for name in names {
        // SAFETY: the block only reads and sets the app's windows, from the main queue it is given.
        let observer = unsafe { objc2_foundation::NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(name), None, Some(&queue), &block) };
        // The observer lives as long as the app.
        std::mem::forget(observer);
    }
}

/// A window's real close, minimize and zoom buttons while they sit in its content, and where each
/// belongs.
struct Hosted {
    window: Retained<NSWindow>,
    buttons: Vec<(Retained<NSButton>, Retained<NSView>, NSRect, NSPoint)>,
}

thread_local! {
    static HOSTED: std::cell::RefCell<Vec<Hosted>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// In full screen macOS keeps the real lights in its title bar, which the client hides so it never
/// covers the grid. From the moment a window starts to enter full screen its three real buttons
/// live in the content view, where they sat, until it has left, so the lights are the same objects
/// in both modes and macOS never lays them out while the window animates: same look, hover
/// glyphs and clicks, and no jump at either end.
pub fn host_full_screen_lights() {
    let queue = objc2_foundation::NSOperationQueue::mainQueue();
    let center = objc2_foundation::NSNotificationCenter::defaultCenter();
    let window_of = |note: std::ptr::NonNull<objc2_foundation::NSNotification>| -> Option<Retained<NSWindow>> {
        // SAFETY: the notification is live for the block's call, and window notifications name their window.
        let object = unsafe { note.as_ref() }.object()?;
        object.downcast::<NSWindow>().ok()
    };
    let enter = block2::RcBlock::new(move |note: std::ptr::NonNull<objc2_foundation::NSNotification>| {
        if let Some(window) = window_of(note) {
            move_lights_into_content(window);
        }
    });
    let exit = block2::RcBlock::new(move |note: std::ptr::NonNull<objc2_foundation::NSNotification>| {
        if let Some(window) = window_of(note) {
            return_lights_to_title_bar(&window);
        }
    });
    // SAFETY: both blocks only touch the window's buttons, from the main queue they are given.
    unsafe {
        let enter_observer = center.addObserverForName_object_queue_usingBlock(Some(objc2_app_kit::NSWindowWillEnterFullScreenNotification), None, Some(&queue), &enter);
        let exit_observer = center.addObserverForName_object_queue_usingBlock(Some(objc2_app_kit::NSWindowDidExitFullScreenNotification), None, Some(&queue), &exit);
        std::mem::forget(enter_observer);
        std::mem::forget(exit_observer);
    }
}

/// AppKit lays its title bar out again while a window is in full screen and takes the buttons back
/// into it, where they are hidden with the bar: after every update, any hosted button that is not
/// in the content, or is hidden, is put back.
fn keep_lights_in_content() {
    HOSTED.with(|h| {
        for hosted in h.borrow().iter() {
            let Some(content) = hosted.window.contentView() else { continue };
            for (button, _, _, spot) in &hosted.buttons {
                // SAFETY: the button is a live window button.
                let home = unsafe { button.superview() };
                if home.as_ref().is_none_or(|v| !std::ptr::eq(Retained::as_ptr(v), Retained::as_ptr(&content))) {
                    wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, "full-screen lights: a button left the content, put back");
                    button.removeFromSuperview();
                    button.setFrameOrigin(*spot);
                    content.addSubview(button);
                }
                if button.isHidden() {
                    wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, "full-screen lights: a button was hidden, shown");
                    button.setHidden(false);
                }
            }
        }
    });
}

fn move_lights_into_content(window: Retained<NSWindow>) {
    let Some(content) = window.contentView() else { return };
    if HOSTED.with(|h| h.borrow().iter().any(|e| Retained::as_ptr(&e.window) == Retained::as_ptr(&window))) {
        return;
    }
    let mut buttons = Vec::new();
    for kind in [NSWindowButton::CloseButton, NSWindowButton::MiniaturizeButton, NSWindowButton::ZoomButton] {
        let Some(button) = window.standardWindowButton(kind) else { continue };
        // SAFETY: the button is a live window button; its superview is the title bar's view.
        let Some(home) = (unsafe { button.superview() }) else { continue };
        let frame = button.frame();
        // The distance from the title bar's top edge, which the content view keeps from its own.
        let top = if home.isFlipped() { frame.origin.y } else { home.bounds().size.height - frame.origin.y - frame.size.height };
        button.removeFromSuperview();
        let content_flipped = content.isFlipped();
        let y = if content_flipped { top } else { content.bounds().size.height - top - frame.size.height };
        button.setFrameOrigin(NSPoint::new(frame.origin.x, y));
        button.setAutoresizingMask(if content_flipped {
            objc2_app_kit::NSAutoresizingMaskOptions::ViewMaxXMargin | objc2_app_kit::NSAutoresizingMaskOptions::ViewMaxYMargin
        } else {
            objc2_app_kit::NSAutoresizingMaskOptions::ViewMaxXMargin | objc2_app_kit::NSAutoresizingMaskOptions::ViewMinYMargin
        });
        content.addSubview(&button);
        buttons.push((button, home, frame, NSPoint::new(frame.origin.x, y)));
    }
    HOSTED.with(|h| h.borrow_mut().push(Hosted { window, buttons }));
}

fn return_lights_to_title_bar(window: &NSWindow) {
    let hosted = HOSTED.with(|h| {
        let mut h = h.borrow_mut();
        let at = h.iter().position(|e| std::ptr::eq(Retained::as_ptr(&e.window), window))?;
        Some(h.remove(at))
    });
    for (button, home, frame, _) in hosted.into_iter().flat_map(|h| h.buttons) {
        button.removeFromSuperview();
        home.addSubview(&button);
        button.setFrame(frame);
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
