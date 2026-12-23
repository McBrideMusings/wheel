//! A reply's ```` ```svg ```` block, cleaned before either app draws it (ADR-0067).

use roxmltree::{Document, Node, ParsingOptions};
use std::collections::HashMap;

const SVG: &str = "http://www.w3.org/2000/svg";
const XLINK: &str = "http://www.w3.org/1999/xlink";
const XML: &str = "http://www.w3.org/XML/1998/namespace";

/// Caps on the source and the tree kept from it.
const MAX_BYTES: usize = 256 * 1024;
const MAX_ELEMENTS: usize = 2000;
const MAX_DEPTH: usize = 32;
/// The most elements the picture may come to once each reference is drawn out: a few lines of
/// `use` nested in `use` otherwise stand for millions.
const MAX_EXPANDED: u64 = 20_000;

const ELEMENTS: &[&str] = &[
    "svg", "g", "defs", "symbol", "use", "rect", "circle", "ellipse", "line", "polyline", "polygon", "path", "text", "tspan", "textPath",
    "linearGradient", "radialGradient", "stop", "pattern", "clipPath", "mask", "marker", "title", "desc",
];

/// Elements whose character data is drawn or labels the picture.
const TEXTUAL: &[&str] = &["text", "tspan", "textPath", "title", "desc"];

/// Elements that may point at another element in the same document with `href`.
const REFERENCING: &[&str] = &["use", "textPath", "linearGradient", "radialGradient", "pattern"];

const ATTRIBUTES: &[&str] = &[
    "id", "class", "style", "transform", "viewBox", "preserveAspectRatio", "width", "height", "x", "y", "x1", "y1", "x2", "y2", "cx", "cy", "r",
    "rx", "ry", "fx", "fy", "fr", "d", "points", "pathLength", "dx", "dy", "rotate", "textLength", "lengthAdjust", "startOffset", "method",
    "spacing", "offset", "stop-color", "stop-opacity", "gradientUnits", "gradientTransform", "spreadMethod", "patternUnits",
    "patternContentUnits", "patternTransform", "clipPathUnits", "maskUnits", "maskContentUnits", "clip-path", "clip-rule", "mask",
    "markerWidth", "markerHeight", "markerUnits", "refX", "refY", "orient", "marker-start", "marker-mid", "marker-end", "fill", "fill-opacity",
    "fill-rule", "stroke", "stroke-width", "stroke-opacity", "stroke-linecap", "stroke-linejoin", "stroke-miterlimit", "stroke-dasharray",
    "stroke-dashoffset", "opacity", "color", "display", "visibility", "overflow", "vector-effect", "paint-order", "font-family", "font-size",
    "font-style", "font-weight", "font-variant", "font-stretch", "text-anchor", "text-decoration", "dominant-baseline", "alignment-baseline",
    "baseline-shift", "letter-spacing", "word-spacing", "writing-mode", "direction", "xml:space",
];

/// The SVG rebuilt from an XML parse that keeps only drawing elements and attributes from an
/// allow-list (shapes, paths, groups, gradients, text, transforms, presentation attributes).
/// Everything else is dropped with its subtree: scripts, `foreignObject`, `image`, `style`,
/// filters, animation, unknown elements, event handlers, and any `href` or `url(…)` that points
/// outside the document. A DOCTYPE or entity declaration, a parse error, a root that is not `svg`,
/// or a picture past the caps gives the reason, so the caller shows the source instead.
pub fn clean(source: &str) -> Result<String, String> {
    if source.len() > MAX_BYTES {
        return Err(format!("it is over {} KB", MAX_BYTES / 1024));
    }
    let start = source.to_ascii_lowercase().find("<svg").ok_or("it has no <svg> element")?;
    let mut text = source[start..].to_owned();
    // Agents often leave the xlink namespace undeclared, which the parser refuses.
    if text.contains("xlink:") && !text.contains("xmlns:xlink") {
        text.insert_str(4, &format!(" xmlns:xlink=\"{XLINK}\""));
    }
    let options = ParsingOptions { allow_dtd: false, nodes_limit: 50_000, ..Default::default() };
    let document = Document::parse_with_options(&text, options).map_err(|e| e.to_string())?;
    let root = document.root_element();
    if root.tag_name().name() != "svg" {
        return Err("its root element is not <svg>".to_owned());
    }
    let mut out = String::new();
    let mut count = 0;
    element(root, 0, &mut count, &mut out).ok_or(format!("it has over {MAX_ELEMENTS} elements or {MAX_DEPTH} levels"))?;
    bounded(&out)?;
    Ok(out)
}

/// [`clean`] for the iPhone, which only needs to know whether there is a picture.
#[uniffi::export]
pub fn svg_sanitize(source: String) -> Option<String> {
    clean(&source).ok()
}

/// Refuse a cleaned picture whose references draw out past [`MAX_EXPANDED`] elements.
fn bounded(svg: &str) -> Result<(), String> {
    let document = Document::parse(svg).map_err(|e| e.to_string())?;
    let ids: HashMap<&str, Node> = document.descendants().filter_map(|n| Some((n.attribute("id")?, n))).collect();
    let cost = expanded(document.root_element(), &ids, &mut HashMap::new(), &mut Vec::new())?;
    if cost > MAX_EXPANDED { Err("its references draw too many elements".to_owned()) } else { Ok(()) }
}

/// How many elements `node` draws, its references drawn out. `chain` holds the ids being followed.
fn expanded<'a>(node: Node<'a, 'a>, ids: &HashMap<&'a str, Node<'a, 'a>>, known: &mut HashMap<&'a str, u64>, chain: &mut Vec<&'a str>) -> Result<u64, String> {
    let mut cost = 1u64;
    for child in node.children().filter(Node::is_element) {
        cost = cost.saturating_add(expanded(child, ids, known, chain)?);
    }
    for attribute in node.attributes() {
        let value = attribute.value();
        let href = (attribute.name() == "href").then(|| value.trim().strip_prefix('#')).flatten();
        let urls = value.split("url(").skip(1).filter_map(|after| after.trim_start_matches([' ', '\'', '"']).strip_prefix('#'));
        let urls = urls.map(|after| after.split([')', '\'', '"', ' ']).next().unwrap_or_default());
        // A marker is drawn once at every vertex under the element that names it.
        let marker = attribute.name().starts_with("marker") || (attribute.name() == "style" && value.contains("marker"));
        let times = if marker { vertices(node) } else { 1 };
        for id in href.into_iter().chain(urls) {
            let Some(&target) = ids.get(id) else { continue };
            let one = match known.get(id) {
                Some(&one) => one,
                None => {
                    if chain.len() >= MAX_DEPTH || chain.contains(&id) {
                        return Err("its references nest too deeply or in a circle".to_owned());
                    }
                    chain.push(id);
                    let one = expanded(target, ids, known, chain)?;
                    chain.pop();
                    known.insert(id, one);
                    one
                }
            };
            cost = cost.saturating_add(one.saturating_mul(times));
        }
    }
    Ok(cost)
}

/// Roughly the vertices of the paths and polygons at and under `node`: a pair of numbers each.
fn vertices(node: Node) -> u64 {
    node.descendants()
        .filter_map(|n| n.attribute("d").or_else(|| n.attribute("points")))
        .map(|d| d.split(|c: char| !(c.is_ascii_digit() || c == '.')).filter(|s| !s.is_empty()).count() as u64 / 2)
        .sum::<u64>()
        .max(1)
}

/// Write `node` and what survives under it; none when the tree is past a cap.
fn element(node: Node, depth: usize, count: &mut usize, out: &mut String) -> Option<()> {
    *count += 1;
    if *count > MAX_ELEMENTS || depth >= MAX_DEPTH {
        return None;
    }
    let tag = node.tag_name();
    let name = tag.name();
    if !ELEMENTS.contains(&name) || tag.namespace().is_some_and(|n| n != SVG) {
        return Some(());
    }
    out.push('<');
    out.push_str(name);
    if depth == 0 {
        out.push_str(&format!(" xmlns=\"{SVG}\" xmlns:xlink=\"{XLINK}\""));
    }
    let mut attributes: Vec<(String, &str)> = node
        .attributes()
        .filter_map(|a| match a.namespace() {
            None => Some((a.name().to_owned(), a.value())),
            Some(XLINK) => Some((format!("xlink:{}", a.name()), a.value())),
            Some(XML) => Some((format!("xml:{}", a.name()), a.value())),
            Some(_) => None,
        })
        .collect();
    attributes.sort();
    for (key, value) in attributes {
        let value = if (key == "href" || key == "xlink:href") && REFERENCING.contains(&name) {
            (value.trim_start().starts_with('#') && is_inert(value)).then(|| value.to_owned())
        } else if key == "style" {
            Some(clean_style(value)).filter(|s| !s.is_empty())
        } else {
            (ATTRIBUTES.contains(&key.as_str()) && is_inert(value)).then(|| value.to_owned())
        };
        if let Some(value) = value {
            out.push_str(&format!(" {key}=\"{}\"", escape(&value, true)));
        }
    }
    out.push('>');
    for child in node.children() {
        if child.is_element() {
            element(child, depth + 1, count, out)?;
        } else if child.is_text() && TEXTUAL.contains(&name) {
            out.push_str(&escape(child.text().unwrap_or_default(), false));
        }
    }
    out.push_str(&format!("</{name}>"));
    Some(())
}

/// Whether every `url(…)` in `value` points at an in-document `#id`, and nothing in it can
/// import, escape or evaluate.
fn is_inert(value: &str) -> bool {
    let lower = value.to_lowercase();
    if ["\\", "@import", "expression(", "javascript:", "image(", "image-set(", "src("].iter().any(|bad| lower.contains(bad)) {
        return false;
    }
    lower.split("url(").skip(1).all(|after| after.trim_start_matches([' ', '\t', '\n', '\r', '\'', '"']).starts_with('#'))
}

/// `style` declarations kept whole or dropped whole, so a stripped value cannot rejoin another.
fn clean_style(style: &str) -> String {
    style
        .split(';')
        .filter(|declaration| {
            declaration.split_once(':').is_some_and(|(name, value)| {
                let name = name.trim().to_lowercase();
                ATTRIBUTES.contains(&name.as_str()) && !["style", "id", "class"].contains(&name.as_str()) && is_inert(value)
            })
        })
        .collect::<Vec<_>>()
        .join(";")
}

fn escape(text: &str, attribute: bool) -> String {
    let out = text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    if attribute { out.replace('"', "&quot;") } else { out }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(source: &str) -> Option<String> {
        svg_sanitize(source.to_owned())
    }

    #[test]
    fn malformed_or_declared_markup_is_refused() {
        assert_eq!(kept("<svg><scr<script></script>ipt>alert(1)</script></svg>"), None);
        assert_eq!(kept("<!DOCTYPE svg [<!ENTITY x SYSTEM \"http://127.0.0.1:1/\">]><svg>&x;</svg>"), None);
        assert_eq!(kept("<svg><!DOCTYPE svg></svg>"), None);
        assert_eq!(kept("<svg><rect></svg>"), None);
        assert_eq!(kept("no image here"), None);
        assert!(clean("<svg><rect></svg>").unwrap_err().contains("rect"));
    }

    #[test]
    fn hostile_nesting_and_references_are_refused() {
        assert_eq!(kept(&format!("<svg>{}", "<g>".repeat(15_000))), None);
        let mut bomb = String::from("<svg><defs><rect id=\"a0\"/>");
        for level in 1..=5 {
            let uses = format!("<use href=\"#a{}\"/>", level - 1).repeat(8);
            bomb += &format!("<g id=\"a{level}\">{uses}</g>");
        }
        assert!(clean(&(bomb + "</defs><use href=\"#a5\"/></svg>")).unwrap_err().contains("too many"));
        assert!(clean("<svg><g id=\"a\"><use href=\"#a\"/></g></svg>").unwrap_err().contains("circle"));
        let marked = format!("<svg><marker id=\"m\">{}</marker><path marker-mid=\"url(#m)\" d=\"M{}\"/></svg>", "<g/>".repeat(100), " 1 1".repeat(500));
        assert_eq!(kept(&marked), None);
        assert!(kept("<svg><defs><linearGradient id=\"g\"/></defs><rect fill=\"url(#g)\"/></svg>").is_some());
    }

    #[test]
    fn scripts_handlers_and_external_references_are_dropped() {
        let out = kept(
            r##"<svg xmlns="http://www.w3.org/2000/svg" onload="x()"><script>alert(1)</script>
            <foreignObject><div/></foreignObject><image href="https://evil.example/a.png"/><use xlink:href="#a"/>
            <rect fill="url(http://evil.example/p)" width="4" height="4" onclick='y()'/></svg>"##,
        )
        .unwrap();
        for banned in ["script", "foreignObject", "onload", "onclick", "evil.example", "alert", "<image"] {
            assert!(!out.contains(banned), "{banned} survived in {out}");
        }
        assert!(out.contains("xlink:href=\"#a\"") && out.contains("<rect"), "{out}");
    }

    #[test]
    fn every_route_to_a_host_is_removed() {
        let out = kept(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="40" height="40">
            <defs><linearGradient id="g" href="http://127.0.0.1:9/grad"><stop offset="0" stop-color="red"/></linearGradient>
            <style>@import url(http://127.0.0.1:9/import.css); rect { fill: url(http://127.0.0.1:9/css) }</style></defs>
            <image href="http://127.0.0.1:9/href"/><image xlink:href="http://127.0.0.1:9/xlink"/>
            <use href="http://127.0.0.1:9/use#a"/><use xlink:href="//127.0.0.1:9/use2"/>
            <rect fill="url(http://127.0.0.1:9/fill)" style="fill:url('http://127.0.0.1:9/style');background:url(http://127.0.0.1:9/bg)"/>
            <rect style="fill:u\72l(http://127.0.0.1:9/escaped)"/>
            <foreignObject><iframe src="http://127.0.0.1:9/frame"/></foreignObject>
            <filter id="f"><feImage href="http://127.0.0.1:9/feimage"/></filter>
            <rect filter="url(#f)" mask="url(http://127.0.0.1:9/mask)"/><circle r="5" fill="red"/></svg>"##,
        )
        .unwrap();
        assert!(!out.contains("127.0.0.1") && !out.contains("@import") && out.contains("<circle"), "{out}");
    }

    #[test]
    fn text_stays_escaped_unknown_elements_go_and_huge_trees_are_refused() {
        let out = kept("<svg><text id=\"a&quot;b\">&lt;script&gt;x&lt;/script&gt;</text><g><blink><rect/></blink></g></svg>").unwrap();
        assert!(out.contains("&lt;script&gt;") && !out.contains("<script") && out.contains("<g></g>") && out.contains("a&quot;b"), "{out}");
        assert_eq!(kept(&format!("<svg>{}</svg>", "<g/>".repeat(2001))), None);
        assert_eq!(kept(&format!("<svg>{}{}</svg>", "<g>".repeat(40), "</g>".repeat(40))), None);
    }
}
