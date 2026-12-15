//! An agent's composer box (HANDOFF.md §4.6): the draft on its first row, wheeld's refusal beside
//! it, and the button row under it (the +, the agent's config chips, the context ring, the
//! microphone and the round Send, Stop or voice button). Each client builds the parts and says
//! what a press does.
use crate::chat::Press;
use gpui::{
    AnyElement, Entity, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, TextRun, Window, div,
    prelude::FluentBuilder as _, px, rgb,
};
use gpui_component::input::{Input, InputState};
use wheel_gpui_core::{composer::RightButton, racks::{self, Hands}};

/// The lines the composer grows to before a longer draft scrolls inside it.
pub const COMPOSER_LINES: usize = 10;
/// The box's padding above the draft and below the button row, its sides, its corner radius.
pub const COMPOSER_TOP: f32 = 12.;
pub const COMPOSER_BOTTOM: f32 = 8.;
pub const COMPOSER_SIDE: f32 = 8.;
pub const COMPOSER_RADIUS: f32 = 22.;
/// The box at its shortest for a pointer: one line of draft and the button row.
pub const COMPOSER_MIN: f32 = 84.;
/// The draft's own side padding inside the box, so its first letter lines up with the + under it.
pub const DRAFT_SIDE: f32 = 8.;
/// The box around its lines: the padding above and below, and the 1 px border.
pub const COMPOSER_INSET: f32 = COMPOSER_TOP + COMPOSER_BOTTOM + 2.;
/// The box's border and sides: the room across it that is neither draft nor button.
pub const BOX_CHROME: f32 = 2. + 2. * COMPOSER_SIDE;
/// The + at the start of the button row, and the microphone and the round button at its end, each
/// this wide and tall for a pointer (`Hands::composer_button`).
pub const ROW_BUTTON: f32 = 32.;
/// The gap between the button row's items.
pub const ROW_GAP: f32 = 6.;
/// The gap between the draft's last line and the button row under it.
pub const BUTTON_ROW_GAP: f32 = 10.;
/// The draft's text size: 14.5 pt over the 16 pt rem.
pub const COMPOSER_TEXT_REMS: f32 = 14.5 / 16.;
/// The widest a refusal beside the draft gets, and the gap before it.
const ERROR_W: f32 = 260.;
const ERROR_GAP: f32 = 8.;

/// How a composer is laid out for its draft: the refusal's width beside the text, the visible
/// lines' height, and the box's height, the button row included.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComposerFit {
    pub error_w: f32,
    pub lines_h: f32,
    pub height: f32,
}

/// `text`'s width at `size` points in the window's font.
pub fn text_width(window: &Window, text: &str, size: f32) -> f32 {
    let style = window.text_style();
    let run = TextRun { len: text.len(), font: style.font(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    f32::from(window.text_system().layout_line(text, px(size), &[run], None).width)
}

/// Lay out `draft` in a composer box `box_w` wide: the draft has the first row to itself and wraps
/// at the room a refusal leaves, and the box grows a line at a time from `COMPOSER_MIN` up to
/// `COMPOSER_LINES` lines, past which the text scrolls.
/// `hands` sets the button row's height.
pub fn composer_fit(window: &Window, draft: &str, error: Option<&str>, box_w: f32, hands: Hands) -> ComposerFit {
    let error_w = error.map_or(0., |e| text_width(window, e, 12.).ceil().min(ERROR_W));
    let text_w = (box_w - BOX_CHROME - 2. * DRAFT_SIDE - if error.is_some() { error_w + ERROR_GAP } else { 0. }).max(20.);
    let mut style = window.text_style();
    style.font_size = gpui::rems(COMPOSER_TEXT_REMS).into();
    let size = style.font_size.to_pixels(window.rem_size());
    let line_h = f32::from(style.line_height_in_pixels(window.rem_size()));
    // The input breaks its lines this far inside its own width.
    let wrap_w = text_w - f32::from(gpui_component::input::RIGHT_MARGIN);
    let run = TextRun { len: draft.len(), font: style.font(), color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let lines = window.text_system().shape_text(draft.to_owned().into(), size, &[run], Some(px(wrap_w)), None).map_or(1, |shaped| shaped.iter().map(|l| l.wrap_boundaries().len() + 1).sum::<usize>());
    let lines_h = lines.clamp(1, COMPOSER_LINES) as f32 * line_h;
    let button = hands.composer_button();
    ComposerFit { error_w, lines_h, height: (lines_h + COMPOSER_INSET + BUTTON_ROW_GAP + button).max(COMPOSER_MIN - ROW_BUTTON + button) }
}

/// The parts of one composer box.
pub struct ComposerBox {
    /// Names the draft's element; unique in the window.
    pub id: String,
    pub fit: ComposerFit,
    pub hands: Hands,
    pub input: Option<Entity<InputState>>,
    /// wheeld's refusal, or with `muted` a note drawn grey, beside the draft.
    pub error: Option<String>,
    pub muted: bool,
    pub plus: Option<AnyElement>,
    /// The agent's config chips after the +.
    pub config: Vec<AnyElement>,
    /// Words before the ring (the Mac's keys).
    pub hint: Option<&'static str>,
    pub ring: Option<AnyElement>,
    pub mic: Option<AnyElement>,
    /// The round button; while a request waits it is None and its slot stays.
    pub round: Option<AnyElement>,
    /// Ride on the draft and on the box (a client's test hooks).
    pub draft_mark: Option<AnyElement>,
    pub box_mark: Option<AnyElement>,
}

/// The composer box.
pub fn composer_box(b: ComposerBox) -> gpui::Div {
    div()
        .relative()
        .flex_none()
        .h(px(b.fit.height))
        .px(px(COMPOSER_SIDE))
        .pt(px(COMPOSER_TOP))
        .pb(px(COMPOSER_BOTTOM))
        .rounded(px(COMPOSER_RADIUS))
        .bg(rgb(racks::SURFACE_CARD))
        .border_1()
        .border_color(rgb(racks::LINE_HAIRLINE))
        .text_color(rgb(racks::TEXT_PRIMARY))
        .overflow_hidden()
        .flex()
        .flex_col()
        .gap(px(BUTTON_ROW_GAP))
        // The draft on the first row, as wide as `composer_fit` wrapped it, so the box is as tall as its lines.
        .child(
            div()
                .flex_none()
                .flex()
                .gap_2()
                .px(px(DRAFT_SIDE))
                .child(
                    div()
                        .id(gpui::ElementId::Name(format!("composer-text-{}", b.id).into()))
                        .relative()
                        // The rest of the row: as wide as `composer_fit` wrapped the draft, without setting the box's minimum width.
                        .flex_1()
                        .min_w_0()
                        .h(px(b.fit.lines_h))
                        .children(b.input.map(|input| Input::new(&input).appearance(false).p_0().text_size(gpui::rems(COMPOSER_TEXT_REMS)).h(px(b.fit.lines_h))))
                        .children(b.draft_mark),
                )
                .children(b.error.map(|e| div().flex_none().w(px(b.fit.error_w)).text_xs().text_color(rgb(if b.muted { racks::TEXT_SECONDARY } else { racks::STOPPED })).child(e))),
        )
        // The + and the config chips at the start, then the hint, the ring, the microphone and the round button at the end.
        .child(
            div()
                .flex_none()
                .h(px(b.hands.composer_button()))
                .flex()
                .items_center()
                .gap(px(ROW_GAP))
                .children(b.plus)
                .children(b.config)
                .child(div().flex_1())
                .when_some(b.hint, |d, hint| d.child(div().flex_none().mr(px(4.)).text_size(px(11.5)).text_color(rgb(racks::TEXT_TERTIARY)).child(hint)))
                .children(b.ring)
                .children(b.mic)
                .child(b.round.unwrap_or_else(|| div().id("round-slot").flex_none().size(px(b.hands.composer_button())).into_any_element())),
        )
        .children(b.box_mark)
}

/// The SF Symbol and its colour for the round button in `state`.
pub fn round_symbol(state: RightButton) -> (&'static str, u32) {
    match state {
        RightButton::Stop => ("stop.fill", racks::TEXT_PRIMARY),
        RightButton::Voice => ("waveform", racks::TEXT_PRIMARY),
        RightButton::Idle => ("arrow.up", racks::TEXT_PRIMARY),
        RightButton::Send => ("arrow.up", racks::ON_ACCENT),
    }
}

/// The round button at the end of the button row: Stop while the agent works, Send with a draft,
/// voice mode with nothing typed, a dimmed Send when the server lacks voice mode. Same size and
/// place in every state; `icon` is `round_symbol`'s symbol, `press` what a press in `state` does.
pub fn round_button(id: &str, state: RightButton, icon: Option<AnyElement>, hands: Hands, press: Press) -> gpui::Stateful<gpui::Div> {
    let (tip, fallback, bg) = match state {
        RightButton::Stop => ("Stop (⌘. or Esc)", "■", racks::SURFACE_RAISED),
        RightButton::Send => ("Send (Return)", "↑", racks::ACCENT),
        RightButton::Voice => ("Voice mode: talk to the agent and hear it", "◉", racks::SURFACE_RAISED),
        RightButton::Idle => ("Type a message to send", "↑", racks::SURFACE_RAISED),
    };
    div()
        .id(gpui::ElementId::Name(format!("right-{id}").into()))
        .tooltip(wheel_plugin_view::tooltip::tip(tip))
        .relative()
        .flex_none()
        .size(px(hands.composer_button()))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(rgb(bg))
        .when(state == RightButton::Idle, |d| d.opacity(0.5))
        .when(state != RightButton::Idle, |d| {
            d.cursor_pointer().on_mouse_down(MouseButton::Left, move |_, window, cx| {
                cx.stop_propagation();
                press(window, cx);
            })
        })
        .child(icon.unwrap_or_else(|| div().text_xs().child(fallback).into_any_element()))
}

/// A context ring in `bounds`: its `track`, then its `fraction` clockwise from the top in `used`,
/// `stroke` wide. Each arc is drawn in two halves, so a full one is a circle.
pub fn paint_ring(bounds: gpui::Bounds<gpui::Pixels>, fraction: f32, stroke: f32, track: gpui::Rgba, used: gpui::Rgba, window: &mut Window) {
    use std::f32::consts::PI;
    let (w, h) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let (cx, cy, r) = (w / 2., h / 2., (w.min(h) - stroke) / 2.);
    let at = |a: f32| gpui::point(px(cx + r * a.cos()), px(cy + r * a.sin()));
    let arc = |from: f32, to: f32| {
        let mut path = gpui::PathBuilder::stroke(px(stroke));
        path.move_to(at(from));
        path.arc_to(gpui::point(px(r), px(r)), px(0.), false, true, at((from + to) / 2.));
        path.arc_to(gpui::point(px(r), px(r)), px(0.), false, true, at(to));
        path.translate(bounds.origin);
        path.build().ok()
    };
    let top = -PI / 2.;
    if let Some(path) = arc(top, top + 2. * PI) {
        window.paint_path(path, track);
    }
    if fraction > 0.
        && let Some(path) = arc(top, top + 2. * PI * fraction.min(1.))
    {
        window.paint_path(path, used);
    }
}

/// The iPhone's model pill (`ModelMenu.swift`): its sides and the gap between the model and its effort.
pub const PILL_SIDE: f32 = 16.;
pub const PILL_GAP: f32 = 6.;
/// The iPhone's usage ring (`ContextUsage.swift`): the ring, its line and the percent inside it.
pub const USAGE_RING: f32 = 30.;
pub const USAGE_LINE: f32 = 2.5;
pub const USAGE_LABEL: f32 = 10.;

/// The iPhone composer row's model pill, `height` tall: the model's name and its effort in grey,
/// from the agent's config. A press is the caller's.
pub fn model_pill(config: &[wheel_proto::ConfigOption], height: f32) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
    let (name, effort) = wheel_gpui_core::footer::model_pill(config);
    div()
        .id("model-pill")
        .min_w_0()
        .h(px(height))
        .px(px(PILL_SIDE))
        .flex()
        .items_center()
        .gap(px(PILL_GAP))
        .rounded_full()
        .bg(rgb(racks::SURFACE_RAISED))
        .text_size(px(15.))
        .child(div().flex_none().text_color(rgb(racks::TEXT_PRIMARY)).child(name.unwrap_or_else(|| "Settings".into())))
        // The effort gives way first on a narrow row.
        .children(effort.map(|e| div().min_w_0().truncate().text_color(rgb(racks::TEXT_SECONDARY)).child(e)))
}

/// The iPhone composer row's usage ring, `width` wide: the share of the context window in use, red
/// past 80%, with the percent inside. A press is the caller's.
pub fn usage_ring(context: Option<&wheel_proto::ContextUse>, width: f32) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement as _, ParentElement as _, Styled as _};
    use wheel_gpui_core::footer;
    let fraction = context.map_or(0., footer::fraction);
    let used = if context.is_some_and(|c| c.percent() > 80) { racks::NEEDS_YOU } else { racks::ACCENT };
    let label = context.map_or_else(|| "–".to_owned(), |c| c.percent().to_string());
    div().id("context-ring").flex_none().w(px(width)).h(px(44.)).flex().items_center().justify_center().child(
        div()
            .relative()
            .size(px(USAGE_RING))
            .flex()
            .items_center()
            .justify_center()
            .child(gpui::canvas(|_, _, _| (), move |bounds, _, window, _| paint_ring(bounds, fraction, USAGE_LINE, rgb(racks::LINE_DIVIDER), rgb(used), window)).absolute().inset_0())
            .child(div().text_size(px(USAGE_LABEL)).font_weight(gpui::FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).child(label)),
    )
}
