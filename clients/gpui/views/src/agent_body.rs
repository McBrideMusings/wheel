//! An agent pane's body as the Mac draws it (D-Main): the transcript column, then the request
//! card, the lists over the composer, the composer with its button row (the +, the config chips,
//! the context ring, the keys, the microphone and the round button), and the status line under
//! it. Presses, tooltips, menus and the check's recorded bounds are the caller's, which adds them
//! to the pieces drawn here.
use gpui::{AnyElement, IntoElement as _, Div, FontStyle, FontWeight, HighlightStyle, InteractiveElement as _, ParentElement as _, SharedString, Stateful, Styled as _, StyledText, Window, canvas, div, prelude::FluentBuilder as _, px, rgb, rgba};
use wheel_gpui_core::{footer, layout::Leaf, racks, transcript::Transcript};
use wheel_proto::{AgentInfo, ConfigOption, UsageBoard};

use crate::composer::{BOX_CHROME, ROW_BUTTON, ROW_GAP};

/// The pane body's padding (`p_2`, above and below).
pub const PAD: f32 = 8.;
/// The gap over the composer and the gap over the footer; the transcript gives up both.
pub const COMPOSER_ABOVE: f32 = crate::transcript::COMPOSER_ABOVE;
pub const FOOTER_ABOVE: f32 = 4.;
pub const STACK_GAPS: f32 = COMPOSER_ABOVE + FOOTER_ABOVE;
/// The room above the transcript: the pane's title line names the session, so it holds no line.
pub const LABEL: f32 = 10.;
/// The transcript's sides inside the pane's padding: D-Main's 22 pt from the pane's edge.
pub const TRANSCRIPT_SIDE: f32 = crate::transcript::CHAT_SIDE;
/// The status line under the composer, and each line a `[chat.footer]` command's zone keeps past
/// its first (`text_xs`'s line).
pub const FOOTER: f32 = 22.;
pub const ZONE_LINE: f32 = 16.;
/// The size of the footer's text (`text_xs`) and the room around its pieces.
pub const FOOTER_TEXT: f32 = 12.;
pub const FOOTER_GAP: f32 = 10.;
/// The gap between the context ring and its figure.
pub const METER_GAP: f32 = 6.;
/// A config chip's padding, both sides together, and its text size (D-Main's model pill).
pub const CONTROL_PAD: f32 = 24.;
pub const CONTROL_TEXT: f32 = 13.;
/// The context ring's diameter and stroke.
pub const RING: f32 = 14.;
pub const RING_STROKE: f32 = 2.;
/// The keys the button row names before the microphone (HANDOFF.md §7.3), and the room it keeps.
pub const KEYS_HINT: &str = "⏎ send · ⌘. stop";
pub const KEYS_HINT_W: f32 = 92.;
/// The pane's 1 px border and `p_2` around the composer box.
pub const PANE_CHROME: f32 = 2. + 2. * PAD;
/// The room across the composer that is neither draft nor button: the pane's chrome and the box's.
pub const COMPOSER_CHROME: f32 = PANE_CHROME + BOX_CHROME;
/// The button row's room that its extras cannot take: the chrome, then the +, the keys, the
/// microphone and the round button, each with its gap.
pub const BUTTON_ROW_CHROME: f32 = COMPOSER_CHROME + 3. * (ROW_BUTTON + ROW_GAP) + KEYS_HINT_W + ROW_GAP;

/// The hint line above the composer, while `chat.composer.hint` says anything.
pub const HINT: f32 = 20.;

/// The hint line above the composer; none for an empty hint, which reserves nothing.
pub fn hint_line(hint: &str) -> Option<Div> {
    (!hint.is_empty()).then(|| div().flex_none().h(px(HINT - 4.)).mt_1().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).overflow_hidden().whitespace_nowrap().text_ellipsis().child(hint.to_owned()))
}

/// The footer's height for transcript `t`: one line, or as many as `[chat.footer] lines` keeps
/// for its command, whatever the command printed, so the composer above it never moves.
pub fn footer_height(t: Option<&Transcript>) -> f32 {
    let reserve = t.and_then(|t| t.footer.as_ref()).and_then(|f| f.footer_zone.as_ref()).map_or(1, |z| z.reserve.max(1));
    FOOTER + (reserve - 1) as f32 * ZONE_LINE
}

/// The footer's items for a transcript as text, (item, text), in the order the setting says; an
/// item with nothing to show is left out (`ChatView.swift`'s `footerItem`).
pub fn footer_items(order: &[String], t: &Transcript, leaf: Option<&Leaf>, agents: &[AgentInfo], board: &UsageBoard) -> Vec<(String, String)> {
    let harness = leaf.and_then(|l| l.harness.as_deref()).unwrap_or("claude");
    let listed = agents.iter().find(|a| a.name == harness).and_then(|a| a.home.as_deref());
    let home = footer::shown_home(t.footer.as_ref().and_then(|f| f.home.as_deref()), harness, listed);
    let mut out = vec![];
    for item in order {
        let text = match item.as_str() {
            // `context` is the composer row's ring.
            "background" => t.footer.as_ref().and_then(footer::background_text),
            "directory" => t.footer.as_ref().map(footer::shown_directory),
            "branch" => t.footer.as_ref().and_then(|f| f.branch.as_ref()).map(|b| format!("\u{2387} {b}")),
            "changes" => t.footer.as_ref().and_then(footer::changes_text),
            "profile" => leaf.and_then(|_| footer::profile_text(board, harness, &home)),
            "billing" => leaf.and_then(|_| footer::billing_text(board, harness, &home, &t.config)),
            _ => None,
        };
        if let Some(text) = text {
            out.push((item.clone(), text));
        }
    }
    out
}

/// The footer items that fit a status line `width` wide, and whether some were hidden
/// (`ChatView.swift`'s `PriorityRow`): items are measured whole and dropped from the end, never clipped.
pub fn fit_footer(window: &Window, items: Vec<(String, String)>, width: f32) -> (Vec<(String, String)>, bool) {
    let measure = |text: &str| crate::composer::text_width(window, text, FOOTER_TEXT).ceil();
    // An item with no text draws nothing and takes no slot, as `PriorityRow` skips a zero-width one.
    let mut items = items;
    items.retain(|(_, text)| !text.is_empty());
    let widths: Vec<f32> = items.iter().map(|(_, text)| measure(text)).collect();
    let keep = footer::fit(&widths, FOOTER_GAP, measure("\u{2026}"), width);
    let more = keep < items.len();
    items.truncate(keep);
    (items, more)
}

/// One footer item's text, its id `footer-<pane>-<item>`.
pub fn footer_item(pane: &str, item: &str, text: &str) -> Stateful<Div> {
    div().id(SharedString::from(format!("footer-{pane}-{item}"))).relative().flex_none().child(text.to_owned())
}

/// The "…" after the items that fit, when some did not.
pub fn footer_more(pane: &str) -> Stateful<Div> {
    div().id(SharedString::from(format!("footer-{pane}-more"))).flex_none().child("\u{2026}")
}

/// The status line under the composer: its items from the left, as many as fit.
pub fn footer_line(items: Vec<AnyElement>) -> Div {
    let left = div().flex().items_center().gap(px(FOOTER_GAP)).overflow_hidden().whitespace_nowrap().flex_1().min_w_0().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).children(items);
    div().flex_none().h(px(FOOTER)).mt(px(FOOTER_ABOVE)).flex().items_center().child(left)
}

/// The status line holding a `[chat.footer]` command's lines, in the room `height` it reserves.
pub fn footer_zone(lines: &[Vec<footer::ZoneRun>], height: f32) -> Div {
    let left = div().flex_1().min_w_0().flex().flex_col().overflow_hidden().whitespace_nowrap().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).children(lines.iter().map(|runs| zone_line(runs)));
    div().relative().flex_none().h(px(height)).mt(px(FOOTER_ABOVE)).flex().items_start().pt(px(3.)).child(left)
}

/// One line a zone command printed, in its ANSI colours over the zone's own grey.
pub fn zone_line(runs: &[footer::ZoneRun]) -> Div {
    div().flex_none().h(px(ZONE_LINE)).overflow_hidden().child(styled_line(runs))
}

/// A command's printed line as text in its ANSI colours, at the size and colour around it.
pub fn styled_line(runs: &[footer::ZoneRun]) -> StyledText {
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    let mut at = 0;
    let highlights = runs
        .iter()
        .map(|r| {
            let range = at..at + r.text.len();
            at = range.end;
            let colour = |c: wheel_gpui_core::terminal::RgbColor| gpui::Hsla::from(rgb(u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)));
            let style = HighlightStyle {
                color: r.fg.map(colour),
                background_color: r.bg.map(colour),
                font_weight: r.bold.then_some(FontWeight::BOLD),
                font_style: r.italic.then_some(FontStyle::Italic),
                underline: r.underline.then(|| gpui::UnderlineStyle { thickness: px(1.), ..Default::default() }),
                ..HighlightStyle::default()
            };
            (range, style)
        })
        .collect::<Vec<_>>();
    StyledText::new(text).with_highlights(highlights)
}

/// The config options the composer row carries, in the agent's order but the one it files under
/// `model` last, beside the ring, as the phone's `ModelMenu` picks it: the mode chip then the model.
pub fn row_config(t: Option<&Transcript>) -> Vec<&ConfigOption> {
    let mut config: Vec<_> = t.map(|t| t.config.iter().collect()).unwrap_or_default();
    config.sort_by_key(|o| o.category.as_deref() == Some("model"));
    config
}

/// What the context ring reads beside it: "37%", or "74K / 200K" while `raw`; "0%" before the agent reports.
pub fn context_text(t: Option<&Transcript>, raw: bool) -> String {
    t.and_then(|t| t.context.as_ref()).map(|c| if raw { footer::raw_text(c) } else { footer::short_text(c) }).unwrap_or_else(|| "0%".into())
}

/// Which of the composer row's extras show and the room they take, each with its gap.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Extras {
    pub config: bool,
    pub figure: bool,
    pub w: f32,
}

/// The extras for a button row with `room` left beside its buttons: the ring always, its figure
/// (`figure_w` wide) and the config controls (`config_w`, one text width each) while they fit;
/// the figure goes first, then the controls together, so the stop button stays in the box.
pub fn composer_extras(room: f32, config_w: &[f32], figure_w: f32) -> Extras {
    let ring = RING + ROW_GAP;
    let figure = METER_GAP + figure_w;
    let config: f32 = config_w.iter().map(|w| w + CONTROL_PAD + ROW_GAP).sum();
    for (config_on, figure_on) in [(true, true), (true, false), (false, false)] {
        let w = ring + if figure_on { figure } else { 0. } + if config_on { config } else { 0. };
        if room >= w || !config_on {
            return Extras { config: config_on && !config_w.is_empty(), figure: figure_on, w };
        }
    }
    unreachable!()
}

/// `composer_extras` for transcript `t` in a pane `pane_w` wide.
pub fn composer_extras_for(window: &Window, t: Option<&Transcript>, raw: bool, pane_w: f32) -> Extras {
    let measure = |text: &str, size: f32| crate::composer::text_width(window, text, size).ceil();
    let config: Vec<f32> = row_config(t).into_iter().map(|o| measure(&footer::control_text(o), CONTROL_TEXT)).collect();
    composer_extras(pane_w - BUTTON_ROW_CHROME, &config, measure(&context_text(t, raw), FOOTER_TEXT))
}

/// Whether a config chip opens its menu: it has choices, and no running turn holds it.
pub fn settable(option: &ConfigOption, busy: bool) -> bool {
    !footer::control_choices(option).is_empty() && !footer::locked(option, busy)
}

/// A config chip: the option's current choice in a pill, as tall as the row's buttons.
pub fn config_chip(pane: &str, option: &ConfigOption, busy: bool) -> Stateful<Div> {
    div()
        .id(SharedString::from(format!("control-{pane}-{}", option.id)))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .h(px(ROW_BUTTON))
        .px(px(CONTROL_PAD / 2.))
        .rounded_full()
        .bg(rgb(racks::SURFACE_RAISED))
        .text_size(px(CONTROL_TEXT))
        .text_color(rgb(if settable(option, busy) { racks::TEXT_PRIMARY } else { racks::TEXT_TERTIARY }))
        .child(footer::control_text(option))
}

/// The context ring in the composer row: the share of the window in use as an arc from the top,
/// tinted as `footer::tint` says, with the figure beside it while `figure`.
pub fn context_ring(pane: &str, t: Option<&Transcript>, raw: bool, figure: bool) -> Stateful<Div> {
    let context = t.and_then(|t| t.context);
    let fraction = context.as_ref().map(footer::fraction).unwrap_or(0.);
    let tint = context.as_ref().map(footer::tint).unwrap_or(racks::ACCENT);
    div()
        .id(SharedString::from(format!("context-{pane}")))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(METER_GAP))
        .h(px(ROW_BUTTON))
        .text_xs()
        .child(canvas(|_, _, _| (), move |bounds, _, window, _| crate::composer::paint_ring(bounds, fraction, RING_STROKE, rgba(racks::FILL_RGBA), rgb(tint), window)).flex_none().w(px(RING)).h(px(RING)))
        .when(figure, |d| d.child(div().text_color(rgb(if context.is_some() { racks::TEXT_SECONDARY } else { racks::TEXT_TERTIARY })).child(context_text(t, raw))))
}

/// A round button of the row (the +, the microphone) holding `icon`, else `fallback` in text
/// where the platform draws no symbols.
pub fn row_button(id: impl Into<SharedString>, icon: Option<AnyElement>, fallback: &'static str) -> Stateful<Div> {
    let icon = icon.unwrap_or_else(|| div().text_xs().child(fallback).into_any_element());
    div().id(id.into()).relative().flex_none().w(px(ROW_BUTTON)).h(px(ROW_BUTTON)).flex().items_center().justify_center().rounded_full().bg(rgb(racks::SURFACE_RAISED)).text_color(rgb(racks::TEXT_PRIMARY)).child(icon)
}

/// What goes into an agent pane's body, top to bottom.
pub struct Body {
    pub pane: String,
    /// The body's height, inside the pane's padding.
    pub height: f32,
    /// The transcript column's contents: the task view, the empty prompt or the rows.
    pub column: Option<AnyElement>,
    /// The room the stack under the column takes: the composer, the footer, and the card, the
    /// lists, the chips and the tasks strip together.
    pub composer_h: f32,
    pub footer_h: f32,
    pub under_h: f32,
    pub strip: Option<AnyElement>,
    pub card: Option<AnyElement>,
    pub list: Option<AnyElement>,
    /// Voice mode's pill, in the composer's place.
    pub voice: Option<AnyElement>,
    /// The composer with whatever sits above its box, or None where the pane draws none.
    pub composer: Option<AnyElement>,
    pub footer: AnyElement,
}

/// An agent pane's body. Only the transcript gives up room; the label, a request card, the
/// composer and the footer keep their heights, and whatever still does not fit is clipped at the
/// pane's edge, as Swift's AgentBody stack is. As wide as the pane, so a long line (a task's
/// output path, the footer's) truncates instead of widening the body past the pane's edge.
pub fn body(b: Body) -> Div {
    let column_h = (b.height - LABEL - b.composer_h - b.footer_h - STACK_GAPS - b.under_h).max(1.);
    let col = div().id(SharedString::from(format!("transcript-{}", b.pane))).flex_none().overflow_hidden().px(px(TRANSCRIPT_SIDE)).h(px(column_h)).children(b.column);
    div()
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .h(px(b.height.max(1.)))
        .overflow_hidden()
        .child(div().flex_none().h(px(LABEL)))
        .child(col)
        .children(b.strip)
        .children(b.card)
        .children(b.list)
        .children(b.voice.map(|pill| div().flex_none().mt(px(COMPOSER_ABOVE)).child(pill)))
        .children(b.composer)
        .child(b.footer)
}

/// The composer's box with the Mac's button row, under whatever sits above it (`above`).
pub fn composer(above: Vec<AnyElement>, boxed: crate::composer::ComposerBox) -> Div {
    div().flex_none().flex().flex_col().children(above).child(crate::composer::composer_box(boxed).mt(px(COMPOSER_ABOVE)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_button_row_drops_the_ring_figure_then_the_config_controls_before_the_stop_button() {
        let all = composer_extras(400., &[50., 60.], 30.);
        assert_eq!((all.config, all.figure), (true, true));
        assert_eq!(all.w, RING + ROW_GAP + METER_GAP + 30. + 50. + 60. + 2. * (CONTROL_PAD + ROW_GAP));
        let tight = composer_extras(all.w - 1., &[50., 60.], 30.);
        assert_eq!((tight.config, tight.figure), (true, false));
        let narrow = composer_extras(60., &[50., 60.], 30.);
        assert_eq!((narrow.config, narrow.figure, narrow.w), (false, false, RING + ROW_GAP));
        let none = composer_extras(400., &[], 30.);
        assert_eq!((none.config, none.figure, none.w), (false, true, RING + ROW_GAP + METER_GAP + 30.));
    }
}
