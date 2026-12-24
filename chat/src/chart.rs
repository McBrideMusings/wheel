//! The ```` ```chart ```` layout as the iPhone takes it: `wheel-charts` shapes with colours
//! resolved to a value or one of the four neutrals the app themes.

use wheel_charts::{Anchor, Color, Item};

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum ChartColor {
    Value { rgb: u32 },
    Grid,
    Axis,
    Text,
    Dim,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum ChartAnchor {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, Debug, PartialEq, uniffi::Record)]
pub struct ChartPoint {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Debug, PartialEq, uniffi::Enum)]
pub enum ChartItem {
    Rect { x: f64, y: f64, w: f64, h: f64, color: ChartColor, radius: f64 },
    Line { points: Vec<ChartPoint>, color: ChartColor, width: f64, dashed: bool },
    Polygon { points: Vec<ChartPoint>, color: ChartColor, opacity: f64 },
    Circle { cx: f64, cy: f64, r: f64, color: ChartColor },
    Text { x: f64, y: f64, text: String, size: f64, anchor: ChartAnchor, color: ChartColor },
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartLegend {
    pub name: String,
    pub color: ChartColor,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartDatum {
    pub label: String,
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartScene {
    pub width: f64,
    pub height: f64,
    pub items: Vec<ChartItem>,
    pub legend: Vec<ChartLegend>,
    pub data: Vec<ChartDatum>,
    pub marks: Vec<String>,
    pub rows: u32,
    pub description: String,
}

/// The chart drawn, or why it cannot be.
#[derive(Clone, Debug, PartialEq, uniffi::Record)]
pub struct ChartResult {
    pub scene: Option<ChartScene>,
    pub error: Option<String>,
}

fn color(c: Color) -> ChartColor {
    match c {
        Color::Grid => ChartColor::Grid,
        Color::Axis => ChartColor::Axis,
        Color::Text => ChartColor::Text,
        Color::Dim => ChartColor::Dim,
        other => ChartColor::Value { rgb: other.rgb(0, 0, 0, 0) },
    }
}

fn points(p: Vec<(f64, f64)>) -> Vec<ChartPoint> {
    p.into_iter().map(|(x, y)| ChartPoint { x, y }).collect()
}

fn item(i: Item) -> ChartItem {
    match i {
        Item::Rect { x, y, w, h, color: c, radius } => ChartItem::Rect { x, y, w, h, color: color(c), radius },
        Item::Line { points: p, color: c, width, dashed } => ChartItem::Line { points: points(p), color: color(c), width, dashed },
        Item::Polygon { points: p, color: c, opacity } => ChartItem::Polygon { points: points(p), color: color(c), opacity },
        Item::Circle { cx, cy, r, color: c } => ChartItem::Circle { cx, cy, r, color: color(c) },
        Item::Text { x, y, text, size, anchor, color: c } => {
            let anchor = match anchor {
                Anchor::Start => ChartAnchor::Start,
                Anchor::Middle => ChartAnchor::Middle,
                Anchor::End => ChartAnchor::End,
            };
            ChartItem::Text { x, y, text, size, anchor, color: color(c) }
        }
    }
}

/// Lay out the chart in `source` `width` points wide, `height` tall unless it says otherwise.
#[uniffi::export]
pub fn chart(source: String, width: f64, height: f64, text_size: f64) -> ChartResult {
    match wheel_charts::render(&source, width, height, text_size) {
        Ok(s) => ChartResult {
            scene: Some(ChartScene {
                width: s.width,
                height: s.height,
                items: s.items.into_iter().map(item).collect(),
                legend: s.legend.into_iter().map(|l| ChartLegend { name: l.name, color: color(l.color) }).collect(),
                data: s.data.into_iter().map(|d| ChartDatum { label: d.label, x: d.x, y: d.y, w: d.w, h: d.h }).collect(),
                marks: s.marks.into_iter().map(str::to_owned).collect(),
                rows: s.rows as u32,
                description: s.description,
            }),
            error: None,
        },
        Err(e) => ChartResult { scene: None, error: Some(e) },
    }
}

/// Whether a fence's language hint names a chart.
#[uniffi::export]
pub fn is_chart(language: Option<String>) -> bool {
    wheel_charts::is_chart(language.as_deref())
}
