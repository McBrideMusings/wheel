//! The line under a transcript's last message while a turn runs, and the turning arc it starts
//! with where the drawing backend has none of its own.
use gpui::{AnyElement, IntoElement, ParentElement as _, PathBuilder, Styled as _, canvas, div, point, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::{racks, running::{Phase, shimmer}, transcript::now_secs};

/// Points the status line is tall.
pub const STATUS_LINE: f32 = 22.;

/// `a` moved `by` (0 to 1) of the way to `b`, channel by channel.
pub fn mix(a: u32, b: u32, by: f32) -> u32 {
    let ch = |shift: u32| {
        let (x, y) = (((a >> shift) & 0xff) as f32, ((b >> shift) & 0xff) as f32);
        ((x + (y - x) * by).round() as u32) << shift
    };
    ch(16) | ch(8) | ch(0)
}

/// `words` one character per box, a bright band sweeping across them over `base`, as the status line draws its words.
pub fn shimmer_words(words: &str, base: u32, now: f64) -> gpui::Div {
    let secs = (now % 1000.) as f32;
    let chars: Vec<char> = words.chars().collect();
    let n = chars.len();
    let mut text = div().relative().flex().flex_none();
    for (i, c) in chars.into_iter().enumerate() {
        let lit = shimmer(i, n, secs);
        text = text.child(div().text_color(rgb(mix(base, 0xffffff, lit * 0.8))).child(c.to_string()));
    }
    text
}

/// The status line: `arc`, then the turn's current work in words, a bright band sweeping across
/// them in the colour of that kind of work, then how long the step (`since`) and the turn (`turn`)
/// have run and how many background tasks run. `mark` rides on the words (a client's test hook).
/// Every frame asks for the next one.
pub fn live_status(phase: Phase, words: &str, since: Option<f64>, turn: Option<f64>, tasks: Option<String>, arc: AnyElement, mark: AnyElement) -> gpui::Div {
    let now = now_secs();
    let tint = phase.tint();
    let base = mix(racks::TEXT_SECONDARY, tint, 0.55);
    let text = shimmer_words(words, base, now);
    let probe = canvas(|_, _, _| (), |_, _, window, _| window.request_animation_frame()).absolute().top_0().left_0().size_full();
    let length = |from: f64| wheel_chat::format_elapsed((now - from).max(0.));
    div()
        .h(px(STATUS_LINE))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(13.))
        .child(arc)
        .child(text.child(probe).child(mark))
        .when_some(since.map(length), |d, step| d.child(div().text_color(rgb(racks::TEXT_TERTIARY)).child(step)))
        .when_some(turn.map(length), |d, whole| d.child(div().text_color(rgb(racks::TEXT_TERTIARY)).child(format!("· turn {whole}"))))
        .when_some(tasks, |d, tasks| d.child(div().text_color(rgb(racks::TEXT_TERTIARY)).child("·")).child(div().text_color(rgb(racks::ACCENT)).child(tasks)))
}

/// The 3/4 arc, 1.8 px wide, turning clockwise once a second in eight steps, drawn as a path; for
/// a backend with no spinner of its own. It asks for a frame each time it paints.
pub fn drawn_arc(color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            let step = ((now_secs() * 8.).floor() % 8.) as f32;
            let start = step * std::f32::consts::FRAC_PI_4;
            let center = bounds.center();
            let r = bounds.size.width.min(bounds.size.height) / 2. - px(0.9);
            let at = |a: f32| point(center.x + r * a.cos(), center.y + r * a.sin());
            let mut path = PathBuilder::stroke(px(1.8));
            path.move_to(at(start));
            path.arc_to(point(r, r), px(0.), true, true, at(start + 1.5 * std::f32::consts::PI));
            if let Ok(path) = path.build() {
                window.paint_path(path, rgb(color));
            }
            window.request_animation_frame();
        },
    )
    .w(px(12.))
    .h(px(12.))
}
