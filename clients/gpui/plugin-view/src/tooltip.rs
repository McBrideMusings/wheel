//! The window's tooltips: one line of text in a dark box, shown by GPUI after the pointer rests
//! on an element that names one (`.tooltip(tip("…"))`, the Swift client's `.help`).
//!
//! They behave as macOS's do: the box appears only once the pointer has rested, and the first
//! move after that hides it until the pointer leaves the element and comes back. GPUI on its own
//! shows a tooltip 500 ms after the pointer enters, moving or not, and keeps it while the pointer
//! is anywhere over the element, so the view does both itself: GPUI builds it once per hover.
use gpui::{App, Bounds, Context, Pixels, Point, Render, Window, div, prelude::*, px, rgb};
use std::cell::RefCell;
use std::time::Duration;

/// How long the pointer must stay put, after GPUI's own 500 ms, before the box appears.
const REST: Duration = Duration::from_millis(250);
/// A move shorter than this, in points, is the hand at rest, not a move.
const STILL: f32 = 2.;

thread_local! {
    /// The text of the last tooltip painted, so a check can read what a hover shows.
    static SHOWN: RefCell<Option<String>> = const { RefCell::new(None) };
    /// Where this frame painted a tooltip's box.
    static BOX: RefCell<Option<Bounds<Pixels>>> = const { RefCell::new(None) };
}

/// Where a hover's tooltip stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    /// The pointer has not yet rested for `REST`.
    Waiting,
    Shown,
    /// The pointer moved while it showed; it stays hidden for the rest of this hover.
    Gone,
}

/// A tooltip's view: its text, where the pointer last stood, and how many moves it has seen.
struct Tip {
    text: String,
    at: Option<Point<Pixels>>,
    moves: usize,
    phase: Phase,
}

/// A tooltip reading `text`.
pub fn tip(text: &str) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.to_owned();
    move |window, cx| {
        let at = Some(window.mouse_position());
        cx.new(|cx| {
            let tip = Tip { text: text.clone(), at, moves: 0, phase: Phase::Waiting };
            tip.wait_for_rest(cx);
            tip
        })
        .into()
    }
}

impl Tip {
    /// Show the box once a whole `REST` passes with no move; each move starts the wait again.
    fn wait_for_rest(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(before) = this.read_with(cx, |t, _| t.moves) else { return };
                cx.background_executor().timer(REST).await;
                let settled = this.update(cx, |t, cx| {
                    if t.phase != Phase::Waiting {
                        return true;
                    }
                    if t.moves == before {
                        t.phase = Phase::Shown;
                        cx.notify();
                        return true;
                    }
                    false
                });
                if settled.unwrap_or(true) {
                    return;
                }
            }
        })
        .detach();
    }

    /// The pointer is at `to`: a real move restarts the wait, or hides a box that shows.
    fn pointer_at(&mut self, to: Point<Pixels>, cx: &mut Context<Self>) {
        let moved = self.at.is_none_or(|at| {
            let (dx, dy) = (f32::from(to.x - at.x), f32::from(to.y - at.y));
            dx * dx + dy * dy >= STILL * STILL
        });
        if !moved {
            return;
        }
        self.at = Some(to);
        match self.phase {
            Phase::Waiting => self.moves += 1,
            Phase::Shown => {
                self.phase = Phase::Gone;
                cx.notify();
            }
            Phase::Gone => {}
        }
    }
}

/// The text of the last tooltip painted, cleared by the read.
pub fn take_shown() -> Option<String> {
    SHOWN.with(|s| s.borrow_mut().take())
}

/// Where the last frame painted a tooltip's box, cleared by the read.
pub fn take_box() -> Option<Bounds<Pixels>> {
    BOX.with(|b| b.borrow_mut().take())
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.weak_entity();
        // The pointer's moves reach the view through a listener its paint adds each frame, whatever the box shows.
        let watch = gpui::canvas(|_, _, _| (), move |_, _, window, _| {
            let this = this.clone();
            window.on_mouse_event(move |e: &gpui::MouseMoveEvent, phase, _, cx| {
                if phase.bubble() {
                    let _ = this.update(cx, |t, cx| t.pointer_at(e.position, cx));
                }
            });
        })
        .absolute()
        .size_0();
        if self.phase != Phase::Shown {
            return div().child(watch);
        }
        // Recorded at paint: GPUI lays out a cached view's stale tooltip each frame before it finds
        // the tooltip hidden, and paints only a shown one.
        let text = self.text.clone();
        div()
            .child(watch)
            .child(gpui::canvas(|_, _, _| (), |bounds, _, _, _| BOX.with(|b| *b.borrow_mut() = Some(bounds))).absolute().top(px(-1.)).left(px(-1.)).right(px(-1.)).bottom(px(-1.)))
            .child(gpui::canvas(|_, _, _| (), move |_, _, _, _| SHOWN.with(|s| *s.borrow_mut() = Some(text.clone()))).absolute().size_0())
            .px_2()
            .py_1()
            .rounded_sm()
            .bg(rgb(wheel_gpui_core::racks::BG_PANE))
            .border_1()
            .border_color(rgb(wheel_gpui_core::racks::LINE_HAIRLINE))
            .text_xs()
            .text_color(rgb(wheel_gpui_core::racks::TEXT_PRIMARY))
            .child(self.text.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::{MouseMoveEvent, Modifiers, PlatformInput, point, px};

    struct Page;
    impl Render for Page {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div().size_full().child(div().id("target").w(px(200.)).h(px(200.)).tooltip(tip("Drag to compare")))
        }
    }

    fn move_to(cx: &mut gpui::VisualTestContext, x: f32, y: f32) {
        cx.update(|window, cx| {
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: point(px(x), px(y)), pressed_button: None, modifiers: Modifiers::default() }), cx);
            window.draw(cx).clear();
        });
    }

    fn painted(cx: &mut gpui::VisualTestContext) -> Option<String> {
        take_shown();
        cx.update(|window, cx| window.draw(cx).clear());
        take_shown()
    }

    /// Resting shows the box; a move hides it for the rest of the hover; leaving and resting again shows it.
    #[gpui::test]
    fn a_tooltip_shows_at_rest_and_a_move_hides_it_until_the_pointer_comes_back(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        cx.update(|window, cx| window.draw(cx).clear());
        move_to(cx, 50., 50.);
        cx.executor().advance_clock(Duration::from_millis(500) + REST * 2);
        cx.run_until_parked();
        assert_eq!(painted(cx).as_deref(), Some("Drag to compare"), "resting shows it");

        move_to(cx, 90., 90.);
        cx.run_until_parked();
        assert_eq!(painted(cx), None, "a move hides it");
        cx.executor().advance_clock(Duration::from_millis(500) + REST * 2);
        cx.run_until_parked();
        assert_eq!(painted(cx), None, "resting again inside does not bring it back");

        move_to(cx, 400., 400.);
        cx.run_until_parked();
        move_to(cx, 60., 60.);
        cx.executor().advance_clock(Duration::from_millis(500) + REST * 2);
        cx.run_until_parked();
        assert_eq!(painted(cx).as_deref(), Some("Drag to compare"), "leaving and coming back shows it again");
    }

    /// A pointer that keeps moving across the element never gets the box, even after GPUI's 500 ms.
    #[gpui::test]
    fn a_moving_pointer_never_shows_the_tooltip(cx: &mut gpui::TestAppContext) {
        let (_, cx) = cx.add_window_view(|_, _| Page);
        cx.update(|window, cx| window.draw(cx).clear());
        for step in 0..20 {
            move_to(cx, 20. + step as f32 * 8., 100.);
            cx.executor().advance_clock(Duration::from_millis(100));
            cx.run_until_parked();
            assert_eq!(painted(cx), None, "shown while moving, at step {step}");
        }
    }
}
