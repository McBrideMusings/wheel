//! Paints `wheel-charts` shapes with GPUI, for a reply's ```` ```chart ```` block and a page's
//! `Chart` component alike. `/state` lists every chart a reply drew under `chat_charts`, by agent.

use gpui::{App, Pixels, TextAlign, Window, px, rgb};
use gpui_component::plot::{IntoPlot, Plot, label::{PlotLabel, Text}};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, HashMap}, rc::Rc};
pub use wheel_charts::{Color, Item, Scene, is_chart};
use wheel_gpui_core::racks;

/// The height a reply's chart takes unless it asks for another or needs more.
pub const HEIGHT: f32 = 200.;
/// The width a chart is measured at to learn its height and legend before it has bounds.
const NOMINAL: f64 = 600.;
const TEXT: f64 = 10.;

pub fn color(c: Color) -> gpui::Hsla {
    rgb(c.rgb(racks::SURFACE_CONTROL, racks::LINE_DIVIDER, racks::TEXT_PRIMARY, racks::TEXT_SECONDARY)).into()
}

/// A chart source laid out, kept by the width it was last painted at.
pub struct Chart {
    pub source: String,
    height: f32,
    /// The layout at [`NOMINAL`] width: its height and legend hold at any width.
    pub measured: Rc<Scene>,
    painted: RefCell<Option<(u32, Rc<Scene>)>>,
}

impl Chart {
    pub fn new(source: &str, height: f32) -> Result<Rc<Chart>, String> {
        let measured = Rc::new(wheel_charts::render(source, NOMINAL, f64::from(height), TEXT)?);
        Ok(Rc::new(Chart { source: source.to_owned(), height, measured, painted: RefCell::default() }))
    }

    pub fn height(&self) -> f32 {
        self.measured.height as f32
    }

    fn at(&self, width: f32) -> Rc<Scene> {
        let key = width.round() as u32;
        if let Some((w, s)) = &*self.painted.borrow()
            && *w == key
        {
            return s.clone();
        }
        let scene = wheel_charts::render(&self.source, f64::from(width), f64::from(self.height), TEXT).map(Rc::new).unwrap_or_else(|_| self.measured.clone());
        *self.painted.borrow_mut() = Some((key, scene.clone()));
        scene
    }

    /// What `/state` lists for the chart.
    pub fn json(&self) -> Value {
        let s = &self.measured;
        json!({"mark": s.marks.join("+"), "rows": s.rows, "x": s.categories, "series": s.legend.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), "data": s.data.iter().map(|d| d.label.as_str()).collect::<Vec<_>>()})
    }
}

/// The shapes, painted into the plot's bounds.
#[derive(IntoPlot)]
pub struct ChartPlot {
    pub chart: Rc<Chart>,
}

impl Plot for ChartPlot {
    fn paint(&mut self, bounds: gpui::Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let scene = self.chart.at(f32::from(bounds.size.width));
        let o = bounds.origin;
        let at = |x: f64, y: f64| gpui::point(o.x + px(x as f32), o.y + px(y as f32));
        let mut labels = Vec::new();
        for item in &scene.items {
            match item {
                Item::Rect { x, y, w, h, color: c, radius } => {
                    let area = gpui::Bounds::new(at(*x, *y), gpui::size(px(*w as f32), px(*h as f32)));
                    window.paint_quad(gpui::quad(area, px(*radius as f32), color(*c), px(0.), color(*c), gpui::BorderStyle::default()));
                }
                Item::Circle { cx, cy, r, color: c } => {
                    let area = gpui::Bounds::new(at(cx - r, cy - r), gpui::size(px(2. * *r as f32), px(2. * *r as f32)));
                    window.paint_quad(gpui::quad(area, px(*r as f32), color(*c), px(0.), color(*c), gpui::BorderStyle::default()));
                }
                Item::Line { points, color: c, width, dashed } => {
                    let mut path = gpui::PathBuilder::stroke(px(*width as f32));
                    if *dashed {
                        path = path.dash_array(&[px(5.), px(3.)]);
                    }
                    for (i, p) in points.iter().enumerate() {
                        if i == 0 { path.move_to(at(p.0, p.1)) } else { path.line_to(at(p.0, p.1)) }
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, color(*c));
                    }
                }
                Item::Polygon { points, color: c, opacity } => {
                    let mut path = gpui::PathBuilder::fill();
                    for (i, p) in points.iter().enumerate() {
                        if i == 0 { path.move_to(at(p.0, p.1)) } else { path.line_to(at(p.0, p.1)) }
                    }
                    path.close();
                    if let Ok(path) = path.build() {
                        let mut fill = color(*c);
                        fill.a = *opacity as f32;
                        window.paint_path(path, fill);
                    }
                }
                Item::Text { x, y, text, size, anchor, color: c } => {
                    let align = match anchor {
                        wheel_charts::Anchor::Start => TextAlign::Left,
                        wheel_charts::Anchor::Middle => TextAlign::Center,
                        wheel_charts::Anchor::End => TextAlign::Right,
                    };
                    let origin = gpui::point(px(*x as f32), px((y - size * 0.6) as f32));
                    labels.push(Text::new(text.clone(), origin, color(*c)).font_size(px(*size as f32)).align(align));
                }
            }
        }
        PlotLabel::new(labels).paint(&bounds, window, cx);
    }
}

/// One agent's drawn charts, by (row, nth chart block in it).
pub type Shown = BTreeMap<(usize, usize), Value>;

/// A block's chart, or why it cannot be drawn.
pub type Parsed = Result<Rc<Chart>, String>;

/// What each agent's replies showed.
#[derive(Default)]
pub struct Charts {
    pub shown: RefCell<HashMap<String, Shown>>,
}

/// [`Chart::new`] once per source and height: a redraw with the same data reads and lays out nothing.
pub fn cached(source: &str, height: f32) -> Parsed {
    thread_local!(static PARSED: RefCell<HashMap<(String, u32), Parsed>> = RefCell::default());
    PARSED.with_borrow_mut(|parsed| {
        if parsed.len() > 64 {
            parsed.clear();
        }
        parsed.entry((source.to_owned(), height.to_bits())).or_insert_with(|| Chart::new(source, height)).clone()
    })
}

impl Charts {

    /// Every chart each agent's replies drew, as `/state` lists them.
    pub fn json(&self) -> Value {
        Value::Object(self.shown.borrow().iter().map(|(agent, shown)| (agent.clone(), Value::Array(shown.values().cloned().collect()))).collect())
    }
}
