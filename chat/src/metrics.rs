//! The numbers both apps size and space a chat with: the type sizes a line takes from the body
//! size, the gaps between turns and parts, and the line spacing a line height asks for.

use serde::{Deserialize, Serialize};

/// `chat.density`: how much room turns and the parts of a reply get.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Density {
    Compact,
    Comfortable,
    Spacious,
}

/// Points between the pieces of a chat at one density.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct ChatGaps {
    /// Above a message that starts a turn.
    pub turn: f64,
    /// Between a message and the reply under it.
    pub reply: f64,
    /// Between the parts of one reply.
    pub part: f64,
}

/// The table both apps read. The sizes are what an app uses when wheeld sends no value for the
/// setting; wheeld's settings table (`daemon/src/settings.rs`) gives the same defaults.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct ChatMetrics {
    /// `chat.font.size`, points.
    pub size: f64,
    /// `chat.line_height`, a multiple of the size.
    pub line_height: f64,
    /// `chat.paragraph_spacing`, points.
    pub paragraph_spacing: f64,
    /// `chat.list.spacing`, points.
    pub list_spacing: f64,
    /// `code.size`, points.
    pub code_size: f64,
    /// `code.block.spacing`, points above a code block.
    pub code_block_spacing: f64,
    /// `chat.images.max_height`, points.
    pub image_max_height: f64,
    /// The widest a conversation is while `chat.limit_width` is on, points.
    pub max_width: f64,
    /// Tool, reasoning and permission lines are this many points under the body size.
    pub line_step: f64,
    /// Times, counts and settings are this many points under the body size.
    pub meta_step: f64,
    /// A font's own line height as a multiple of its size, which line spacing adds to.
    pub font_line_height: f64,
}

pub const METRICS: ChatMetrics = ChatMetrics {
    size: 14.0,
    line_height: 1.625,
    paragraph_spacing: 14.0,
    list_spacing: 0.0,
    code_size: 12.0,
    code_block_spacing: 18.0,
    image_max_height: 220.0,
    max_width: 736.0,
    line_step: 1.0,
    meta_step: 3.0,
    font_line_height: 1.2,
};

/// How a heading of one level sits: its size as a multiple of the body's, and the points above and
/// below it.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct HeadingMetrics {
    pub scale: f64,
    pub above: f64,
    pub below: f64,
}

/// A heading's lines sit this many times its size apart.
pub const HEADING_LINE_HEIGHT: f64 = 1.25;

#[uniffi::export]
pub fn heading_metrics(level: u8) -> HeadingMetrics {
    match level {
        0 | 1 => HeadingMetrics { scale: 1.714, above: 36.0, below: 8.0 },
        2 => HeadingMetrics { scale: 1.5, above: 32.0, below: 8.0 },
        3 => HeadingMetrics { scale: 1.25, above: 26.0, below: 6.0 },
        _ => HeadingMetrics { scale: 1.0, above: 20.0, below: 4.0 },
    }
}

/// Whether a reply `width` points wide is too narrow for the parts of a card side by side
/// (`tags::reply_tags`).
#[uniffi::export]
pub fn narrow(width: f64) -> bool {
    width < 480.0
}

#[uniffi::export]
pub fn chat_metrics() -> ChatMetrics {
    METRICS
}

/// The gaps at `density`.
#[uniffi::export]
pub fn chat_gaps(density: Density) -> ChatGaps {
    match density {
        Density::Compact => ChatGaps { turn: 14.0, reply: 8.0, part: 4.0 },
        Density::Comfortable => ChatGaps { turn: 24.0, reply: 12.0, part: 8.0 },
        Density::Spacious => ChatGaps { turn: 36.0, reply: 18.0, part: 12.0 },
    }
}

/// Extra points between the lines of text of `size` at `line_height`, over the font's own line
/// height.
#[uniffi::export]
pub fn line_spacing(size: f64, line_height: f64) -> f64 {
    (size * (line_height - METRICS.font_line_height)).max(0.0)
}

/// Points between two blocks of body text set `points` apart, as a stylesheet draws them: the gap
/// plus the whole line spacing, half from below the upper block's last line and half from above
/// the lower block's first.
#[uniffi::export]
pub fn block_gap(points: f64, size: f64, line_height: f64) -> f64 {
    points + line_spacing(size, line_height)
}
