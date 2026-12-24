//! A reply's maths, typeset with RaTeX as SVG and drawn by GPUI. A `$$…$$` formula is a block of
//! its own; a `$…$` one sits in its line, on room `markdown::formula_room` leaves in the text, so
//! the line still wraps and selects. A formula that does not parse stays as written. `/state` lists
//! what drew under `chat_maths`.
use gpui::{App, Bounds, Corners, Pixels, SvgRenderer, point, px, size};
use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_svg::{SvgOptions, render_to_svg};
use ratex_types::{Color, MathStyle};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, HashMap}, rc::Rc, sync::Arc};

/// One formula drawn: its picture, and its size and depth below the baseline, in points.
pub struct Formula {
    pub image: Arc<gpui::RenderImage>,
    pub width: f32,
    pub height: f32,
    pub depth: f32,
}

/// (TeX, set on its own line, colour, text size in tenths of a point).
type Key = (String, bool, u32, u32);

#[derive(Default)]
pub struct Formulas {
    /// The renderer, taken from the app once.
    renderer: RefCell<Option<SvgRenderer>>,
    /// A narrow no-break space's width per point of text, by chat font.
    spaces: RefCell<HashMap<&'static str, f32>>,
    drawn: RefCell<HashMap<Key, Result<Rc<Formula>, String>>>,
    /// What each agent's replies drew, by TeX.
    shown: RefCell<BTreeMap<String, BTreeMap<String, Value>>>,
}

/// Margin around the glyphs, so an italic's overshoot is not cut off.
const PAD: f32 = 1.;

impl Formulas {
    /// Take what typesetting needs from the app, for text set in `family`.
    pub fn ready(&self, family: &'static str, cx: &App) {
        self.renderer.borrow_mut().get_or_insert_with(|| cx.svg_renderer());
        self.spaces.borrow_mut().entry(family).or_insert_with(|| {
            let text = cx.text_system();
            let font = text.resolve_font(&gpui::font(family));
            text.advance(font, px(100.), '\u{202F}').map(|a| f32::from(a.width) / 100.).ok().filter(|w| *w > 0.).unwrap_or(0.2)
        });
    }

    /// A narrow no-break space's width in `family` at `text_size` points.
    pub fn space(&self, family: &str, text_size: f32) -> f32 {
        self.spaces.borrow().get(family).copied().unwrap_or(0.2) * text_size
    }

    /// `tex` drawn at `text_size` points in `rgb`, or why it cannot be.
    pub fn draw(&self, tex: &str, display: bool, rgb: u32, text_size: f32) -> Result<Rc<Formula>, String> {
        let renderer = self.renderer.borrow().clone().ok_or_else(|| "not ready".to_owned())?;
        let mut drawn = self.drawn.borrow_mut();
        if drawn.len() > 512 {
            drawn.clear();
        }
        drawn.entry((tex.to_owned(), display, rgb, (text_size * 10.) as u32)).or_insert_with(|| {
            let (svg, width, height, depth) = typeset(tex, display, rgb, text_size)?;
            let image = renderer.render_single_frame(svg.as_bytes(), 1.).map_err(|e| format!("Cannot draw the formula: {e}"))?;
            Ok(Rc::new(Formula { image, width, height, depth }))
        }).clone()
    }

    /// Record what a reply drew for `tex`, for `/state`.
    pub fn show(&self, agent: &str, tex: &str, display: bool, drawn: Result<(f32, f32), &str>) {
        let entry = match drawn {
            Ok((width, height)) => json!({"tex": tex, "display": display, "drawn": true, "width": width, "height": height}),
            Err(error) => json!({"tex": tex, "display": display, "drawn": false, "error": error}),
        };
        self.shown.borrow_mut().entry(agent.to_owned()).or_default().insert(tex.to_owned(), entry);
    }

    pub fn json(&self) -> Value {
        Value::Object(self.shown.borrow().iter().map(|(agent, shown)| (agent.clone(), shown.values().cloned().collect())).collect())
    }
}

/// `tex` as an SVG `text_size` points per em, with its width, height and depth in points.
fn typeset(tex: &str, display: bool, rgb: u32, text_size: f32) -> Result<(String, f32, f32, f32), String> {
    let nodes = ratex_parser::parser::parse(tex).map_err(|e| e.to_string())?;
    let channel = |shift: u32| ((rgb >> shift) & 0xff) as f32 / 255.;
    let options = LayoutOptions {
        style: if display { MathStyle::Display } else { MathStyle::Text },
        color: Color { r: channel(16), g: channel(8), b: channel(0), a: 1. },
        ..LayoutOptions::default()
    };
    let list = to_display_list(&layout(&nodes, &options));
    let svg = render_to_svg(&list, &SvgOptions { font_size: f64::from(text_size), padding: f64::from(PAD), embed_glyphs: true, ..SvgOptions::default() });
    let points = |em: f64| em as f32 * text_size;
    Ok((svg, points(list.width) + 2. * PAD, points(list.height + list.depth) + 2. * PAD, points(list.depth) + PAD))
}

/// Paint `formula`, scaled by `scale`, from `left` with its baseline at `baseline`.
pub fn paint(formula: &Formula, scale: f32, left: Pixels, baseline: Pixels, window: &mut gpui::Window) {
    let (w, h) = (px(formula.width * scale), px(formula.height * scale));
    let top = baseline - px((formula.height - formula.depth) * scale);
    let _ = window.paint_image(Bounds::new(point(left, top), size(w, h)), Corners::default(), formula.image.clone(), 0, false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_formula_typesets_and_a_broken_one_says_why() {
        let (svg, width, height, depth) = typeset(r"e^{i\pi}+1=0", false, 0xffffff, 16.).expect("Euler did not typeset");
        assert!(svg.contains("<svg") && svg.contains("<path") && width > 50. && height > depth, "{width}x{height}");
        assert!(!typeset(r"\frac{1}{", false, 0, 16.).expect_err("half a fraction typeset").is_empty());
    }
}
