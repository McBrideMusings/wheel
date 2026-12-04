//! A turning arc the render server animates, so a frame is drawn only when something else changes.
//!
//! The app paints a marker quad ([`spinner_mark`]) where an arc belongs. After each frame is drawn,
//! the scene says where every marker is, what clips it and what was painted over it; each gets a
//! `CAShapeLayer` above the window's Metal layer, masked to the part nothing covers. A scene drawn
//! into an image (a snapshot) has the arc composited onto it instead.

use cocoa::base::{BOOL, NO, YES, id, nil};
use gpui::{Background, Bounds, Hsla, PaintQuad, Pixels, Rgba, ScaledPixels, Scene, hsla, px, quad};
use objc::{class, msg_send, sel, sel_impl};
use parking_lot::Mutex;
use std::{ffi::c_void, f64::consts::PI};

/// The stroke of the arc, in points.
const LINE: f64 = 1.8;
/// The share of the circle the arc covers.
const SWEEP: f64 = 1.5 * PI;
/// Steps in the one turn a second.
const STEPS: u64 = 8;

/// The marker's background: fully transparent, with a hue no style paints.
fn mark() -> Hsla {
    hsla(0.7919, 0.4243, 0.1357, 0.)
}

/// The quad that stands for a turning arc of `color` filling `bounds`. It draws nothing itself.
pub fn spinner_mark(bounds: Bounds<Pixels>, color: Hsla) -> PaintQuad {
    quad(bounds, px(0.), mark(), px(0.), color, Default::default())
}

fn is_mark(background: &Background) -> bool {
    background.as_solid() == Some(mark())
}

/// A rect in device pixels, from the window's top left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    fn of(b: &Bounds<ScaledPixels>) -> Self {
        Rect { x: b.origin.x.0, y: b.origin.y.0, w: b.size.width.0, h: b.size.height.0 }
    }
    fn and(self, o: Rect) -> Option<Rect> {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        let (r, b) = ((self.x + self.w).min(o.x + o.w), (self.y + self.h).min(o.y + o.h));
        (r > x && b > y).then_some(Rect { x, y, w: r - x, h: b - y })
    }
    /// What is left of this rect without `hole`, as rects.
    fn without(self, hole: Rect) -> Vec<Rect> {
        let Some(h) = self.and(hole) else { return vec![self] };
        let (r, b) = (self.x + self.w, self.y + self.h);
        [
            Rect { x: self.x, y: self.y, w: self.w, h: h.y - self.y },
            Rect { x: self.x, y: h.y + h.h, w: self.w, h: b - (h.y + h.h) },
            Rect { x: self.x, y: h.y, w: h.x - self.x, h: h.h },
            Rect { x: h.x + h.w, y: h.y, w: r - (h.x + h.w), h: h.h },
        ]
        .into_iter()
        .filter(|p| p.w > 0. && p.h > 0.)
        .collect()
    }
}

/// One arc of a frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Arc {
    pub bounds: Rect,
    /// The parts of `bounds` that are inside its clip and have nothing painted over them.
    pub visible: Vec<Rect>,
    pub color: Hsla,
}

/// Every arc `scene` shows. Shadows cover nothing: whatever casts one paints over the arc itself.
pub fn arcs(scene: &Scene) -> Vec<Arc> {
    scene
        .quads
        .iter()
        .filter(|q| is_mark(&q.background))
        .filter_map(|m| {
            let bounds = Rect::of(&m.bounds);
            let mut visible = vec![bounds.and(Rect::of(&m.content_mask.bounds))?];
            let mut cover = |order: u32, b: &Bounds<ScaledPixels>, clip: &Bounds<ScaledPixels>| {
                if order <= m.order {
                    return;
                }
                if let Some(hole) = Rect::of(b).and(Rect::of(clip)) {
                    visible = visible.iter().flat_map(|v| v.without(hole)).collect();
                }
            };
            for q in scene.quads.iter().filter(|q| !is_mark(&q.background)) {
                if !q.background.is_transparent() {
                    cover(q.order, &q.bounds, &q.content_mask.bounds);
                    continue;
                }
                // A border with nothing inside it covers its four strips only.
                if q.border_color.a == 0. {
                    continue;
                }
                let (b, w) = (&q.bounds, &q.border_widths);
                let strip = |x: f32, y: f32, width: f32, height: f32| Bounds {
                    origin: gpui::point(ScaledPixels(x), ScaledPixels(y)),
                    size: gpui::size(ScaledPixels(width), ScaledPixels(height)),
                };
                let (x, y, width, height) = (b.origin.x.0, b.origin.y.0, b.size.width.0, b.size.height.0);
                for s in [
                    strip(x, y, width, w.top.0),
                    strip(x, y + height - w.bottom.0, width, w.bottom.0),
                    strip(x, y, w.left.0, height),
                    strip(x + width - w.right.0, y, w.right.0, height),
                ] {
                    cover(q.order, &s, &q.content_mask.bounds);
                }
            }
            scene.paths.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            scene.underlines.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            scene.monochrome_sprites.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            scene.subpixel_sprites.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            scene.polychrome_sprites.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            scene.surfaces.iter().for_each(|p| cover(p.order, &p.bounds, &p.content_mask.bounds));
            (!visible.is_empty()).then_some(Arc { bounds, visible, color: m.border_color })
        })
        .collect()
}

/// The arcs the windows' layers show now, as `[x, y, w, h]` in device pixels: for a state query.
static SHOWN: Mutex<Vec<(usize, Vec<[f32; 4]>)>> = Mutex::new(Vec::new());

/// Every arc layer shown in any window.
pub fn shown_spinners() -> Vec<[f32; 4]> {
    SHOWN.lock().iter().flat_map(|(_, arcs)| arcs.iter().copied()).collect()
}

/// The arcs the last scene drawn into an image held: a window never shown presents no frame, so
/// its layers never follow the scene, and a check reads these instead.
static IMAGED: Mutex<Vec<[f32; 4]>> = Mutex::new(Vec::new());

/// The arcs the last window image drew, `[x, y, w, h]` in device pixels.
pub fn imaged_spinners() -> Vec<[f32; 4]> {
    IMAGED.lock().clone()
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGPoint {
    x: f64,
    y: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}
#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGPathCreateMutable() -> *mut c_void;
    fn CGPathAddRect(path: *mut c_void, transform: *const c_void, rect: CGRect);
    fn CGPathAddArc(path: *mut c_void, transform: *const c_void, x: f64, y: f64, radius: f64, start: f64, end: f64, clockwise: bool);
    fn CGPathRelease(path: *mut c_void);
    fn CGColorCreateSRGB(r: f64, g: f64, b: f64, a: f64) -> *mut c_void;
    fn CGColorRelease(color: *mut c_void);
}

fn string(s: &str) -> id {
    unsafe {
        let c = std::ffi::CString::new(s).expect("no NUL");
        msg_send![class!(NSString), stringWithUTF8String: c.as_ptr()]
    }
}

/// One arc's layers: a container clipped by `mask`, holding the turning shape.
struct Layers {
    container: id,
    shape: id,
    arc: Option<(Arc, [f64; 2], bool)>,
}

/// The arc layers of one window.
#[derive(Default)]
pub(crate) struct Spinners {
    layers: Vec<Layers>,
    parent: usize,
}

impl Spinners {
    /// Make the layers under `parent` (the window's Metal layer) show `scene`'s arcs, in a
    /// transaction left open until the returned guard drops, and say whether any layer changed:
    /// a frame that moves one presents inside that transaction, so the arc and what it sits in
    /// reach the screen together.
    pub(crate) fn sync(&mut self, scene: &Scene, parent: id, viewport_height: f32) -> (Option<Open>, bool) {
        let arcs = arcs(scene);
        if arcs.is_empty() && self.layers.is_empty() {
            return (None, false);
        }
        let mut moved = self.layers.len() != arcs.len();
        let open = Open::new();
        unsafe {
            let scale: f64 = msg_send![parent, contentsScale];
            let scale = if scale > 0. { scale } else { 1. };
            let flipped: BOOL = msg_send![parent, contentsAreFlipped];
            let flipped = flipped != NO;
            while self.layers.len() > arcs.len() {
                if let Some(gone) = self.layers.pop() {
                    let _: () = msg_send![gone.container, removeFromSuperlayer];
                    let _: () = msg_send![gone.container, release];
                }
            }
            while self.layers.len() < arcs.len() {
                let container: id = msg_send![class!(CALayer), new];
                let shape: id = msg_send![class!(CAShapeLayer), new];
                // The container's insides count from its top left, as the scene does.
                let _: () = msg_send![container, setGeometryFlipped: if flipped { NO } else { YES }];
                let _: () = msg_send![container, setZPosition: 1.0f64];
                let _: () = msg_send![container, addSublayer: shape];
                let _: () = msg_send![shape, release];
                let _: () = msg_send![parent, addSublayer: container];
                self.layers.push(Layers { container, shape, arc: None });
            }
            for (layers, arc) in self.layers.iter_mut().zip(&arcs) {
                let height = f64::from(viewport_height);
                let key = (arc.clone(), [height, scale], flipped);
                if layers.arc.as_ref() == Some(&key) {
                    continue;
                }
                layers.place(arc, scale, height, flipped);
                layers.arc = Some(key);
                moved = true;
            }
        }
        let key = parent as usize;
        self.parent = key;
        let mut shown = SHOWN.lock();
        shown.retain(|(k, _)| *k != key);
        if !arcs.is_empty() {
            shown.push((key, arcs.iter().map(|a| [a.bounds.x, a.bounds.y, a.bounds.w, a.bounds.h]).collect()));
        }
        (Some(open), moved)
    }
}

/// An open Core Animation transaction with implicit animations off, committed on drop.
pub(crate) struct Open;

impl Open {
    fn new() -> Self {
        unsafe {
            let _: () = msg_send![class!(CATransaction), begin];
            let _: () = msg_send![class!(CATransaction), setDisableActions: YES];
        }
        Open
    }
}

impl Drop for Open {
    fn drop(&mut self) {
        unsafe {
            let _: () = msg_send![class!(CATransaction), commit];
        }
    }
}

impl Drop for Spinners {
    fn drop(&mut self) {
        for gone in self.layers.drain(..) {
            unsafe {
                let _: () = msg_send![gone.container, removeFromSuperlayer];
                let _: () = msg_send![gone.container, release];
            }
        }
        SHOWN.lock().retain(|(k, _)| *k != self.parent);
    }
}

impl Layers {
    unsafe fn place(&mut self, arc: &Arc, scale: f64, viewport_height: f64, flipped: bool) {
        let pt = |v: f32| f64::from(v) / scale;
        let (w, h) = (pt(arc.bounds.w), pt(arc.bounds.h));
        let y = if flipped { pt(arc.bounds.y) } else { viewport_height / scale - pt(arc.bounds.y) - h };
        let frame = CGRect { origin: CGPoint { x: pt(arc.bounds.x), y }, size: CGSize { width: w, height: h } };
        let whole = CGRect { origin: CGPoint { x: 0., y: 0. }, size: CGSize { width: w, height: h } };
        unsafe {
            let _: () = msg_send![self.container, setFrame: frame];
            let _: () = msg_send![self.shape, setFrame: whole];
            let _: () = msg_send![self.shape, setContentsScale: scale];
            let path = CGPathCreateMutable();
            CGPathAddArc(path, std::ptr::null(), w / 2., h / 2., (w.min(h) - LINE) / 2., 0., SWEEP, false);
            let _: () = msg_send![self.shape, setPath: path];
            CGPathRelease(path);
            let c = Rgba::from(arc.color);
            let color = CGColorCreateSRGB(c.r.into(), c.g.into(), c.b.into(), c.a.into());
            let _: () = msg_send![self.shape, setStrokeColor: color];
            let _: () = msg_send![self.shape, setFillColor: nil];
            CGColorRelease(color);
            let _: () = msg_send![self.shape, setLineWidth: LINE];
            let _: () = msg_send![self.shape, setLineCap: string("round")];
            if arc.visible == [arc.bounds] {
                let _: () = msg_send![self.container, setMask: nil];
            } else {
                let mask: id = msg_send![class!(CAShapeLayer), new];
                let _: () = msg_send![mask, setFrame: whole];
                let path = CGPathCreateMutable();
                for v in &arc.visible {
                    let rect = CGRect {
                        origin: CGPoint { x: pt(v.x - arc.bounds.x), y: pt(v.y - arc.bounds.y) },
                        size: CGSize { width: pt(v.w), height: pt(v.h) },
                    };
                    CGPathAddRect(path, std::ptr::null(), rect);
                }
                let _: () = msg_send![mask, setPath: path];
                CGPathRelease(path);
                let _: () = msg_send![self.container, setMask: mask];
                let _: () = msg_send![mask, release];
            }
            let turning: id = msg_send![self.shape, animationForKey: string("turn")];
            if turning == nil {
                // Eight steps a second; every arc starts from the same moment, so they all agree.
                let turn: id = msg_send![class!(CAKeyframeAnimation), animationWithKeyPath: string("transform.rotation.z")];
                let values: id = msg_send![class!(NSMutableArray), array];
                for step in 0..STEPS {
                    let angle: id = msg_send![class!(NSNumber), numberWithDouble: step as f64 / STEPS as f64 * 2. * PI];
                    let _: () = msg_send![values, addObject: angle];
                }
                let _: () = msg_send![turn, setValues: values];
                let _: () = msg_send![turn, setCalculationMode: string("discrete")];
                let _: () = msg_send![turn, setDuration: 1.0f64];
                let _: () = msg_send![turn, setRepeatCount: f32::MAX];
                let _: () = msg_send![turn, setBeginTime: 1e-9f64];
                let _: () = msg_send![turn, setRemovedOnCompletion: NO];
                let _: () = msg_send![self.shape, addAnimation: turn forKey: string("turn")];
            }
        }
    }
}

/// Draw `scene`'s arcs, at the step the clock is on, onto `pixels` (RGBA, `width` a row).
pub(crate) fn composite(scene: &Scene, pixels: &mut [u8], width: usize, scale: f32) {
    let ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let turned = (ms / (1000 / STEPS) % STEPS) as f64 / STEPS as f64 * 2. * PI;
    let arcs = arcs(scene);
    *IMAGED.lock() = arcs.iter().map(|a| [a.bounds.x, a.bounds.y, a.bounds.w, a.bounds.h]).collect();
    for arc in arcs {
        let c = Rgba::from(arc.color);
        let (cx, cy) = (arc.bounds.x + arc.bounds.w / 2., arc.bounds.y + arc.bounds.h / 2.);
        let line = LINE as f32 * scale;
        let radius = (arc.bounds.w.min(arc.bounds.h) - line) / 2.;
        for v in &arc.visible {
            for y in v.y.max(0.) as usize..(v.y + v.h).ceil() as usize {
                for x in v.x.max(0.) as usize..((v.x + v.w).ceil() as usize).min(width) {
                    let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                    let from_start = (f64::from(dy.atan2(dx)) - turned).rem_euclid(2. * PI);
                    let cover = (line / 2. + 0.5 - (dx.hypot(dy) - radius).abs()).clamp(0., 1.) * c.a;
                    let Some(p) = pixels.get_mut((y * width + x) * 4..(y * width + x) * 4 + 3) else { continue };
                    if from_start > SWEEP || cover <= 0. {
                        continue;
                    }
                    for (channel, value) in p.iter_mut().zip([c.r, c.g, c.b]) {
                        *channel = (f32::from(*channel) * (1. - cover) + value * 255. * cover).round() as u8;
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{ContentMask, Edges, Quad, point, size};

    fn at(x: f32, y: f32, w: f32, h: f32) -> Bounds<ScaledPixels> {
        Bounds { origin: point(ScaledPixels(x), ScaledPixels(y)), size: size(ScaledPixels(w), ScaledPixels(h)) }
    }

    fn painted(bounds: Bounds<ScaledPixels>, background: Hsla, border: f32) -> Quad {
        Quad {
            bounds,
            content_mask: ContentMask { bounds: at(0., 0., 1000., 1000.) },
            background: background.into(),
            border_color: hsla(0., 0., 0., 1.),
            border_widths: Edges::all(ScaledPixels(border)),
            ..Default::default()
        }
    }

    #[test]
    fn an_arc_loses_what_is_painted_over_it_and_nothing_painted_under_it() {
        let mut scene = Scene::default();
        scene.insert_primitive(painted(at(0., 0., 100., 100.), hsla(0., 0., 1., 1.), 0.));
        scene.insert_primitive(painted(at(10., 10., 20., 20.), mark(), 0.));
        // A border round the whole pane, painted after its children, leaves the arc alone.
        scene.insert_primitive(painted(at(0., 0., 100., 100.), hsla(0., 0., 0., 0.), 1.));
        let whole = Rect { x: 10., y: 10., w: 20., h: 20. };
        assert_eq!(arcs(&scene)[0].visible, [whole]);
        // Something over its right half leaves the left half.
        scene.insert_primitive(painted(at(20., 0., 50., 50.), hsla(0., 0., 0., 0.5), 0.));
        assert_eq!(arcs(&scene)[0].visible, [Rect { x: 10., y: 10., w: 10., h: 20. }]);
        // Something over all of it leaves no arc.
        scene.insert_primitive(painted(at(0., 0., 100., 100.), hsla(0., 0., 0., 1.), 0.));
        assert!(arcs(&scene).is_empty());
    }
}
