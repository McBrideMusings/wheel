//! The running background tasks of an agent (`RunningStrip.swift`, `RunningMark.swift`): a strip
//! above its composer with a row per task, a row's last lines, the full view over the transcript
//! that reads a task's output from wheeld (`task_output`), and what `/state` reports of them.
//! The words and sizes are `crate::running`.
use super::*;
use crate::running::{self, AgentTasks};
use crate::tooltip::tip;
use serde_json::{Value, json};
use wheel_chat::steps::{StepList, StepMark};
use wheel_chat::subagents::{SubagentRow, SubagentState, Subagents};
use wheel_proto::{BackgroundTask, TaskKind};

/// What an agent's tasks draw above its composer, and the room it takes.
#[derive(Default)]
pub(super) struct TaskStrip {
    pub strip: Option<gpui::Div>,
    pub height: f32,
}

/// What an agent's tasks draw over its conversation.
#[derive(Default)]
pub(super) struct TasksOver {
    /// The task open in place of the conversation.
    pub full: Option<gpui::Div>,
    /// The subagents' list in the pane's top corner, where the pane has room for it.
    pub corner: Option<gpui::Div>,
}

const RULE: u32 = crate::racks::LINE_HAIRLINE;
const MUTED: u32 = crate::racks::TEXT_SECONDARY;
const FAINT: u32 = crate::racks::TEXT_TERTIARY;

fn dot(tint: u32, size: f32) -> gpui::Div {
    div().flex_none().w(px(size)).h(px(size)).rounded_full().bg(rgb(tint))
}

/// The tasks the strip has a row for: a subagent is in the subagents' list when there is one.
fn strip_tasks(tasks: &[BackgroundTask], listed: bool) -> Vec<BackgroundTask> {
    tasks.iter().filter(|t| !listed || !running::is_subagent(t)).cloned().collect()
}

impl Client {
    /// `agent`'s running tasks, oldest first.
    pub fn tasks_of(&self, agent: &str) -> &[BackgroundTask] {
        self.transcripts.get(agent).and_then(|t| t.footer.as_ref()).map(|f| f.tasks.as_slice()).unwrap_or_default()
    }

    /// The task the full view shows over `agent`'s transcript.
    pub fn full_task(&self, agent: &str) -> Option<&str> {
        self.running.agents.get(agent).and_then(|s| s.full.as_deref())
    }

    /// Whether `agent`'s strip row for `task` is open to its last lines.
    pub fn task_open(&self, agent: &str, task: &str) -> bool {
        self.running.agents.get(agent).is_some_and(|s| s.expanded.contains(task))
    }

    /// A press on a strip row: it opens to its last lines, or shuts.
    pub fn toggle_task(&mut self, agent: &str, task: &str) {
        self.press(format!("task row {task}"));
        let state = self.running.agents.entry(agent.to_owned()).or_default();
        if !state.expanded.remove(task) {
            state.expanded.insert(task.to_owned());
        }
    }

    /// A press on the strip's last row: every running task gets a row, or the list folds again.
    pub fn toggle_all_tasks(&mut self, agent: &str) {
        self.press(format!("task more {agent}"));
        let state = self.running.agents.entry(agent.to_owned()).or_default();
        state.all = !state.all;
    }

    /// The expand control on a row, and a tab of the full view: the full view shows `task`.
    pub fn open_full_task(&mut self, agent: &str, task: &str) {
        self.press(format!("task full {task}"));
        self.running.agents.entry(agent.to_owned()).or_default().full = Some(task.to_owned());
        self.sync_tasks();
    }

    /// Close: the full view shuts. False when none was open.
    pub fn close_full_task(&mut self, agent: &str) -> bool {
        self.press(format!("task close {agent}"));
        self.running.agents.get_mut(agent).and_then(|s| s.full.take()).is_some()
    }

    /// Show in Transcript: the transcript scrolls to the call that started the task and the full
    /// view shuts.
    pub fn reveal_task_call(&mut self, agent: &str, task: &str) {
        self.press(format!("task reveal {task}"));
        let Some(call) = self.tasks_of(agent).iter().find(|t| t.id == task).and_then(|t| t.call.clone()) else { return };
        if let Some(row) = self.transcripts.get(agent).and_then(|t| t.rows.iter().position(|r| matches!(&r.kind, Kind::Tool { id, .. } if *id == call))) {
            self.log(format!("transcript {agent}: shows call {call}"));
            self.reveal(agent, row);
        }
        if let Some(state) = self.running.agents.get_mut(agent) {
            state.full = None;
        }
    }

    /// Keep each agent's open rows, full view and output to the tasks that still run, and ask for
    /// the output of the task the full view shows when it has grown since the last ask.
    pub(super) fn sync_tasks(&mut self) {
        let agents: Vec<String> = self.running.agents.keys().cloned().collect();
        for agent in agents {
            let tasks = self.tasks_of(&agent).to_vec();
            let link_up = self.link == Link::Up;
            let ask = self.running.agents.get_mut(&agent).and_then(|state| {
                state.keep_only(&tasks);
                let shown = state.full.clone()?;
                let task = tasks.iter().find(|t| t.id == shown)?;
                if state.asked_at.get(&shown) == Some(&task.output_bytes) || !link_up {
                    return None;
                }
                state.asked_at.insert(shown.clone(), task.output_bytes);
                Some(shown)
            });
            if let Some(shown) = ask {
                let req = self.next_req;
                self.next_req += 1;
                self.running.asks.insert(req, (agent.clone(), shown.clone()));
                self.log(format!("task output ask {agent} {shown} req {req}"));
                self.send(&ClientMsg::TaskOutput { req: Some(req), agent, task: shown });
            }
        }
    }

    /// wheeld's `task_output` reply.
    pub(super) fn on_running_message(&mut self, message: &ServerMsg) -> bool {
        let ServerMsg::TaskOutput { req, text, truncated } = message else { return false };
        // A reply for a task that ended meanwhile is not kept.
        if let Some((agent, task)) = self.running.asks.get(req).cloned() {
            self.log(format!("task output {agent} {task}: {} bytes, truncated {truncated}", text.len()));
        }
        self.running.read(*req, text, *truncated)
    }

    /// wheeld refused a `task_output` ask.
    pub(super) fn running_refused(&mut self, req: u64, message: &str) {
        if let Some((agent, task)) = self.running.asks.remove(&req) {
            self.log(format!("task output {agent} {task} refused: {message}"));
        }
    }

    /// The footer as `/state` reports it (`DebugServer.swift`): the status line's count, each
    /// task with what its row shows, the task the full view is on, and the transcript rows
    /// carrying a running mark.
    pub fn running_json(&self, agent: &str) -> Value {
        let Some(footer) = self.transcripts.get(agent).and_then(|t| t.footer.as_ref()) else { return Value::Null };
        let now = settings::now_ms();
        let none = AgentTasks::default();
        let state = self.running.agents.get(agent).unwrap_or(&none);
        let tasks: Vec<Value> = footer.tasks.iter().map(|task| json!({
            "id": task.id, "kind": match task.kind { TaskKind::Shell => "shell", TaskKind::Agent => "agent" }, "name": task.name, "command": task.command, "call": task.call,
            "started_ms": task.started_ms, "elapsed": running::clock(running::elapsed_secs(task, now)), "latest": running::latest(task), "tail": task.tail,
            "output_bytes": task.output_bytes, "quiet_secs": running::quiet_secs(task, now), "output_error": task.output_error,
            "summary": task.summary, "progress": running::progress(task).map(|(done, total)| json!({"done": done, "total": total})),
            "percent": task.percent,
            "progress_bar_drawn": self.control_bounds(agent, &format!("task-progress:{}", task.id)).is_some(),
            "expanded": state.expanded.contains(&task.id), "output_read_bytes": state.outputs.get(&task.id).map(|(text, _)| text.len()),
            "output_read": state.outputs.get(&task.id).map(|(text, _)| text),
            "detail": state.expanded.contains(&task.id).then(|| running::detail_lines(task, now)),
            "strip_row_drawn": self.control_bounds(agent, &format!("task-row:{}", task.id)).is_some(),
        })).collect();
        let marks: Vec<Value> = self.transcripts.get(agent).map(|t| t.rows.iter().enumerate().filter_map(|(ix, row)| {
            let Kind::Tool { id, .. } = &row.kind else { return None };
            running::marked(&footer.tasks, id).map(|task| json!({"row": ix, "call": id, "task": task.id, "text": running::mark_text(task, now)}))
        }).collect()).unwrap_or_default();
        let list = self.subagents_of(agent);
        let listed = list.is_some();
        let subagents = list.map(|list| json!({"current": list.current, "state": format!("{:?}", list.state).to_lowercase(), "count": list.count, "open": state.subagents,
            "drawn": if self.control_bounds(agent, "subagents:corner").is_some() { "corner" } else if self.control_bounds(agent, "subagents:line").is_some() { "line" } else { "none" },
            "rows": list.rows.iter().map(|r| json!({"id": r.id, "name": r.name, "state": format!("{:?}", r.state).to_lowercase(), "time": r.time})).collect::<Vec<_>>()}));
        let steps = self.steps_of(agent).map(|(list, open)| json!({"count": list.count, "finished": list.finished, "open": open,
            "at": self.control_bounds(agent, "steps:line").map(|(x, y, w, h)| [x + w / 2., y + h / 2.]),
            "rows": wheel_chat::steps::step_rows(&list, open).iter().enumerate().map(|(i, r)| json!({"text": r.text, "mark": format!("{:?}", r.mark).to_lowercase(),
                "drawn": self.control_bounds(agent, &format!("step:{i}")).is_some()})).collect::<Vec<_>>()}));
        json!({"steps": steps, "subagents": subagents, "more": running::more_text(&strip_tasks(&footer.tasks, listed), state.all), "all_rows": state.all, "more_drawn": self.control_bounds(agent, "task-more").is_some(),
            "background_text": crate::footer::background_text(footer), "branch": footer.branch, "tasks": tasks, "full_task": state.full, "marks": marks, "ticking": self.task_clock.is_some(),
            "full_view_drawn": state.full.as_ref().is_some_and(|task| self.control_bounds(agent, &format!("task-close:{task}")).is_some())})
    }

    /// The strip, its room and the full view for `agent`'s pane.
    /// Subagents list in the corner when `corner` says there is room, else on a line of their own in the strip.
    pub(super) fn task_strip(&self, pane: &str, agent: Option<&str>, corner: bool, cx: &mut Context<Self>) -> TaskStrip {
        let Some(agent) = agent else { return TaskStrip::default() };
        let tasks = self.tasks_of(agent);
        let subagents = self.subagents_of(agent);
        let steps = self.steps_of(agent);
        if tasks.is_empty() && subagents.is_none() && steps.is_none() {
            return TaskStrip::default();
        }
        let none = AgentTasks::default();
        let state = self.running.agents.get(agent).unwrap_or(&none);
        let others = strip_tasks(tasks, subagents.is_some());
        let mut height = running::strip_height(&others, &state.expanded, state.all);
        let steps_h = steps.as_ref().map_or(0., |(list, open)| running::steps_height(list, *open));
        let mut strip = div().flex_none().flex().flex_col().children(steps.map(|(list, open)| self.step_box(agent, &list, open, cx))).when(!others.is_empty(), |d| d.child(self.strip(pane, agent, &others, state, height, cx)));
        height += steps_h;
        if let Some(list) = subagents.filter(|_| !corner) {
            height += running::subagents_height(&list, state.subagents);
            strip = strip.child(self.subagent_line(agent, &list, tasks, state.subagents, cx));
        }
        TaskStrip { strip: Some(strip), height }
    }

    /// The parts of `agent`'s tasks that lie over its conversation; `corner` when the pane has room for the subagents' list.
    pub(super) fn tasks_over(&self, agent: Option<&str>, corner: bool, cx: &mut Context<Self>) -> TasksOver {
        let Some(agent) = agent else { return TasksOver::default() };
        let tasks = self.tasks_of(agent);
        let none = AgentTasks::default();
        let state = self.running.agents.get(agent).unwrap_or(&none);
        TasksOver {
            full: state.full.as_ref().and_then(|id| tasks.iter().find(|t| &t.id == id)).map(|task| self.full_view(agent, task, tasks, state, cx)),
            corner: self.subagents_of(agent).filter(|_| corner).map(|list| self.subagent_corner(agent, &list, tasks, cx)),
        }
    }

    pub(super) fn subagents_of(&self, agent: &str) -> Option<Subagents> {
        let transcript = self.transcripts.get(agent)?;
        let footer = transcript.footer.as_ref()?;
        running::subagents(&footer.tasks, &footer.finished, running::asked_ms(transcript), settings::now_ms())
    }

    /// A press on the subagents' line: a row each shows under it, or the line alone.
    pub fn toggle_subagents(&mut self, agent: &str) {
        self.press(format!("subagents {agent}"));
        let state = self.running.agents.entry(agent.to_owned()).or_default();
        state.subagents = !state.subagents;
    }

    /// The steps `agent` lists for its work, and whether they are open to all of them.
    fn steps_of(&self, agent: &str) -> Option<(StepList, bool)> {
        let transcript = self.transcripts.get(agent)?;
        let list = running::steps(&transcript.footer.as_ref()?.steps, transcript.busy())?;
        let open = self.running.agents.get(agent).and_then(|s| s.steps.as_ref()) == Some(&list.key);
        Some((list, open))
    }

    /// Open the step list to every step, or fold it.
    pub fn toggle_steps(&mut self, agent: &str) {
        let Some((list, open)) = self.steps_of(agent) else { return };
        self.press(format!("steps {agent}"));
        self.log(format!("steps {agent}: {} {}", if open { "folded" } else { "opened" }, list.count));
        self.running.agents.entry(agent.to_owned()).or_default().steps = (!open).then_some(list.key);
    }

    fn step_mark(&self, mark: StepMark) -> gpui::Div {
        let slate = wheel_gpui_core::design::DARK;
        let icon = |name, color| self.symbol(name, 12., color).map_or_else(|| div().into_any_element(), IntoElement::into_any_element);
        let mark = match mark {
            StepMark::Done => icon("check", slate.ok),
            StepMark::Working => crate::status::arc(slate.accent).into_any_element(),
            StepMark::Paused => icon("circle", slate.accent),
            StepMark::Waiting => icon("circle", slate.text_3),
        };
        div().flex_none().size(px(14.)).flex().items_center().justify_center().child(mark)
    }

    /// The steps above the composer: how many are done, the one the agent is on and the next; a
    /// press opens them all. A finished list is its last step alone.
    fn step_box(&self, agent: &str, list: &StepList, open: bool, cx: &mut Context<Self>) -> gpui::Div {
        let slate = wheel_gpui_core::design::DARK;
        let a = agent.to_owned();
        let head = div().id(gpui::ElementId::Name(format!("steps-{agent}").into())).relative().flex_none().h(px(running::ROW)).flex().items_center().gap_2().cursor_pointer().text_xs()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.toggle_steps(&a);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(self.step_mark(list.mark))
            .children(list.finished.clone().map(|last| div().min_w_0().truncate().text_color(rgb(slate.text)).child(last)))
            .child(div().flex_none().text_color(rgb(slate.text_2)).child(if list.finished.is_some() { format!("\u{b7} {}", list.count) } else { list.count.clone() }))
            .child(div().flex_1())
            .children(self.symbol(if open { "chevron-down" } else { "chevron-up" }, 12., slate.text_2))
            .child(recorded(agent, "steps:line", &self.controls));
        let rows = wheel_chat::steps::step_rows(list, open);
        let shown = rows.len().min(running::STEPS_SHOWN) as f32 * running::ROW;
        div().flex_none().flex().flex_col().mt_1().px_2().rounded_md().border_1().border_color(rgb(slate.line)).bg(rgb(slate.surface)).overflow_hidden()
            .child(head)
            .child(div().id(gpui::ElementId::Name(format!("steps-rows-{agent}").into())).flex_none().h(px(shown)).flex().flex_col().overflow_y_scroll()
                .children(rows.into_iter().enumerate().map(|(i, row)| {
                    let color = match row.mark {
                        StepMark::Working | StepMark::Paused => slate.text,
                        StepMark::Done => slate.text_2,
                        StepMark::Waiting => slate.text_3,
                    };
                    div().id(gpui::ElementId::Name(format!("step-{agent}-{i}").into())).relative().flex_none().h(px(running::ROW)).flex().items_center().gap_2().text_xs()
                        .tooltip(tip(&row.text))
                        .child(self.step_mark(row.mark))
                        .child(div().flex_1().min_w_0().truncate().text_color(rgb(color)).child(row.text))
                        .child(recorded(agent, &format!("step:{i}"), &self.controls))
                })))
    }

    fn subagent_mark(&self, state: SubagentState) -> gpui::Div {
        let slate = wheel_gpui_core::design::DARK;
        let mark = match state {
            SubagentState::Working => crate::status::arc(slate.accent).into_any_element(),
            SubagentState::Done => self.symbol("check", 12., slate.ok).map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
            SubagentState::Failed => self.symbol("x", 12., slate.danger).map_or_else(|| div().into_any_element(), IntoElement::into_any_element),
        };
        div().flex_none().size(px(14.)).flex().items_center().justify_center().child(mark)
    }

    /// One subagent: its state, what it does and its time; a press on one still working opens its full view.
    fn subagent_row(&self, agent: &str, row: &SubagentRow, tasks: &[BackgroundTask], cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let slate = wheel_gpui_core::design::DARK;
        let live = tasks.iter().any(|t| t.id == row.id);
        let (a, id) = (agent.to_owned(), row.id.clone());
        div().id(gpui::ElementId::Name(format!("subagent-{agent}-{}", row.id).into())).relative().flex_none().h(px(running::ROW)).flex().items_center().gap_2().text_xs()
            .tooltip(tip(&row.name))
            .when(live, |d| d.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.open_full_task(&a, &id);
                cx.stop_propagation();
                cx.notify();
            })))
            .child(self.subagent_mark(row.state))
            .child(div().flex_1().min_w_0().truncate().text_color(rgb(if live { slate.text } else { slate.text_2 })).child(row.name.clone()))
            .child(div().flex_none().text_color(rgb(slate.text_2)).child(row.time.clone()))
            .child(recorded(agent, &format!("subagent:{}", row.id), &self.controls))
    }

    /// The subagents in the top corner of a wide pane.
    fn subagent_corner(&self, agent: &str, list: &Subagents, tasks: &[BackgroundTask], cx: &mut Context<Self>) -> gpui::Div {
        let slate = wheel_gpui_core::design::DARK;
        div().absolute().top(px(running::CORNER_TOP)).right(px(running::CORNER_GAP)).w(px(running::CORNER)).flex().flex_col()
            .px(px(12.)).py(px(4.)).rounded(px(10.)).border_1().border_color(rgb(slate.line)).bg(rgb(slate.surface))
            .child(div().flex_none().h(px(running::ROW)).flex().items_center().text_xs().font_weight(FontWeight::MEDIUM).text_color(rgb(slate.text_2)).child("Subagents"))
            .children(list.rows.iter().map(|row| self.subagent_row(agent, row, tasks, cx)))
            .child(recorded(agent, "subagents:corner", &self.controls))
    }

    /// The subagents above the composer of a narrower pane: a line that opens to a row each.
    fn subagent_line(&self, agent: &str, list: &Subagents, tasks: &[BackgroundTask], open: bool, cx: &mut Context<Self>) -> gpui::Div {
        let slate = wheel_gpui_core::design::DARK;
        let a = agent.to_owned();
        let line = div().id(gpui::ElementId::Name(format!("subagents-{agent}").into())).relative().flex_none().h(px(running::ROW)).flex().items_center().gap_2().cursor_pointer().text_xs()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.toggle_subagents(&a);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(self.subagent_mark(list.state))
            .child(div().min_w_0().truncate().text_color(rgb(slate.text)).child(list.current.clone()))
            .child(div().flex_none().text_color(rgb(slate.text_2)).child(format!("\u{b7} {}", list.count)))
            .child(div().flex_1())
            .children(self.symbol(if open { "chevron-down" } else { "chevron-up" }, 12., slate.text_2))
            .child(recorded(agent, "subagents:line", &self.controls));
        div().flex_none().flex().flex_col().mt_1().px_2().rounded_md().border_1().border_color(rgb(slate.line)).bg(rgb(slate.surface)).overflow_hidden()
            .child(line)
            .when(open, |d| d.children(list.rows.iter().map(|row| self.subagent_row(agent, row, tasks, cx))))
    }

    fn strip(&self, pane: &str, agent: &str, tasks: &[BackgroundTask], state: &AgentTasks, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let now = settings::now_ms();
        let mut rows = div().flex_none().flex().flex_col().mt_1().h(px(height - 4.)).rounded_md().border_1().border_color(rgb(RULE)).bg(rgb(crate::racks::SURFACE_CODE)).overflow_hidden();
        for (i, task) in running::rows_shown(tasks, state.all).iter().enumerate() {
            if i > 0 {
                rows = rows.child(div().flex_none().h(px(1.)).bg(rgb(RULE)));
            }
            let open = state.expanded.contains(&task.id);
            let quiet = running::quiet_secs(task, now).is_some();
            let (id, a) = (task.id.clone(), agent.to_owned());
            let (full_id, full_agent) = (task.id.clone(), agent.to_owned());
            let header = div().id(gpui::ElementId::Name(format!("task-row-{pane}-{}", task.id).into())).relative().flex_none().h(px(running::ROW)).px_2()
                .flex().items_center().gap_2().cursor_pointer().text_xs()
                .tooltip(tip(task.command.as_deref().unwrap_or(&task.name)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.toggle_task(&a, &id);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(dot(if quiet { crate::racks::NEEDS_YOU } else { crate::racks::DONE }, 6.))
                .child(div().flex_none().max_w(px(220.)).truncate().font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(task.name.clone()))
                .child(div().flex_1().min_w_0().truncate().font_family("Menlo").text_color(rgb(if quiet { crate::racks::NEEDS_YOU } else { MUTED })).child(running::row_text(task, now, open)))
                .when_some(running::progress(task), |d, (done, total)| d.child(progress_bar(done, total).child(recorded(agent, &format!("task-progress:{}", task.id), &self.controls))))
                // A workflow's bar counts its agents; any other task's is the percentage it printed.
                .when_some(task.percent.filter(|_| running::progress(task).is_none()), |d, percent| d
                    .child(progress_bar(percent.into(), 100).child(recorded(agent, &format!("task-progress:{}", task.id), &self.controls)))
                    .child(div().flex_none().w(px(30.)).flex().justify_end().text_color(rgb(MUTED)).child(format!("{percent}%"))))
                .child(div().flex_none().w(px(52.)).flex().justify_end().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(running::clock(running::elapsed_secs(task, now))))
                .child(div().id(gpui::ElementId::Name(format!("task-full-{pane}-{}", task.id).into())).relative().flex_none().cursor_pointer().text_color(rgb(MUTED))
                    .tooltip(tip("Show this task's whole output over the transcript"))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.open_full_task(&full_agent, &full_id);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child("\u{2922}")
                    .child(recorded(agent, &format!("task-full:{}", task.id), &self.controls)))
                .child(recorded(agent, &format!("task-row:{}", task.id), &self.controls));
            let mut row = div().flex_none().flex().flex_col().child(header);
            if open {
                let lines = running::detail_lines(task, now);
                let lines_box = div().flex_none().h(px(8. + running::LINE * lines.len() as f32)).px(px(7.)).py(px(4.)).rounded(px(5.)).bg(rgb(crate::racks::SURFACE_CONTROL)).overflow_hidden()
                    .flex().flex_col().text_xs().font_family("Menlo").text_color(rgb(crate::racks::TEXT_PRIMARY))
                    .children(lines.into_iter().map(|l| div().flex_none().h(px(running::LINE)).truncate().child(if l.is_empty() { " ".to_owned() } else { l })));
                row = row.child(div().flex_none().h(px(running::detail_height(running::detail_lines(task, now).len()))).pt(px(4.)).px(px(22.)).flex().flex_col().gap(px(4.))
                    .child(lines_box)
                    .child(div().flex_none().h(px(running::LINE)).truncate().text_xs().text_color(rgb(FAINT)).child(running::facts(task, now))));
            }
            rows = rows.child(row);
        }
        if let Some(label) = running::more_text(tasks, state.all) {
            let a = agent.to_owned();
            let chevron = if state.all { "chevron.down" } else { "chevron.up" };
            rows = rows.child(div().flex_none().h(px(1.)).bg(rgb(RULE))).child(
                div().id(gpui::ElementId::Name(format!("task-more-{pane}").into())).relative().flex_none().h(px(running::ROW))
                    .flex().items_center().justify_center().gap_1().cursor_pointer().text_xs().text_color(rgb(crate::racks::ACCENT))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.toggle_all_tasks(&a);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(label)
                    .children(self.symbol(chevron, 10., crate::racks::ACCENT))
                    .child(recorded(agent, "task-more", &self.controls)));
        }
        rows
    }

    /// The full view of `task` over the transcript: its header, a tab per task, the command or
    /// brief, the recent output following its end, and the task's facts.
    fn full_view(&self, agent: &str, task: &BackgroundTask, tasks: &[BackgroundTask], state: &AgentTasks, cx: &mut Context<Self>) -> gpui::Div {
        let now = settings::now_ms();
        let quiet = running::quiet_secs(task, now).is_some();
        let read = state.outputs.get(&task.id);
        let lines = running::full_lines(task, read, now);
        let button = |label: &'static str, id: String, enabled: bool, run: Box<dyn Fn(&mut Client)>, cx: &mut Context<Self>| {
            let el = div().id(gpui::ElementId::Name(format!("{id}-{agent}").into())).relative().flex_none().px_2().py(px(2.)).rounded_sm().text_xs()
                .bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(if enabled { crate::racks::TEXT_PRIMARY } else { FAINT }))
                .child(label).child(recorded(agent, &id, &self.controls));
            if enabled {
                el.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    run(this);
                    cx.stop_propagation();
                    cx.notify();
                }))
            } else {
                el
            }
        };
        let (a, id) = (agent.to_owned(), task.id.clone());
        let reveal = button("Show in Transcript", format!("task-reveal:{}", task.id), task.call.is_some(), Box::new(move |this| this.reveal_task_call(&a, &id)), cx);
        let a = agent.to_owned();
        let close = button("Close", format!("task-close:{}", task.id), true, Box::new(move |this| {
            this.close_full_task(&a);
        }), cx);
        let header = div().flex_none().h(px(36.)).px_3().flex().items_center().gap_2()
            .child(dot(if quiet { crate::racks::NEEDS_YOU } else { crate::racks::DONE }, 7.))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_color(rgb(crate::racks::TEXT_PRIMARY)).child(task.name.clone()))
            .child(div().flex_none().w(px(60.)).flex().justify_end().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(running::clock(running::elapsed_secs(task, now))))
            .child(reveal).child(close);
        let rule = || div().flex_none().h(px(1.)).bg(rgb(RULE));
        let mut view = div().size_full().flex().flex_col().overflow_hidden().bg(rgb(crate::racks::SURFACE_CODE)).border_1().border_color(rgb(RULE)).rounded_md().child(header).child(rule());
        if tasks.len() > 1 {
            let mut tabs = div().flex_none().h(px(28.)).px_3().flex().items_center().gap_1().text_xs();
            for other in tasks {
                let (a, id) = (agent.to_owned(), other.id.clone());
                let shown = other.id == task.id;
                tabs = tabs.child(div().id(gpui::ElementId::Name(format!("task-tab-{agent}-{}", other.id).into())).relative().flex_none().px_2().py(px(2.)).rounded_sm().cursor_pointer()
                    .bg(rgb(if shown { crate::racks::SURFACE_RAISED } else { crate::racks::SURFACE_CONTROL })).text_color(rgb(if shown { crate::racks::TEXT_PRIMARY } else { MUTED }))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.open_full_task(&a, &id);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .child(format!("{}  {}", other.name, running::clock(running::elapsed_secs(other, now))))
                    .child(recorded(agent, &format!("task-tab:{}", other.id), &self.controls)));
            }
            view = view.child(tabs).child(rule());
        }
        if let Some(command) = &task.command {
            let first = command.lines().next().unwrap_or_default();
            view = view.child(div().flex_none().h(px(24.)).px_3().flex().items_center().text_xs().font_family("Menlo").text_color(rgb(MUTED))
                .child(div().flex_1().min_w_0().truncate().child(if task.kind == TaskKind::Shell { format!("$ {first}") } else { first.to_owned() }))).child(rule());
        }
        let mut output = div().flex_1().min_h_0().px_3().py_2().flex().flex_col().justify_end().overflow_hidden().text_xs().font_family("Menlo").text_color(rgb(crate::racks::TEXT_PRIMARY));
        if read.is_some_and(|(_, truncated)| *truncated) {
            output = output.child(div().flex_none().h(px(running::LINE)).text_color(rgb(FAINT)).child("Earlier output left out: this shows the last 256 KB."));
        }
        output = output.children(lines.into_iter().map(|l| div().flex_none().h(px(running::LINE)).truncate().child(if l.is_empty() { " ".to_owned() } else { l })));
        view.child(output).child(rule())
            // The text is its own min_w_0 child: a flex row's text keeps its full width and clips instead of ending in "…".
            .child(div().flex_none().h(px(24.)).px_3().flex().items_center().text_xs().text_color(rgb(FAINT))
                .child(div().flex_1().min_w_0().truncate().child(format!("{} \u{b7} following the end", running::facts(task, now)))))
    }
}

/// A share of a task done, filled along a fixed-width track.
fn progress_bar(done: usize, total: usize) -> gpui::Div {
    const WIDTH: f32 = 56.;
    let fill = if total == 0 { 0. } else { WIDTH * done.min(total) as f32 / total as f32 };
    div().relative().flex_none().w(px(WIDTH)).h(px(4.)).rounded_full().bg(rgb(crate::racks::SURFACE_RAISED))
        .child(div().absolute().left_0().top_0().h_full().w(px(fill)).rounded_full().bg(rgb(crate::racks::ACCENT)))
}
