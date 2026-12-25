//! Lucide's icons (ISC, `icons/LICENSE-lucide`), which both apps ship: the Mac draws an icon's SVG
//! and the iPhone, which has no SVG decoder, strokes it as the commands `icon_strokes` gives.
//! `icons/update-lucide.py` rewrites `icons/lucide.txt` from a Lucide release; `icons/wheel.txt`
//! holds Wheel's own icons, drawn on the same grid.
use std::{collections::HashMap, sync::OnceLock};
use svgtypes::{SimplePathSegment, SimplifyingPathParser};

const DATA: &str = include_str!("../icons/lucide.txt");
const OWN: &str = include_str!("../icons/wheel.txt");

/// Every icon's name and the markup inside its `<svg>`, on a 24-point grid.
pub fn table() -> &'static HashMap<&'static str, &'static str> {
    static TABLE: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
    TABLE.get_or_init(|| DATA.lines().chain(OWN.lines()).filter(|l| !l.starts_with('#')).filter_map(|l| l.split_once('\t')).collect())
}

pub fn body(name: &str) -> Option<&'static str> {
    table().get(name).copied()
}

/// One pen command of an icon, on Lucide's 24-point grid.
#[derive(Clone, Copy, Debug, PartialEq, uniffi::Enum)]
pub enum IconStroke {
    Move { x: f64, y: f64 },
    Line { x: f64, y: f64 },
    Curve { x1: f64, y1: f64, x2: f64, y2: f64, x: f64, y: f64 },
    Close,
}

/// How far a quarter circle's control points sit from its ends, per unit of radius.
const QUARTER: f64 = 0.5522847498;

/// An ellipse inside a box with corners `rx` and `ry` round: a circle when they fill it.
fn rounded(x: f64, y: f64, w: f64, h: f64, rx: f64, ry: f64, out: &mut Vec<IconStroke>) {
    let (rx, ry) = (rx.min(w / 2.), ry.min(h / 2.));
    let (cx, cy) = (rx * (1. - QUARTER), ry * (1. - QUARTER));
    let (r, b) = (x + w, y + h);
    out.extend([
        IconStroke::Move { x: x + rx, y },
        IconStroke::Line { x: r - rx, y },
        IconStroke::Curve { x1: r - cx, y1: y, x2: r, y2: y + cy, x: r, y: y + ry },
        IconStroke::Line { x: r, y: b - ry },
        IconStroke::Curve { x1: r, y1: b - cy, x2: r - cx, y2: b, x: r - rx, y: b },
        IconStroke::Line { x: x + rx, y: b },
        IconStroke::Curve { x1: x + cx, y1: b, x2: x, y2: b - cy, x, y: b - ry },
        IconStroke::Line { x, y: y + ry },
        IconStroke::Curve { x1: x, y1: y + cy, x2: x + cx, y2: y, x: x + rx, y },
        IconStroke::Close,
    ]);
}

/// The strokes icon `name` is drawn with; none for a name the table lacks.
#[uniffi::export]
pub fn icon_strokes(name: String) -> Vec<IconStroke> {
    body(&name).and_then(strokes).unwrap_or_default()
}

fn strokes(body: &str) -> Option<Vec<IconStroke>> {
    let svg = format!("<svg>{body}</svg>");
    let doc = roxmltree::Document::parse(&svg).ok()?;
    let mut out = vec![];
    for node in doc.root_element().descendants().filter(|n| n.is_element()).skip(1) {
        let n = |key: &str| node.attribute(key).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.);
        match node.tag_name().name() {
            "path" => {
                for segment in SimplifyingPathParser::from(node.attribute("d")?) {
                    let last = out.iter().rev().find_map(|s| match s {
                        IconStroke::Move { x, y } | IconStroke::Line { x, y } | IconStroke::Curve { x, y, .. } => Some((*x, *y)),
                        IconStroke::Close => None,
                    }).unwrap_or_default();
                    out.push(match segment.ok()? {
                        SimplePathSegment::MoveTo { x, y } => IconStroke::Move { x, y },
                        SimplePathSegment::LineTo { x, y } => IconStroke::Line { x, y },
                        SimplePathSegment::CurveTo { x1, y1, x2, y2, x, y } => IconStroke::Curve { x1, y1, x2, y2, x, y },
                        SimplePathSegment::Quadratic { x1, y1, x, y } => IconStroke::Curve { x1: last.0 + (x1 - last.0) * 2. / 3., y1: last.1 + (y1 - last.1) * 2. / 3., x2: x + (x1 - x) * 2. / 3., y2: y + (y1 - y) * 2. / 3., x, y },
                        SimplePathSegment::ClosePath => IconStroke::Close,
                    });
                }
            }
            "circle" => rounded(n("cx") - n("r"), n("cy") - n("r"), n("r") * 2., n("r") * 2., n("r"), n("r"), &mut out),
            "ellipse" => rounded(n("cx") - n("rx"), n("cy") - n("ry"), n("rx") * 2., n("ry") * 2., n("rx"), n("ry"), &mut out),
            "rect" => {
                let (rx, ry) = (node.attribute("rx"), node.attribute("ry"));
                let of = |a: Option<&str>, b: Option<&str>| a.or(b).and_then(|v| v.parse().ok()).unwrap_or(0.);
                rounded(n("x"), n("y"), n("width"), n("height"), of(rx, ry), of(ry, rx), &mut out);
            }
            "line" => out.extend([IconStroke::Move { x: n("x1"), y: n("y1") }, IconStroke::Line { x: n("x2"), y: n("y2") }]),
            shape @ ("polyline" | "polygon") => {
                let all: Vec<f64> = node.attribute("points")?.split([' ', ',']).filter(|p| !p.is_empty()).map(str::parse).collect::<Result<_, _>>().ok()?;
                for (at, p) in all.chunks_exact(2).enumerate() {
                    out.push(if at == 0 { IconStroke::Move { x: p[0], y: p[1] } } else { IconStroke::Line { x: p[0], y: p[1] } });
                }
                if shape == "polygon" {
                    out.push(IconStroke::Close);
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_strokes_inside_its_grid() {
        assert!(table().len() > 2000);
        for (name, body) in table() {
            let all = strokes(body).unwrap_or_else(|| panic!("{name}: {body}"));
            assert!(matches!(all.first(), Some(IconStroke::Move { .. })), "{name}");
            for s in all {
                if let IconStroke::Move { x, y } | IconStroke::Line { x, y } | IconStroke::Curve { x, y, .. } = s {
                    assert!((-0.5..=24.5).contains(&x) && (-0.5..=24.5).contains(&y), "{name}: {x} {y}");
                }
            }
        }
        assert!(icon_strokes("no-such-icon".into()).is_empty());
    }
}
