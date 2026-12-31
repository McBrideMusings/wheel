//! A voice's level over time as bars, newest at the right: dictation's recording in the composer's
//! button row. It draws what the caller hands it, in the caller's colour.
use gpui::{Bounds, ParentElement as _, Styled as _, canvas, div, fill, point, px, rgb, size};

const BAR: f32 = 3.;
const GAP: f32 = 2.;
const HEIGHT: f32 = 24.;
/// A bar's height for audio `level` loud (RMS): speech sits low in that range, so its root is drawn.
pub(super) fn bar_height(level: f32) -> f32 {
    (level.max(0.).sqrt() * 2.2 * HEIGHT).clamp(BAR, HEIGHT)
}

/// `levels` as bars that fill the room they are given: older ones go off its left edge, and the room
/// not yet recorded shows as silent dots. Only the bars that fit are painted.
pub(super) fn waveform(levels: &[f32], colour: u32) -> gpui::Div {
    let levels = levels.to_vec();
    div().flex_1().min_w_0().h(px(HEIGHT)).child(canvas(|_, _, _| (), move |bounds, _, window, _| {
        let mut newest = levels.iter().rev();
        let mut x = bounds.right() - px(BAR);
        while x >= bounds.left() {
            let h = bar_height(newest.next().copied().unwrap_or(0.));
            let colour = if h > BAR { colour } else { crate::racks::TEXT_TERTIARY };
            let bar = Bounds::new(point(x, bounds.top() + px((HEIGHT - h) / 2.)), size(px(BAR), px(h)));
            window.paint_quad(fill(bar, rgb(colour)).corner_radii(px(BAR / 2.)));
            x -= px(BAR + GAP);
        }
    }).size_full())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_is_a_dot_and_shouting_stops_at_the_top() {
        assert_eq!((bar_height(0.), bar_height(1.)), (BAR, HEIGHT));
        assert!(bar_height(0.02) > BAR && bar_height(0.02) < HEIGHT);
    }
}
