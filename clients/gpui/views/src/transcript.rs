//! One row of an agent's transcript as every drawing of a chat lays it out: the person's message
//! at the right, a reply's blocks, a work line, a reasoning or tool line, a plan, a notice, an
//! error, and the edits card under a turn's last line. What only one app adds (its buttons, menus,
//! queue lines, a pane card's open button) comes in through [`RowParts`]; the Mac client, the
//! iPhone app and wheeld's headless drawing call this one copy.
use crate::{
    chat::{Texts, user_bubble},
    chat_lines::{Draw, LineCtx},
};
use gpui::{ParentElement as _, Styled as _, div, prelude::FluentBuilder as _, rgb};
use wheel_gpui_core::{
    markdown::Text,
    racks,
    transcript::{Kind, Row, Transcript},
};
use wheel_proto::CardRef;

/// What a row draws that differs between the apps, given each app's context `C` (a view's
/// `Context`, or the `App`).
pub trait RowParts<C> {
    /// The person's message `text` (`reload`: a message the agent will be sent again), queued or not.
    fn user(&mut self, row: &Row, text: &str, queued: bool, reload: bool, texts: &mut Texts, cx: &mut C) -> gpui::Div;
    /// Reply row `ix`'s blocks and whatever goes with them.
    fn reply(&mut self, ix: usize, row: &Row, texts: &mut Texts, cx: &mut C) -> gpui::Div;
    /// The card a row carries.
    fn card(&mut self, ix: usize, card: &CardRef, cx: &mut C) -> gpui::Div;
    /// `text` with its paths and addresses made links.
    fn linked(&self, text: &str) -> Text;
}

/// A message the person sent, at the transcript's right; a queued one says so above it.
pub fn user_row(text: gpui::Div, queued: bool) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .items_end()
        .pb_1()
        .when(queued, |d| d.child(div().text_xs().text_color(rgb(racks::TEXT_TERTIARY)).child("queued")))
        .child(user_bubble(text))
}

/// The row's own drawing: `own` is what the chat layout drew at row `ix` besides an edits card
/// (`None`: the row folded into an earlier line and draws nothing of its own).
pub fn row_body<C>(t: &Transcript, ix: usize, own: Option<Draw>, lines: &LineCtx, texts: &mut Texts, parts: &mut dyn RowParts<C>, cx: &mut C) -> gpui::Div {
    let Some(row) = t.rows.get(ix) else { return div() };
    match own {
        None => div(),
        Some(Draw::Item(k)) => lines.work_el(t, ix, k, texts),
        Some(_) => match &row.kind {
            Kind::User { text, queued } => parts.user(row, text, *queued, false, texts, cx),
            Kind::Reload { text } => parts.user(row, text, true, true, texts, cx),
            Kind::Reply(_) => parts.reply(ix, row, texts, cx),
            Kind::Thought(_) => lines.thought_el(t, ix, texts),
            Kind::Tool { .. } => lines.tool_line(t, ix, texts),
            Kind::Plan(entries) => {
                let mut plan = div().flex().flex_col().text_color(rgb(racks::TEXT_SECONDARY));
                for e in entries {
                    let mark = match e.status.as_str() {
                        "completed" => "☑",
                        "in_progress" => "◐",
                        _ => "☐",
                    };
                    plan = plan.child(texts.inline("plan", &parts.linked(&format!("{mark} {}", e.content)), racks::TEXT_SECONDARY));
                }
                plan
            }
            Kind::Mode(m) => div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(format!("Mode: {m}")),
            Kind::Card(card) => parts.card(ix, card, cx),
            Kind::Notice(x) => div().text_xs().text_color(rgb(racks::TEXT_SECONDARY)).child(texts.inline("notice", &parts.linked(x), racks::TEXT_SECONDARY)),
            Kind::Error(x) => div().text_color(rgb(racks::STOPPED)).child(texts.inline("error", &parts.linked(x), racks::STOPPED)),
        },
    }
}

/// What `plan` draws at a row besides an edits card.
pub fn own_draw(plan: &[Draw]) -> Option<Draw> {
    plan.iter().find(|d| !matches!(d, Draw::Edits(_))).copied()
}

/// `el`, row `ix`'s drawing, with the edits card `plan` puts under it and the gap between rows.
/// The list lays each row out as a root with the column's width available; a flex root takes its
/// content's width unless told, so the row is as wide as the column and its texts wrap there.
pub fn finish_row(el: gpui::Div, ix: usize, plan: &[Draw], lines: &LineCtx) -> gpui::Div {
    let card = plan.iter().find_map(|d| match d {
        Draw::Edits(k) => Some(*k),
        _ => None,
    });
    let el = match card {
        Some(k) => div().flex().flex_col().child(el).child(lines.edits_el(ix, k)),
        None => el,
    };
    el.w_full().pb_1()
}

/// The transcript's sides in a chat page.
pub const CHAT_SIDE: f32 = 14.;
/// The gap between the transcript and the composer.
pub const COMPOSER_ABOVE: f32 = 8.;
/// What an agent's empty transcript says.
pub const EMPTY: &str = "Give this agent a task.";

/// The transcript column `h` high: the list of its rows, or what an empty one says.
pub fn column(h: f32, rows: Option<gpui::AnyElement>) -> gpui::Div {
    let column = div().flex_none().w_full().h(gpui::px(h.max(1.)));
    match rows {
        Some(rows) => column.child(rows),
        None => column.flex().items_center().justify_center().text_color(rgb(racks::TEXT_TERTIARY)).child(EMPTY),
    }
}

/// A chat page `h` high, top to bottom: the transcript column, the running line, a request's card
/// and the composer.
pub fn page(h: f32, column: gpui::Div, status: Option<gpui::AnyElement>, card: Option<gpui::Div>, composer: gpui::Div) -> gpui::Div {
    div()
        .w_full()
        .h(gpui::px(h))
        .px(gpui::px(CHAT_SIDE))
        .flex()
        .flex_col()
        .text_size(gpui::px(crate::chat::METRICS.size as f32))
        .text_color(rgb(racks::TEXT_PRIMARY))
        .child(column)
        .children(status)
        .children(card)
        .child(composer.mt(gpui::px(COMPOSER_ABOVE)))
}

/// The line after the last row while a turn runs: what the turn waits on (`waiting`: a request
/// of the agent's), then its running background tasks. `arc` is the app's spinning arc in the
/// phase's tint, `mark` what the app records the line by.
pub fn running_line(t: &Transcript, waiting: bool, arc: impl FnOnce(u32) -> gpui::AnyElement, mark: gpui::AnyElement) -> gpui::Div {
    use wheel_gpui_core::running;
    let (_, tasks) = running::status_words(waiting, t.footer.as_ref().map_or(0, |f| f.tasks.len()));
    let (phase, words, since) = running::live_line(t, waiting);
    crate::status::live_status(phase, &words, since, running::turn_started(t), tasks, arc(phase.tint()), mark)
}

/// The icons under a finished turn's last reply (RowView.swift's `actions`): Copy, and Fork where
/// the harness and the server can fork, each SF Symbol with its tooltip.
pub const COPY: (&str, &str) = ("doc.on.doc", "Copy this reply");
pub const FORK: (&str, &str) = ("arrow.triangle.branch", "Fork the conversation through this turn into a new pane");

/// Copy and, when the turn can fork, Fork, side by side.
pub fn reply_actions(copy: gpui::AnyElement, fork: Option<gpui::AnyElement>) -> gpui::Div {
    use gpui::{ParentElement as _, Styled as _};
    gpui::div().flex().items_center().gap(gpui::px(6.)).child(copy).children(fork)
}
