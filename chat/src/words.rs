//! The words on each line of a chat: a tool call's sentence and icon, a run's or a work line's
//! summary, a thought's length, the running turn's line, and how durations read.

use crate::edits::{self, LineCounts};
use crate::layout::{TurnSpan, WorkSummary};
use crate::rows::{ChatRow, RowKind, ToolPart};

/// `<1s`, `4.2s`, `38s`, `1m 5s`.
#[uniffi::export]
pub fn format_elapsed(seconds: f64) -> String {
    if seconds < 1.0 {
        return "<1s".into();
    }
    if seconds < 10.0 {
        return format!("{seconds:.1}s");
    }
    let whole = seconds as i64;
    if seconds < 60.0 {
        return format!("{whole}s");
    }
    format!("{}m {}s", whole / 60, whole % 60)
}

/// `7s`, `1m 5s`: whole seconds, so a ticking timer changes each second by the same amount.
#[uniffi::export]
pub fn format_clock(seconds: f64) -> String {
    let whole = seconds.max(0.0) as i64;
    if whole < 60 { format!("{whole}s") } else { format!("{}m {}s", whole / 60, whole % 60) }
}

/// How many running background tasks an agent chat shows as rows above its composer before the
/// row that leads to the rest.
#[uniffi::export]
pub fn task_row_limit() -> u32 {
    2
}

/// That row's words, `3 more`; none while every running task has a row.
#[uniffi::export]
pub fn task_rows_more(running: u32) -> Option<String> {
    let hidden = running.saturating_sub(task_row_limit());
    (hidden > 0).then(|| format!("{hidden} more"))
}

/// What a tool line shows: an icon for the kind of action, a sentence, the lines it added and
/// removed, and for a failed call the reason.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ToolRowWords {
    /// The SF Symbol for the kind of action.
    pub symbol: String,
    /// `Read model.go`, `Searched for addSuggestions in model_test.go`.
    pub label: String,
    /// The lines the call added and removed across its diffs; none when it carries none or failed.
    pub counts: Option<LineCounts>,
    /// A failed call's first line of output, cut short.
    pub reason: Option<String>,
}

/// The words of a tool call's line.
#[uniffi::export]
pub fn tool_row_words(title: String, kind: String, status: String, content: Vec<ToolPart>, detail: Option<String>) -> ToolRowWords {
    call_words(&title, &kind, &status, &content, detail.as_deref())
}

/// The words of a tool row; none for a row that is not a call.
pub(crate) fn tool_words(row: &ChatRow) -> Option<ToolRowWords> {
    let RowKind::Tool { title, kind, status, content, detail } = &row.kind else { return None };
    Some(call_words(title, kind, status, content, detail.as_deref()))
}

fn call_words(title: &str, kind: &str, status: &str, content: &[ToolPart], detail: Option<&str>) -> ToolRowWords {
    let diffs: Vec<_> = content
        .iter()
        .filter_map(|p| match p {
            ToolPart::Diff { old_text, new_text, .. } => Some((old_text.as_deref(), new_text.as_str())),
            _ => None,
        })
        .collect();
    let creates = diffs.first().is_some_and(|(old, _)| old.is_none());
    let failed = status == "failed";
    let counts = (!diffs.is_empty() && !failed).then(|| {
        diffs.iter().fold(LineCounts::default(), |total, (old, new)| {
            let c = edits::counts(*old, new);
            LineCounts { added: total.added + c.added, removed: total.removed + c.removed }
        })
    });
    ToolRowWords {
        symbol: symbol(kind, creates).into(),
        label: label(title, kind, creates, detail.is_some()),
        counts,
        reason: if failed { reason(content) } else { None },
    }
}

/// A call's sentence alone, with no line counting: `Working · Read model.go` needs only this.
fn sentence(title: &str, kind: &str, content: &[ToolPart], detail: Option<&str>) -> String {
    let creates = content.iter().any(|p| matches!(p, ToolPart::Diff { old_text: None, .. }));
    label(title, kind, creates, detail.is_some())
}

fn symbol(kind: &str, creates: bool) -> &'static str {
    match kind {
        "read" => "doc.text",
        "search" => "magnifyingglass",
        "edit" if creates => "doc.badge.plus",
        "edit" => "pencil",
        "delete" => "trash",
        "move" => "arrow.right.doc.on.clipboard",
        "execute" => "terminal",
        "skill" => "wand.and.stars",
        "subagent" => "person.2",
        "fetch" => "globe",
        "mcp" => "puzzlepiece.extension",
        "think" => "brain",
        _ => "wrench",
    }
}

fn label(title: &str, kind: &str, creates: bool, described: bool) -> String {
    let name = |path: &str| path.rsplit('/').find(|s| !s.is_empty()).unwrap_or(path).to_owned();
    let rest = |prefix: &str| title.strip_prefix(prefix);
    match kind {
        "execute" if described => title.into(),
        "execute" => format!("Ran {title}"),
        "read" => rest("Read ").map_or(title.into(), |p| format!("Read {}", name(p))),
        "edit" => {
            if let Some(p) = rest("Edit ") {
                return format!("Edited {}", name(p));
            }
            if let Some(p) = rest("Write ") {
                return format!("{} {}", if creates { "Created" } else { "Edited" }, name(p));
            }
            title.into()
        }
        "delete" => rest("Delete ").map_or(title.into(), |p| format!("Deleted {}", name(p))),
        "search" => {
            if let Some(pattern) = rest("grep ") {
                // `grep <pattern> in <path>`: the path is named by its last component.
                if let Some(at) = pattern.rfind(" in ") {
                    return format!("Searched for {} in {}", &pattern[..at], name(&pattern[at + 4..]));
                }
                return format!("Searched for {pattern}");
            }
            rest("Find ").map_or(title.into(), |p| format!("Searched for files matching {p}"))
        }
        "fetch" => {
            if let Some(url) = rest("Fetch ") {
                return format!("Fetched {url}");
            }
            rest("Search ").map_or(title.into(), |q| format!("Searched the web for {q}"))
        }
        "skill" => rest("Skill ").map_or(title.into(), |s| format!("Used the {s} skill")),
        "mcp" => {
            // `mcp__server__tool` reads `server: tool`.
            let parts: Vec<&str> = title.split("__").collect();
            if parts.len() >= 3 && parts[0] == "mcp" {
                format!("{}: {}", parts[1], parts[2..].join("__"))
            } else {
                title.into()
            }
        }
        _ => title.into(),
    }
}

/// The first non-empty line of a failed call's output, at most 80 visible characters. A bare `\r`
/// (a progress line) ends a line too, and the cut never splits an accent or an emoji.
fn reason(content: &[ToolPart]) -> Option<String> {
    use unicode_segmentation::UnicodeSegmentation;
    let newline = |c: char| matches!(c, '\n' | '\r' | '\u{0B}' | '\u{0C}' | '\u{85}' | '\u{2028}' | '\u{2029}');
    content.iter().find_map(|p| {
        let ToolPart::Text { text } = p else { return None };
        let line = text.split(newline).map(str::trim).find(|l| !l.is_empty())?;
        let mut chars = line.graphemes(true);
        let kept: String = chars.by_ref().take(79).collect();
        Some(match chars.clone().count() {
            0 | 1 => line.into(),
            _ => kept + "…",
        })
    })
}

/// What the calls in `rows` did, from their kinds: `Ran 1 command, read 2 files`.
#[uniffi::export]
pub fn tools_summary(rows: Vec<ChatRow>) -> String {
    summary(&rows)
}

pub(crate) fn summary(rows: &[ChatRow]) -> String {
    const KNOWN: [&str; 7] = ["execute", "read", "edit", "delete", "move", "search", "fetch"];
    let mut order: Vec<(&str, u32)> = Vec::new();
    let mut edited: Vec<&str> = Vec::new();
    for row in rows {
        let RowKind::Tool { kind, content, .. } = &row.kind else { continue };
        let key = KNOWN.iter().find(|k| **k == kind).copied().unwrap_or("other");
        let at = order.iter().position(|(k, _)| *k == key).unwrap_or_else(|| {
            order.push((key, 0));
            order.len() - 1
        });
        if key == "edit" {
            let paths: Vec<&str> = content
                .iter()
                .filter_map(|p| match p {
                    ToolPart::Diff { path, .. } => Some(path.as_str()),
                    _ => None,
                })
                .collect();
            if paths.is_empty() {
                order[at].1 += 1;
            }
            for path in paths {
                if !edited.contains(&path) {
                    edited.push(path);
                    order[at].1 += 1;
                }
            }
        } else {
            order[at].1 += 1;
        }
    }
    let words: Vec<String> = order
        .iter()
        .map(|&(key, n)| {
            let noun = |one: &str, many: &str| if n == 1 { one.to_owned() } else { many.to_owned() };
            match key {
                "execute" => format!("ran {n} {}", noun("command", "commands")),
                "read" => format!("read {n} {}", noun("file", "files")),
                "edit" => format!("edited {n} {}", noun("file", "files")),
                "delete" => format!("deleted {n} {}", noun("file", "files")),
                "move" => format!("moved {n} {}", noun("file", "files")),
                "search" => format!("searched {n} {}", noun("time", "times")),
                "fetch" => format!("fetched {n} {}", noun("page", "pages")),
                _ => format!("used {n} {}", noun("tool", "tools")),
            }
        })
        .collect();
    let Some(first) = words.first() else { return "Used 0 tools".into() };
    let mut out = first[..1].to_uppercase() + &first[1..];
    for w in &words[1..] {
        out += ", ";
        out += w;
    }
    out
}

/// A run line's words (`chat.tools.summary` runs): what its calls did, `Running …` while one runs,
/// and how many failed.
#[uniffi::export]
pub fn run_line_words(rows: Vec<ChatRow>) -> String {
    run_words(&rows)
}

pub(crate) fn run_words(rows: &[ChatRow]) -> String {
    let words = summary(rows);
    if rows.iter().any(|r| r.open) {
        return words.replace("Ran ", "Running ");
    }
    let failed = rows.iter().filter(|r| r.failed()).count();
    if failed > 0 { format!("{words} · {failed} failed") } else { words }
}

/// A work line's words: `Worked for 38s` once its work is over (for the line that closes a
/// finished turn, the turn's length, or `Stopped after` when the person stopped it), shaped by
/// `chat.work.summary`, and the calls under way while it runs.
#[uniffi::export]
pub fn work_line_words(rows: Vec<ChatRow>, turn: Option<TurnSpan>, summary: WorkSummary) -> String {
    work_words(&rows, turn, summary)
}

pub(crate) fn work_words(rows: &[ChatRow], turn: Option<TurnSpan>, mode: WorkSummary) -> String {
    if rows.iter().any(|r| r.open) {
        return summary(rows).replace("Ran ", "Running ");
    }
    let time = if let Some(turn) = turn {
        let length = format_elapsed((turn.end - turn.start).max(0.0));
        if turn.stopped {
            return format!("Stopped after {length}");
        }
        format!("Worked for {length}")
    } else {
        let start = rows.iter().filter_map(|r| r.started).reduce(f64::min);
        let end = rows.iter().filter_map(|r| r.ended).reduce(f64::max);
        match (start, end) {
            (Some(start), Some(end)) => format!("Worked for {}", format_elapsed((end - start).max(0.0))),
            _ => return "Worked".into(),
        }
    };
    if mode == WorkSummary::Time || !rows.iter().any(ChatRow::is_tool) {
        return time;
    }
    let counts = summary(rows);
    if mode == WorkSummary::Counts { counts } else { format!("{time} · {counts}") }
}

/// One entry of an opened work line once its consecutive calls of one kind are folded.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct WorkEntry {
    /// The calls' kind for a fold of two or more; none for one row.
    pub kind: Option<String>,
    /// Indices into the line's rows.
    pub rows: Vec<u32>,
    /// A fold's words: `Read files 3`; empty for one row.
    pub words: String,
}

/// The line's rows with each stretch of two or more consecutive calls of one kind folded into one
/// entry. A thought between two calls ends the stretch.
#[uniffi::export]
pub fn work_entries(rows: Vec<ChatRow>) -> Vec<WorkEntry> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let Some(kind) = rows[i].tool_kind() else {
            out.push(WorkEntry { kind: None, rows: vec![i as u32], words: String::new() });
            i += 1;
            continue;
        };
        let mut j = i + 1;
        while j < rows.len() && rows[j].tool_kind() == Some(kind) {
            j += 1;
        }
        if j - i >= 2 {
            let words = format!("{} {}", fold_label(kind), j - i);
            out.push(WorkEntry { kind: Some(kind.to_owned()), rows: (i as u32..j as u32).collect(), words });
        } else {
            out.push(WorkEntry { kind: None, rows: vec![i as u32], words: String::new() });
        }
        i = j;
    }
    out
}

fn fold_label(kind: &str) -> &'static str {
    match kind {
        "read" => "Read files",
        "edit" => "Edited files",
        "delete" => "Deleted files",
        "move" => "Moved files",
        "search" => "Searched",
        "execute" => "Ran commands",
        "fetch" => "Fetched pages",
        "skill" => "Used skills",
        "subagent" => "Ran agents",
        _ => "Used tools",
    }
}

/// A thought's line: `Thinking` while it streams, `Thought for 4s` once it ends, `Thought` with no
/// times.
#[uniffi::export]
pub fn thought_words(row: ChatRow, now: f64) -> String {
    thought(&row, now)
}

pub(crate) fn thought(row: &ChatRow, now: f64) -> String {
    if row.open {
        return "Thinking".into();
    }
    row.elapsed(now).map_or("Thought".into(), |s| format!("Thought for {}", format_elapsed(s)))
}

/// What a running turn is doing at this moment.
#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum Activity {
    WaitingForModel,
    Thinking,
    Writing,
    WaitingForPermission,
    Tool { title: String, kind: String, content: Vec<ToolPart>, detail: Option<String> },
}

/// The running turn's line, in words.
#[uniffi::export]
pub fn live_words(activity: Activity) -> String {
    match activity {
        Activity::WaitingForModel => "Waiting for the model".into(),
        Activity::Thinking => "Thinking".into(),
        Activity::Writing => "Writing the reply".into(),
        Activity::WaitingForPermission => "Waiting for your permission".into(),
        Activity::Tool { title, kind, content, detail } => {
            format!("Working · {}", sentence(&title, &kind, &content, detail.as_deref()))
        }
    }
}
