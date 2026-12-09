//! The `chat.*` settings that decide what a transcript folds into, and the fold itself: rows into
//! lines, runs of calls, work lines and edits cards.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::edits;
use crate::rows::{ChatRow, RowKind};

/// `chat.tools.summary`: a line per call, per run of calls, or per stretch of a turn's work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ToolSummary {
    Each,
    Runs,
    Turn,
}

/// `chat.work.summary`: a finished work line says how long the work took, what it did, or both.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum WorkSummary {
    Time,
    Counts,
    Both,
}

/// `chat.thinking`: reasoning streams in view, shows as a "Thought for" line, or is not drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Thinking {
    Live,
    Collapsed,
    Hidden,
}

/// The `chat.*` settings that decide which rows a transcript folds into lines and cards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, uniffi::Record)]
pub struct ChatLayout {
    pub tools: ToolSummary,
    pub work_summary: WorkSummary,
    pub thinking: Thinking,
    /// `chat.edits.card`: a finished turn that edited files ends with a card of them.
    pub edits_card: bool,
    /// `chat.edits.shown`: how many files the edits card lists before folding the rest.
    pub edits_shown: u32,
}

impl Default for ChatLayout {
    fn default() -> Self {
        ChatLayout {
            tools: ToolSummary::Turn,
            work_summary: WorkSummary::Time,
            thinking: Thinking::Collapsed,
            edits_card: true,
            edits_shown: 3,
        }
    }
}

/// The layout with every setting at its default.
#[uniffi::export]
pub fn standard_layout() -> ChatLayout {
    ChatLayout::default()
}

fn word<T: for<'de> Deserialize<'de>>(value: &str) -> Option<T> {
    serde_json::from_value(serde_json::Value::String(value.to_owned())).ok()
}

/// The layout the settings wheeld resolved for a space give, by key. A key that is absent, or a
/// value this build does not know, keeps that field's default.
#[uniffi::export]
pub fn layout_from_settings(settings: HashMap<String, String>) -> ChatLayout {
    let mut layout = ChatLayout::default();
    let value = |key: &str| settings.get(key).map(String::as_str);
    if let Some(v) = value("chat.tools.summary").and_then(word) {
        layout.tools = v;
    }
    if let Some(v) = value("chat.work.summary").and_then(word) {
        layout.work_summary = v;
    }
    if let Some(v) = value("chat.thinking").and_then(word) {
        layout.thinking = v;
    }
    if let Some(v) = value("chat.edits.card") {
        layout.edits_card = v == "true";
    }
    if let Some(v) = value("chat.edits.shown").and_then(|v| v.parse::<u32>().ok()).filter(|v| *v >= 1) {
        layout.edits_shown = v;
    }
    layout
}

/// What one laid-out entry draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    /// One row.
    Row,
    /// A run of tool calls as one line (`chat.tools.summary` runs).
    Tools,
    /// A stretch of a turn's tool calls and reasoning as one line (`turn`).
    Work,
    /// The card of the files a finished turn edited; `rows` are the turn's rows.
    Edits,
}

/// When a finished turn began and ended, and whether the person stopped it.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct TurnSpan {
    pub start: f64,
    pub end: f64,
    pub stopped: bool,
}

/// One entry of the laid-out transcript, naming rows by index.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct LayoutItem {
    pub kind: ItemKind,
    pub rows: Vec<u32>,
    /// On the work line that closes a finished turn with times: the turn's span, which its words
    /// measure.
    pub turn: Option<TurnSpan>,
}

impl LayoutItem {
    fn new(kind: ItemKind, rows: Vec<usize>) -> Self {
        LayoutItem { kind, rows: rows.into_iter().map(|i| i as u32).collect(), turn: None }
    }
}

/// The rows as an app lays them out, top to bottom. A turn runs from one message to the next; it
/// is finished when a message that has started follows it, or nothing does and the agent is not
/// `busy`.
#[uniffi::export]
pub fn layout_items(rows: Vec<ChatRow>, layout: ChatLayout, busy: bool) -> Vec<LayoutItem> {
    items(&rows, &layout, busy)
}

pub(crate) fn items(rows: &[ChatRow], layout: &ChatLayout, busy: bool) -> Vec<LayoutItem> {
    let hidden = |row: &ChatRow| matches!(row.kind, RowKind::Thought) && layout.thinking == Thinking::Hidden;
    let is_work = |row: &ChatRow| match row.kind {
        RowKind::Tool { .. } => true,
        RowKind::Thought => !hidden(row),
        _ => false,
    };
    let mut items = Vec::new();
    let mut index = 0;
    while index < rows.len() {
        if rows[index].is_user() {
            items.push(LayoutItem::new(ItemKind::Row, vec![index]));
            index += 1;
            continue;
        }
        let mut end = index;
        while end < rows.len() && !rows[end].is_user() {
            end += 1;
        }
        let turn = index..end;
        let first_work = items.len();
        match layout.tools {
            ToolSummary::Each => {
                for i in turn.clone().filter(|&i| !hidden(&rows[i])) {
                    items.push(LayoutItem::new(ItemKind::Row, vec![i]));
                }
            }
            ToolSummary::Runs => {
                let mut i = turn.start;
                while i < turn.end {
                    if !rows[i].is_tool() {
                        if !hidden(&rows[i]) {
                            items.push(LayoutItem::new(ItemKind::Row, vec![i]));
                        }
                        i += 1;
                        continue;
                    }
                    let mut run = Vec::new();
                    let mut j = i;
                    while j < turn.end {
                        if rows[j].is_tool() {
                            run.push(j);
                        } else if !hidden(&rows[j]) {
                            break;
                        }
                        j += 1;
                    }
                    items.push(LayoutItem::new(ItemKind::Tools, run));
                    i = j;
                }
            }
            ToolSummary::Turn => {
                // Every row that is not work is drawn alone, the agent's messages included; each
                // stretch of calls and thoughts between two of them is one section.
                let mut section = Vec::new();
                for i in turn.clone() {
                    if is_work(&rows[i]) {
                        section.push(i);
                    } else if !hidden(&rows[i]) {
                        if !section.is_empty() {
                            items.push(LayoutItem::new(ItemKind::Work, std::mem::take(&mut section)));
                        }
                        items.push(LayoutItem::new(ItemKind::Row, vec![i]));
                    }
                }
                if !section.is_empty() {
                    items.push(LayoutItem::new(ItemKind::Work, section));
                }
                // The last work line of a finished turn with times closes it and carries its span.
                let user = turn.start.checked_sub(1).filter(|&u| rows[u].is_user()).map(|u| &rows[u]);
                if let Some(user) = user.filter(|u| u.turn_done) {
                    if let (Some(start), Some(end)) = (user.started, user.turn_ended) {
                        let span = TurnSpan { start, end, stopped: user.turn_stopped };
                        if let Some(last) = items[first_work..].iter_mut().rev().find(|i| i.kind == ItemKind::Work) {
                            let after = *last.rows.last().unwrap() as usize + 1;
                            if !rows[after..turn.end].iter().any(is_work) {
                                last.turn = Some(span);
                            }
                        }
                    }
                }
            }
        }
        let finished = if end < rows.len() { !rows[end].is_queued() } else { !busy };
        if layout.edits_card && finished && edits::any(&rows[turn.clone()]) {
            items.push(LayoutItem::new(ItemKind::Edits, turn.collect()));
        }
        index = end;
    }
    items
}
