//! The native pane host of one window (wheel-kq6t.1): a slot view per native pane, a subview of
//! GPUI's content view that holds the pane's content: a browser made here
//! (`web.rs`), or what the pane host adds (an artifact page, a plugin view). Here each slot is placed,
//! hidden, faded and masked around the cards and the overlay drawn over it, given the keyboard,
//! and reached by the check's synthetic pointer. A plugin page's `WebView` and `Map` get slots of
//! their own too, keyed `<host pane>#<node>`: a web page or artifact page from `web.rs`, an
//! MKMapView made here, or a `VideoStream`'s view (`video_stream`). A press that lands in a slot reaches the GPUI
//! view as a `pressed` frame, since GPUI never sees it.
use super::video::VideoEmbed;
use super::{main_thread, video_stream::StreamEmbed};
use wheel_webkit::Pages;
use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use objc2::{DefinedClass, MainThreadOnly, define_class, msg_send, rc::Retained, runtime::{AnyObject, ProtocolObject}};
use objc2_app_kit::{NSEvent, NSEventMask, NSEventModifierFlags, NSEventType, NSResponder, NSView};
use objc2_core_graphics::CGMutablePath;
use objc2_core_location::CLLocationCoordinate2D;
use objc2_foundation::{NSPoint, NSProcessInfo, NSRect, NSSize, NSString};
use objc2_map_kit::{MKAnnotation, MKCoordinateRegion, MKCoordinateSpan, MKMapView, MKPointAnnotation};
use objc2_quartz_core::CAShapeLayer;
use wheel_proto::FeedEvent;
use wheel_webkit::WKWebView;
use serde_json::{Map, Value, json};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::c_void,
    ptr::NonNull,
    rc::Rc,
};
use wheel_gpui_core::native::{BrowserEvent, EmbedPicture, Embedded, FeedFrame, Frame, Host, Keyboard, Mouse, MouseKind, PictureSource, Pixels, StreamTouch};

/// A page's `ui.Map` in its slot: where it was asked to look (latitude, longitude, span), whether
/// it has looked there yet, and the markers it shows.
struct MapEmbed {
    view: Retained<MKMapView>,
    asked: [f64; 3],
    /// SwiftUI's `Map(initialPosition:)` looks once: the region is set the first time the view has a size, never again.
    set: bool,
    markers: Vec<(String, f64, f64)>,
}

impl MapEmbed {
    fn look(&mut self) {
        let b = self.view.bounds().size;
        if self.set || b.width <= 0. || b.height <= 0. {
            return;
        }
        let [latitude, longitude, span] = self.asked;
        let region = MKCoordinateRegion { center: CLLocationCoordinate2D { latitude, longitude }, span: MKCoordinateSpan { latitudeDelta: span, longitudeDelta: span } };
        unsafe { self.view.setRegion(region) };
        self.set = true;
    }

    fn mark(&mut self, markers: &[(String, f64, f64)]) {
        if self.markers == markers {
            return;
        }
        unsafe {
            self.view.removeAnnotations(&self.view.annotations());
            for (title, latitude, longitude) in markers {
                let pin = MKPointAnnotation::new();
                pin.setCoordinate(CLLocationCoordinate2D { latitude: *latitude, longitude: *longitude });
                pin.setTitle(Some(&NSString::from_str(title)));
                self.view.addAnnotation(ProtocolObject::from_ref(&*pin));
            }
        }
        self.markers = markers.to_vec();
    }

    fn facts(&self) -> Value {
        let r = unsafe { self.view.region() };
        let titles: Vec<String> = unsafe { self.view.annotations() }.iter().filter_map(|a| unsafe { a.title() }.map(|t| t.to_string())).collect();
        json!({"asked": self.asked, "set": self.set, "center": [r.center.latitude, r.center.longitude], "span": [r.span.latitudeDelta, r.span.longitudeDelta], "markers": titles.len(), "titles": titles})
    }
}

#[derive(Default)]
pub struct SlotIvars {
    /// The holes in the slot's own coordinates: neither drawn nor hit.
    holes: RefCell<Vec<NSRect>>,
    /// The cards over the slot as GPUI placed them (x, y, w, h from the window's top left).
    holes_top: RefCell<Vec<[f64; 4]>>,
    /// The corner radius of each of `holes_top`, in points (0, or missing, is square): the picture shows in a rounded hole's corners.
    radii: RefCell<Vec<f64>>,
    /// How many rects the mask keeps: 1 with no hole over the slot.
    shown: Cell<usize>,
    /// The slot's page is as tall as its document, so a scroll over it scrolls the GPUI page around it.
    passes_scroll: Cell<bool>,
    /// Takes no click or scroll: its server is restarting.
    inert: Cell<bool>,
    /// Takes no click or scroll: a popover is open over the window.
    shielded: Cell<bool>,
}

define_class!(
    /// A pane's container. Its holes (an overlay's, and the cards drawn over it) neither draw nor hit-test.
    #[unsafe(super(NSView, NSResponder, objc2_foundation::NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "WheelPaneSlot"]
    #[ivars = SlotIvars]
    pub struct Slot;

    impl Slot {
        #[unsafe(method(isFlipped))]
        fn is_flipped(&self) -> bool {
            true
        }

        #[unsafe(method(hitTest:))]
        fn hit_test(&self, point: NSPoint) -> *mut NSView {
            let local = self.convertPoint_fromView(point, unsafe { self.superview() }.as_deref());
            if self.ivars().inert.get() || self.ivars().shielded.get() || self.ivars().holes.borrow().iter().any(|h| contains(*h, local)) {
                return std::ptr::null_mut();
            }
            // SAFETY: NSView's own hitTest:, which returns an autoreleased view or nil.
            unsafe { msg_send![super(self), hitTest: point] }
        }
    }
);

fn contains(r: NSRect, p: NSPoint) -> bool {
    p.x >= r.origin.x && p.x < r.origin.x + r.size.width && p.y >= r.origin.y && p.y < r.origin.y + r.size.height
}

fn intersection(a: NSRect, b: NSRect) -> Option<NSRect> {
    let (x0, y0) = (a.origin.x.max(b.origin.x), a.origin.y.max(b.origin.y));
    let (x1, y1) = ((a.origin.x + a.size.width).min(b.origin.x + b.size.width), (a.origin.y + a.size.height).min(b.origin.y + b.size.height));
    (x1 > x0 && y1 > y0).then(|| NSRect::new(NSPoint::new(x0, y0), NSSize::new(x1 - x0, y1 - y0)))
}

/// What is left of `bounds` once every hole is taken away, as rects, so two holes that overlap stay holes.
pub fn remainder(bounds: NSRect, holes: &[NSRect]) -> Vec<NSRect> {
    let mut left = vec![bounds];
    for hole in holes {
        left = left
            .into_iter()
            .flat_map(|r| {
                let Some(h) = intersection(r, *hole) else { return vec![r] };
                let (rx, ry, rw, rh) = (r.origin.x, r.origin.y, r.size.width, r.size.height);
                let (hx, hy, hw, hh) = (h.origin.x, h.origin.y, h.size.width, h.size.height);
                [
                    (rx, ry, rw, hy - ry),
                    (rx, hy + hh, rw, ry + rh - (hy + hh)),
                    (rx, hy, hx - rx, hh),
                    (hx + hw, hy, rx + rw - (hx + hw), hh),
                ]
                .into_iter()
                .filter(|&(_, _, w, h)| w > 0. && h > 0.)
                .map(|(x, y, w, h)| NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)))
                .collect()
            })
            .collect();
    }
    left
}

impl Slot {
    fn new() -> Retained<Self> {
        let this = main_thread().alloc::<Self>().set_ivars(SlotIvars::default());
        // SAFETY: NSView's designated initializer.
        let this: Retained<Self> = unsafe { msg_send![super(this), initWithFrame: NSRect::ZERO] };
        this.setWantsLayer(true);
        this.ivars().shown.set(1);
        this
    }

    /// Cut `rects` (the root's coordinates, each with its corner radius) out of the slot.
    fn cut(&self, rects: &[(NSRect, f64)]) {
        let superview = unsafe { self.superview() };
        let bounds = self.bounds();
        let cuts: Vec<(NSRect, f64)> = rects.iter().map(|(r, radius)| (self.convertRect_fromView(*r, superview.as_deref()), *radius)).filter(|(h, _)| intersection(*h, bounds).is_some()).collect();
        let holes: Vec<NSRect> = cuts.iter().map(|(h, _)| *h).collect();
        let left = remainder(bounds, &holes);
        *self.ivars().holes.borrow_mut() = holes;
        self.ivars().shown.set(left.len());
        let path = CGMutablePath::new();
        for r in &left {
            // SAFETY: a null transform adds the rect as it is.
            unsafe { CGMutablePath::add_rect(Some(&path), std::ptr::null(), *r) };
        }
        // A rounded hole gives back the four slivers between its rect's corners and its arcs.
        for (h, radius) in &cuts {
            let r = radius.min(h.size.width / 2.).min(h.size.height / 2.);
            if r <= 0. {
                continue;
            }
            const K: f64 = 0.552_284_75;
            let (x0, y0, x1, y1) = (h.origin.x, h.origin.y, h.origin.x + h.size.width, h.origin.y + h.size.height);
            // Each corner: its point, and the direction into the hole along x and y.
            for (cx, cy, sx, sy) in [(x0, y0, 1., 1.), (x1, y0, -1., 1.), (x0, y1, 1., -1.), (x1, y1, -1., -1.)] {
                // SAFETY: a null transform adds the points as they are.
                unsafe {
                    CGMutablePath::move_to_point(Some(&path), std::ptr::null(), cx, cy);
                    CGMutablePath::add_line_to_point(Some(&path), std::ptr::null(), cx + sx * r, cy);
                    CGMutablePath::add_curve_to_point(Some(&path), std::ptr::null(), cx + sx * r * (1. - K), cy, cx, cy + sy * r * (1. - K), cx, cy + sy * r);
                }
                CGMutablePath::close_subpath(Some(&path));
            }
        }
        let mask = CAShapeLayer::new();
        mask.setPath(Some(&path));
        if let Some(layer) = self.layer() {
            // SAFETY: a fresh shape layer no other layer holds.
            unsafe { layer.setMask(Some(&mask)) };
        }
    }

    fn is_or_holds(&self, view: &NSView) -> bool {
        let me: &NSView = self;
        std::ptr::eq(view, me) || view.isDescendantOf(me)
    }
}

/// One window's slots, by pane id.
pub struct PaneHost {
    root: Retained<NSView>,
    /// The window's key routing.
    keys: Rc<super::keys::Keys>,
    frames: UnboundedSender<Frame>,
    slots: RefCell<HashMap<String, Retained<Slot>>>,
    /// The rect cut out of every slot while a menu or the preview card is open, the root's coordinates.
    overlay: Cell<Option<NSRect>>,
    /// A popover is open: every slot, one made under it included, takes no press.
    shielded: Cell<bool>,
    /// The view the check's last press or move reached: its drag and release go there too.
    mouse_target: RefCell<Option<Retained<NSView>>>,
    mouse_number: Cell<isize>,
    press_monitor: RefCell<Option<Retained<AnyObject>>>,
    scroll_monitor: RefCell<Option<Retained<AnyObject>>>,
    /// The web pages in this window's slots.
    pages: Rc<Pages>,
    /// The videos pages embed, by slot key.
    videos: RefCell<HashMap<String, VideoEmbed>>,
    /// The maps pages embed, by slot key.
    maps: RefCell<HashMap<String, MapEmbed>>,
    /// The video streams pages embed, by slot key.
    streams: RefCell<HashMap<String, Rc<StreamEmbed>>>,
    /// The Files panes' Quick Look views, by slot key, with the file each shows.
    looks: RefCell<HashMap<String, (Retained<NSView>, Embedded)>>,
    /// The panes a live feed pictures.
    feeds: RefCell<HashMap<String, super::pane_feed::Fed>>,
}

impl PaneHost {
    /// The pane or embed whose slot view is at `address`.
    fn slot_owner(&self, address: usize) -> Option<String> {
        self.slots.borrow().iter().find(|(_, s)| Retained::as_ptr(s) as usize == address).map(|(id, _)| id.clone())
    }

    /// The slot view of `pane`, made and added to the window on first ask.
    fn slot(&self, pane: &str) -> Retained<Slot> {
        self.slots.borrow_mut().entry(pane.to_owned()).or_insert_with(|| {
            let slot = Slot::new();
            slot.ivars().shielded.set(self.shielded.get());
            self.root.addSubview(&slot);
            slot
        }).clone()
    }

    fn first_responder(&self) -> Option<Retained<NSView>> {
        self.root.window()?.firstResponder()?.downcast().ok()
    }

    /// The host of GPUI's content view `root`; a press in a slot goes to `frames`. a `hidden` window is
    /// deaf to the pointer.
    pub fn new(root: *mut c_void, frames: UnboundedSender<Frame>, hidden: bool) -> Rc<Self> {
        // SAFETY: GPUI's content view of a live window, retained while the host lives.
        let root = unsafe { Retained::retain(root.cast::<NSView>()) }.expect("the window's content view");
        let host = Rc::new(Self {
            keys: super::keys::Keys::new(root.clone(), hidden),
            root,
            pages: Pages::new(frames.clone(), Some(super::capture::CAPTURE)),
            frames,
            slots: RefCell::default(),
            overlay: Cell::new(None),
            shielded: Cell::new(false),
            mouse_target: RefCell::default(),
            mouse_number: Cell::new(0),
            press_monitor: RefCell::default(),
            scroll_monitor: RefCell::default(),
            videos: RefCell::default(),
            maps: RefCell::default(),
            streams: RefCell::default(),
            looks: RefCell::default(),
            feeds: RefCell::default(),
        });
        // A press lands on a native view before GPUI sees it, so the GPUI view hears of it here
        // and closes what a press away closes (its popovers), as a Swift popover closes on one.
        let weak = Rc::downgrade(&host);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit hands the monitor a live event for the length of the call.
            let e = unsafe { event.as_ref() };
            if let Some(host) = weak.upgrade() {
                host.heard_press(e);
            }
            event.as_ptr()
        });
        let mask = NSEventMask::LeftMouseDown | NSEventMask::RightMouseDown | NSEventMask::OtherMouseDown;
        // SAFETY: the block returns the event it was given, which AppKit then delivers.
        *host.press_monitor.borrow_mut() = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(mask, &block) };
        // A scroll over a page that fits its document goes to GPUI's view, which scrolls the plugin page holding it.
        let weak = Rc::downgrade(&host);
        let block = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
            // SAFETY: AppKit hands the monitor a live event for the length of the call.
            let e = unsafe { event.as_ref() };
            match weak.upgrade() {
                Some(host) if host.scroll_passes(e) => {
                    // SAFETY: NSView's scrollWheel: with the event AppKit is delivering.
                    let _: () = unsafe { msg_send![&*host.root, scrollWheel: e] };
                    std::ptr::null_mut()
                }
                _ => event.as_ptr(),
            }
        });
        // SAFETY: the block returns the event, or nil once it has handed it to GPUI's view.
        *host.scroll_monitor.borrow_mut() = unsafe { NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::ScrollWheel, &block) };
        host
    }

    /// Whether scroll `event` lands on a slot whose page fits its document.
    fn scroll_passes(&self, event: &NSEvent) -> bool {
        let mtm = main_thread();
        let (Some(window), Some(superview)) = (self.root.window(), unsafe { self.root.superview() }) else { return false };
        if !event.window(mtm).is_some_and(|w| std::ptr::eq(&*w, &*window)) {
            return false;
        }
        let at = superview.convertPoint_fromView(event.locationInWindow(), None);
        let Some(hit) = self.root.hitTest(at) else { return false };
        self.slots.borrow().values().any(|s| s.ivars().passes_scroll.get() && s.is_or_holds(&hit))
    }

    fn heard_press(&self, event: &NSEvent) {
        let mtm = main_thread();
        let (Some(window), Some(superview)) = (self.root.window(), unsafe { self.root.superview() }) else { return };
        if !event.window(mtm).is_some_and(|w| std::ptr::eq(&*w, &*window)) {
            return;
        }
        let at = superview.convertPoint_fromView(event.locationInWindow(), None);
        let hit = self.root.hitTest(at);
        self.pressed(hit.as_deref(), self.root.convertPoint_fromView(at, Some(&superview)));
    }

    /// A press reached `hit` at `point` (the root's coordinates): when that lies in a slot, say so
    /// with the point from the window's top left.
    fn pressed(&self, hit: Option<&NSView>, point: NSPoint) {
        let Some(pane) = hit.and_then(|v| self.owner(v)) else { return };
        let y = if self.root.isFlipped() { point.y } else { self.root.bounds().size.height - point.y };
        let _ = self.frames.unbounded_send(Frame::Event(BrowserEvent::Pressed { pane: pane.to_owned(), point: [point.x as f32, y as f32] }));
    }

    /// The pane whose slot `view` is or lies inside.
    fn owner(&self, view: &NSView) -> Option<String> {
        self.slots.borrow().iter().find(|(_, s)| s.is_or_holds(view)).map(|(id, _)| id.clone())
    }

    /// `[x, y, w, h]` from the window's top left as a rect in the root's coordinates.
    fn rect_from_top(&self, a: [f64; 4]) -> NSRect {
        let y = if self.root.isFlipped() { a[1] } else { self.root.bounds().size.height - a[1] - a[3] };
        NSRect::new(NSPoint::new(a[0], y), NSSize::new(a[2], a[3]))
    }

    fn point_rect_from_top(&self, p: [f64; 2]) -> NSPoint {
        NSPoint::new(p[0], if self.root.isFlipped() { p[1] } else { self.root.bounds().size.height - p[1] })
    }

    /// What is cut out of `slot`: the overlay's rect and the cards over it, in the root's coordinates.
    fn cuts(&self, slot: &Slot) -> Vec<(NSRect, f64)> {
        let radii = slot.ivars().radii.borrow();
        self.overlay.get().into_iter().map(|r| (r, 0.)).chain(slot.ivars().holes_top.borrow().iter().enumerate().map(|(i, a)| (self.rect_from_top(*a), radii.get(i).copied().unwrap_or(0.)))).collect()
    }

    /// The WKWebView a slot holds, made here or by the pane host: in the slot, or lent to a picture's
    /// holding window (`capture::hold`).
    fn web_view(slot: &Slot) -> Option<Retained<WKWebView>> {
        slot.subviews().firstObject().and_then(|v| v.downcast::<WKWebView>().ok()).or_else(|| super::capture::lent_from(slot))
    }

    /// The view the window's hit test reaches at `point` (the window's top left).
    fn view_at(&self, point: NSPoint) -> Option<Retained<NSView>> {
        let superview = unsafe { self.root.superview() };
        self.root.hitTest(self.root.convertPoint_toView(point, superview.as_deref()))
    }
}

fn class_name(view: &NSView) -> String {
    view.class().name().to_string_lossy().into_owned()
}

impl Host for PaneHost {
    fn place(&self, pane: &str, rect: [f64; 4], hidden: bool, holes: &[[f64; 4]], alpha: f64) {
        let Some(slot) = self.slots.borrow().get(pane).cloned() else { return };
        slot.setHidden(hidden);
        slot.setAlphaValue(alpha);
        *slot.ivars().holes_top.borrow_mut() = holes.to_vec();
        slot.setFrame(self.rect_from_top(rect));
        let bounds = slot.bounds();
        for content in slot.subviews().iter() {
            content.setFrame(bounds);
        }
        slot.cut(&self.cuts(&slot));
        if let Some(fed) = self.feeds.borrow().get(pane) {
            fed.settle();
        }
        if let Some(map) = self.maps.borrow_mut().get_mut(pane) {
            map.look();
        }
    }

    fn corner_radius(&self, pane: &str, radius: f64) {
        let Some(layer) = self.slots.borrow().get(pane).and_then(|s| s.layer()) else { return };
        layer.setCornerRadius(radius);
        layer.setMasksToBounds(radius > 0.);
    }

    fn inert(&self, pane: &str, inert: bool) {
        if let Some(slot) = self.slots.borrow().get(pane) {
            slot.ivars().inert.set(inert);
        }
    }

    fn shield(&self, on: bool) {
        self.shielded.set(on);
        for slot in self.slots.borrow().values() {
            slot.ivars().shielded.set(on);
        }
    }

    fn hole_radii(&self, pane: &str, radii: &[f64]) {
        let Some(slot) = self.slots.borrow().get(pane).cloned() else { return };
        if *slot.ivars().radii.borrow() == radii {
            return;
        }
        *slot.ivars().radii.borrow_mut() = radii.to_vec();
        slot.cut(&self.cuts(&slot));
    }

    fn overlay(&self, rect: Option<[f64; 4]>) {
        self.overlay.set(rect.map(|a| self.rect_from_top(a)));
        if rect.is_some()
            && let Some(window) = self.root.window()
        {
            window.makeFirstResponder(Some(&self.root));
        }
        for slot in self.slots.borrow().values() {
            slot.cut(&self.cuts(slot));
        }
    }

    fn focus(&self, pane: &str) -> bool {
        // A pane with no native view is drawn by GPUI: its view takes the keyboard.
        let content = self.slots.borrow().get(pane).and_then(|s| s.subviews().firstObject());
        let target: &NSResponder = content.as_deref().map_or(&self.root, |c| c);
        self.root.window().is_some_and(|w| w.makeFirstResponder(Some(target)))
    }

    fn close(&self, pane: &str) {
        self.pages.close(pane);
        self.videos.borrow_mut().remove(pane);
        self.maps.borrow_mut().remove(pane);
        self.streams.borrow_mut().remove(pane);
        self.looks.borrow_mut().remove(pane);
        if let Some(slot) = self.slots.borrow_mut().remove(pane) {
            slot.removeFromSuperview();
        }
    }

    fn hide_all(&self) {
        let held = self.root.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast::<NSView>().ok());
        if held.is_some_and(|v| self.owner(&v).is_some())
            && let Some(window) = self.root.window()
        {
            window.makeFirstResponder(Some(&self.root));
        }
        for slot in self.slots.borrow().values() {
            slot.setHidden(true);
        }
        self.keys.keymap([]);
        self.overlay.set(None);
    }

    fn detach(&self) {
        self.keys.detach();
        for monitor in [self.press_monitor.borrow_mut().take(), self.scroll_monitor.borrow_mut().take()].into_iter().flatten() {
            // SAFETY: the monitor `addLocalMonitorForEventsMatchingMask_handler` returned.
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        self.pages.close_all();
        self.videos.borrow_mut().clear();
        self.maps.borrow_mut().clear();
        self.streams.borrow_mut().clear();
        self.looks.borrow_mut().clear();
        for (_, slot) in self.slots.borrow_mut().drain() {
            slot.removeFromSuperview();
        }
        self.mouse_target.borrow_mut().take();
    }

    fn mouse(&self, m: &Mouse) -> Option<String> {
        let point = self.point_rect_from_top(m.point);
        // NSWindow.sendEvent drops mouse events for an unordered window, so route as AppKit does
        // after its own step: hit test, then the view gets the NSEvent. A drag or release goes to
        // the view that took the press.
        if matches!(m.kind, MouseKind::Down | MouseKind::Move) {
            *self.mouse_target.borrow_mut() = self.view_at(point);
        }
        let target = self.mouse_target.borrow().clone();
        if m.kind == MouseKind::Down {
            self.pressed(target.as_deref(), point);
        }
        let kind = match m.kind {
            MouseKind::Down => NSEventType::LeftMouseDown,
            MouseKind::Drag => NSEventType::LeftMouseDragged,
            MouseKind::Move => NSEventType::MouseMoved,
            MouseKind::Up => NSEventType::LeftMouseUp,
        };
        let mut flags = NSEventModifierFlags::empty();
        if m.control {
            flags |= NSEventModifierFlags::Control;
        }
        if m.command {
            flags |= NSEventModifierFlags::Command;
        }
        self.mouse_number.set(self.mouse_number.get() + 1);
        let window_number = self.root.window().map_or(0, |w| w.windowNumber());
        let event = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            kind,
            self.root.convertPoint_toView(point, None),
            flags,
            NSProcessInfo::processInfo().systemUptime(),
            window_number,
            None,
            self.mouse_number.get(),
            m.clicks as isize,
            if m.kind == MouseKind::Up { 0. } else { 1. },
        );
        let target = target?;
        if let Some(event) = event {
            match m.kind {
                MouseKind::Down => target.mouseDown(&event),
                MouseKind::Drag => target.mouseDragged(&event),
                MouseKind::Move => target.mouseMoved(&event),
                MouseKind::Up => target.mouseUp(&event),
            }
        }
        Some(class_name(&target))
    }

    fn hit(&self, point: [f64; 2]) -> (Option<String>, Option<String>) {
        let hit = self.view_at(self.point_rect_from_top(point));
        (hit.as_deref().map(class_name), hit.as_deref().and_then(|v| self.owner(v)))
    }

    fn facts(&self) -> (Map<String, Value>, Option<[f64; 4]>) {
        let height = self.root.bounds().size.height;
        let maps = self.maps.borrow();
        let streams = self.streams.borrow();
        let videos = self.videos.borrow();
        let looks = self.looks.borrow();
        let responder = self.root.window().and_then(|w| w.firstResponder()).and_then(|r| r.downcast::<NSView>().ok());
        let top = |r: NSRect| [r.origin.x, if self.root.isFlipped() { r.origin.y } else { height - r.origin.y - r.size.height }, r.size.width, r.size.height];
        let panes = self
            .slots
            .borrow()
            .iter()
            .map(|(id, s)| {
                let facts = json!({
                    "hidden": s.isHidden(), "alpha": s.alphaValue(), "frame_top": top(s.frame()),
                    "masked": s.layer().is_some_and(|l| l.mask().is_some()), "corner_radius": s.layer().map_or(0., |l| l.cornerRadius()), "shielded": s.ivars().shielded.get(), "holes": *s.ivars().holes_top.borrow(), "mask_rects": s.ivars().shown.get(),
                });
                let mut facts = facts;
                if let Some(map) = maps.get(id) {
                    facts["map"] = map.facts();
                    // A map is no page, so `pages` says nothing of its keyboard; it holds it as a page does.
                    facts["focused"] = json!(responder.as_deref().is_some_and(|r| s.is_or_holds(r)));
                }
                if let Some(video) = videos.get(id) {
                    facts["video"] = video.facts();
                    facts["focused"] = json!(responder.as_deref().is_some_and(|r| s.is_or_holds(r)));
                }
                if let Some((view, Embedded::QuickLook { path, version })) = looks.get(id) {
                    // A PDF draws in another process (an NSRemoteView), whose pixels no snapshot here can read.
                    let mut tree = vec![];
                    let mut stack = vec![view.clone()];
                    while let Some(v) = stack.pop() {
                        tree.push(class_name(&v));
                        stack.extend(v.subviews().iter());
                    }
                    facts["quick_look"] = json!({"path": path, "version": version, "class": class_name(view), "views": tree});
                }
                if let Some(stream) = streams.get(id) {
                    facts["stream"] = stream.facts();
                    facts["focused"] = json!(responder.as_deref().is_some_and(|r| s.is_or_holds(r)));
                }
                (id.clone(), facts)
            })
            .collect();
        (panes, self.overlay.get().map(top))
    }

    fn open_browser(&self, pane: &str, url: &str, server: Option<&str>) {
        let slot = self.slot(pane);
        self.pages.open(pane, &slot, url, server, None);
    }

    fn open_artifact(&self, pane: &str, page: &wheel_gpui_core::layout::ServedPage, cwd: &str, daemon: &wheel_gpui_core::native::Daemon) {
        let slot = self.slot(pane);
        self.pages.open_artifact_page(pane, pane, &slot, page, cwd, daemon, false);
    }

    fn open_embed(&self, key: &str, what: &Embedded) {
        let slot = self.slot(key);
        if !matches!(what, Embedded::Map { .. })
            && let Some(map) = self.maps.borrow_mut().remove(key)
        {
            map.view.removeFromSuperview();
        }
        if !matches!(what, Embedded::Stream { .. }) {
            self.streams.borrow_mut().remove(key);
        }
        if !matches!(what, Embedded::Video { .. }) {
            self.videos.borrow_mut().remove(key);
        }
        if !matches!(what, Embedded::QuickLook { .. })
            && let Some((view, _)) = self.looks.borrow_mut().remove(key)
        {
            view.removeFromSuperview();
        }
        slot.ivars().passes_scroll.set(false);
        match what {
            Embedded::Web { url, server } => self.pages.open_embedded(key, &slot, url, server.as_deref()),
            Embedded::Artifact { id, name, scope, cwd, daemon, fits } => {
                slot.ivars().passes_scroll.set(*fits);
                let page = wheel_gpui_core::layout::ServedPage { name: name.clone(), scope: scope.clone(), path: String::new() };
                self.pages.open_artifact_page(key, id, &slot, &page, cwd, daemon, true);
            }
            Embedded::Map { latitude, longitude, span, markers } => {
                self.pages.close(key);
                let mut maps = self.maps.borrow_mut();
                let map = maps.entry(key.to_owned()).or_insert_with(|| {
                    // SAFETY: MKMapView's designated initializer, on the main thread.
                    let view = unsafe { MKMapView::initWithFrame(MKMapView::alloc(main_thread()), slot.bounds()) };
                    slot.addSubview(&view);
                    MapEmbed { view, asked: [*latitude, *longitude, *span], set: false, markers: vec![] }
                });
                map.mark(markers);
                map.look();
            }
            Embedded::Video { url, media, controls, playing, seek, gain } => {
                self.pages.close(key);
                let mut videos = self.videos.borrow_mut();
                if let Some(video) = videos.get_mut(key).filter(|v| v.shows(url, media.as_ref())) {
                    video.apply(*controls, *playing, *seek, *gain);
                    return;
                }
                videos.remove(key);
                if let Some(mut video) = VideoEmbed::new(url, media.as_ref(), key, self.frames.clone(), slot.bounds(), main_thread()) {
                    video.apply(*controls, *playing, *seek, *gain);
                    slot.addSubview(&video.view);
                    videos.insert(key.to_owned(), video);
                }
            }
            Embedded::QuickLook { path, .. } => {
                self.pages.close(key);
                let mut looks = self.looks.borrow_mut();
                match looks.get_mut(key) {
                    Some((view, shown)) if shown != what => {
                        super::quick_look::show(view, path);
                        *shown = what.clone();
                    }
                    Some(_) => {}
                    None => {
                        if let Some(view) = super::quick_look::view(path, slot.bounds(), main_thread()) {
                            slot.addSubview(&view);
                            looks.insert(key.to_owned(), (view, what.clone()));
                        }
                    }
                }
            }
            Embedded::Stream { .. } => {
                self.pages.close(key);
                let stream = self.streams.borrow_mut().entry(key.to_owned()).or_insert_with(|| {
                    let stream = StreamEmbed::new(key, self.frames.clone());
                    stream.view.setFrame(slot.bounds());
                    slot.addSubview(&stream.view);
                    stream
                }).clone();
                stream.open(what);
            }
        }
    }

    fn browser(&self, pane: &str, action: &str, value: &Value) {
        self.pages.browser(pane, action, value);
    }

    fn reload(&self, pane: &str) -> bool {
        self.pages.reload(pane)
    }

    fn embed_pictures(&self, pane: &str, done: Box<dyn FnOnce(Vec<EmbedPicture>)>) {
        let prefix = format!("{pane}#");
        let height = self.root.bounds().size.height;
        let top = |r: NSRect| [r.origin.x, if self.root.isFlipped() { r.origin.y } else { height - r.origin.y - r.size.height }, r.size.width, r.size.height];
        let shown: Vec<(String, Retained<Slot>)> = self.slots.borrow().iter().filter(|(k, s)| k.starts_with(&prefix) && !s.isHidden()).map(|(k, s)| (k.clone(), s.clone())).collect();
        let pictures: Rc<RefCell<Vec<EmbedPicture>>> = Rc::default();
        let left = Rc::new(Cell::new(shown.len() + 1));
        let done = Rc::new(RefCell::new(Some(done)));
        let finish = {
            let pictures = pictures.clone();
            Rc::new(move |picture: Option<EmbedPicture>| {
                pictures.borrow_mut().extend(picture);
                left.set(left.get() - 1);
                if left.get() == 0 && let Some(done) = done.borrow_mut().take() {
                    done(std::mem::take(&mut *pictures.borrow_mut()));
                }
            })
        };
        for (key, slot) in shown {
            let frame = top(slot.frame());
            // The slot is flipped, so what its holes leave counts from its top left as the window's rects do.
            let visible: Vec<[f64; 4]> = remainder(slot.bounds(), &slot.ivars().holes.borrow()).into_iter().map(|r| [frame[0] + r.origin.x, frame[1] + r.origin.y, r.size.width, r.size.height]).collect();
            let radius = slot.layer().map_or(0., |l| l.cornerRadius());
            let cover = self.streams.borrow().get(&key).is_some_and(|s| s.fills());
            let picture = move |source: Option<PictureSource>| source.map(|source| EmbedPicture { frame, visible, source, radius, cover });
            // A web view or a map gives a PNG, decoded when the picture is made.
            let decoded = |png: Option<Vec<u8>>| -> Option<PictureSource> {
                png.map(|png| -> PictureSource {
                    Box::new(move || image::load_from_memory(&png).ok().map(|i| i.to_rgba8()).map(|i| Pixels { width: i.width(), height: i.height(), rgba: i.into_raw() }))
                })
            };
            if let Some(map) = self.maps.borrow().get(&key) {
                finish(picture(decoded(wheel_webkit::cached_png(&map.view))));
            } else if let Some((view, _)) = self.looks.borrow().get(&key) {
                finish(picture(decoded(wheel_webkit::cached_png(view))));
            } else if let Some(stream) = self.streams.borrow().get(&key) {
                finish(picture(stream.frame().map(|f| -> PictureSource { Box::new(move || f.pixels()) })));
            } else if let Some(video) = self.videos.borrow().get(&key) {
                // Sound alone has no frame: the player draws its symbol and controls itself.
                finish(picture(video.picture().or_else(|| decoded(wheel_webkit::cached_png(&video.view)))));
            } else if let Some(web) = Self::web_view(&slot) {
                let finish = finish.clone();
                let shown = web.clone();
                super::capture::hold(&web, Box::new(move |hold| {
                    wheel_webkit::snapshot_image(&shown, None, move |r| {
                        drop(hold);
                        finish(picture(decoded(r.ok().and_then(|i| wheel_webkit::image_png(&i)))));
                    });
                }));
            } else {
                finish(None);
            }
        }
        finish(None);
    }

    fn feed_begin(&self, pane: &str) -> Result<(), String> {
        let view = self.slots.borrow().get(pane).and_then(|s| Self::web_view(s)).ok_or("this window has not shown the pane's page yet")?;
        self.feeds.borrow_mut().insert(pane.to_owned(), super::pane_feed::Fed::begin(view));
        Ok(())
    }

    fn feed_frame(&self, pane: &str, done: Box<dyn FnOnce(Result<FeedFrame, String>)>) {
        let current = self.slots.borrow().get(pane).and_then(|s| Self::web_view(s));
        match self.feeds.borrow().get(pane) {
            Some(fed) if current.is_some_and(|v| fed.shows(&v)) => fed.frame(self.keys.clone(), done),
            _ => done(Err("the pane's page went away".into())),
        }
    }

    fn feed_input(&self, pane: &str, events: &[FeedEvent]) -> Result<(), String> {
        self.feeds.borrow_mut().get_mut(pane).ok_or("the pane is not being fed")?.input(events)
    }

    fn feed_end(&self, pane: &str) {
        let fed = self.feeds.borrow_mut().remove(pane);
        drop(fed);
    }

    fn render(&self, id: u64, pane: &str, full: bool) -> bool {
        let Some(view) = self.slots.borrow().get(pane).and_then(|s| Self::web_view(s)) else { return false };
        self.pages.render(id, &view, full);
        true
    }

    fn hold(&self, pane: &str, seconds: f64) -> bool {
        let Some(view) = self.slots.borrow().get(pane).and_then(|s| Self::web_view(s)) else { return false };
        let Ok(length) = std::time::Duration::try_from_secs_f64(seconds) else { return false };
        super::capture::hold(&view, Box::new(move |hold| {
            let bound = dispatch2::MainThreadBound::new(hold, super::main_thread());
            let when = dispatch2::DispatchTime::try_from(length).unwrap_or(dispatch2::DispatchTime::NOW);
            let _ = dispatch2::DispatchQueue::main().after(when, move || {
                let mtm = objc2::MainThreadMarker::new().expect("the main queue runs on the main thread");
                drop(bound.into_inner(mtm));
            });
        }));
        true
    }

    fn inspect(&self, id: u64, pane: &str, action: &str, arg: Option<&str>) {
        self.pages.inspect(id, pane, action, arg);
    }

    fn snapshot(&self, directory: &str) {
        self.pages.clear_waiting();
        let shown: Vec<(String, Retained<WKWebView>)> =
            self.slots.borrow().iter().filter(|(_, s)| !s.isHidden()).filter_map(|(id, s)| Self::web_view(s).map(|v| (id.clone(), v))).collect();
        for (pane, view) in shown {
            self.pages.snapshot_to(&pane, &view, directory);
        }
        // A map draws through AppKit's cache, written at once.
        let slots = self.slots.borrow();
        for (key, map) in self.maps.borrow().iter().filter(|(k, _)| slots.get(*k).is_some_and(|s| !s.isHidden())) {
            if let Some(png) = wheel_webkit::cached_png(&map.view) {
                let _ = std::fs::write(format!("{directory}/{}-map.png", key.replace('/', "_")), png);
            }
        }
        for (key, (view, _)) in self.looks.borrow().iter().filter(|(k, _)| slots.get(*k).is_some_and(|s| !s.isHidden())) {
            if let Some(png) = wheel_webkit::cached_png(view) {
                let _ = std::fs::write(format!("{directory}/{}-quicklook.png", key.replace('/', "_")), png);
            }
        }
        // A stream's picture is the layer's last frame, in the video's pixels.
        for (key, stream) in self.streams.borrow().iter().filter(|(k, _)| slots.get(*k).is_some_and(|s| !s.isHidden())) {
            if let Some(png) = stream.png() {
                let _ = std::fs::write(format!("{directory}/{}-stream.png", key.replace('/', "_")), png);
            }
        }
    }

    fn pages(&self) -> (Map<String, Value>, Value) {
        self.pages.report(self.first_responder().as_deref())
    }

    fn keyboard(&self) -> Keyboard {
        let responder = self.first_responder();
        Keyboard {
            root: self.keys.root_focused(),
            page: self.pages.focused(responder.as_deref()),
            before_key: self.keys.held_slot().and_then(|address| self.slot_owner(address)),
        }
    }

    fn stream_touch(&self, key: &str, touch: &StreamTouch) -> bool {
        let Some(stream) = self.streams.borrow().get(key).cloned() else { return false };
        match touch {
            StreamTouch::Type(characters) => stream.type_characters(characters),
            StreamTouch::Click => stream.click_middle(),
        }
    }

    fn stream_focus(&self, pane: Option<&str>) {
        super::video_stream::set_focus(pane);
    }

    fn keymap(&self, chords: Vec<String>) {
        self.keys.keymap(chords);
    }

    fn post_key(&self, value: &Value) -> Value {
        self.keys.post_key(value)
    }

    fn menu_key(&self, key: &str, shift: bool) -> Value {
        self.keys.menu_key(key, shift)
    }

    fn window_status(&self) -> Value {
        self.keys.status()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(x: f64, y: f64, w: f64, h: f64) -> NSRect {
        NSRect::new(NSPoint::new(x, y), NSSize::new(w, h))
    }

    #[test]
    fn holes_leave_the_rest() {
        let bounds = r(0., 0., 100., 100.);
        assert_eq!(remainder(bounds, &[]).len(), 1);
        // A hole in the middle leaves four rects whose area is the bounds' less the hole's.
        let left = remainder(bounds, &[r(40., 40., 20., 20.)]);
        assert_eq!(left.len(), 4);
        assert_eq!(left.iter().map(|r| r.size.width * r.size.height).sum::<f64>(), 10000. - 400.);
        // A hole that covers an edge leaves one rect; one outside leaves the bounds whole.
        assert_eq!(remainder(bounds, &[r(0., 0., 100., 30.)]), vec![r(0., 30., 100., 70.)]);
        assert_eq!(remainder(bounds, &[r(200., 0., 10., 10.)]), vec![bounds]);
        // Two holes that overlap stay holes: the area left is the bounds' less their union's.
        let two = remainder(bounds, &[r(10., 10., 30., 30.), r(20., 20., 30., 30.)]);
        assert_eq!(two.iter().map(|r| r.size.width * r.size.height).sum::<f64>(), 10000. - (900. + 900. - 400.));
    }
}
