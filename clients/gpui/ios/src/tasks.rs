//! The line under an agent's conversation and its background tasks sheet, as
//! `apple/iOS/Sources/AgentPane.swift`'s `StatusLine` and `TasksSheet.swift` draw them
//! (HANDOFF.md §4.7, R10, §4.9): "Waiting on you" while a request waits, "N running tasks" that
//! opens the sheet; Running rows with a stop button, a live timer and the latest output line;
//! Finished rows with how each ended, opening to its detail. The words are
//! `wheel_gpui_core::running`.
use crate::{
    app::Phone,
    sheet::{Detent, Page, Sheet, section},
};
use gpui::{Context, FontWeight, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, div, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::{racks, running};
use wheel_proto::{BackgroundTask, ClientMsg, TaskKind, TaskStatus};

/// The status line's height, its dots and the gap between them.
pub const STATUS_LINE: f32 = 30.;
const DOT: f32 = 5.;
const DOT_GAP: f32 = 4.;
/// A task row's corner radius, sides and inner padding; the stop button's ring and its square.
const ROW_RADIUS: f32 = 22.;
const LIST_SIDE: f32 = 16.;
const CARD_PADDING: f32 = 14.;
const STOP: f32 = 36.;
const STOP_SQUARE: f32 = 10.;
const GLYPH: f32 = 20.;

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Phone {
    /// The line under chat `key`'s conversation, or None when no request waits and no task runs.
    pub(crate) fn status_line(&self, key: &str, waiting: bool, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let chat = self.chats.get(key)?;
        let running = chat.transcript.footer.as_ref().map_or(0, |f| f.tasks.len());
        if !waiting && running == 0 {
            return None;
        }
        let (lead, tasks) = running::status_words(waiting, running);
        let k = key.to_owned();
        Some(
            div()
                .flex_none()
                .h(px(STATUS_LINE))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(16.))
                .when(waiting, |d| {
                    d.child(div().flex().gap(px(DOT_GAP)).child(div().size(px(DOT)).rounded_full().bg(rgb(racks::NEEDS_YOU))).child(div().size(px(DOT)).rounded_full().bg(rgb(racks::NEEDS_YOU)).opacity(0.5)))
                        .child(div().text_color(rgb(racks::NEEDS_YOU)).child(lead))
                })
                .when(waiting && tasks.is_some(), |d| d.child(div().text_color(rgb(racks::TEXT_TERTIARY)).child("\u{b7}")))
                .children(tasks.map(|words| {
                    div()
                        .id("running-tasks")
                        .h(px(44.))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .text_color(rgb(racks::ACCENT))
                        .child(words)
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                this.open_sheet(Sheet::Tasks { key: k.clone(), detail: None }, cx);
                                cx.notify();
                            }),
                        )
                })),
        )
    }

    fn person(&self) -> Option<gpui::AnyElement> {
        wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, "person.crop.circle", 14., racks::TEXT_SECONDARY)
    }

    /// Chat `key`'s tasks sheet: its running and finished tasks, or finished task `detail`.
    pub(crate) fn tasks_sheet(&self, key: &str, detail: Option<&str>, cx: &mut Context<Self>) -> Option<Page> {
        let chat = self.chats.get(key)?;
        let footer = chat.transcript.footer.clone().unwrap_or_default();
        if let Some(task) = detail.and_then(|id| footer.finished.iter().find(|t| t.id == id)) {
            let title = if task.name.is_empty() { task.id.clone() } else { task.name.clone() };
            return Some((title, true, Detent::Large, task_detail(task).into_any_element()));
        }
        let now = now_ms();
        let can_stop = footer.stops_tasks && self.remotes.get(chat.server).is_some_and(|r| r.offer.as_ref().is_some_and(|o| o.has("task_stop")));
        let mut body = div().flex().flex_col().pb(px(14.));
        if !footer.tasks.is_empty() {
            body = body.child(section("Running", footer.tasks.len()));
            for task in &footer.tasks {
                let stop = can_stop.then(|| {
                    let (server, agent, id) = (chat.server, chat.agent.clone(), task.id.clone());
                    div()
                        .id(gpui::ElementId::Name(format!("stop-task-{}", task.id).into()))
                        .tooltip(wheel_plugin_view::tooltip::tip(&format!("Stop {}", task.name)))
                        .flex_none()
                        .size(px(44.))
                        .mt(px(-4.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .child(div().size(px(STOP)).rounded_full().border_2().border_color(rgb(racks::TEXT_CODE)).flex().items_center().justify_center().child(div().size(px(STOP_SQUARE)).rounded(px(2.)).bg(rgb(racks::TEXT_CODE))))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                log::info!("wheel-ios: stop task {id} of {agent}");
                                if let Some(remote) = this.remotes.get(server) {
                                    remote.send(&ClientMsg::TaskStop { req: None, agent: agent.clone(), task: id.clone() });
                                }
                            }),
                        )
                });
                let facts = format!("{} \u{b7} {}", running::clock(running::elapsed_secs(task, now)), running::latest(task));
                body = body.child(task_card(task, self.person(), div().text_color(rgb(racks::ACCENT)).truncate().child(facts), stop.map(|s| s.into_any_element())));
            }
        }
        if !footer.finished.is_empty() {
            body = body.child(section("Finished", footer.finished.len()));
            for task in &footer.finished {
                let tone = if task.end.as_ref().is_some_and(|e| e.status == TaskStatus::Failed) { racks::STOPPED } else { racks::TEXT_SECONDARY };
                let chevron = wheel_plugin_view::symbols::symbol(&self.symbols, crate::symbols::symbol, "chevron.right", 14., racks::TEXT_TERTIARY);
                let (k, id) = (key.to_owned(), task.id.clone());
                let row = div()
                    .id(gpui::ElementId::Name(format!("finished-task-{}", task.id).into()))
                    .cursor_pointer()
                    .child(task_card(task, self.person(), div().text_color(rgb(tone)).truncate().child(running::ending(task)), chevron))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.sheet = Some(Sheet::Tasks { key: k.clone(), detail: Some(id.clone()) });
                            cx.notify();
                        }),
                    );
                body = body.child(row);
            }
        }
        if footer.tasks.is_empty() && footer.finished.is_empty() {
            body = body.child(div().pt(px(14.)).flex().justify_center().text_size(px(16.)).text_color(rgb(racks::TEXT_SECONDARY)).child("No background tasks"));
        }
        Some(("Background tasks".into(), false, Detent::Medium, body.into_any_element()))
    }
}

/// A task's card: the glyph, the name over its kind and `facts`, and `trailing` at its end.
/// A subagent's glyph is `person`, the `person.crop.circle` symbol.
fn task_card(task: &BackgroundTask, person: Option<gpui::AnyElement>, facts: gpui::Div, trailing: Option<gpui::AnyElement>) -> gpui::Div {
    let shell = task.kind == TaskKind::Shell;
    let name = if task.name.is_empty() { task.command.clone().unwrap_or_else(|| task.id.clone()) } else { task.name.clone() };
    div().px(px(LIST_SIDE)).pb(px(10.)).child(
        div()
            .flex()
            .items_start()
            .gap(px(12.))
            .pt(px(CARD_PADDING))
            .pb(px(CARD_PADDING))
            .pl(px(LIST_SIDE))
            .pr(px(CARD_PADDING))
            .rounded(px(ROW_RADIUS))
            .bg(rgb(racks::SURFACE_CARD))
            .child(div().flex_none().w(px(GLYPH)).pt(px(2.)).text_color(rgb(racks::TEXT_SECONDARY)).map(|d| if shell { d.font_family("Menlo").text_size(px(13.)).child(">_") } else { d.children(person) }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(16.)).text_color(rgb(racks::TEXT_PRIMARY)).line_clamp(2).child(name))
                    .child(div().flex().gap(px(8.)).text_size(px(13.)).child(div().flex_none().text_color(rgb(racks::TEXT_CODE)).child(if shell { "Shell" } else { "Agent" })).child(facts.min_w_0())),
            )
            .children(trailing),
    )
}

/// A finished task opened from its row: how it ended, when, and what it ran and printed last.
fn task_detail(task: &BackgroundTask) -> gpui::Div {
    let failed = task.end.as_ref().is_some_and(|e| e.status == TaskStatus::Failed);
    let ended = task.end.as_ref().map_or(task.started_ms, |e| e.ended_ms);
    let block = |text: String, size: f32| div().p(px(12.)).rounded(px(12.)).bg(rgb(racks::SURFACE_CODE)).font_family("Menlo").text_size(px(size)).text_color(rgb(racks::TEXT_CODE)).child(text);
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(LIST_SIDE))
        .child(div().text_size(px(16.)).text_color(rgb(if failed { racks::STOPPED } else { racks::TEXT_SECONDARY })).child(running::ending(task)))
        .child(div().text_size(px(13.)).text_color(rgb(racks::TEXT_SECONDARY)).child(running::facts(task, ended)))
        .children(task.command.clone().map(|c| block(c, 13.)))
        .when(!task.tail.is_empty(), |d| d.child(block(task.tail.join("\n"), 12.).font_weight(FontWeight::NORMAL)))
}
