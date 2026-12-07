//! `tab-icons fetch` downloads each catalogue entry's SVG into the cache and checks its sha256;
//! `tab-icons gen` flattens them into the path data and colours the client draws a pane's program
//! tile from, and writes `core/src/tab_glyphs.rs`. A vendor mark drawn on its own tile loses the
//! tile, whose colour becomes the background; a one-colour mark is drawn in the foreground colour.

use anyhow::{Context, Result, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use usvg::tiny_skia_path::{PathSegment, Rect, Transform};

/// Each mark is laid into a square of this many units.
const BOX: f32 = 24.;

#[derive(Deserialize)]
struct Catalog {
    glyph: Vec<Entry>,
}

#[derive(Deserialize)]
struct Entry {
    id: String,
    name: String,
    #[serde(default)]
    names: Vec<String>,
    symbol: Option<String>,
    source: Option<String>,
    kind: Option<String>,
    sha256: Option<String>,
    /// Colours the catalogue sets over the ones read from the mark.
    bg: Option<String>,
    fg: Option<String>,
}

/// One filled shape in the 24-unit square.
struct Shape {
    color: u32,
    even_odd: bool,
    d: String,
}

fn main() -> Result<()> {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let catalog: Catalog = toml::from_str(&std::fs::read_to_string(dir.join("catalog.toml"))?)?;
    let cache = std::env::var_os("TAB_ICONS_CACHE").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache/wheel/tab-icons/src")
    });
    match std::env::args().nth(1).as_deref() {
        Some("fetch") => fetch(&catalog, &cache),
        Some("gen") | None => {
            let out = dir.join("../core/src/tab_glyphs.rs");
            std::fs::write(&out, generate(&catalog, &dir, &cache)?)?;
            println!("wrote {}", out.display());
            let sync = dir.join("../../../tools/sync-pane-icons.py");
            let status = std::process::Command::new("python3")
                .arg(&sync)
                .status()
                .with_context(|| format!("run {}", sync.display()))?;
            if !status.success() {
                bail!("could not sync the iOS pane tiles: {status}");
            }
            Ok(())
        }
        Some("sheet") => {
            let out = PathBuf::from(std::env::args().nth(2).context("sheet <out.svg>")?);
            let mut sheet = Sheet::default();
            generate_with(&catalog, &dir, &cache, Some(&mut sheet))?;
            std::fs::write(&out, sheet.finish())?;
            println!("wrote {}", out.display());
            Ok(())
        }
        Some(other) => bail!("unknown command {other}: use fetch, gen or sheet"),
    }
}

/// Where an entry's SVG is read from: a mark made here from the vendor's own (a trace of its
/// PNG, or its mark cut out of a lockup) is kept in `local/`; any other comes from the fetch cache.
fn svg_path(e: &Entry, dir: &Path, cache: &Path) -> PathBuf {
    if e.kind.as_deref().is_some_and(|k| k.starts_with("traced-") || k == "vendor-cut" || k == "own") {
        dir.join("local").join(format!("{}.svg", e.id))
    } else {
        cache.join(format!("{}.svg", e.id))
    }
}

fn fetch(catalog: &Catalog, cache: &Path) -> Result<()> {
    std::fs::create_dir_all(cache)?;
    let mut drifted = vec![];
    for e in catalog.glyph.iter().filter(|e| e.sha256.is_some()) {
        let (Some(url), Some(want)) = (&e.source, &e.sha256) else { continue };
        let file = cache.join(format!("{}.svg", e.id));
        let status = std::process::Command::new("curl").args(["-sSLf", "-A", "Mozilla/5.0", "--max-time", "30", "-o"]).arg(&file).arg(url).status()?;
        let got = std::fs::read(&file).map(|b| hex(&Sha256::digest(b))).unwrap_or_default();
        if !status.success() || got != *want {
            drifted.push(format!("{} ({url})", e.id));
        }
    }
    if !drifted.is_empty() {
        bail!("{} sources missing or changed since the catalogue recorded them:\n{}", drifted.len(), drifted.join("\n"));
    }
    println!("all sources match the catalogue");
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    })
}

fn generate(catalog: &Catalog, dir: &Path, cache: &Path) -> Result<String> {
    generate_with(catalog, dir, cache, None)
}

/// Every tile drawn as the client draws it, eight to a row, for a person to look over.
#[derive(Default)]
struct Sheet {
    body: String,
    n: usize,
}

impl Sheet {
    fn add(&mut self, id: &str, bg: u32, fg: u32, shapes: Option<&[Shape]>, own: bool) {
        let (x, y) = ((self.n % 8) as f32 * 132., (self.n / 8) as f32 * 112.);
        self.n += 1;
        let _ = write!(self.body, r##"<g transform="translate({x} {y})"><rect x="38" y="10" width="56" height="56" rx="12" fill="#{bg:06X}"/>"##);
        match shapes {
            Some(shapes) => {
                let _ = write!(self.body, r#"<g transform="translate(48 20) scale(1.5)">"#);
                for s in shapes {
                    let c = if own { s.color } else { fg };
                    let rule = if s.even_odd { "evenodd" } else { "nonzero" };
                    let _ = write!(self.body, r##"<path fill="#{c:06X}" fill-rule="{rule}" d="{}"/>"##, s.d);
                }
                self.body.push_str("</g>");
            }
            None => {
                let _ = write!(self.body, r##"<text x="66" y="44" font-size="11" text-anchor="middle" fill="#{fg:06X}">SF</text>"##);
            }
        }
        let _ = write!(self.body, r##"<text x="66" y="86" font-family="Menlo" font-size="11" text-anchor="middle" fill="#fff">{id}</text></g>"##);
    }
    fn finish(self) -> String {
        let h = self.n.div_ceil(8) as f32 * 112.;
        format!(r##"<svg xmlns="http://www.w3.org/2000/svg" width="1056" height="{h}"><rect width="1056" height="{h}" fill="#1F1F1F"/>{}</svg>"##, self.body)
    }
}

fn generate_with(catalog: &Catalog, dir: &Path, cache: &Path, mut sheet: Option<&mut Sheet>) -> Result<String> {
    let mut out = String::from("// Generated by `cargo run -p tab-icons` from clients/gpui/tab-icons/catalog.toml; do not edit.\n\nuse crate::tab_icons::{Art, Glyph, Shape};\n\npub static GLYPHS: &[Glyph] = &[\n");
    for e in &catalog.glyph {
        let (art, bg, fg, drawn) = match &e.symbol {
            Some(symbol) => (format!("Art::Symbol({symbol:?})"), 0x2B2D31, 0xE8E8EA, None),
            None => {
                let file = svg_path(e, dir, cache);
                let data = std::fs::read(&file).with_context(|| format!("{}: run `tab-icons fetch` first ({})", e.id, file.display()))?;
                if let Some(want) = &e.sha256
                    && hex(&Sha256::digest(&data)) != *want
                {
                    bail!("{}: {} differs from the sha256 the catalogue recorded", e.id, file.display());
                }
                let (shapes, tile) = shapes(&data).with_context(|| e.id.clone())?;
                let (bg, fg, art) = colour(&shapes, tile);
                (art, bg, fg, Some(shapes))
            }
        };
        let (bg, fg) = chosen(e, bg, fg, &art)?;
        if let Some(sheet) = sheet.as_deref_mut() {
            sheet.add(&e.id, bg, fg, drawn.as_deref(), art.contains("Some(0x"));
        }
        let names = e.names.iter().map(|n| format!("{n:?}")).collect::<Vec<_>>().join(", ");
        let _ = writeln!(out, "    Glyph {{ id: {:?}, name: {:?}, names: &[{names}], bg: 0x{bg:06X}, fg: 0x{fg:06X}, art: {art} }},", e.id, e.name);
    }
    out.push_str("];\n");
    Ok(out)
}

/// The colours the catalogue sets over the ones read from the mark. A one-colour mark given only a
/// background is drawn in white or black, whichever stands out on it.
fn chosen(e: &Entry, bg: u32, fg: u32, art: &str) -> Result<(u32, u32)> {
    let set_bg = e.bg.as_deref().map(parse_hex).transpose()?;
    let set_fg = e.fg.as_deref().map(parse_hex).transpose()?;
    let one_colour = !art.contains("Some(0x");
    let bg = set_bg.unwrap_or(bg);
    let fg = set_fg.unwrap_or(if set_bg.is_some() && one_colour { contrast(bg) } else { fg });
    Ok((bg, fg))
}

fn contrast(c: u32) -> u32 {
    if luminance(c) > 0.55 { 0x000000 } else { 0xFFFFFF }
}

fn parse_hex(s: &str) -> Result<u32> {
    Ok(u32::from_str_radix(s.trim_start_matches('#'), 16)?)
}

/// The mark's shapes in the 24-unit square, and the colour of the tile it was drawn on, if any.
/// A shape smaller than this in the 24-unit box covers less than a pixel of an 18 pt tile at 3x.
const MIN_SIZE: f32 = 0.45;

fn shapes(data: &[u8]) -> Result<(Vec<Shape>, Option<u32>)> {
    let mut opt = usvg::Options::default();
    opt.fontdb_mut().load_system_fonts();
    let tree = usvg::Tree::from_data(data, &opt)?;
    let mut raw: Vec<(u32, bool, usvg::tiny_skia_path::Path)> = vec![];
    collect(tree.root(), &mut raw);
    if raw.is_empty() {
        bail!("no filled shape");
    }
    let bounds = |p: &usvg::tiny_skia_path::Path| p.bounds();
    let mut all = raw.iter().map(|(_, _, p)| bounds(p)).reduce(union).unwrap();
    // A first shape covering nearly all of the drawing is the vendor's own tile behind the mark,
    // unless the drawing is all one colour: then it is part of the mark.
    let mut tile = None;
    let first = bounds(&raw[0].2);
    if raw.len() > 1
        && first.width() * first.height() >= 0.85 * all.width() * all.height()
        && raw[1..].iter().any(|(c, _, _)| *c != raw[0].0)
    {
        tile = Some(raw[0].0);
        raw.remove(0);
        all = raw.iter().map(|(_, _, p)| bounds(p)).reduce(union).unwrap();
    }
    let side = all.width().max(all.height());
    let scale = BOX / side;
    let ts = Transform::from_translate(-all.left(), -all.top())
        .post_scale(scale, scale)
        .post_translate((BOX - all.width() * scale) / 2., (BOX - all.height() * scale) / 2.);
    let mut out: Vec<Shape> = vec![];
    for (color, even_odd, path) in raw {
        let Some(path) = path.transform(ts) else { continue };
        if path.bounds().width().max(path.bounds().height()) < MIN_SIZE {
            continue;
        }
        // A detailed illustration thinned to what an 18 pt tile can show is often far shorter.
        let d = [path_data(&path), path_data(&thinned(&path))].into_iter().min_by_key(String::len).unwrap();
        // Shapes of one colour and the nonzero rule draw the same as one path.
        match out.last_mut() {
            Some(last) if last.color == color && !last.even_odd && !even_odd => last.d.push_str(&d),
            _ => out.push(Shape { color, even_odd, d }),
        }
    }
    Ok((out, tile))
}

/// Points within this distance of the line through their neighbours are dropped: a fifth of a
/// pixel of an 18 pt tile at 3x.
const TOLERANCE: f32 = 0.09;

/// `path` as straight lines, curves flattened and every point the outline can lose without
/// moving more than `TOLERANCE` dropped (Ramer-Douglas-Peucker).
fn thinned(path: &usvg::tiny_skia_path::Path) -> usvg::tiny_skia_path::Path {
    use usvg::tiny_skia_path::{PathBuilder, Point};
    let mut runs: Vec<(Vec<Point>, bool)> = vec![];
    let mut pen = Point::zero();
    let curve = |pts: &mut Vec<Point>, f: &dyn Fn(f32) -> Point, len: f32| {
        let steps = (len / 0.5).ceil().clamp(2., 64.) as usize;
        pts.extend((1..=steps).map(|i| f(i as f32 / steps as f32)));
    };
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                runs.push((vec![p], false));
                pen = p;
            }
            PathSegment::LineTo(p) => {
                runs.last_mut().unwrap().0.push(p);
                pen = p;
            }
            PathSegment::QuadTo(a, p) => {
                let s = pen;
                let len = s.distance(a) + a.distance(p);
                curve(&mut runs.last_mut().unwrap().0, &|t| {
                    let u = 1. - t;
                    Point::from_xy(u * u * s.x + 2. * u * t * a.x + t * t * p.x, u * u * s.y + 2. * u * t * a.y + t * t * p.y)
                }, len);
                pen = p;
            }
            PathSegment::CubicTo(a, b, p) => {
                let s = pen;
                let len = s.distance(a) + a.distance(b) + b.distance(p);
                curve(&mut runs.last_mut().unwrap().0, &|t| {
                    let u = 1. - t;
                    let (w0, w1, w2, w3) = (u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t);
                    Point::from_xy(w0 * s.x + w1 * a.x + w2 * b.x + w3 * p.x, w0 * s.y + w1 * a.y + w2 * b.y + w3 * p.y)
                }, len);
                pen = p;
            }
            PathSegment::Close => {
                if let Some(run) = runs.last_mut() {
                    run.1 = true;
                    pen = run.0[0];
                }
            }
        }
    }
    let mut b = PathBuilder::new();
    for (pts, closed) in runs {
        let kept = rdp(&pts);
        b.move_to(kept[0].x, kept[0].y);
        for p in &kept[1..] {
            b.line_to(p.x, p.y);
        }
        if closed {
            b.close();
        }
    }
    b.finish().unwrap_or_else(|| path.clone())
}

fn rdp(pts: &[usvg::tiny_skia_path::Point]) -> Vec<usvg::tiny_skia_path::Point> {
    if pts.len() < 3 {
        return pts.to_vec();
    }
    let (a, z) = (pts[0], pts[pts.len() - 1]);
    let (dx, dy) = (z.x - a.x, z.y - a.y);
    let len = (dx * dx + dy * dy).sqrt();
    let far = pts[1..pts.len() - 1]
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let d = if len < 1e-6 { p.distance(a) } else { ((p.x - a.x) * dy - (p.y - a.y) * dx).abs() / len };
            (i + 1, d)
        })
        .max_by(|x, y| x.1.total_cmp(&y.1))
        .unwrap();
    if far.1 <= TOLERANCE {
        return vec![a, z];
    }
    let mut left = rdp(&pts[..=far.0]);
    left.pop();
    left.extend(rdp(&pts[far.0..]));
    left
}

/// Whether `path` is one axis-aligned rectangle.
fn is_rect(path: &usvg::tiny_skia_path::Path) -> bool {
    let mut xs = vec![];
    let mut ys = vec![];
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) | PathSegment::LineTo(p) => {
                xs.push(p.x);
                ys.push(p.y);
            }
            PathSegment::Close => {}
            _ => return false,
        }
    }
    let distinct = |v: &mut Vec<f32>| {
        v.sort_by(f32::total_cmp);
        v.dedup_by(|a, b| (*a - *b).abs() < 1e-3);
        v.len()
    };
    (4..=5).contains(&xs.len()) && distinct(&mut xs) == 2 && distinct(&mut ys) == 2
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_ltrb(a.left().min(b.left()), a.top().min(b.top()), a.right().max(b.right()), a.bottom().max(b.bottom())).unwrap_or(a)
}

/// Every visible filled or stroked path under `group`, in paint order, in the drawing's
/// coordinates: strokes become their outlines, gradients their first stop.
fn collect(group: &usvg::Group, out: &mut Vec<(u32, bool, usvg::tiny_skia_path::Path)>) {
    for node in group.children() {
        match node {
            // A rectangle of paint seen through a mask or clip (a gradient laid over a mark's
            // outline) is the outline in the paint's colour; any other drawing under a mask or
            // clip is drawn as it is.
            usvg::Node::Group(g) if g.mask().is_some() || g.clip_path().is_some() => {
                let mut fill = vec![];
                collect(g, &mut fill);
                let outline_root = g.mask().map(|m| m.root()).or_else(|| g.clip_path().map(|c| c.root()));
                let mut outline = vec![];
                if let Some(root) = outline_root {
                    collect(root, &mut outline);
                }
                match &fill[..] {
                    [(color, _, rect)] if !outline.is_empty() && is_rect(rect) => {
                        let ts = g.abs_transform();
                        out.extend(outline.into_iter().filter_map(|(_, even_odd, path)| Some((*color, even_odd, path.transform(ts)?))));
                    }
                    _ => out.extend(fill),
                }
            }
            usvg::Node::Group(g) => collect(g, out),
            usvg::Node::Text(t) => collect(t.flattened(), out),
            usvg::Node::Image(_) => {}
            usvg::Node::Path(p) if p.is_visible() => {
                let ts = p.abs_transform();
                if let Some(fill) = p.fill()
                    && let Some(color) = paint(fill.paint(), fill.opacity().get())
                    && let Some(path) = p.data().clone().transform(ts)
                {
                    out.push((color, fill.rule() == usvg::FillRule::EvenOdd, path));
                }
                if let Some(stroke) = p.stroke()
                    && let Some(color) = paint(stroke.paint(), stroke.opacity().get())
                    && let Some(outline) = p.data().stroke(&stroke.to_tiny_skia(), 1.)
                    && let Some(path) = outline.transform(ts)
                {
                    out.push((color, false, path));
                }
            }
            usvg::Node::Path(_) => {}
        }
    }
}

/// A paint as one colour; none for a paint that draws nothing.
fn paint(paint: &usvg::Paint, opacity: f32) -> Option<u32> {
    if opacity < 0.05 {
        return None;
    }
    let c = match paint {
        usvg::Paint::Color(c) => *c,
        usvg::Paint::LinearGradient(g) => g.stops().first()?.color(),
        usvg::Paint::RadialGradient(g) => g.stops().first()?.color(),
        usvg::Paint::Pattern(_) => return None,
    };
    Some((u32::from(c.red) << 16) | (u32::from(c.green) << 8) | u32::from(c.blue))
}

/// SVG path data in its shortest form: one decimal (a twentieth of a pixel at 18 pt on a 3x
/// screen), no leading zero, a separator only before a number that is not negative, a repeated
/// command letter left out, and a line to the point the pen is at dropped.
fn path_data(path: &usvg::tiny_skia_path::Path) -> String {
    let n = |v: f32| {
        let s = format!("{:.1}", v);
        let s = s.trim_end_matches('0').trim_end_matches('.');
        let s = if s == "-0" { "0" } else { s };
        s.replacen("0.", ".", usize::from(s.starts_with("0.") || s.starts_with("-0.")))
    };
    let mut d = String::new();
    let mut last = ' ';
    let mut pen = (String::new(), String::new());
    let put = |d: &mut String, cmd: char, last: &mut char, nums: &[String]| {
        if cmd != *last || cmd == 'M' {
            d.push(cmd);
        } else if !nums[0].starts_with('-') {
            d.push(' ');
        }
        for (i, v) in nums.iter().enumerate() {
            if i > 0 && !v.starts_with('-') {
                d.push(' ');
            }
            d.push_str(v);
        }
        *last = cmd;
    };
    for seg in path.segments() {
        match seg {
            PathSegment::MoveTo(p) => {
                pen = (n(p.x), n(p.y));
                put(&mut d, 'M', &mut last, &[pen.0.clone(), pen.1.clone()]);
            }
            PathSegment::LineTo(p) => {
                let to = (n(p.x), n(p.y));
                if to != pen {
                    put(&mut d, 'L', &mut last, &[to.0.clone(), to.1.clone()]);
                    pen = to;
                }
            }
            PathSegment::QuadTo(a, p) => {
                pen = (n(p.x), n(p.y));
                put(&mut d, 'Q', &mut last, &[n(a.x), n(a.y), pen.0.clone(), pen.1.clone()]);
            }
            PathSegment::CubicTo(a, b, p) => {
                pen = (n(p.x), n(p.y));
                put(&mut d, 'C', &mut last, &[n(a.x), n(a.y), n(b.x), n(b.y), pen.0.clone(), pen.1.clone()]);
            }
            PathSegment::Close => {
                d.push('Z');
                last = 'Z';
            }
        }
    }
    d
}

fn luminance(c: u32) -> f32 {
    let ch = |s: u32| ((c >> s) & 255) as f32 / 255.;
    0.2126 * ch(16) + 0.7152 * ch(8) + 0.0722 * ch(0)
}

/// The tile's background and foreground, and the mark as Rust: a one-colour mark is drawn in
/// the foreground colour on its brand colour (or on its own tile's colour); a many-colour mark
/// keeps its colours on its own tile, or on a ground its colours stand out from.
fn colour(shapes: &[Shape], tile: Option<u32>) -> (u32, u32, String) {
    let mut colours: Vec<u32> = shapes.iter().map(|s| s.color).collect();
    colours.sort();
    colours.dedup();
    let list = |own: bool| {
        shapes.iter().map(|s| {
            let color = if own { format!("Some(0x{:06X})", s.color) } else { "None".to_owned() };
            format!("Shape {{ color: {color}, even_odd: {}, d: {:?} }}", s.even_odd, s.d)
        }).collect::<Vec<_>>().join(", ")
    };
    if let [only] = colours[..] {
        let (bg, fg) = match tile {
            Some(t) => (t, only),
            None => (only, contrast(only)),
        };
        return (bg, fg, format!("Art::Paths(&[{}])", list(false)));
    }
    let mean = colours.iter().map(|c| luminance(*c)).sum::<f32>() / colours.len() as f32;
    let bg = tile.unwrap_or(if mean > 0.5 { 0x1E1F24 } else { 0xF4F4F5 });
    (bg, contrast(bg), format!("Art::Paths(&[{}])", list(true)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use usvg::tiny_skia_path::PathBuilder;

    fn path(points: &[(f32, f32)], close: bool) -> usvg::tiny_skia_path::Path {
        let mut b = PathBuilder::new();
        b.move_to(points[0].0, points[0].1);
        for p in &points[1..] {
            b.line_to(p.0, p.1);
        }
        if close {
            b.close();
        }
        b.finish().unwrap()
    }

    #[test]
    fn path_data_is_short_and_reads_back_the_same_points() {
        let p = path(&[(0.04, 0.5), (12.26, 0.5), (12.26, -3.)], true);
        assert_eq!(path_data(&p), "M0 .5L12.3 .5 12.3-3Z", "one decimal, no leading zero, no repeated L, no space before a minus");
    }

    #[test]
    fn thinning_drops_points_on_a_straight_edge_and_keeps_corners() {
        let p = path(&[(0., 0.), (5., 0.02), (10., 0.), (10., 10.)], false);
        assert_eq!(path_data(&thinned(&p)), "M0 0L10 0 10 10");
    }

    #[test]
    fn a_rectangle_is_four_corners_and_a_triangle_is_not() {
        assert!(is_rect(&path(&[(0., 0.), (32., 0.), (32., 32.), (0., 32.)], true)));
        assert!(!is_rect(&path(&[(0., 0.), (32., 0.), (16., 32.)], true)));
    }
}
