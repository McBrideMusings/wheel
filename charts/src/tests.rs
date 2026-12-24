use super::*;

fn scene(source: &str) -> Scene {
    render(source, 600., 200., 11.).unwrap_or_else(|e| panic!("{e}: {source}"))
}

fn rects(s: &Scene) -> Vec<(f64, f64, f64, f64)> {
    s.items.iter().filter_map(|i| match i { Item::Rect { x, y, w, h, .. } => Some((*x, *y, *w, *h)), _ => None }).collect()
}

fn texts(s: &Scene) -> Vec<&str> {
    s.items.iter().filter_map(|i| match i { Item::Text { text, .. } => Some(text.as_str()), _ => None }).collect()
}

fn why(source: &str) -> String {
    render(source, 600., 200., 11.).unwrap_err()
}

const STACKED: &str = r#"{"mark":"bar","data":{"values":[{"d":"Mon","n":3,"s":"a"},{"d":"Mon","n":1,"s":"b"},{"d":"Tue","n":2,"s":"a"}]},
"encoding":{"x":{"field":"d","type":"nominal"},"y":{"field":"n","type":"quantitative"},"color":{"field":"s","type":"nominal"}}}"#;

#[test]
fn stacked_bars_sit_on_each_other() {
    let s = scene(STACKED);
    let r = rects(&s);
    assert_eq!(r.len(), 3);
    let (a, b) = (r[0], r[1]);
    assert!((b.1 + b.3 - a.1).abs() < 0.1, "b's bottom is a's top: {a:?} {b:?}");
    assert!((a.3 / b.3 - 3.).abs() < 0.05, "heights 3 to 1: {a:?} {b:?}");
    assert_eq!(s.categories, ["Mon", "Tue"]);
    assert_eq!(s.legend.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["a", "b"]);
    assert!(s.data.iter().any(|d| d.label == "b, Mon: 1"), "{:?}", s.data);
}

#[test]
fn normalized_and_sideways_bars() {
    let s = scene(&STACKED.replace(r#""type":"quantitative"}"#, r#""type":"quantitative","stack":"normalize"}"#));
    let r = rects(&s);
    assert!(((r[0].3 + r[1].3) - r[2].3).abs() < 0.1, "each column totals the whole: {r:?}");

    let side = scene(r#"{"mark":"bar","data":{"values":[{"d":"Mon","n":3},{"d":"Tue","n":6}]},"encoding":{"y":{"field":"d"},"x":{"field":"n"}}}"#);
    let r = rects(&side);
    assert!((r[1].2 / r[0].2 - 2.).abs() < 0.05, "widths follow the values: {r:?}");
    assert!((r[0].0 - r[1].0).abs() < 0.1, "both start at zero");
    assert!(r[0].1 < r[1].1, "the first category is on top: {r:?}");
}

#[test]
fn numbers_on_a_bar_axis_are_categories() {
    let s = scene(r#"{"mark":"bar","data":{"values":[{"x":2027,"y":1},{"x":2026,"y":2}]},"encoding":{"x":{"field":"x"},"y":{"field":"y"}}}"#);
    assert_eq!(s.categories, ["2026", "2027"]);
    assert_eq!(rects(&s).len(), 2);
}

#[test]
fn a_limit_line_over_bars() {
    let s = scene(r#"{"data":{"values":[{"d":"a","n":4}]},"layer":[{"mark":"bar","encoding":{"x":{"field":"d"},"y":{"field":"n"}}},{"mark":"rule","encoding":{"y":{"datum":8}}}]}"#);
    let bar = rects(&s)[0];
    let line = s.items.iter().find_map(|i| match i { Item::Line { points, dashed: true, .. } => Some(points[0].1), _ => None }).expect("a dashed rule");
    assert!(line < bar.1, "the limit at 8 is above a bar of 4: {line} {bar:?}");
    assert_eq!(s.marks, ["bar", "rule"]);
}

#[test]
fn log_ticks_inside_and_across_decades() {
    let log = |values: &str| scene(&format!(r#"{{"mark":"point","data":{{"values":{values}}},"encoding":{{"x":{{"field":"x"}},"y":{{"field":"y","type":"quantitative","scale":{{"type":"log"}},"axis":{{"title":false}}}}}}}}"#));
    let s = log(r#"[{"x":1,"y":1},{"x":2,"y":1000}]"#);
    for tick in ["1", "10", "100", "1000"] {
        assert!(texts(&s).contains(&tick), "{tick}: {:?}", texts(&s));
    }
    let inside = scene(r#"{"mark":"point","data":{"values":[{"x":"a","y":3},{"x":"b","y":7}]},"encoding":{"x":{"field":"x"},"y":{"field":"y","type":"quantitative","scale":{"type":"log","domain":[2,8]}}}}"#);
    assert!(texts(&inside).contains(&"5"), "{:?}", texts(&inside));
    assert_eq!(why(r#"{"mark":"point","data":{"values":[{"x":1,"y":0}]},"encoding":{"x":{"field":"x"},"y":{"field":"y","type":"quantitative","scale":{"type":"log"}}}}"#), "a log scale needs values above zero");
}

#[test]
fn every_mark_draws() {
    let rows = r#"{"values":[{"d":"2026-01-01","c":"x","n":1,"g":"p"},{"d":"2026-04-01","c":"x","n":5,"g":"q"},{"d":"2026-07-01","c":"y","n":2,"g":"p"},{"d":"2026-10-01","c":"y","n":9,"g":"q"},{"d":"2026-10-02","c":"y","n":30,"g":"p"}]}"#;
    let q = r#"{"field":"n","type":"quantitative"}"#;
    let date = r#"{"field":"d","type":"temporal"}"#;
    for (mark, encoding) in [
        ("line", format!(r#"{{"x":{date},"y":{q}}}"#)),
        ("area", format!(r#"{{"x":{date},"y":{q},"color":{{"field":"g"}}}}"#)),
        ("point", format!(r#"{{"x":{q},"y":{q}}}"#)),
        ("bar", format!(r#"{{"x":{{"field":"c"}},"y":{q},"xOffset":{{"field":"g"}},"color":{{"field":"g"}}}}"#)),
        ("boxplot", format!(r#"{{"x":{{"field":"c"}},"y":{q}}}"#)),
        ("errorbar", format!(r#"{{"x":{{"field":"c"}},"y":{q}}}"#)),
        ("rect", format!(r#"{{"x":{{"field":"c"}},"y":{{"field":"g"}},"color":{{"field":"n","type":"quantitative","aggregate":"sum"}}}}"#)),
        ("arc", format!(r#"{{"theta":{{"field":"n","type":"quantitative","aggregate":"sum"}},"color":{{"field":"g"}}}}"#)),
        ("text", format!(r#"{{"x":{{"field":"c"}},"y":{q},"text":{q}}}"#)),
    ] {
        let s = scene(&format!(r#"{{"mark":"{mark}","data":{rows},"encoding":{encoding}}}"#));
        assert!(!s.items.is_empty() && (mark == "text" || !s.data.is_empty()), "{mark}");
        for item in &s.items {
            let inside = |x: f64, y: f64| x > -1. && x < s.width + 1. && y > -1. && y < s.height + 1.;
            match item {
                Item::Rect { x, y, w, h, .. } => assert!(inside(*x, *y) && inside(x + w, y + h), "{mark}: {item:?}"),
                Item::Line { points, .. } | Item::Polygon { points, .. } => assert!(points.iter().all(|p| inside(p.0, p.1)), "{mark}: {item:?}"),
                Item::Circle { cx, cy, .. } => assert!(inside(*cx, *cy), "{mark}: {item:?}"),
                Item::Text { x, y, .. } => assert!(inside(*x, *y), "{mark}: {item:?}"),
            }
        }
    }
    let line = scene(&format!(r#"{{"mark":"line","data":{rows},"encoding":{{"x":{date},"y":{q}}}}}"#));
    assert!(texts(&line).contains(&"Apr") || texts(&line).contains(&"Jul"), "month ticks: {:?}", texts(&line));
}

#[test]
fn what_is_not_drawn_says_why() {
    assert_eq!(why("{nope"), "it is not JSON");
    assert_eq!(why(r#"{"mark":"geoshape","data":{"values":[{}]}}"#), "mark \"geoshape\" is not drawn");
    assert_eq!(why(r#"{"transform":[],"mark":"bar"}"#), "\"transform\" is not drawn");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[]}}"#), "data has no rows");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[{"x":"a","y":1},{"x":"b","y":"2"}]},"encoding":{"x":{"field":"x"},"y":{"field":"y","type":"quantitative"}}}"#), "row 2 has no number \"y\"");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[{"x":"a"}]},"encoding":{"x":{"field":"x"},"y":{"field":"y"}}}"#), "row 1 has no \"y\"");
    assert_eq!(why(r#"{"mark":"bar","encoding":{"x":{"bin":true,"field":"x"}},"data":{"values":[{}]}}"#), "\"bin\" in x is not drawn");
    assert_eq!(why(r#"{"mark":"bar","data":[{"x":"a","y":1}]}"#), "data must be an object");
    assert!(why(r#"{"mark":"bar","data":{"values":[{"x":"a","y":1e308},{"x":"a","y":1e308}]},"encoding":{"x":{"field":"x"},"y":{"field":"y","type":"quantitative"}}}"#).contains("too large"));
}

#[test]
fn two_thousand_rows_lay_out_quickly() {
    let rows: Vec<String> = (0..2000).map(|i| format!(r#"{{"x":{i},"y":{}}}"#, i % 97)).collect();
    let source = format!(r#"{{"mark":"line","data":{{"values":[{}]}},"encoding":{{"x":{{"field":"x"}},"y":{{"field":"y"}}}}}}"#, rows.join(","));
    let at = std::time::Instant::now();
    scene(&source);
    assert!(at.elapsed().as_millis() < 500, "{:?}", at.elapsed());
}

fn labels(source: &str) -> Vec<String> {
    scene(source).data.into_iter().map(|d| d.label).collect()
}

#[test]
fn errorbars_use_the_ends_they_are_given() {
    let by_error = r#"{"mark":"errorbar","data":{"values":[{"x":"a","y":10,"e":2}]},"encoding":{"x":{"field":"x"},"y":{"field":"y","type":"quantitative"},"yError":{"field":"e"}}}"#;
    assert_eq!(labels(by_error), ["a: from 8 to 12"]);
    let ends = r#"{"mark":"errorbar","data":{"values":[{"x":"a","lo":3,"hi":9}]},"encoding":{"x":{"field":"x"},"y":{"field":"lo","type":"quantitative"},"y2":{"field":"hi"}}}"#;
    assert_eq!(labels(ends), ["a: from 3 to 9"]);
}

#[test]
fn a_text_layer_sums_its_rows() {
    let s = scene(r#"{"mark":"text","data":{"values":[{"d":"Mon","n":3},{"d":"Mon","n":1}]},"encoding":{"x":{"field":"d"},"y":{"field":"n","type":"quantitative","aggregate":"sum"},"text":{"field":"n","aggregate":"sum"}}}"#);
    let t = texts(&s);
    assert!(t.contains(&"4") && !t.contains(&"1"), "{t:?}");
}

#[test]
fn bars_and_a_line_share_date_bands() {
    let s = scene(r#"{"data":{"values":[{"d":"2026-01-01","n":3},{"d":"2026-02-01T00:00","n":5}]},"layer":[{"mark":"bar","encoding":{"x":{"field":"d","type":"temporal"},"y":{"field":"n","type":"quantitative"}}},{"mark":"line","encoding":{"x":{"field":"d","type":"temporal"},"y":{"field":"n","type":"quantitative"}}}]}"#);
    assert_eq!(s.categories, ["2026-01-01", "2026-02-01"]);
}

#[test]
fn a_mark_with_nothing_to_show_says_why() {
    assert_eq!(why(r#"{"mark":"line","data":{"values":[{"n":5}]},"encoding":{"y":{"field":"n"}}}"#), "a line needs x and y");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[{"n":"3","d":"a"}]},"encoding":{"x":{"field":"d"},"y":{"field":"n"}}}"#), "a bar needs numbers on x or y");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[{"d":"a","n":1,"c":2}]},"encoding":{"x":{"field":"d"},"y":{"field":"n"},"color":{"field":"c","type":"quantitative"}}}"#), "a quantitative color on a bar is not drawn");
    assert_eq!(why(r#"{"mark":"bar","data":{"values":[{"d":"a","n":1}]},"encoding":{"x":{"field":"d"},"y":{"field":"n"},"y2":{"field":"n"}}}"#), "x2 or y2 on a bar is not drawn");
    let one = scene(r#"{"mark":"bar","data":{"values":[{"n":5}]},"encoding":{"x":{"field":"n"}}}"#);
    assert!(rects(&one)[0].2 > 100., "{:?}", rects(&one));
}

#[test]
fn numbered_series_and_hidden_legends() {
    let source = r#"{"mark":"bar","data":{"values":[{"d":"a","n":1,"year":2025},{"d":"a","n":2,"year":2026}]},"encoding":{"x":{"field":"d"},"y":{"field":"n"},"color":{"field":"year"}}}"#;
    let s = scene(source);
    assert_eq!(s.legend.iter().map(|l| l.color).collect::<Vec<_>>(), [Color::Series(0), Color::Series(1)]);
    assert!(scene(&source.replace(r#""field":"year""#, r#""field":"year","legend":null"#)).legend.is_empty());
}

#[test]
fn a_constant_rule_is_one_line_in_its_named_colour() {
    let s = scene(r#"{"data":{"values":[{"d":"a","n":4},{"d":"b","n":2}]},"layer":[{"mark":"bar","encoding":{"x":{"field":"d"},"y":{"field":"n"}}},{"mark":"rule","encoding":{"y":{"datum":8},"color":{"value":"red"}}}]}"#);
    let rules: Vec<_> = s.items.iter().filter(|i| matches!(i, Item::Line { dashed: true, color: Color::Rgb(0xD05050), .. })).collect();
    assert_eq!(rules.len(), 1);
    assert_eq!(s.data.iter().filter(|d| d.label == "line at 8").count(), 1);
}

#[test]
fn a_line_over_rows_runs_down_them() {
    let s = scene(r#"{"mark":"line","data":{"values":[{"day":"a","n":5},{"day":"b","n":1},{"day":"c","n":3}]},"encoding":{"y":{"field":"day"},"x":{"field":"n","type":"quantitative"}}}"#);
    let line = s.items.iter().find_map(|i| match i { Item::Line { points, width, .. } if *width == 2. => Some(points.clone()), _ => None }).expect("a line");
    assert!(line.windows(2).all(|w| w[0].1 < w[1].1), "{line:?}");
    assert_eq!(s.data[0].label, "a: 5");
}

#[test]
fn many_categories_across_draw_and_many_down_the_side_do_not() {
    let rows: Vec<String> = (0..1000).map(|i| format!(r#"{{"x":"{i}","y":{}}}"#, i % 97)).collect();
    let data = rows.join(",");
    let across = scene(&format!(r#"{{"mark":"bar","data":{{"values":[{data}]}},"encoding":{{"x":{{"field":"x"}},"y":{{"field":"y","type":"quantitative"}}}}}}"#));
    assert_eq!(across.data.len(), 1000);
    let down = why(&format!(r#"{{"mark":"bar","data":{{"values":[{data}]}},"encoding":{{"y":{{"field":"x"}},"x":{{"field":"y","type":"quantitative"}}}}}}"#));
    assert!(down.contains("down the side"), "{down}");
}
