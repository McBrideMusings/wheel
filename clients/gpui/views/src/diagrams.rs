//! A reply's Mermaid diagrams and SVG pictures: a ```svg block is cleaned and drawn as it is; a
//! ```mermaid block is laid out as SVG by `wheel-diagrams`
//! and drawn to a picture by GPUI's SVG renderer once per source, in the client, in the chat's palette, and shown in the code block's frame
//! in place of its source. A block that does not parse keeps its source with the parse error under
//! it. `/state` lists every diagram a reply drew under `chat_diagrams`, by agent.
use crate::chat::{CODE_BG, CODE_DIM, CODE_PLAIN, Texts, code_frame};
use gpui::{App, InteractiveElement as _, IntoElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, StyledImage as _, canvas, div, px, relative};
use serde_json::{Value, json};
use std::{cell::RefCell, collections::{BTreeMap, HashMap, HashSet}, rc::Rc, sync::Arc};
use wheel_plugin_view::symbols::symbol;

/// The tallest a diagram is drawn, in points; a taller one is scaled down to it.
pub const MAX_HEIGHT: f32 = 420.;

/// One block's source as drawn: its picture and natural size, or why it did not parse.
pub enum Drawing {
    Drawn { image: Arc<gpui::RenderImage>, width: f32, height: f32 },
    Failed(String),
}

/// One agent's drawn diagrams, by (row, nth Mermaid block in it).
type Shown = BTreeMap<(usize, usize), Value>;

/// Every diagram the transcripts drew, by source, and what each reply showed.
#[derive(Default)]
pub struct Diagrams {
    /// Typeset maths, held here as one more thing a reply draws as a picture.
    pub formulas: crate::maths::Formulas,
    /// The picture each chat has open over its pane.
    pub lightbox: crate::lightbox::Lightbox,
    drawn: RefCell<HashMap<(Kind, String), Rc<Drawing>>>,
    /// Per agent, each (row, nth Mermaid block in it) a reply drew: whether it is a picture, its drawn size, its error.
    shown: RefCell<HashMap<String, Shown>>,
    /// The diagrams showing their source, by (agent, row, nth).
    source: Rc<RefCell<HashSet<(Place, String)>>>,
    /// Where each diagram's source toggle was last painted.
    toggles: Rc<RefCell<HashMap<Place, (f32, f32)>>>,
}

type Place = (String, usize, usize);

pub use wheel_diagrams::is_mermaid;

/// The fences drawn as pictures.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Mermaid,
    Svg,
}

impl Kind {
    /// The kind a fence's language hint names, if either.
    pub fn of(language: Option<&str>) -> Option<Kind> {
        if is_mermaid(language) {
            return Some(Kind::Mermaid);
        }
        language.is_some_and(|l| l.trim().eq_ignore_ascii_case("svg")).then_some(Kind::Svg)
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Mermaid => "mermaid",
            Kind::Svg => "svg",
        }
    }
}

/// The chat's palette (`block_el`'s colours).
fn palette() -> wheel_diagrams::Palette {
    let c = |s: &str| s.to_owned();
    wheel_diagrams::Palette {
        background: format!("#{CODE_BG:06x}"),
        fill: c("#1a2621"),
        fill_alt: c("#22302a"),
        ground: c("#141d19"),
        border: c("#7fb89a"),
        cluster_border: c("#3d5247"),
        line: c("#8fa89b"),
        text: c("#d9e8e1"),
    }
}

/// `source` laid out as SVG with its natural size, or the parse error.
pub fn layout(source: &str) -> Result<(String, f32, f32), String> {
    wheel_diagrams::layout(source, &palette())
}

/// `source` laid out and drawn to a picture now, so its first frame already shows it.
fn draw(source: &str, cx: &App) -> Drawing {
    match layout(source) {
        Ok((svg, width, height)) => match cx.svg_renderer().render_single_frame(svg.as_bytes(), 1.) {
            Ok(image) => Drawing::Drawn { image, width, height },
            Err(e) => Drawing::Failed(format!("Cannot draw the SVG: {e}")),
        },
        Err(e) => Drawing::Failed(e),
    }
}

/// The widest an SVG is drawn, in points.
const MAX_WIDTH: f32 = 1200.;

/// An agent's SVG cleaned (`wheel_chat::svg`) and drawn to a picture at the size it shows.
fn draw_svg(source: &str, cx: &App) -> Drawing {
    let clean = match wheel_chat::svg::clean(source) {
        Ok(clean) => clean,
        Err(e) => return Drawing::Failed(e),
    };
    let (width, height) = match wheel_diagrams::svg_size(&clean) {
        Ok(size) => size,
        Err(e) => return Drawing::Failed(e),
    };
    let wide = (MAX_WIDTH / width.max(1.)).min(1.);
    let scale = wide.min(MAX_HEIGHT / height.max(1.));
    match cx.svg_renderer().render_single_frame(clean.as_bytes(), scale) {
        Ok(image) => Drawing::Drawn { image, width: width * wide, height: height * wide },
        Err(e) => Drawing::Failed(format!("Cannot draw the SVG: {e}")),
    }
}

/// The most pixels across a picture opened in the lightbox is drawn at.
/// GPUI's renderer draws an SVG at `SMOOTH` times the scale asked for.
const SHARP: f32 = 4096.;
const SMOOTH: f32 = 2.;

/// `source` drawn for the lightbox, large enough to stay sharp zoomed, with its size in points.
fn draw_large(kind: Kind, source: &str, cx: &App) -> Option<(Arc<gpui::RenderImage>, (f32, f32))> {
    let (svg, width, height) = match kind {
        Kind::Mermaid => layout(source).ok()?,
        Kind::Svg => {
            let clean = wheel_chat::svg::clean(source).ok()?;
            let (width, height) = wheel_diagrams::svg_size(&clean).ok()?;
            (clean, width, height)
        }
    };
    let scale = (SHARP / width.max(height).max(1.) / SMOOTH).min(2.);
    let image = cx.svg_renderer().render_single_frame(svg.as_bytes(), scale).ok()?;
    Some((image, (width, height)))
}

/// The drawn size of a `width` by `height` diagram: its own, scaled down to `MAX_HEIGHT` tall.
pub fn fitted(width: f32, height: f32) -> (f32, f32) {
    let scale = (MAX_HEIGHT / height.max(1.)).min(1.);
    (width * scale, height * scale)
}

impl Diagrams {
    /// The drawing of `source`, made once per source while a reply streams and redraws.
    fn drawing(&self, kind: Kind, source: &str, cx: &App) -> Rc<Drawing> {
        let mut drawn = self.drawn.borrow_mut();
        if drawn.len() > 64 {
            drawn.clear();
        }
        drawn
            .entry((kind, source.to_owned()))
            .or_insert_with(|| Rc::new(if kind == Kind::Svg { draw_svg(source, cx) } else { draw(source, cx) }))
            .clone()
    }

    /// Every diagram each agent's replies drew, as `/state` lists them.
    pub fn json(&self) -> Value {
        let toggles = self.toggles.borrow();
        Value::Object(self.shown.borrow().iter().map(|(agent, shown)| {
            let entries = shown.iter().map(|(&(row, nth), entry)| {
                let mut entry = entry.clone();
                entry["toggle"] = json!(toggles.get(&(agent.clone(), row, nth)));
                entry
            });
            (agent.clone(), Value::Array(entries.collect()))
        }).collect())
    }

    /// The header button that swaps the diagram at `place` with its source.
    fn toggle(&self, place: Place, code: String, showing_source: bool, texts: &Texts) -> gpui::AnyElement {
        let (name, tip) = if showing_source { ("photo", "Show the diagram") } else { ("chevron.left.forwardslash.chevron.right", "Show the source") };
        let size = (wheel_chat::metrics::METRICS.size - wheel_chat::metrics::METRICS.meta_step) as f32;
        let icon = symbol(texts.symbols, texts.raster, name, size, CODE_DIM).unwrap_or_else(|| div().child(tip).into_any_element());
        let (source, toggles, painted) = (self.source.clone(), self.toggles.clone(), place.clone());
        div()
            .id(gpui::ElementId::Name(format!("source-{}-{}-{}", place.0, place.1, place.2).into()))
            .relative()
            .min_w(px(16.))
            .flex()
            .justify_center()
            .cursor_pointer()
            .tooltip(wheel_plugin_view::tooltip::tip(tip))
            .child(icon)
            .child(canvas(move |bounds, _, _| {
                let middle = bounds.center();
                toggles.borrow_mut().insert(painted, (f32::from(middle.x), f32::from(middle.y)));
            }, |_, _, _, _| ()).absolute().size_full())
            .on_mouse_down(MouseButton::Left, move |_, window, cx: &mut App| {
                cx.stop_propagation();
                let mut source = source.borrow_mut();
                let key = (place.clone(), code.clone());
                if !source.remove(&key) {
                    source.insert(key);
                }
                window.refresh();
            })
            .into_any_element()
    }
}

/// The element a closed Mermaid or SVG block in a reply draws (an open one, still streaming, stays code): the diagram in the code block's frame, or the
/// parse error, under which the caller draws the source as a code block.
pub fn diagram_el(kind: Kind, code: &str, texts: &mut Texts, cx: &App) -> Result<gpui::Div, String> {
    let drawing = texts.diagrams.drawing(kind, code, cx);
    let nth = texts.diagram;
    texts.diagram += 1;
    let mut entry = json!({"row": texts.row, "block": nth, "kind": kind.name(), "drawn": false, "width": 0, "height": 0, "error": null, "lines": code.lines().count()});
    let el = match &*drawing {
        Drawing::Drawn { image, width, height } => {
            let (w, h) = fitted(*width, *height);
            entry["drawn"] = json!(true);
            entry["width"] = json!(w);
            entry["height"] = json!(h);
            let place = (texts.agent.clone(), texts.row, nth);
            // Keyed by the text too: another diagram drawn in this place later starts as a diagram.
            let showing_source = texts.diagrams.source.borrow().contains(&(place.clone(), code.to_owned()));
            entry["source"] = json!(showing_source);
            let body = if showing_source {
                let words = texts.styled("code", code, &[], CODE_PLAIN, None, false);
                div().px(px(12.)).pt(px(4.)).pb(px(10.)).font_family(crate::chat::MONO).text_size(px(wheel_chat::metrics::METRICS.code_size as f32)).line_height(relative(1.5)).child(words)
            } else {
                let picture = gpui::img(gpui::ImageSource::Render(image.clone())).w(px(w)).h(px(h)).max_w_full().object_fit(gpui::ObjectFit::Contain);
                let pane = texts.pictures.scope();
                let picture = if texts.diagrams.lightbox.draws(&pane) {
                    let (lightbox, source) = (texts.diagrams.lightbox.clone(), code.to_owned());
                    div().p_2().child(div()
                        .id(gpui::ElementId::Name(format!("open-diagram-{}-{}-{nth}", texts.agent, texts.row).into()))
                        .cursor_pointer()
                        .child(picture)
                        .on_click(move |_, window, cx: &mut App| {
                            if let Some((image, natural)) = draw_large(kind, &source, cx) {
                                lightbox.show(&pane, gpui::ImageSource::Render(image), natural, kind.name());
                                window.refresh();
                            }
                        }))
                } else {
                    div().p_2().child(picture)
                };
                texts.hidden(code, picture)
            };
            let toggle = texts.diagrams.toggle(place, code.to_owned(), showing_source, texts);
            Ok(code_frame(kind.name(), code.to_owned(), format!("copy-diagram-{}-{nth}", texts.row), Some(toggle), body, texts))
        }
        Drawing::Failed(error) => {
            entry["error"] = json!(error);
            Err(error.clone())
        }
    };
    texts.diagrams.shown.borrow_mut().entry(texts.agent.clone()).or_default().insert((texts.row, nth), entry);
    el
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flowchart_draws_and_garbage_says_why() {
        let (svg, width, height) = layout("flowchart LR\n  A[Start] --> B{Ready?}\n  B -->|yes| C[Ship]\n  B -->|no| A").expect("the flowchart did not lay out");
        assert!(svg.contains("<svg") && width > 100. && height > 20., "{width}x{height}");
        let error = layout("flowchart LR\n  A --> \n  ((((").expect_err("garbage laid out");
        assert!(!error.is_empty());
        assert!(is_mermaid(Some("Mermaid")) && !is_mermaid(Some("rust")) && !is_mermaid(None));
        assert_eq!(fitted(200., 840.), (100., 420.));
        assert!(Kind::of(Some("SVG")) == Some(Kind::Svg) && Kind::of(Some("mermaid")) == Some(Kind::Mermaid) && Kind::of(Some("xml")).is_none());
    }
}
