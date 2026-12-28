//! The words and sizes of the strip of running background tasks above an agent's composer, its
//! full view over the transcript, and the `● running m:ss` mark on a call's transcript row, as
//! the Swift client writes them (`apple/WheelUI/Sources/WheelUI/RunningStrip.swift`,
//! `RunningMark.swift`, `apple/WheelKit/Sources/WheelKit/AgentFooter.swift`'s `RunningTask`).
//! The tasks come from the footer (`AgentFooter::tasks`); `task_output` reads a shell's output.
use std::collections::{HashMap, HashSet};
use wheel_chat::steps::{StepEntry, StepList};
use wheel_chat::subagents::{SubagentTask, Subagents};
use wheel_proto::{BackgroundTask, StepState, TaskKind, TaskStatus, TaskStep};

/// Output older than this with the task still running reads as quiet.
pub const QUIET_AFTER_MS: u64 = 5 * 60 * 1000;

/// What the client holds about each agent's tasks beyond the footer: which strip rows are open,
/// which task the full view shows, the output read for each, and the reads in flight.
#[derive(Default)]
pub struct Running {
    pub agents: HashMap<String, AgentTasks>,
    /// The `task_output` requests in flight: which agent's task each reply belongs to.
    pub asks: HashMap<u64, (String, String)>,
}

#[derive(Default, Clone)]
pub struct AgentTasks {
    pub expanded: HashSet<String>,
    /// The strip shows every running task, not only the first `task_row_limit`.
    pub all: bool,
    pub full: Option<String>,
    /// The subagents' line above the composer is open to a row each.
    pub subagents: bool,
    /// The key of the step list the person opened to every step.
    pub steps: Option<String>,
    /// The output last read for each task, and whether earlier output was left out.
    pub outputs: HashMap<String, (String, bool)>,
    /// The `output_bytes` each task had when its output was last asked for.
    pub asked_at: HashMap<String, u64>,
}

impl AgentTasks {
    /// A task that ended takes its open row, full view and output with it.
    pub fn keep_only(&mut self, tasks: &[BackgroundTask]) {
        let running: HashSet<&str> = tasks.iter().map(|t| t.id.as_str()).collect();
        self.expanded.retain(|id| running.contains(id.as_str()));
        // Once every task has a row, the list starts folded again.
        self.all &= tasks.len() > wheel_chat::task_row_limit() as usize;
        if self.full.as_deref().is_some_and(|id| !running.contains(id)) {
            self.full = None;
        }
        self.outputs.retain(|id, _| running.contains(id.as_str()));
        self.asked_at.retain(|id, _| running.contains(id.as_str()));
    }
}

impl Running {
    /// The reply to a `task_output` ask, kept when its task still runs.
    pub fn read(&mut self, req: u64, text: &str, truncated: bool) -> bool {
        let Some((agent, task)) = self.asks.remove(&req) else { return false };
        let state = self.agents.entry(agent).or_default();
        if state.asked_at.contains_key(&task) {
            state.outputs.insert(task, (text.to_owned(), truncated));
        }
        true
    }
}

/// Whether `task` is a subagent; a workflow is not, one whose phases have no agent yet included.
pub fn is_subagent(task: &BackgroundTask) -> bool {
    task.kind == TaskKind::Agent && !is_workflow(task)
}

/// The subagents of an agent whose tasks are `running` and `finished`, and whose person last
/// asked something at `asked_ms`, on wheeld's clock.
pub fn subagents(running: &[BackgroundTask], finished: &[BackgroundTask], asked_ms: Option<u64>, now: u64) -> Option<Subagents> {
    let listed = running.iter().chain(finished).filter(|t| is_subagent(t)).map(|t| SubagentTask {
        id: t.id.clone(),
        name: t.name.clone(),
        started_ms: t.started_ms,
        ended_ms: t.end.as_ref().map(|e| e.ended_ms),
        failed: t.end.as_ref().is_some_and(|e| matches!(e.status, TaskStatus::Failed | TaskStatus::Stopped)),
    });
    wheel_chat::subagents::subagents(listed.collect(), asked_ms, now)
}

/// The width of the subagents' list in the corner of a pane.
pub const CORNER: f32 = 216.;
/// Its distance from the pane's edge and from the replies.
pub const CORNER_GAP: f32 = 16.;
/// The room over that list, for the button that shows the terminal.
pub const CORNER_TOP: f32 = 34.;

/// Whether a pane `pane` wide has room for the list beside a conversation `chat` wide in its middle.
pub fn corner_fits(pane: f32, chat: f32) -> bool {
    (pane - chat) / 2. >= CORNER + 2. * CORNER_GAP
}

/// The height of the subagents above the composer: their line, and a row each while open.
pub fn subagents_height(list: &Subagents, open: bool) -> f32 {
    4. + 2. + ROW + if open { list.rows.len() as f32 * ROW } else { 0. }
}

/// The steps an agent lists for its work, whose turn runs while it is `busy`.
pub fn steps(steps: &[wheel_proto::PlanItem], busy: bool) -> Option<StepList> {
    let entries = steps.iter().map(|s| StepEntry { text: s.content.clone(), status: s.status.clone() }).collect();
    wheel_chat::steps::step_list(entries, busy)
}

/// The rows of an open list on screen before it scrolls.
pub const STEPS_SHOWN: usize = 10;

/// The height of the step list above the composer: its count, and the rows it shows under it.
pub fn steps_height(list: &StepList, open: bool) -> f32 {
    4. + 2. + (1 + wheel_chat::steps::step_rows(list, open).len().min(STEPS_SHOWN)) as f32 * ROW
}

/// Seconds the task has run at `now` (unix ms).
pub fn elapsed_secs(task: &BackgroundTask, now: u64) -> u64 {
    now.saturating_sub(task.started_ms) / 1000
}

/// `m:ss`, or `h:mm:ss` from an hour, as the strip and the transcript show a running time.
pub fn clock(seconds: u64) -> String {
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

/// Seconds since a shell's output last grew (since its start when there is none yet), when that
/// is over five minutes; none while output is recent. Subagents write no output file, so they
/// are never quiet.
pub fn quiet_secs(task: &BackgroundTask, now: u64) -> Option<u64> {
    if task.kind != TaskKind::Shell {
        return None;
    }
    let since = now.saturating_sub(task.last_output_ms.unwrap_or(task.started_ms));
    (since >= QUIET_AFTER_MS).then_some(since / 1000)
}

/// "1 tool call", "26.7k tokens": tokens in thousands with one decimal.
fn thousands(n: u64) -> String {
    format!("{:.1}k tokens", n as f64 / 1000.)
}

/// A workflow's finished agents out of all it has started or queued; none for any other task.
pub fn progress(task: &BackgroundTask) -> Option<(usize, usize)> {
    (!task.steps.is_empty()).then(|| (task.steps.iter().filter(|s| matches!(s.state, StepState::Done | StepState::Failed)).count(), task.steps.len()))
}

/// The step a workflow is on: its first running agent, as `phase: label`.
fn current_step(task: &BackgroundTask) -> Option<String> {
    task.steps.iter().find(|s| s.state == StepState::Running).map(step_name)
}

fn step_name(step: &TaskStep) -> String {
    match &step.phase {
        Some(phase) => format!("{phase}: {}", step.label),
        None => step.label.clone(),
    }
}

/// The line the strip shows beside the name: the latest output line, the agent's own status
/// line, a workflow's or subagent's progress, or why there is none.
pub fn latest(task: &BackgroundTask) -> String {
    match task.kind {
        TaskKind::Agent => {
            // A workflow's summary is the line it was started with, so its progress comes first.
            if let Some(summary) = task.summary.as_ref().filter(|_| task.steps.is_empty()) {
                return summary.clone();
            }
            let mut parts = vec![];
            if let Some((done, total)) = progress(task) {
                parts.push(format!("{done}/{total} {}", if total == 1 { "agent" } else { "agents" }));
                parts.extend(current_step(task));
            } else if let Some(n) = task.tool_uses {
                parts.push(if n == 1 { "1 tool call".to_owned() } else { format!("{n} tool calls") });
            }
            if let Some(tool) = task.last_tool.as_ref().filter(|_| task.steps.is_empty()) {
                parts.push(format!("last: {tool}"));
            }
            if let Some(tokens) = task.tokens {
                parts.push(thousands(tokens));
            }
            if parts.is_empty() { task.tail.last().cloned().unwrap_or_else(|| "started".into()) } else { parts.join(" \u{b7} ") }
        }
        TaskKind::Shell => task.output_error.clone().or_else(|| task.tail.last().cloned()).unwrap_or_else(|| "no output yet".into()),
    }
}

/// What the strip row shows beside the name: nothing while the row is open, a quiet shell's
/// silence ahead of its latest line, else the latest line.
pub fn row_text(task: &BackgroundTask, now: u64, open: bool) -> String {
    if open {
        return String::new();
    }
    match quiet_secs(task, now) {
        Some(secs) => format!("no output for {}m \u{b7} {}", secs / 60, latest(task)),
        None => latest(task),
    }
}

/// A moment as the facts line writes it, `1:19pm`, in local time.
pub fn time_of_day(ms: u64) -> String {
    let secs = (ms / 1000) as libc::time_t;
    // SAFETY: localtime_r writes only into `tm`, which outlives the call.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe { libc::localtime_r(&secs, &mut tm) };
    let hour = match tm.tm_hour % 12 { 0 => 12, h => h };
    format!("{hour}:{:02}{}", tm.tm_min, if tm.tm_hour >= 12 { "pm" } else { "am" })
}

/// `started 1:19pm · last output 2s ago · 21 bytes · /private/tmp/…/b8jhu969e.output`, with only
/// the facts the task has.
pub fn facts(task: &BackgroundTask, now: u64) -> String {
    let mut parts = vec![format!("started {}", time_of_day(task.started_ms))];
    if let Some((done, total)) = progress(task) {
        parts.push(format!("{done} of {total} agents finished"));
    }
    match (task.kind, task.last_output_ms, task.tokens) {
        (TaskKind::Agent, _, Some(tokens)) => parts.push(thousands(tokens)),
        (TaskKind::Shell, Some(last), _) => parts.push(format!("last output {} ago", wheel_chat::format_elapsed(now.saturating_sub(last) as f64 / 1000.))),
        _ => {}
    }
    if task.output_bytes > 0 {
        parts.push(crate::composer::byte_count(task.output_bytes));
    }
    if let Some(path) = &task.output_path {
        parts.push(path.clone());
    }
    parts.join(" \u{b7} ")
}

/// How a finished task ended (`TaskEnding.swift`): `Failed · exit 1` when an exit code says
/// more than its run time, else `Completed · 38s`; `Ended` for one with no end.
pub fn ending(task: &BackgroundTask) -> String {
    let Some(end) = &task.end else { return "Ended".into() };
    let word = match end.status {
        TaskStatus::Completed => "Completed",
        TaskStatus::Failed => "Failed",
        TaskStatus::Stopped => "Stopped",
        TaskStatus::Ended => "Ended",
    };
    let label = match end.exit_code.filter(|_| end.status != TaskStatus::Completed) {
        Some(code) => return format!("{word} \u{b7} exit {code}"),
        None => word.to_owned(),
    };
    if end.ended_ms <= task.started_ms || task.started_ms == 0 {
        return label;
    }
    format!("{label} \u{b7} {}", wheel_chat::format_elapsed((end.ended_ms - task.started_ms) as f64 / 1000.))
}

fn mark(state: StepState) -> char {
    match state {
        StepState::Done => '\u{2713}',
        StepState::Running => '\u{25cf}',
        StepState::Failed => '\u{2717}',
        StepState::Queued => '\u{25cb}',
    }
}

/// An agent's line: `✓` done, `●` running, `✗` failed, `○` queued, its name, model and time.
fn agent_line(step: &TaskStep, mut name: String, now: u64) -> String {
    // An unlabelled agent is named by its whole prompt, which would push its facts off the line.
    if let Some((cut, _)) = name.char_indices().nth(48) {
        name.truncate(cut);
        name.push('\u{2026}');
    }
    let mut line = format!("{} {name}", mark(step.state));
    let ran = match step.state {
        StepState::Running => step.started_ms.map(|at| now.saturating_sub(at)),
        StepState::Queued => None,
        StepState::Done | StepState::Failed => step.duration_ms,
    };
    for fact in [step.model.clone(), ran.map(|ms| clock(ms / 1000))].into_iter().flatten() {
        line = format!("{line} \u{b7} {fact}");
    }
    line
}

/// A phase's state from its agents', and what its line says about them. Until the workflow has
/// `passed` it, a phase whose agents have all ended may still start another, so it reads running.
fn phase_facts(steps: &[&TaskStep], passed: bool) -> (StepState, String) {
    if steps.iter().all(|s| s.state == StepState::Queued) {
        return (StepState::Queued, "not started".into());
    }
    let finished = steps.iter().filter(|s| matches!(s.state, StepState::Done | StepState::Failed)).count();
    let mut facts = format!("{finished} of {}", steps.len());
    if finished < steps.len() || !passed {
        return (StepState::Running, facts);
    }
    let start = steps.iter().filter_map(|s| s.started_ms).min();
    let end = steps.iter().filter_map(|s| Some(s.started_ms? + s.duration_ms?)).max();
    if let (Some(start), Some(end)) = (start, end) {
        facts = format!("{facts} \u{b7} {}", clock(end.saturating_sub(start) / 1000));
    }
    let failed = steps.iter().any(|s| s.state == StepState::Failed);
    (if failed { StepState::Failed } else { StepState::Done }, facts)
}

/// A workflow as lines: one per phase, its agents under it while it runs (under every phase with
/// `every`), then the agents that belong to none. An agent's line carries its state; a phase's none.
fn workflow_lines(task: &BackgroundTask, now: u64, every: bool) -> Vec<(Option<StepState>, String)> {
    let width = task.phases.iter().map(|p| p.chars().count()).max().unwrap_or(0);
    let mut lines = vec![];
    for (at, phase) in task.phases.iter().enumerate() {
        let steps: Vec<&TaskStep> = task.steps.iter().filter(|s| s.phase.as_ref() == Some(phase)).collect();
        let passed = task.steps.iter().any(|s| s.phase.as_ref().is_some_and(|p| task.phases[at + 1..].contains(p)));
        let (state, facts) = phase_facts(&steps, passed);
        lines.push((None, format!("{} {phase:<width$}  {facts}", mark(state))));
        if state == StepState::Running || every {
            lines.extend(steps.iter().map(|s| (Some(s.state), format!("   {}", agent_line(s, s.label.clone(), now)))));
        }
    }
    let loose = task.steps.iter().filter(|s| s.phase.as_ref().is_none_or(|p| !task.phases.contains(p)));
    lines.extend(loose.map(|s| (Some(s.state), agent_line(s, step_name(s), now))));
    lines
}

/// `lines` in `room` lines: finished agents go first, oldest first, then the last waiting ones,
/// then the last running ones, so every phase keeps its line.
fn fit(mut lines: Vec<(Option<StepState>, String)>, room: usize) -> Vec<String> {
    while lines.len() > room {
        let finished = lines.iter().position(|l| matches!(l.0, Some(StepState::Done | StepState::Failed)));
        let gone = finished
            .or_else(|| lines.iter().rposition(|l| l.0 == Some(StepState::Queued)))
            .or_else(|| lines.iter().rposition(|l| l.0.is_some()));
        let Some(gone) = gone else { break };
        lines.remove(gone);
    }
    lines.into_iter().map(|l| l.1).collect()
}

fn is_workflow(task: &BackgroundTask) -> bool {
    !task.steps.is_empty() || !task.phases.is_empty()
}

/// A row opened: a shell's last lines, a workflow's stages and agents in eight lines, a subagent's
/// brief.
pub fn detail_lines(task: &BackgroundTask, now: u64) -> Vec<String> {
    let lines: Vec<String> = match task.kind {
        TaskKind::Agent if is_workflow(task) => fit(workflow_lines(task, now, false), 8),
        TaskKind::Agent => task.command.clone().unwrap_or_else(|| latest(task)).split('\n').map(str::to_owned).collect(),
        TaskKind::Shell if task.tail.is_empty() => vec![latest(task)],
        TaskKind::Shell => task.tail.clone(),
    };
    lines.into_iter().take(8).collect()
}

/// What the full view's output area shows: the output read for the task; until that arrives,
/// its last lines from the footer; for a subagent, which writes no output file, its progress.
pub fn full_lines(task: &BackgroundTask, read: Option<&(String, bool)>, now: u64) -> Vec<String> {
    if let Some((text, _)) = read.filter(|(text, _)| !text.is_empty()) {
        let mut lines: Vec<String> = text.split('\n').map(str::to_owned).collect();
        if lines.last().is_some_and(String::is_empty) {
            lines.pop();
        }
        return lines;
    }
    if let Some(error) = &task.output_error {
        return vec![error.clone()];
    }
    match task.kind {
        TaskKind::Agent if is_workflow(task) => workflow_lines(task, now, true).into_iter().map(|l| l.1).collect(),
        TaskKind::Agent => vec![latest(task)],
        TaskKind::Shell if task.tail.is_empty() => vec!["no output yet".into()],
        TaskKind::Shell => task.tail.clone(),
    }
}

/// The task whose call a transcript row holds, for the running mark.
pub fn marked<'a>(tasks: &'a [BackgroundTask], call: &str) -> Option<&'a BackgroundTask> {
    tasks.iter().find(|t| t.call.as_deref() == Some(call))
}

/// The mark itself, `● running 40:12`.
pub fn mark_text(task: &BackgroundTask, now: u64) -> String {
    format!("\u{25cf} running {}", clock(elapsed_secs(task, now)))
}

/// The mark's colour: green, amber once the task's output has been quiet five minutes.
pub fn tint(task: &BackgroundTask, now: u64) -> u32 {
    if quiet_secs(task, now).is_some() { 0xff9f0a } else { 0x30d158 }
}

/// What the running turn is doing right now, which sets the status line's words and colour.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Phase {
    Model,
    Thinking,
    Writing,
    Waiting,
    Tool(ToolTone),
}

/// The kind of call a running tool line is, grouped by what the person would call it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ToolTone {
    Run,
    Look,
    Edit,
    Net,
    Agent,
}

impl Phase {
    /// The phase a wheeld's status names (`PaneStatus::Working`'s `phase`).
    pub fn from_wire(name: &str) -> Option<Phase> {
        Some(match name {
            "model" => Phase::Model,
            "thinking" => Phase::Thinking,
            "writing" => Phase::Writing,
            "run" => Phase::Tool(ToolTone::Run),
            "look" => Phase::Tool(ToolTone::Look),
            "edit" => Phase::Tool(ToolTone::Edit),
            "net" => Phase::Tool(ToolTone::Net),
            "agent" => Phase::Tool(ToolTone::Agent),
            _ => return None,
        })
    }
    /// The line's colour: one hue per kind of work, so a glance says what the agent is doing.
    pub fn tint(self) -> u32 {
        match self {
            Phase::Model | Phase::Thinking => 0xbf5af2,
            Phase::Writing => 0x30d158,
            Phase::Waiting => 0xff9f0a,
            Phase::Tool(ToolTone::Run) => 0xff9f0a,
            Phase::Tool(ToolTone::Look) => 0x0a84ff,
            Phase::Tool(ToolTone::Edit) => 0x30d158,
            Phase::Tool(ToolTone::Net) => 0x64d2ff,
            Phase::Tool(ToolTone::Agent) => 0xff6482,
        }
    }
}

/// The running turn's phase, its words (`Running cargo build`, `Thinking`) and when it began, in
/// seconds since 1970, from the transcript's last row: an open call, an open thought, a reply
/// still streaming, else the wait for the model. `waiting` (a permission request) wins.
pub fn live_line(t: &crate::transcript::Transcript, waiting: bool) -> (Phase, String, Option<f64>) {
    use crate::transcript::Kind;
    if waiting {
        return (Phase::Waiting, "Waiting on you".into(), None);
    }
    let Some(row) = t.rows.last() else { return (Phase::Model, "Waiting for the model".into(), None) };
    match &row.kind {
        Kind::Tool { kind, .. } if row.open => {
            let label = match row.chat_row().kind {
                wheel_chat::RowKind::Tool { title, kind, content, detail, .. } => wheel_chat::words::tool_row_words(title, kind, "in_progress".into(), content, detail).label,
                _ => String::new(),
            };
            let tone = match kind.as_str() {
                "execute" => ToolTone::Run,
                "edit" | "delete" | "move" => ToolTone::Edit,
                "fetch" | "mcp" => ToolTone::Net,
                "subagent" | "skill" => ToolTone::Agent,
                _ => ToolTone::Look,
            };
            (Phase::Tool(tone), label, row.started)
        }
        Kind::Thought(_) if row.open => (Phase::Thinking, "Thinking".into(), row.started),
        Kind::Reply(_) => (Phase::Writing, "Writing the reply".into(), row.started),
        _ => (Phase::Model, "Waiting for the model".into(), row.started),
    }
}

/// When the running turn began, in seconds since 1970: the last message the person sent that is
/// no longer queued. None for replayed history.
pub fn turn_started(t: &crate::transcript::Transcript) -> Option<f64> {
    use crate::transcript::Kind;
    t.rows.iter().rev().find(|r| matches!(r.kind, Kind::User { queued: false, .. })).and_then(|r| r.started)
}

/// When the person's last message left the queue and its turn started, on wheeld's clock, unix ms,
/// as a task's times are. None for replayed history.
pub fn asked_ms(t: &crate::transcript::Transcript) -> Option<u64> {
    use crate::transcript::Kind;
    let asked = t.rows.iter().rev().find(|r| matches!(r.kind, Kind::User { queued: false, .. }))?;
    asked.began.map(|at| ((at - t.clock_offset) * 1000.).round().max(0.) as u64)
}

/// Seconds one sweep of the shimmer takes.
pub const SHIMMER_PERIOD: f32 = 1.6;
/// How far to white a letter at the band's middle goes.
pub const SHIMMER_LIGHT: f32 = 0.8;

/// How bright the shimmer is at character `i` of `n` at `secs` into the animation: a soft band
/// sweeping left to right once every `SHIMMER_PERIOD`, 0 outside it and 1 at its middle.
pub fn shimmer(i: usize, n: usize, secs: f32) -> f32 {
    let span = n as f32 + 6.;
    let at = (secs / SHIMMER_PERIOD).fract() * span - 3.;
    let d = (i as f32 - at).abs();
    (1. - d / 3.).max(0.)
}

/// A strip row's height: its 4 pt of padding above and below one `text_xs` line.
pub const ROW: f32 = 24.;
/// A `text_xs` line, and the lines' box inside an open row: 4 pt of padding above and below.
pub const LINE: f32 = 16.;

/// An open row's detail: 4 pt under the row, the lines in their box, 4 pt, the facts line.
pub fn detail_height(lines: usize) -> f32 {
    4. + 8. + LINE * lines as f32 + 4. + LINE
}

/// The tasks the strip has rows for: the first `task_row_limit`, or all of them once asked for.
pub fn rows_shown(tasks: &[BackgroundTask], all: bool) -> &[BackgroundTask] {
    let limit = if all { tasks.len() } else { tasks.len().min(wheel_chat::task_row_limit() as usize) };
    &tasks[..limit]
}

/// The last row of a strip with more tasks than its rows: `3 more`, or `Show less` once open.
pub fn more_text(tasks: &[BackgroundTask], all: bool) -> Option<String> {
    let more = wheel_chat::task_rows_more(tasks.len() as u32)?;
    Some(if all { "Show less".into() } else { more })
}

/// The strip's height above the composer: its 1 pt border, each row shown, a 1 pt rule between
/// rows, each open row's detail, the row that leads to the rest, and the 4 pt gap above it; none
/// while no task runs.
pub fn strip_height(tasks: &[BackgroundTask], open: &HashSet<String>, all: bool) -> f32 {
    if tasks.is_empty() {
        return 0.;
    }
    let shown = rows_shown(tasks, all);
    let details: f32 = shown.iter().filter(|t| open.contains(&t.id)).map(|t| detail_height(detail_lines(t, 0).len())).sum();
    let rows = shown.len() + usize::from(more_text(tasks, all).is_some());
    4. + 2. + ROW * rows as f32 + (rows - 1) as f32 + details
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_list_takes_a_row_for_its_count_and_each_step_it_shows() {
        let step = |status: &str| wheel_proto::PlanItem { content: "s".into(), status: status.into() };
        let of = |states: &[&str]| steps(&states.iter().map(|s| step(s)).collect::<Vec<_>>(), true).unwrap();
        let list = of(&["completed", "in_progress", "pending", "pending"]);
        assert_eq!((steps_height(&list, false), steps_height(&list, true)), (6. + 3. * ROW, 6. + 5. * ROW));
        assert_eq!(steps_height(&of(&["completed"]), false), 6. + ROW);
        assert_eq!(steps_height(&of(&["pending"; 40]), true), 6. + 11. * ROW);
        assert!(steps(&[], true).is_none());
    }

    #[test]
    fn a_workflow_lists_every_phase_and_opens_the_running_one() {
        let step = |label: &str, phase: &str, state, started_ms, duration_ms| TaskStep { label: label.into(), phase: Some(phase.into()), state, started_ms, duration_ms, ..Default::default() };
        let mut t = agent();
        t.phases = ["Assess", "Fan-out", "Land"].map(String::from).to_vec();
        t.steps = vec![step("a", "Assess", StepState::Done, Some(1_000), Some(65_000)), step("docs", "Fan-out", StepState::Running, None, None)];
        assert_eq!(detail_lines(&t, 0), ["\u{2713} Assess   1 of 1 \u{b7} 1:05", "\u{25cf} Fan-out  0 of 1", "   \u{25cf} docs", "\u{25cb} Land     not started"]);
        assert_eq!(full_lines(&t, None, 0)[1], "   \u{2713} a \u{b7} 1:05");
        // Every agent reported so far has ended, but the workflow has not moved past the stage.
        t.steps[1].state = StepState::Done;
        assert_eq!(detail_lines(&t, 0)[1], "\u{25cf} Fan-out  1 of 1");
    }

    #[test]
    fn a_workflow_with_no_agent_yet_is_not_a_subagent() {
        assert!(is_subagent(&agent()));
        assert!(!is_subagent(&BackgroundTask { phases: vec!["Assess".into()], ..agent() }));
    }

    #[test]
    fn a_crowded_stage_keeps_every_stage_line_and_its_running_agents() {
        let mut t = agent();
        t.phases = ["Assess", "Fan-out", "Land"].map(String::from).to_vec();
        t.steps = (0..12).map(|i| TaskStep { label: format!("a{i}"), phase: Some("Fan-out".into()), state: if i < 9 { StepState::Done } else { StepState::Running }, ..Default::default() }).collect();
        let lines = detail_lines(&t, 0);
        assert_eq!(lines.len(), 8);
        assert_eq!([&lines[1], &lines[4], &lines[6], &lines[7]], ["\u{25cf} Fan-out  9 of 12", "   \u{25cf} a9", "   \u{25cf} a11", "\u{25cb} Land     not started"]);
    }

    #[test]
    fn a_step_names_its_model_and_how_long_it_has_run() {
        let step = |state, started_ms, duration_ms| TaskStep { label: "a".into(), state, model: Some("sonnet".into()), started_ms, duration_ms, ..Default::default() };
        let mut t = agent();
        t.steps = vec![step(StepState::Done, Some(1_000), Some(130_000)), step(StepState::Running, Some(1_000), None), step(StepState::Queued, None, None)];
        assert_eq!(detail_lines(&t, 66_000), ["\u{2713} a \u{b7} sonnet \u{b7} 2:10", "\u{25cf} a \u{b7} sonnet \u{b7} 1:05", "\u{25cb} a \u{b7} sonnet"]);
    }

    #[test]
    fn the_turn_starts_at_the_last_message_that_left_the_queue() {
        use crate::transcript::{Kind, Row, Transcript};
        let mut t = Transcript::default();
        let user = |id, queued, at| Row::new(id, Kind::User { text: String::new(), queued }, None, Some(at));
        t.rows.push(user(0, false, 10.));
        t.rows.push(user(1, false, 20.));
        t.rows.push(user(2, true, 30.));
        assert_eq!(turn_started(&t), Some(20.));
        t.clock_offset = 5.;
        assert_eq!(asked_ms(&t), None);
        // The message was sent at 20 and waited until 28 for its turn.
        t.rows[1].began = Some(28.);
        assert_eq!(asked_ms(&t), Some(23_000));
    }

    #[test]
    fn the_shimmer_sweeps_across_and_leaves_the_rest_dim() {
        assert_eq!(shimmer(0, 10, 0.8 * 0.0), 0.0);
        let mid = (0..10).map(|i| shimmer(i, 10, 0.8)).fold(0., f32::max);
        assert!(mid > 0.9);
        assert!(shimmer(9, 10, 0.0) == 0.);
    }

    fn shell(tail: &[&str]) -> BackgroundTask {
        BackgroundTask { id: "bash-1".into(), kind: TaskKind::Shell, name: "Build".into(), started_ms: 1_000_000, tail: tail.iter().map(|s| (*s).to_owned()).collect(), ..Default::default() }
    }

    #[test]
    fn a_finished_task_says_how_it_ended() {
        let end = |status, exit_code| Some(wheel_proto::TaskEnd { status, exit_code, ended_ms: 1_038_000 });
        let mut t = shell(&[]);
        assert_eq!(ending(&t), "Ended");
        t.end = end(TaskStatus::Failed, Some(1));
        assert_eq!(ending(&t), "Failed \u{b7} exit 1");
        t.end = end(TaskStatus::Completed, Some(0));
        assert_eq!(ending(&t), format!("Completed \u{b7} {}", wheel_chat::format_elapsed(38.)));
    }

    fn agent() -> BackgroundTask {
        BackgroundTask { id: "agent-1".into(), kind: TaskKind::Agent, name: "find callers".into(), command: Some("Find every caller\nof AgentFooter".into()), tool_uses: Some(2), last_tool: Some("Bash".into()), tokens: Some(26_666), ..Default::default() }
    }

    #[test]
    fn a_running_time_reads_m_ss_and_h_mm_ss() {
        assert_eq!(clock(0), "0:00");
        assert_eq!(clock(2412), "40:12");
        assert_eq!(clock(3600 + 61), "1:01:01");
        assert_eq!(elapsed_secs(&shell(&[]), 1_000_000 + 72_900), 72);
    }

    #[test]
    fn the_latest_line_is_the_output_a_subagents_progress_or_why_there_is_none() {
        assert_eq!(latest(&shell(&["a", "line 3"])), "line 3");
        assert_eq!(latest(&shell(&[])), "no output yet");
        assert_eq!(latest(&BackgroundTask { output_error: Some("no output file".into()), ..shell(&["x"]) }), "no output file");
        assert_eq!(latest(&agent()), "2 tool calls \u{b7} last: Bash \u{b7} 26.7k tokens");
        assert_eq!(latest(&BackgroundTask { kind: TaskKind::Agent, ..Default::default() }), "started");
        assert_eq!(latest(&BackgroundTask { summary: Some("Reading the callers".into()), ..agent() }), "Reading the callers");
    }

    fn workflow() -> BackgroundTask {
        let step = |label: &str, phase: Option<&str>, state| TaskStep { label: label.into(), phase: phase.map(String::from), state, ..Default::default() };
        BackgroundTask {
            id: "w1".into(), kind: TaskKind::Agent, name: "wrap-up".into(), summary: Some("Wrap up the branch".into()), tool_uses: Some(40), last_tool: Some("perf".into()), tokens: Some(350_700),
            steps: vec![step("bugs", Some("Review"), StepState::Done), step("docs", Some("Review"), StepState::Failed), step("perf", Some("Verify"), StepState::Running), step("land", None, StepState::Queued)],
            ..Default::default()
        }
    }

    #[test]
    fn a_workflow_shows_its_agents_finished_and_the_one_running() {
        let w = workflow();
        assert_eq!(progress(&w), Some((2, 4)));
        assert_eq!(latest(&w), "2/4 agents \u{b7} Verify: perf \u{b7} 350.7k tokens");
        assert_eq!(detail_lines(&w, 0), ["\u{2713} Review: bugs", "\u{2717} Review: docs", "\u{25cf} Verify: perf", "\u{25cb} land"]);
        assert_eq!(full_lines(&w, None, 0), detail_lines(&w, 0));
        assert!(facts(&w, 0).contains("2 of 4 agents finished"));
        assert_eq!(quiet_secs(&w, u64::MAX / 2), None);
        // Past eight agents the open row drops the oldest finished ones, still eight lines.
        let mut many = w.clone();
        many.steps = (0..12).map(|i| TaskStep { label: format!("a{i}"), state: if i < 9 { StepState::Done } else { StepState::Running }, ..Default::default() }).collect();
        let lines = detail_lines(&many, 0);
        assert_eq!((lines.len(), lines[0].as_str()), (8, "\u{2713} a4"));
        many.steps[2].state = StepState::Running;
        assert_eq!(detail_lines(&many, 0)[0], "\u{25cf} a2");
    }

    #[test]
    fn only_a_shell_with_no_output_for_five_minutes_is_quiet() {
        let t = shell(&["x"]);
        assert_eq!(quiet_secs(&t, 1_000_000 + 299_999), None);
        assert_eq!(quiet_secs(&t, 1_000_000 + 300_000), Some(300));
        assert_eq!(quiet_secs(&BackgroundTask { last_output_ms: Some(1_290_000), ..t.clone() }, 1_300_000), None);
        assert_eq!(quiet_secs(&agent(), u64::MAX / 2), None);
        assert_eq!(row_text(&t, 1_000_000 + 420_000, false), "no output for 7m \u{b7} x");
        assert_eq!(row_text(&t, 1_000_000 + 420_000, true), "");
        assert_eq!(tint(&t, 1_000_000), 0x30d158);
        assert_eq!(tint(&t, 1_000_000 + 300_000), 0xff9f0a);
    }

    #[test]
    fn an_open_row_shows_the_last_eight_lines_or_the_brief() {
        let lines: Vec<String> = (1..=12).map(|i| format!("l{i}")).collect();
        let t = BackgroundTask { tail: lines.clone(), ..shell(&[]) };
        assert_eq!(detail_lines(&t, 0), lines[..8]);
        assert_eq!(detail_lines(&agent(), 0), vec!["Find every caller", "of AgentFooter"]);
        assert_eq!(detail_lines(&shell(&[]), 0), vec!["no output yet"]);
    }

    #[test]
    fn the_full_view_shows_the_read_output_then_the_footers_lines() {
        let t = shell(&["tail"]);
        assert_eq!(full_lines(&t, Some(&("one\ntwo\n".into(), false)), 0), vec!["one", "two"]);
        assert_eq!(full_lines(&t, Some(&(String::new(), false)), 0), vec!["tail"]);
        assert_eq!(full_lines(&t, None, 0), vec!["tail"]);
        assert_eq!(full_lines(&shell(&[]), None, 0), vec!["no output yet"]);
        assert_eq!(full_lines(&agent(), None, 0), vec!["2 tool calls \u{b7} last: Bash \u{b7} 26.7k tokens"]);
    }

    #[test]
    fn the_facts_line_has_only_the_facts_the_task_has() {
        let t = BackgroundTask { output_bytes: 21, last_output_ms: Some(1_040_000), output_path: Some("/tmp/x.output".into()), ..shell(&[]) };
        let line = facts(&t, 1_042_000);
        assert!(line.starts_with("started "), "{line}");
        assert!(line.ends_with(" \u{b7} last output 2.0s ago \u{b7} 21 bytes \u{b7} /tmp/x.output"), "{line}");
        assert!(facts(&agent(), 0).ends_with(" \u{b7} 26.7k tokens"));
    }

    #[test]
    fn the_mark_goes_on_the_row_that_holds_the_call() {
        let tasks = vec![BackgroundTask { call: Some("bg-call-1".into()), ..shell(&[]) }, agent()];
        assert_eq!(marked(&tasks, "bg-call-1").map(|t| t.id.as_str()), Some("bash-1"));
        assert!(marked(&tasks, "call-9").is_none());
        assert_eq!(mark_text(&tasks[0], 1_000_000 + 2_412_000), "\u{25cf} running 40:12");
    }

    #[test]
    fn the_strip_takes_room_for_its_rows_and_each_open_detail() {
        let tasks = vec![shell(&["a"]), agent()];
        assert_eq!(strip_height(&[], &HashSet::new(), false), 0.);
        assert_eq!(strip_height(&tasks, &HashSet::new(), false), 4. + 2. + 48. + 1.);
        let open: HashSet<String> = ["agent-1".to_owned()].into();
        assert_eq!(strip_height(&tasks, &open, false), 55. + detail_height(2));
        // A third task is counted on a row of its own until the list is open.
        let three = vec![shell(&["a"]), agent(), agent()];
        assert_eq!((rows_shown(&three, false).len(), more_text(&three, false)), (2, Some("1 more".to_owned())));
        assert_eq!(strip_height(&three, &HashSet::new(), false), 4. + 2. + 72. + 2.);
        assert_eq!((rows_shown(&three, true).len(), more_text(&three, true)), (3, Some("Show less".to_owned())));
        assert_eq!(strip_height(&three, &HashSet::new(), true), 4. + 2. + 96. + 3.);
    }

    #[test]
    fn a_task_that_ended_takes_its_open_row_and_output_with_it() {
        let mut state = AgentTasks { full: Some("bash-1".into()), ..Default::default() };
        state.expanded.insert("bash-1".into());
        state.expanded.insert("agent-1".into());
        state.outputs.insert("bash-1".into(), ("x".into(), false));
        state.keep_only(&[agent()]);
        assert_eq!(state.full, None);
        assert!(state.outputs.is_empty());
        assert_eq!(state.expanded.len(), 1);
    }

    #[test]
    fn a_reply_is_kept_only_for_a_task_that_was_asked_about() {
        let mut running = Running::default();
        running.asks.insert(7, ("w1".into(), "bash-1".into()));
        running.agents.entry("w1".into()).or_default().asked_at.insert("bash-1".into(), 21);
        assert!(running.read(7, "out", true));
        assert_eq!(running.agents["w1"].outputs["bash-1"], ("out".to_owned(), true));
        assert!(!running.read(7, "again", false));
    }
}
