//! Reads the drawn subset of Vega-Lite. A key or value outside it is an error that names it, so a
//! chart is never drawn with part of what was asked for silently missing.

use chrono::{DateTime, NaiveDate, NaiveDateTime};
use serde_json::{Map, Value};

pub const MAX_ROWS: usize = 2000;
const MAX_LAYERS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mark {
    Bar,
    Line,
    Area,
    Point,
    Rule,
    Text,
    Arc,
    Rect,
    Boxplot,
    Errorbar,
}

impl Mark {
    const ALL: [Mark; 10] = [Mark::Bar, Mark::Line, Mark::Area, Mark::Point, Mark::Rule, Mark::Text, Mark::Arc, Mark::Rect, Mark::Boxplot, Mark::Errorbar];

    pub fn name(self) -> &'static str {
        match self {
            Mark::Bar => "bar",
            Mark::Line => "line",
            Mark::Area => "area",
            Mark::Point => "point",
            Mark::Rule => "rule",
            Mark::Text => "text",
            Mark::Arc => "arc",
            Mark::Rect => "rect",
            Mark::Boxplot => "boxplot",
            Mark::Errorbar => "errorbar",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Quantitative,
    Temporal,
    Nominal,
    Ordinal,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Aggregate {
    Count,
    Sum,
    Mean,
    Median,
    Min,
    Max,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stack {
    Default,
    Zero,
    Normalize,
    None,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Sort {
    /// Vega-Lite's default: ascending.
    Default,
    /// `null` or `false`: the order of the data.
    Data,
    Ascending,
    Descending,
    ByMeasure { descending: bool },
    List(Vec<String>),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Extent {
    Stderr,
    Stdev,
    Iqr,
}

#[derive(Clone, Debug)]
pub struct Channel {
    pub field: Option<String>,
    pub kind: Option<Kind>,
    /// `datum` or `value`: one constant for every mark.
    pub constant: Option<Value>,
    pub aggregate: Option<Aggregate>,
    pub stack: Stack,
    pub sort: Sort,
    pub title: Option<String>,
    pub axis_hidden: bool,
    pub legend_hidden: bool,
    pub log: bool,
    pub domain: Option<(Value, Value)>,
    pub zero: Option<bool>,
}

impl Default for Channel {
    fn default() -> Self {
        Channel { field: None, kind: None, constant: None, aggregate: None, stack: Stack::Default, sort: Sort::Default, title: None, axis_hidden: false, legend_hidden: false, log: false, domain: None, zero: None }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Encoding {
    pub x: Option<Channel>,
    pub y: Option<Channel>,
    pub x2: Option<Channel>,
    pub y2: Option<Channel>,
    pub y_error: Option<Channel>,
    pub color: Option<Channel>,
    pub x_offset: Option<Channel>,
    pub y_offset: Option<Channel>,
    pub theta: Option<Channel>,
    pub text: Option<Channel>,
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub mark: Mark,
    pub color: Option<u32>,
    /// A pie's hole, as a radius in points.
    pub inner_radius: f64,
    /// Dots on a line or area.
    pub points: bool,
    pub extent: Extent,
    pub encoding: Encoding,
    pub rows: Vec<Map<String, Value>>,
}

#[derive(Clone, Debug)]
pub struct Spec {
    pub title: Option<String>,
    pub description: Option<String>,
    pub height: Option<f64>,
    pub layers: Vec<Layer>,
}

/// A number, or the seconds since 1970 of a date or date-time string, read as written.
pub fn seconds(s: &str) -> Option<f64> {
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        return Some(d.and_hms_opt(0, 0, 0)?.and_utc().timestamp() as f64);
    }
    if let Ok(t) = DateTime::parse_from_rfc3339(s) {
        return Some(t.naive_local().and_utc().timestamp() as f64);
    }
    ["%Y-%m-%dT%H:%M:%S", "%Y-%m-%dT%H:%M", "%Y-%m-%d %H:%M:%S", "%Y-%m-%d %H:%M"]
        .iter()
        .find_map(|f| NaiveDateTime::parse_from_str(s, f).ok())
        .map(|t| t.and_utc().timestamp() as f64)
}

fn object<'a>(v: &'a Value, what: &str) -> Result<&'a Map<String, Value>, String> {
    v.as_object().ok_or_else(|| format!("{what} must be an object"))
}

fn only(o: &Map<String, Value>, keys: &[&str], inside: &str) -> Result<(), String> {
    match o.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("\"{k}\"{inside} is not drawn")),
        None => Ok(()),
    }
}

/// `null` and `false` both mean "off": a pane script's table cannot hold a null.
fn off(v: &Value) -> bool {
    v.is_null() || *v == Value::Bool(false)
}

fn text_of(v: &Value, what: &str) -> Result<String, String> {
    v.as_str().map(str::to_owned).ok_or_else(|| format!("{what} must be text"))
}

pub fn colour(v: &Value) -> Result<u32, String> {
    let s = text_of(v, "a color")?;
    let named = [("red", 0xD0_5050), ("green", 0x55_AA66), ("blue", 0x44_88DD), ("orange", 0xE0_8830), ("purple", 0x99_66CC), ("yellow", 0xD9_B430), ("gray", 0x88_8888), ("grey", 0x88_8888), ("black", 0), ("white", 0xFF_FFFF)];
    if let Some((_, c)) = named.iter().find(|(n, _)| *n == s) {
        return Ok(*c);
    }
    s.strip_prefix('#')
        .filter(|h| h.len() == 6 && h.bytes().all(|b| b.is_ascii_hexdigit()))
        .and_then(|h| u32::from_str_radix(h, 16).ok())
        .ok_or_else(|| format!("color \"{s}\" is not #rrggbb or a basic colour name"))
}

fn channel(name: &str, v: &Value) -> Result<Channel, String> {
    let o = object(v, name)?;
    only(o, &["field", "type", "datum", "value", "aggregate", "stack", "sort", "title", "axis", "scale", "tooltip", "legend"], &format!(" in {name}"))?;
    let mut c = Channel::default();
    if let Some(f) = o.get("field") {
        c.field = Some(text_of(f, "field")?);
    }
    if let Some(t) = o.get("type") {
        c.kind = Some(match t.as_str() {
            Some("quantitative") => Kind::Quantitative,
            Some("temporal") => Kind::Temporal,
            Some("nominal") => Kind::Nominal,
            Some("ordinal") => Kind::Ordinal,
            _ => return Err(format!("type {t} in {name} is not drawn")),
        });
    }
    c.constant = o.get("datum").or_else(|| o.get("value")).cloned();
    if let Some(v) = c.constant.as_ref().filter(|_| name == "color") {
        colour(v)?;
    }
    if let Some(l) = o.get("legend") {
        if !off(l) {
            return Err(format!("legend {l} is not drawn"));
        }
        c.legend_hidden = true;
    }
    if let Some(a) = o.get("aggregate").filter(|a| !off(a)) {
        c.aggregate = Some(match a.as_str() {
            Some("count") => Aggregate::Count,
            Some("sum") => Aggregate::Sum,
            Some("mean") | Some("average") => Aggregate::Mean,
            Some("median") => Aggregate::Median,
            Some("min") => Aggregate::Min,
            Some("max") => Aggregate::Max,
            _ => return Err(format!("aggregate {a} is not drawn")),
        });
    }
    if let Some(s) = o.get("stack") {
        c.stack = match s {
            _ if off(s) => Stack::None,
            Value::Bool(true) => Stack::Zero,
            Value::String(s) if s == "zero" => Stack::Zero,
            Value::String(s) if s == "normalize" => Stack::Normalize,
            _ => return Err(format!("stack {s} is not drawn")),
        };
    }
    if let Some(s) = o.get("sort") {
        c.sort = match s {
            _ if off(s) => Sort::Data,
            Value::String(s) => match s.as_str() {
                "ascending" => Sort::Ascending,
                "descending" => Sort::Descending,
                "x" | "y" | "theta" => Sort::ByMeasure { descending: false },
                "-x" | "-y" | "-theta" => Sort::ByMeasure { descending: true },
                _ => return Err(format!("sort \"{s}\" is not drawn")),
            },
            Value::Array(a) => Sort::List(a.iter().map(plain).collect()),
            _ => return Err(format!("sort {s} is not drawn")),
        };
    }
    if let Some(t) = o.get("title").filter(|t| !t.is_null()) {
        c.title = Some(if off(t) { String::new() } else { text_of(t, "title")? });
    }
    if let Some(a) = o.get("axis") {
        if off(a) {
            c.axis_hidden = true;
        } else {
            let a = object(a, "axis")?;
            only(a, &["title"], " in axis")?;
            if let Some(t) = a.get("title") {
                c.title = Some(if off(t) { String::new() } else { text_of(t, "title")? });
            }
        }
    }
    if let Some(s) = o.get("scale").filter(|s| !off(s)) {
        let s = object(s, "scale")?;
        only(s, &["type", "domain", "zero"], " in scale")?;
        match s.get("type").and_then(Value::as_str) {
            None | Some("linear") => {}
            Some("log") => c.log = true,
            Some(t) => return Err(format!("scale type \"{t}\" is not drawn")),
        }
        if let Some(d) = s.get("domain") {
            match d.as_array().map(Vec::as_slice) {
                Some([a, b]) => c.domain = Some((a.clone(), b.clone())),
                _ => return Err("scale domain must be two ends".into()),
            }
        }
        c.zero = s.get("zero").and_then(Value::as_bool);
    }
    if c.field.is_none() && c.constant.is_none() && c.aggregate != Some(Aggregate::Count) {
        return Err(format!("{name} has no field"));
    }
    Ok(c)
}

/// A value as a category shows it: text as written, a whole number without `.0`.
pub fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Number(n) => match n.as_f64() {
            Some(f) if f.fract() == 0. && f.abs() < 1e15 => format!("{}", f as i64),
            Some(f) => format!("{f}"),
            None => n.to_string(),
        },
        other => other.to_string(),
    }
}

fn rows(data: &Value) -> Result<Vec<Map<String, Value>>, String> {
    let o = object(data, "data")?;
    only(o, &["values"], " in data")?;
    let values = o.get("values").and_then(Value::as_array).ok_or("data must be {\"values\": [rows]}")?;
    if values.is_empty() {
        return Err("data has no rows".into());
    }
    if values.len() > MAX_ROWS {
        return Err(format!("data has {} rows and at most {MAX_ROWS} are drawn", values.len()));
    }
    values.iter().enumerate().map(|(i, r)| r.as_object().cloned().ok_or_else(|| format!("row {} is not an object", i + 1))).collect()
}

fn encoding(v: Option<&Value>, mut base: Encoding) -> Result<Encoding, String> {
    let Some(v) = v else { return Ok(base) };
    let o = object(v, "encoding")?;
    for (name, v) in o {
        let slot = match name.as_str() {
            "x" => &mut base.x,
            "y" => &mut base.y,
            "x2" => &mut base.x2,
            "y2" => &mut base.y2,
            "yError" => &mut base.y_error,
            "color" => &mut base.color,
            "xOffset" => &mut base.x_offset,
            "yOffset" => &mut base.y_offset,
            "theta" => &mut base.theta,
            "text" => &mut base.text,
            "tooltip" => continue,
            other => return Err(format!("encoding \"{other}\" is not drawn")),
        };
        *slot = Some(channel(name, v)?);
    }
    Ok(base)
}

fn layer(o: &Map<String, Value>, base: &Encoding, inherited: Option<&[Map<String, Value>]>) -> Result<Layer, String> {
    let mark = o.get("mark").ok_or("a chart needs a mark")?;
    let empty = Map::new();
    let (name, style) = match mark {
        Value::String(s) => (s.as_str(), &empty),
        Value::Object(m) => (m.get("type").and_then(Value::as_str).ok_or("mark needs a type")?, m),
        _ => return Err("mark must be a name or an object".into()),
    };
    let mark = *Mark::ALL.iter().find(|m| m.name() == name).ok_or_else(|| format!("mark \"{name}\" is not drawn"))?;
    only(style, &["type", "color", "innerRadius", "point", "extent", "tooltip"], " in mark")?;
    let extent = match style.get("extent").and_then(Value::as_str) {
        None | Some("stderr") => Extent::Stderr,
        Some("stdev") => Extent::Stdev,
        Some("iqr") => Extent::Iqr,
        Some(e) => return Err(format!("extent \"{e}\" is not drawn")),
    };
    let encoding = encoding(o.get("encoding"), base.clone())?;
    let rows = match (o.get("data"), inherited) {
        (Some(d), _) => rows(d)?,
        (None, Some(r)) => r.to_vec(),
        // A rule or label drawn from constants needs no rows.
        (None, None) if encoding.x.iter().chain(&encoding.y).all(|c| c.constant.is_some()) => vec![Map::new()],
        (None, None) => return Err("data must be {\"values\": [rows]}".into()),
    };
    Ok(Layer {
        mark,
        color: style.get("color").map(colour).transpose()?,
        inner_radius: style.get("innerRadius").and_then(Value::as_f64).unwrap_or(0.).max(0.),
        points: style.get("point").is_some_and(|p| !off(p)),
        extent,
        encoding,
        rows,
    })
}

pub fn parse(source: &str) -> Result<Spec, String> {
    let v: Value = serde_json::from_str(source).map_err(|_| "it is not JSON".to_owned())?;
    let o = v.as_object().ok_or("it must be one JSON object")?;
    only(o, &["$schema", "title", "description", "data", "mark", "encoding", "layer", "width", "height"], "")?;
    let data = o.get("data").map(rows).transpose()?;
    let base = encoding(o.get("encoding"), Encoding::default())?;
    let layers = match o.get("layer") {
        None => vec![layer(o, &Encoding::default(), data.as_deref())?],
        Some(list) => {
            if o.contains_key("mark") {
                return Err("a chart has a mark or a layer list, not both".into());
            }
            let list = list.as_array().filter(|l| !l.is_empty()).ok_or("layer must be a list")?;
            if list.len() > MAX_LAYERS {
                return Err(format!("at most {MAX_LAYERS} layers are drawn"));
            }
            list.iter()
                .map(|l| {
                    let l = object(l, "a layer")?;
                    only(l, &["mark", "encoding", "data"], " in a layer")?;
                    layer(l, &base, data.as_deref())
                })
                .collect::<Result<_, _>>()?
        }
    };
    Ok(Spec {
        title: o.get("title").map(|t| text_of(t, "title")).transpose()?,
        description: o.get("description").map(|t| text_of(t, "description")).transpose()?,
        height: o.get("height").and_then(Value::as_f64),
        layers,
    })
}
