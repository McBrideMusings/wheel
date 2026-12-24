//! A reply's ```` ```chart ```` block and the page `Chart` component: a subset of Vega-Lite read
//! here and laid out into positioned shapes that each app paints natively (ADR-0082). No platform,
//! no fonts, no theme: text widths are estimated and colours are roles.

mod layout;
pub mod spec;

pub use layout::layout;
pub use spec::{Mark, Spec, parse};

/// The series colours, in the order series take them.
pub const SERIES: [u32; 6] = [0x7FB89A, 0x6AA6D6, 0xD9A55B, 0xC47FB8, 0xD07A6A, 0x9A8FD6];

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Color {
    /// The nth series, taken from [`SERIES`] in turn.
    Series(u32),
    /// A continuous scale's low (0) to high (1) end.
    Ramp(f64),
    Grid,
    Axis,
    Text,
    Dim,
    /// A colour the block named.
    Rgb(u32),
}

impl Color {
    /// The colour as `0xrrggbb`, given the app's four neutral colours.
    pub fn rgb(self, grid: u32, axis: u32, text: u32, dim: u32) -> u32 {
        match self {
            Color::Series(n) => SERIES[n as usize % SERIES.len()],
            Color::Ramp(f) => {
                let f = f.clamp(0., 1.);
                let mix = |a: u32, b: u32| (a as f64 + (b as f64 - a as f64) * f).round() as u32;
                (mix(0x24, 0x9F) << 16) | (mix(0x3A, 0xE0) << 8) | mix(0x4A, 0xB8)
            }
            Color::Grid => grid,
            Color::Axis => axis,
            Color::Text => text,
            Color::Dim => dim,
            Color::Rgb(c) => c,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Anchor {
    Start,
    Middle,
    End,
}

/// One shape, in points from the chart's top left.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Rect { x: f64, y: f64, w: f64, h: f64, color: Color, radius: f64 },
    Line { points: Vec<(f64, f64)>, color: Color, width: f64, dashed: bool },
    Polygon { points: Vec<(f64, f64)>, color: Color, opacity: f64 },
    Circle { cx: f64, cy: f64, r: f64, color: Color },
    /// `y` is the text's vertical middle.
    Text { x: f64, y: f64, text: String, size: f64, anchor: Anchor, color: Color },
}

#[derive(Clone, Debug, PartialEq)]
pub struct LegendEntry {
    pub name: String,
    pub color: Color,
}

/// One drawn value, for a screen reader.
#[derive(Clone, Debug, PartialEq)]
pub struct Datum {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Scene {
    pub width: f64,
    /// What the chart needs, which may be more than the height asked for.
    pub height: f64,
    pub items: Vec<Item>,
    pub legend: Vec<LegendEntry>,
    pub data: Vec<Datum>,
    pub marks: Vec<&'static str>,
    pub categories: Vec<String>,
    pub rows: usize,
    pub description: String,
}

/// The chart in `source` laid out `width` wide, at least `height` tall unless the block says
/// otherwise, with labels `text_size` points high; or why it cannot be drawn.
pub fn render(source: &str, width: f64, height: f64, text_size: f64) -> Result<Scene, String> {
    std::panic::catch_unwind(|| layout(&parse(source)?, width, height, text_size))
        .unwrap_or_else(|_| Err("the chart's layout failed".into()))
}

/// Whether a fenced block's language names a chart.
pub fn is_chart(language: Option<&str>) -> bool {
    language.is_some_and(|l| l.trim().eq_ignore_ascii_case("chart"))
}

#[cfg(test)]
mod tests;
