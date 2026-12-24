//! A reply's picture opened over its chat pane, never past it (ADR-0066). It behaves as the
//! lightbox of an artifact page (`daemon/src/page_lightbox.js`): the picture fitted on a dark
//! ground, a click on it zooms in and out, a drag or a scroll pans, a click outside it, Esc or the
//! close button closes. A pinch zooms further. The transcript stays mounted underneath, so closing
//! finds it where it was.
use gpui::{App, prelude::FluentBuilder as _, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, canvas, div, px};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{HashMap, HashSet}, rc::Rc};

/// The space left around a fitted picture, in points.
const MARGIN: f32 = 32.;
/// The furthest a pinch zooms, as a multiple of the fitted size.
const MOST: f32 = 8.;
/// How far a press may move and still be a click.
const SLOP: f32 = 4.;

/// Where an open picture stands.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct View {
    /// Its size over the fitted size.
    pub zoom: f32,
    /// Its centre's offset from the pane's centre.
    pub pan: (f32, f32),
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1., pan: (0., 0.) }
    }
}

/// The size a `natural` picture takes fitted in `pane`.
pub fn fitted(natural: (f32, f32), pane: (f32, f32)) -> (f32, f32) {
    let room = ((pane.0 - 2. * MARGIN).max(50.), (pane.1 - 2. * MARGIN).max(50.));
    let scale = (room.0 / natural.0.max(1.)).min(room.1 / natural.1.max(1.));
    (natural.0 * scale, natural.1 * scale)
}

impl View {
    /// The pan kept where the picture's edges never come inside the pane's.
    fn clamped(mut self, fit: (f32, f32), pane: (f32, f32)) -> View {
        let limit = |size: f32, room: f32| ((size - room) / 2.).max(0.);
        let (x, y) = (limit(fit.0 * self.zoom, pane.0), limit(fit.1 * self.zoom, pane.1));
        self.pan = (self.pan.0.clamp(-x, x), self.pan.1.clamp(-y, y));
        self
    }

    /// Zoomed to `zoom`, the point at `at` (from the pane's centre) staying under the pointer.
    pub fn zoomed(self, zoom: f32, at: (f32, f32), fit: (f32, f32), pane: (f32, f32)) -> View {
        let zoom = zoom.clamp(1., MOST);
        let ratio = zoom / self.zoom;
        View { zoom, pan: ((self.pan.0 - at.0) * ratio + at.0, (self.pan.1 - at.1) * ratio + at.1) }.clamped(fit, pane)
    }

    pub fn panned(self, by: (f32, f32), fit: (f32, f32), pane: (f32, f32)) -> View {
        View { pan: (self.pan.0 + by.0, self.pan.1 + by.1), ..self }.clamped(fit, pane)
    }

    /// A click: back to fitted, or in to the picture's own size, at least twice the fitted one.
    pub fn clicked(self, at: (f32, f32), natural: (f32, f32), fit: (f32, f32), pane: (f32, f32)) -> View {
        if self.zoom > 1. {
            return View::default();
        }
        self.zoomed((natural.0 / fit.0.max(1.)).max(2.), at, fit, pane)
    }
}

struct Open {
    image: gpui::ImageSource,
    natural: (f32, f32),
    label: String,
    view: View,
    /// The press held on the picture: where it began, the pan then, and whether it has moved.
    press: Option<((f32, f32), (f32, f32), bool)>,
    /// The overlay's place in the window, from its last paint.
    bounds: gpui::Bounds<gpui::Pixels>,
    /// The picture's, as last painted.
    painted: gpui::Bounds<gpui::Pixels>,
}

/// The open picture of each chat pane, by the pane's id.
#[derive(Clone, Default)]
pub struct Lightbox {
    /// The panes drawing `overlay`; a press on a picture anywhere else keeps its old meaning.
    hosts: Rc<RefCell<HashSet<String>>>,
    open: Rc<RefCell<HashMap<String, Open>>>,
}

impl Lightbox {
    /// Whether `pane` draws the overlay, so a picture pressed in it can open there.
    pub fn draws(&self, pane: &str) -> bool {
        self.hosts.borrow().contains(pane)
    }

    /// `pane` is about to be drawn again: it hosts the lightbox only if it asks for the overlay.
    pub fn unhost(&self, pane: &str) {
        self.hosts.borrow_mut().remove(pane);
    }

    /// Show `image`, `natural` points across, over `pane`.
    pub fn show(&self, pane: &str, image: gpui::ImageSource, natural: (f32, f32), label: &str) {
        let open = Open { image, natural, label: label.to_owned(), view: View::default(), press: None, bounds: Default::default(), painted: Default::default() };
        self.open.borrow_mut().insert(pane.to_owned(), open);
    }

    pub fn is_open(&self, pane: &str) -> bool {
        self.open.borrow().contains_key(pane)
    }

    /// Close `pane`'s picture; false when none was open.
    pub fn close(&self, pane: &str) -> bool {
        self.open.borrow_mut().remove(pane).is_some()
    }

    /// The open pictures, as `/state` lists them.
    pub fn json(&self) -> Value {
        let rect = |b: gpui::Bounds<gpui::Pixels>| [f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height)];
        Value::Object(self.open.borrow().iter().map(|(pane, o)| {
            (pane.clone(), json!({"label": o.label, "zoom": o.view.zoom, "pan": [o.view.pan.0, o.view.pan.1], "pane": rect(o.bounds), "picture": rect(o.painted)}))
        }).collect())
    }

    /// Change `agent`'s open picture with `change`, which gets its fitted and pane sizes, and draw again.
    fn update(&self, agent: &str, window: &mut gpui::Window, change: impl FnOnce(&mut Open, (f32, f32), (f32, f32))) {
        if let Some(o) = self.open.borrow_mut().get_mut(agent) {
            let pane = (f32::from(o.bounds.size.width), f32::from(o.bounds.size.height));
            change(o, fitted(o.natural, pane), pane);
            window.refresh();
        }
    }

    /// The layer over `agent`'s body, `size` points, while a picture is open; `close` is the close
    /// button's icon. It hides the pointer from what is under it while `blocks`, which a client
    /// turns off for a drag of the window's own that may cross it. It takes the press the pane
    /// would have had, so `pressed` does what a press on the pane does.
    pub fn overlay(&self, agent: &str, size: (f32, f32), blocks: bool, pressed: impl Fn(&mut gpui::Window, &mut App) + 'static, close: gpui::AnyElement) -> Option<gpui::AnyElement> {
        self.hosts.borrow_mut().insert(agent.to_owned());
        let (image, natural, view) = {
            let open = self.open.borrow();
            let o = open.get(agent)?;
            (o.image.clone(), o.natural, o.view)
        };
        let fit = fitted(natural, size);
        let (w, h) = (fit.0 * view.zoom, fit.1 * view.zoom);
        let (left, top) = ((size.0 - w) / 2. + view.pan.0, (size.1 - h) / 2. + view.pan.1);
        // The point of an event, from the overlay's centre.
        let from_centre = |p: gpui::Point<gpui::Pixels>, b: gpui::Bounds<gpui::Pixels>| {
            let c = b.center();
            (f32::from(p.x - c.x), f32::from(p.y - c.y))
        };
        let (here, key) = (self.clone(), agent.to_owned());
        let measure = canvas(
            move |bounds, window, _| {
                if let Some(o) = here.open.borrow_mut().get_mut(&key) {
                    o.bounds = bounds;
                }
                (window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal), here, key)
            },
            move |bounds, (hitbox, here, key), window, _| {
                window.on_mouse_event(move |e: &gpui::PinchEvent, phase, window, cx: &mut App| {
                    if phase != gpui::DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                        return;
                    }
                    let at = from_centre(e.position, bounds);
                    here.update(&key, window, |o, fit, pane| o.view = o.view.zoomed(o.view.zoom * (1. + e.delta).max(0.1), at, fit, pane));
                    cx.stop_propagation();
                });
            },
        )
        .absolute()
        .size_full();
        let (press, drag, release, scroll, outside) = (self.clone(), self.clone(), self.clone(), self.clone(), self.clone());
        let (k1, k2, k3, k4, k5) = (agent.to_owned(), agent.to_owned(), agent.to_owned(), agent.to_owned(), agent.to_owned());
        let picture = div()
            .id(gpui::ElementId::Name(format!("lightbox-picture-{agent}").into()))
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(w))
            .h(px(h))
            .cursor_pointer()
            // Named, so an animated picture plays.
            .child(gpui::img(image).id("lightbox-image").size_full())
            .child(canvas({
                let (here, key) = (self.clone(), agent.to_owned());
                move |bounds, _, _| {
                    if let Some(o) = here.open.borrow_mut().get_mut(&key) {
                        o.painted = bounds;
                    }
                }
            }, |_, _, _, _| ()).absolute().top_0().left_0().size_full())
            .on_mouse_down(MouseButton::Left, move |e, window, _| {
                press.update(&k1, window, |o, _, _| o.press = Some(((f32::from(e.position.x), f32::from(e.position.y)), o.view.pan, false)));
            });
        let shut = self.clone();
        let k1s = agent.to_owned();
        let (lost, k6) = (self.clone(), agent.to_owned());
        let button = div()
            .id(gpui::ElementId::Name(format!("lightbox-close-{agent}").into()))
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded_full()
            .bg(gpui::rgba(0x000000AA))
            .cursor_pointer()
            .tooltip(wheel_plugin_view::tooltip::tip("Close"))
            .child(close)
            .on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                shut.close(&k5);
                window.refresh();
            });
        Some(div()
            .id(gpui::ElementId::Name(format!("lightbox-{agent}").into()))
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .overflow_hidden()
            .when(blocks, |d| d.occlude())
            .bg(gpui::rgba(0x000000E0))
            .child(measure)
            .child(picture)
            .child(button)
            // A press outside the picture closes; the button stops its own.
            .on_mouse_down(MouseButton::Left, move |e: &gpui::MouseDownEvent, window, cx| {
                pressed(window, cx);
                let on_picture = outside.open.borrow().get(&k4).is_some_and(|o| over(o, e.position));
                if !on_picture {
                    outside.close(&k4);
                    window.refresh();
                }
            })
            .on_mouse_move(move |e, window, _| {
                if e.pressed_button != Some(MouseButton::Left) {
                    return;
                }
                drag.update(&k2, window, |o, fit, pane| {
                    let Some((from, pan, moved)) = o.press else { return };
                    let by = (f32::from(e.position.x) - from.0, f32::from(e.position.y) - from.1);
                    if moved || by.0.hypot(by.1) >= SLOP {
                        o.press = Some((from, pan, true));
                        o.view = View { pan, ..o.view }.panned(by, fit, pane);
                    }
                });
            })
            .on_mouse_up(MouseButton::Left, move |e, window, _| {
                release.update(&k3, window, |o, fit, pane| {
                    if let Some((_, _, false)) = o.press.take() {
                        o.view = o.view.clicked(from_centre(e.position, o.bounds), o.natural, fit, pane);
                    }
                });
            })
            // A drag may end past the pane.
            .on_mouse_up_out(MouseButton::Left, move |_, window, _| lost.update(&k6, window, |o, _, _| o.press = None))
            .on_scroll_wheel(move |e, window, cx| {
                cx.stop_propagation();
                let by = e.delta.pixel_delta(px(20.));
                scroll.update(&k1s, window, |o, fit, pane| o.view = o.view.panned((f32::from(by.x), f32::from(by.y)), fit, pane));
            })
            .into_any_element())
    }
}

/// Whether `at`, in the window, is on the picture.
fn over(o: &Open, at: gpui::Point<gpui::Pixels>) -> bool {
    let pane = (f32::from(o.bounds.size.width), f32::from(o.bounds.size.height));
    let fit = fitted(o.natural, pane);
    let c = o.bounds.center();
    let (x, y) = (f32::from(at.x - c.x) - o.view.pan.0, f32::from(at.y - c.y) - o.view.pan.1);
    x.abs() <= fit.0 * o.view.zoom / 2. && y.abs() <= fit.1 * o.view.zoom / 2.
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fits_zooms_about_the_pointer_and_never_pans_past_its_edges() {
        let (natural, pane) = ((2400., 1200.), (664., 464.));
        let fit = fitted(natural, pane);
        assert_eq!(fit, (600., 300.));
        // A click goes to the picture's own size, the clicked point staying put; a second one back.
        let at = View::default().clicked((100., 0.), natural, fit, pane);
        assert_eq!(at, View { zoom: 4., pan: (-300., 0.) });
        assert_eq!(at.clicked((0., 0.), natural, fit, pane), View::default());
        // A small picture still doubles, a pinch stops at the limit, and a pan at the edge.
        assert_eq!(View::default().clicked((0., 0.), fit, fit, pane).zoom, 2.);
        assert_eq!(View::default().zoomed(100., (0., 0.), fit, pane).zoom, MOST);
        assert_eq!(at.panned((-5000., 5000.), fit, pane).pan, (-868., 368.));
        assert_eq!(View::default().panned((50., 50.), fit, pane), View::default());
    }
}
