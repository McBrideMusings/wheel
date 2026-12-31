//! The logic that decides what an agent chat shows, shared by the Mac and iPhone apps (ADR-0067).
//! The Mac links this crate directly; the iPhone calls it through the Swift UniFFI generates
//! (`tools/build-chat-lib.sh`). The shared cases in `clients/shared/chat-layout.json` hold what it
//! must answer.

uniffi::setup_scaffolding!();

pub mod accounts;
pub mod agents;
pub mod chart;
pub mod composer;
pub mod edits;
pub mod fences;
pub mod icons;
pub mod items;
pub mod svg;
pub mod layout;
pub mod links;
pub mod marks;
pub mod mcp;
pub mod mention;
pub mod metrics;
pub mod pane_chips;
pub mod pane_search;
pub mod rows;
pub mod sample;
pub mod steps;
pub mod subagents;
pub mod tags;
pub mod status_line;
pub mod voice;
pub mod words;

pub use accounts::{account_choices, account_variable, AccountChoice, LoginFact};
pub use agents::{agent_groups, card_heading, card_mark, CardMark, AgentCard, AgentEntry, AgentGroup, CardState};
pub use items::{parse_items, Item, ItemAlign, ItemBody, ItemPress};
pub use edits::{DiffLine, TurnEditedFile, EditsSummary, EditsRest, LineCounts};
pub use layout::{ChatLayout, ItemKind, LayoutItem, Thinking, ToolSummary, TurnSpan, WorkSummary};
pub use pane_chips::{MessagePiece, PaneChip};
pub use metrics::{ChatGaps, ChatMetrics, Density};
pub use rows::{ChatRow, RowKind, ToolPart};
pub use words::{Activity, ToolRowWords, WorkEntry};

/// The lines added and removed going from `old` (none for a new file) to `new`.
pub fn line_counts(old: Option<&str>, new: &str) -> LineCounts {
    edits::counts(old, new)
}

/// The type sizes and gaps as one table, re-exported for the Mac.
pub use metrics::METRICS;
pub use words::{format_clock, format_elapsed, task_row_limit, task_rows_more};

/// `voice::is_filler`, for the iPhone.
#[uniffi::export]
pub fn is_filler_speech(text: String, while_speaking: bool) -> bool {
    voice::is_filler(&text, while_speaking)
}

/// The agent event's `kind` as wheeld sends it, or nothing when the text is not an event.
#[uniffi::export]
pub fn event_kind(json: String) -> Option<String> {
    let event: wheel_proto::AgentEvent = serde_json::from_str(&json).ok()?;
    let value = serde_json::to_value(event).ok()?;
    value["kind"].as_str().map(str::to_owned)
}

/// One line of a laid-out chat, with the words it reads now: what the shared cases compare and
/// what `chat-lines` prints.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize, uniffi::Record)]
pub struct ChatLine {
    pub item: ItemKind,
    pub rows: Vec<u32>,
    /// The line's words: a tool call's sentence and its counts, a work or run line's summary, a
    /// thought's length, an edits card's title, files and fold. A row with no words of the
    /// layout's own (a message, a reply, a notice) reads as its kind.
    pub words: String,
}

/// `words +2 −1`, as each app draws a line's counts after its words.
fn counted(words: String, counts: Option<LineCounts>) -> String {
    match counts {
        Some(c) => format!("{words} +{} \u{2212}{}", c.added, c.removed),
        None => words,
    }
}

fn row_words(row: &ChatRow, now: f64) -> String {
    match &row.kind {
        RowKind::User { queued: true } => "user (queued)".into(),
        RowKind::User { .. } => "user".into(),
        RowKind::Agent => "agent".into(),
        RowKind::Thought => words::thought(row, now),
        RowKind::Tool { .. } => {
            let w = words::tool_words(row).expect("a tool row has words");
            let line = counted(w.label, w.counts);
            match w.reason {
                Some(reason) => format!("{line} · {reason}"),
                None => line,
            }
        }
        RowKind::Mode => "mode".into(),
        RowKind::Notice => "notice".into(),
        RowKind::Error => "error".into(),
        RowKind::Card => "card".into(),
    }
}

/// The chat `rows` lay out under `layout`, as lines with their words at `now` (seconds since 1970).
#[uniffi::export]
pub fn chat_lines(rows: Vec<ChatRow>, layout: ChatLayout, busy: bool, now: f64) -> Vec<ChatLine> {
    layout::items(&rows, &layout, busy)
        .into_iter()
        .map(|item| {
            let members: Vec<ChatRow> = item.rows.iter().map(|&i| rows[i as usize].clone()).collect();
            let words = match item.kind {
                ItemKind::Row => row_words(&members[0], now),
                ItemKind::Tools => words::run_words(&members),
                ItemKind::Work => {
                    let w = words::work_words(&members, item.turn, layout.work_summary);
                    // A finished work line shows the lines its calls changed, when there are any.
                    let total = edits::totals(&members);
                    let changed = !members.iter().any(|r| r.open) && total.added + total.removed > 0;
                    counted(w, changed.then_some(total))
                }
                ItemKind::Edits => {
                    let card = edits::card(edits::files(&members), layout.edits_shown, false);
                    let mut parts = vec![counted(card.title, Some(LineCounts { added: card.added, removed: card.removed }))];
                    for file in &card.files[..card.listed as usize] {
                        parts.push(counted(file.path.clone(), Some(LineCounts { added: file.added, removed: file.removed })));
                    }
                    if let Some(rest) = card.rest {
                        parts.push(counted(rest.words, Some(LineCounts { added: rest.added, removed: rest.removed })));
                    }
                    parts.join(" | ")
                }
            };
            ChatLine { item: item.kind, rows: item.rows, words }
        })
        .collect()
}

#[cfg(test)]
mod tests;
