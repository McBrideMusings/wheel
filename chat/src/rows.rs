//! The rows a chat lays out, as each app hands them to the library: what a row is and when it
//! ran, without the reply text the layout never reads.

use serde::{Deserialize, Serialize};

/// One part of what a tool call sent, as wheeld's `tool_call` event carries it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToolPart {
    Text {
        text: String,
    },
    /// A file change; `old_text` is none for a new file.
    Diff {
        path: String,
        #[serde(default)]
        old_text: Option<String>,
        new_text: String,
    },
    /// A content type the app does not know.
    #[serde(other)]
    Other,
}

/// What a row is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "row", rename_all = "snake_case")]
pub enum RowKind {
    /// A message the person sent; `queued` while it waits for its turn to start.
    User {
        #[serde(default)]
        queued: bool,
    },
    Agent,
    Thought,
    Tool {
        title: String,
        kind: String,
        status: String,
        #[serde(default)]
        content: Vec<ToolPart>,
        /// What the call ran on when `title` is the agent's own description of it.
        #[serde(default)]
        detail: Option<String>,
    },
    Plan,
    Mode,
    Notice,
    Error,
    Card,
}

/// One transcript row. Times are seconds since 1970 on the app's clock.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, uniffi::Record)]
pub struct ChatRow {
    pub id: i64,
    #[serde(flatten)]
    pub kind: RowKind,
    /// When the row's first event arrived; none for replayed history.
    #[serde(default)]
    pub started: Option<f64>,
    /// When a tool call or thought ended; none while it runs and for replayed history.
    #[serde(default)]
    pub ended: Option<f64>,
    /// A tool call or thought still in progress.
    #[serde(default)]
    pub open: bool,
    /// On a user row: the turn it started has ended.
    #[serde(default)]
    pub turn_done: bool,
    /// On a user row: when its turn ended.
    #[serde(default)]
    pub turn_ended: Option<f64>,
    /// On a user row: the person stopped the turn.
    #[serde(default)]
    pub turn_stopped: bool,
}

impl ChatRow {
    pub(crate) fn is_user(&self) -> bool {
        matches!(self.kind, RowKind::User { .. })
    }

    pub(crate) fn is_queued(&self) -> bool {
        matches!(self.kind, RowKind::User { queued: true })
    }

    pub(crate) fn is_tool(&self) -> bool {
        matches!(self.kind, RowKind::Tool { .. })
    }

    pub(crate) fn tool_kind(&self) -> Option<&str> {
        match &self.kind {
            RowKind::Tool { kind, .. } => Some(kind),
            _ => None,
        }
    }

    pub(crate) fn failed(&self) -> bool {
        matches!(&self.kind, RowKind::Tool { status, .. } if status == "failed")
    }

    /// How long the row ran: to `ended`, or to `now` while it is open. None with no start time,
    /// or when it ended with none.
    pub(crate) fn elapsed(&self, now: f64) -> Option<f64> {
        let started = self.started?;
        match self.ended {
            Some(ended) => Some((ended - started).max(0.0)),
            None if self.open => Some((now - started).max(0.0)),
            None => None,
        }
    }

    /// The diffs of a call that did not fail.
    pub(crate) fn diffs(&self) -> impl Iterator<Item = (&str, Option<&str>, &str)> {
        let content: &[ToolPart] = match &self.kind {
            RowKind::Tool { status, content, .. } if status != "failed" => content,
            _ => &[],
        };
        content.iter().filter_map(|part| match part {
            ToolPart::Diff { path, old_text, new_text } => Some((path.as_str(), old_text.as_deref(), new_text.as_str())),
            _ => None,
        })
    }
}
