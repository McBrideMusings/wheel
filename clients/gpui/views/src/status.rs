//! The line under a transcript's last message while a turn runs, and the turning arc it starts
//! with where the drawing backend has none of its own.
use gpui::{AnyElement, IntoElement, ParentElement as _, PathBuilder, Styled as _, canvas, div, point, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::{racks, running::{Phase, SHIMMER_LIGHT, shimmer}, transcript::now_secs};

/// Points the status line is tall.
pub const STATUS_LINE: f32 = 22.;

/// How long an ambient animation (a shimmer, a stepping arc) waits between frames: about 12 a
/// second, which the eye reads as moving and which costs a tenth of a frame per display refresh.
pub const AMBIENT_FRAME: std::time::Duration = std::time::Duration::from_millis(80);

thread_local! {
    /// The views and waits with a frame already asked for, so a view painting several ambient parts asks once.
    static WAITING: std::cell::RefCell<std::collections::HashSet<(gpui::EntityId, std::time::Duration)>> = Default::default();
}

/// Redraw the view being painted after `AMBIENT_FRAME`, instead of at the next display refresh as
/// `Window::request_animation_frame` does: something that only shimmers needs no more.
pub fn request_ambient_frame(window: &mut gpui::Window, cx: &mut gpui::App) {
    request_frame_after(AMBIENT_FRAME, window, cx);
}

fn request_frame_after(wait: std::time::Duration, window: &mut gpui::Window, cx: &mut gpui::App) {
    let view = window.current_view();
    if !WAITING.with(|w| w.borrow_mut().insert((view, wait))) {
        return;
    }
    window.spawn(cx, async move |cx| {
        cx.background_executor().timer(wait).await;
        WAITING.with(|w| w.borrow_mut().remove(&(view, wait)));
        cx.update(|_, cx| cx.notify(view)).ok();
    }).detach();
}

/// Marks letter `i` of `n`, painted in a colour and filling some bounds, for a drawing backend that
/// sweeps the band across the letters itself.
pub type MarkLetter = fn(gpui::Bounds<gpui::Pixels>, gpui::Hsla, usize, usize, &mut gpui::Window);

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
        text = text.child(div().text_color(rgb(mix(base, 0xffffff, lit * SHIMMER_LIGHT))).child(c.to_string()));
    }
    text
}

/// `words` one character per box in `base`, each over its `mark`: the backend animates the band.
fn marked_words(words: &str, base: u32, mark: MarkLetter) -> gpui::Div {
    let n = words.chars().count();
    let mut text = div().relative().flex().flex_none();
    for (i, c) in words.chars().enumerate() {
        let under = canvas(|_, _, _| (), move |bounds, _, window, _| mark(bounds, rgb(base).into(), i, n, window)).absolute().top_0().left_0().size_full();
        text = text.child(div().relative().text_color(rgb(base)).child(under).child(c.to_string()));
    }
    text
}

/// The status line: `arc`, then the turn's current work in words, a bright band sweeping across
/// them in the colour of that kind of work, then how long the step (`since`) and the turn (`turn`)
/// have run and how many background tasks run. `mark` rides on the words (a client's test hook).
/// With `letters` the backend sweeps the band, and the line draws again once a second for its
/// times; without, it asks for an ambient frame (`AMBIENT_FRAME`) at a time.
pub fn live_status(phase: Phase, words: &str, since: Option<f64>, turn: Option<f64>, tasks: Option<String>, arc: AnyElement, mark: AnyElement, letters: Option<MarkLetter>) -> gpui::Div {
    let now = now_secs();
    let tint = phase.tint();
    let base = mix(racks::TEXT_SECONDARY, tint, 0.55);
    let text = match letters {
        Some(letters) => marked_words(words, base, letters),
        None => shimmer_words(words, base, now),
    };
    let wait = match letters {
        None => Some(AMBIENT_FRAME),
        Some(_) => (since.is_some() || turn.is_some()).then_some(std::time::Duration::from_secs(1)),
    };
    let probe = canvas(|_, _, _| (), move |_, _, window, cx| {
        if let Some(wait) = wait {
            request_frame_after(wait, window, cx);
        }
    }).absolute().top_0().left_0().size_full();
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
/// a backend with no spinner of its own. It asks for an ambient frame each time it paints.
pub fn drawn_arc(color: u32) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, cx| {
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
            request_ambient_frame(window, cx);
        },
    )
    .w(px(12.))
    .h(px(12.))
}
