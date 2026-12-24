//! Turns a parsed spec into shapes: values and aggregates per layer, shared axes, then marks.

use std::collections::HashMap;
use crate::spec::{Aggregate, Channel, Extent, Kind, Layer, Mark, Sort, Spec, Stack, colour, plain, seconds};
use crate::{Anchor, Color, Datum, Item, LegendEntry, Scene};
use chrono::{DateTime, Datelike, NaiveDate};
use plotters::coord::ranged1d::{BoldPoints, Ranged};
use plotters::coord::types::RangedCoordf64;
use serde_json::{Map, Value};

/// How a channel's values are placed.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Place {
    Number,
    Time,
    Category,
    /// A date on a band: a category written the same way whatever the row said.
    Date,
}

impl Place {
    fn banded(self) -> bool {
        matches!(self, Place::Category | Place::Date)
    }
}

/// The one spelling of a date as a category.
fn stamp(t: f64) -> String {
    let format = if t % 86_400. == 0. { "%Y-%m-%d" } else if t % 60. == 0. { "%Y-%m-%d %H:%M" } else { "%Y-%m-%d %H:%M:%S" };
    DateTime::from_timestamp(t as i64, 0).map(|d| d.format(format).to_string()).unwrap_or_default()
}

/// Where one layer bands dates on an axis, the other layers' dates there join the same bands.
fn band_dates(layers: &mut [Prepared]) {
    for along_x in [true, false] {
        if !layers.iter().any(|p| if along_x { p.x == Place::Date } else { p.y == Place::Date }) {
            continue;
        }
        for p in layers.iter_mut() {
            let place = if along_x { &mut p.x } else { &mut p.y };
            if *place != Place::Time {
                continue;
            }
            *place = Place::Date;
            for pt in &mut p.points {
                let both = if along_x { [&mut pt.x, &mut pt.x2] } else { [&mut pt.y, &mut pt.y2] };
                for v in both {
                    if let Some(V::Num(t)) = v {
                        *v = Some(V::Cat(stamp(*t)));
                    }
                }
            }
        }
    }
}

#[derive(Clone, PartialEq, Debug)]
enum V {
    Num(f64),
    Cat(String),
}

impl V {
    fn key(&self) -> String {
        match self {
            V::Num(n) => plain(&Value::from(*n)),
            V::Cat(s) => s.clone(),
        }
    }
    fn num(&self) -> Option<f64> {
        match self {
            V::Num(n) => Some(*n),
            V::Cat(_) => None,
        }
    }
}

#[derive(Clone, Default, Debug)]
struct Pt {
    x: Option<V>,
    y: Option<V>,
    x2: Option<V>,
    y2: Option<V>,
    error: Option<f64>,
    color: String,
    ramp: Option<f64>,
    offset: String,
    text: String,
    theta: f64,
    /// A boxplot's or errorbar's raw values.
    values: Vec<f64>,
    /// The measure's stacked (from, to).
    span: (f64, f64),
}

struct Prepared<'a> {
    layer: &'a Layer,
    sideways: bool,
    x: Place,
    y: Place,
    points: Vec<Pt>,
}

fn inferred(c: &Channel, rows: &[Map<String, Value>]) -> Kind {
    if let Some(k) = c.kind {
        return k;
    }
    if c.aggregate.is_some() {
        return Kind::Quantitative;
    }
    let mut any = false;
    let numbers = match (&c.constant, &c.field) {
        (Some(v), _) => {
            any = true;
            v.is_number()
        }
        (None, Some(f)) => rows.iter().filter_map(|r| r.get(f)).filter(|v| !v.is_null()).all(|v| {
            any = true;
            v.is_number()
        }),
        _ => true,
    };
    if numbers && any { Kind::Quantitative } else { Kind::Nominal }
}

fn place(kind: Kind) -> Place {
    match kind {
        Kind::Quantitative => Place::Number,
        Kind::Temporal => Place::Time,
        _ => Place::Category,
    }
}

/// The channel's value in row `n`, `None` when the row holds null.
fn value(c: &Channel, at: Place, row: &Map<String, Value>, n: usize) -> Result<Option<V>, String> {
    let v = match (&c.constant, &c.field) {
        (Some(v), _) => v,
        (None, Some(f)) => row.get(f).ok_or_else(|| format!("row {n} has no \"{f}\""))?,
        _ => return Ok(None),
    };
    if v.is_null() {
        return Ok(None);
    }
    let name = c.field.as_deref().unwrap_or("value");
    Ok(Some(match at {
        Place::Number => V::Num(v.as_f64().filter(|f| f.is_finite()).ok_or_else(|| format!("row {n} has no number \"{name}\""))?),
        Place::Date => return value(c, Place::Time, row, n).map(|v| v.and_then(|v| v.num()).map(|t| V::Cat(stamp(t)))),
        Place::Time => V::Num(match v {
            Value::String(s) => seconds(s),
            other => other.as_f64().map(|ms| ms / 1000.),
        }
        .filter(|f| f.is_finite() && f.abs() < 1e11)
        .ok_or_else(|| format!("row {n}'s \"{name}\" is not a date"))?),
        Place::Category => V::Cat(plain(v)),
    }))
}

fn reduce(how: Aggregate, mut v: Vec<f64>) -> f64 {
    v.sort_by(f64::total_cmp);
    let n = v.len() as f64;
    match how {
        Aggregate::Count => n,
        Aggregate::Sum => v.iter().sum(),
        Aggregate::Mean => v.iter().sum::<f64>() / n.max(1.),
        Aggregate::Median => quantile(&v, 0.5),
        Aggregate::Min => v.first().copied().unwrap_or(0.),
        Aggregate::Max => v.last().copied().unwrap_or(0.),
    }
}

/// The `q` quantile of sorted `v`, interpolated.
fn quantile(v: &[f64], q: f64) -> f64 {
    let at = q * v.len().saturating_sub(1) as f64;
    let (lo, hi) = (at.floor() as usize, at.ceil() as usize);
    match (v.get(lo), v.get(hi)) {
        (Some(a), Some(b)) => a + (b - a) * (at - lo as f64),
        _ => 0.,
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Slot {
    X,
    Y,
    Theta,
    Ramp,
    Text,
}

fn prepare(layer: &Layer) -> Result<Prepared<'_>, String> {
    let e = &layer.encoding;
    let rows = &layer.rows;
    let mark = layer.mark;
    let kind = |c: &Option<Channel>| c.as_ref().map(|c| inferred(c, rows));
    let (kx, ky) = (kind(&e.x), kind(&e.y));
    let dimensioned = matches!(mark, Mark::Bar | Mark::Area | Mark::Boxplot | Mark::Errorbar);
    let measure = |k: Option<Kind>| k == Some(Kind::Quantitative);
    let sideways = dimensioned && measure(kx) && !measure(ky);
    let mut x = kx.map(place).unwrap_or(Place::Category);
    let mut y = ky.map(place).unwrap_or(Place::Category);
    // These marks sit on a band along their dimension, so a number or date there is a category.
    if matches!(mark, Mark::Bar | Mark::Boxplot | Mark::Errorbar) || (mark == Mark::Area && x == Place::Number && y == Place::Number) {
        let band = |p: Place| if p == Place::Time { Place::Date } else { Place::Category };
        if sideways { y = band(y) } else { x = band(x) }
    }
    if mark == Mark::Rect {
        let band = |p: Place| if p == Place::Time { Place::Date } else { Place::Category };
        (x, y) = (band(x), band(y));
    }
    if mark == Mark::Arc {
        if e.theta.is_none() {
            return Err("an arc needs theta".into());
        }
    } else if e.theta.is_some() {
        return Err(format!("theta on a {} is not drawn", mark.name()));
    } else if e.x.is_none() && e.y.is_none() {
        return Err(format!("a {} needs x or y", mark.name()));
    }
    if matches!(mark, Mark::Area | Mark::Line | Mark::Point | Mark::Rect) && (e.x.is_none() || e.y.is_none()) {
        return Err(format!("a {} needs x and y", mark.name()));
    }
    if e.y_error.is_some() && mark != Mark::Errorbar {
        return Err(format!("yError on a {} is not drawn", mark.name()));
    }
    if e.y_error.is_some() && sideways {
        return Err("yError on a sideways errorbar is not drawn".into());
    }
    if (e.x2.is_some() || e.y2.is_some()) && !matches!(mark, Mark::Rule | Mark::Errorbar) {
        return Err(format!("x2 or y2 on a {} is not drawn", mark.name()));
    }
    if mark == Mark::Text && e.text.is_none() {
        return Err("a text mark needs a text channel".into());
    }
    if mark == Mark::Rect && (e.x.is_none() || e.y.is_none() || e.color.is_none()) {
        return Err("a rect needs x, y and color".into());
    }

    // Only a rect shades by value; elsewhere numbers in colour are series names.
    if mark != Mark::Rect && e.color.as_ref().is_some_and(|c| c.constant.is_none() && (c.kind == Some(Kind::Quantitative) || c.aggregate.is_some())) {
        return Err(format!("a quantitative color on a {} is not drawn", mark.name()));
    }
    let ramp = e.color.as_ref().filter(|c| mark == Mark::Rect && c.constant.is_none() && inferred(c, rows) == Kind::Quantitative);
    // An errorbar given its ends draws them; otherwise it sums up its rows.
    let distribution = mark == Mark::Boxplot || (mark == Mark::Errorbar && e.y_error.is_none() && e.x2.is_none() && e.y2.is_none());
    let aggregated: Vec<(Slot, &Channel)> = [(Slot::X, e.x.as_ref()), (Slot::Y, e.y.as_ref()), (Slot::Theta, e.theta.as_ref()), (Slot::Ramp, ramp), (Slot::Text, e.text.as_ref())]
        .into_iter()
        .filter_map(|(s, c)| c.filter(|c| c.aggregate.is_some()).map(|c| (s, c)))
        .collect();

    let mut points: Vec<Pt> = Vec::new();
    // Rows that share every channel not being reduced fall in one group.
    let mut groups: Vec<(String, usize, Vec<Vec<f64>>)> = Vec::new();
    let mut index = HashMap::<String, usize>::new();
    let measure_slot = if sideways { Slot::X } else { Slot::Y };
    for (i, row) in rows.iter().enumerate() {
        let n = i + 1;
        let skip = |s: Slot| aggregated.iter().any(|(a, _)| *a == s) || (distribution && s == measure_slot);
        let mut p = Pt::default();
        let mut missing = false;
        for (slot, c, at, out) in [(Some(Slot::X), &e.x, x, &mut p.x), (Some(Slot::Y), &e.y, y, &mut p.y), (None, &e.x2, x, &mut p.x2), (None, &e.y2, y, &mut p.y2)] {
            if let Some(c) = c.as_ref().filter(|_| !slot.is_some_and(skip)) {
                *out = value(c, at, row, n)?;
                missing |= out.is_none();
            }
        }
        if let Some(c) = &e.y_error {
            p.error = value(c, Place::Number, row, n)?.and_then(|v| v.num());
        }
        if let Some(c) = e.color.as_ref().filter(|c| ramp.is_none() && c.constant.is_none()) {
            p.color = value(c, Place::Category, row, n)?.map(|v| v.key()).unwrap_or_default();
        }
        if let Some(c) = ramp.filter(|_| !skip(Slot::Ramp)) {
            p.ramp = value(c, Place::Number, row, n)?.and_then(|v| v.num());
        }
        for c in e.x_offset.iter().chain(&e.y_offset) {
            p.offset = value(c, Place::Category, row, n)?.map(|v| v.key()).unwrap_or_default();
        }
        if let Some(c) = e.text.as_ref().filter(|_| !skip(Slot::Text)) {
            p.text = value(c, Place::Category, row, n)?.map(|v| v.key()).unwrap_or_default();
        }
        if let Some(c) = e.theta.as_ref().filter(|_| !skip(Slot::Theta)) {
            p.theta = value(c, Place::Number, row, n)?.and_then(|v| v.num()).unwrap_or(0.);
        }
        if missing {
            continue;
        }
        if aggregated.is_empty() && !distribution {
            points.push(p);
            continue;
        }
        let key = format!("{:?}\u{1}{:?}\u{1}{}\u{1}{}\u{1}{}", p.x, p.y, p.color, p.offset, p.text);
        let mut reduced = Vec::new();
        let wanted: Vec<&Channel> = if distribution {
            let c = if sideways { &e.x } else { &e.y };
            vec![c.as_ref().ok_or("a distribution needs a measure")?]
        } else {
            aggregated.iter().map(|(_, c)| *c).collect()
        };
        for c in &wanted {
            reduced.push(match c.field.as_ref() {
                Some(_) => value(c, Place::Number, row, n)?.and_then(|v| v.num()),
                None => Some(0.),
            });
        }
        let at = *index.entry(key).or_insert_with(|| {
            points.push(p);
            groups.push((String::new(), points.len() - 1, vec![Vec::new(); wanted.len()]));
            groups.len() - 1
        });
        for (k, v) in reduced.into_iter().enumerate() {
            if let Some(v) = v {
                groups[at].2[k].push(v);
            }
        }
    }
    for (_, at, lists) in groups {
        let p = &mut points[at];
        if distribution {
            p.values = lists.into_iter().next().unwrap_or_default();
            p.values.sort_by(f64::total_cmp);
            continue;
        }
        for ((slot, c), list) in aggregated.iter().zip(lists) {
            let v = reduce(c.aggregate.unwrap_or(Aggregate::Sum), list);
            match slot {
                Slot::X => p.x = Some(V::Num(v)),
                Slot::Y => p.y = Some(V::Num(v)),
                Slot::Theta => p.theta = v,
                Slot::Ramp => p.ramp = Some(v),
                Slot::Text => p.text = short(v),
            }
        }
    }
    if aggregated.iter().any(|(s, _)| *s == Slot::X) {
        x = Place::Number;
    }
    if aggregated.iter().any(|(s, _)| *s == Slot::Y) {
        y = Place::Number;
    }
    let numeric = |along_x: bool| points.iter().any(|p| (if along_x { &p.x } else { &p.y }).as_ref().and_then(V::num).is_some() || !p.values.is_empty());
    if matches!(mark, Mark::Bar | Mark::Area | Mark::Boxplot | Mark::Errorbar) && !points.is_empty() && !numeric(sideways) {
        return Err(format!("{} {} needs numbers on x or y", if matches!(mark, Mark::Area | Mark::Errorbar) { "an" } else { "a" }, mark.name()));
    }
    // A rule or label made only of constants is one, however many rows there are.
    let all = [&e.x, &e.y, &e.x2, &e.y2, &e.color, &e.text];
    if matches!(mark, Mark::Rule | Mark::Text) && all.into_iter().flatten().all(|c| c.constant.is_some()) {
        points.truncate(1);
    }
    Ok(Prepared { layer, sideways, x, y, points })
}

/// Stacks each bar's or area's values within its category (and offset), in series order.
fn stack(p: &mut Prepared, series: &[String]) -> Result<(), String> {
    if !matches!(p.layer.mark, Mark::Bar | Mark::Area) {
        return Ok(());
    }
    let e = &p.layer.encoding;
    let measure = if p.sideways { &e.x } else { &e.y };
    let Some(measure) = measure else { return Ok(()) };
    let how = match measure.stack {
        Stack::Default if measure.log => Stack::None,
        Stack::Default => Stack::Zero,
        other => other,
    };
    let sideways = p.sideways;
    let of = |pt: &Pt| (if sideways { &pt.x } else { &pt.y }).as_ref().and_then(V::num).unwrap_or(0.);
    let dim = |pt: &Pt| format!("{}\u{1}{}", (if sideways { &pt.y } else { &pt.x }).as_ref().map(V::key).unwrap_or_default(), pt.offset);
    let mut order: Vec<usize> = (0..p.points.len()).collect();
    order.sort_by_key(|&i| series.iter().position(|s| *s == p.points[i].color));
    let mut totals = HashMap::<String, f64>::new();
    for pt in &p.points {
        *totals.entry(dim(pt)).or_insert(0.) += of(pt).abs();
    }
    let mut ends = HashMap::<String, (f64, f64)>::new();
    for i in order {
        let key = dim(&p.points[i]);
        let mut v = of(&p.points[i]);
        if how == Stack::Normalize {
            let total = totals[&key];
            v = if total == 0. { 0. } else { v / total };
        }
        let span = if how == Stack::None {
            (0., v)
        } else {
            let end = ends.entry(key).or_insert((0., 0.));
            let from = if v >= 0. { &mut end.0 } else { &mut end.1 };
            let start = *from;
            *from += v;
            (start, *from)
        };
        if !span.0.is_finite() || !span.1.is_finite() {
            return Err("the values are too large to add up".into());
        }
        p.points[i].span = span;
    }
    Ok(())
}

/// Where a value sits along an axis, as a fraction from its low end.
enum Scale {
    /// The categories in order, and where each one is.
    Band(Vec<String>, HashMap<String, usize>),
    Linear(f64, f64),
    Log(f64, f64),
    Time(f64, f64),
}

fn linear(lo: f64, hi: f64, v: f64) -> f64 {
    let range: RangedCoordf64 = (lo..hi).into();
    f64::from(range.map(&v, (0, 1_000_000))) / 1e6
}

impl Scale {
    fn fraction(&self, v: &V) -> f64 {
        match self {
            Scale::Band(list, at) => {
                let i = at.get(&v.key()).copied().unwrap_or(0);
                (i as f64 + 0.5) / list.len().max(1) as f64
            }
            Scale::Linear(lo, hi) | Scale::Time(lo, hi) => linear(*lo, *hi, v.num().unwrap_or(*lo).clamp(lo.min(*hi), lo.max(*hi))),
            Scale::Log(lo, hi) => linear(lo.log10(), hi.log10(), v.num().unwrap_or(*lo).clamp(lo.min(*hi), lo.max(*hi)).log10()),
        }
    }

    /// Each tick's value and label.
    fn ticks(&self, wanted: usize) -> Vec<(V, String)> {
        match self {
            Scale::Band(list, _) => list.iter().map(|c| (V::Cat(c.clone()), c.clone())).collect(),
            Scale::Linear(lo, hi) => {
                let range: RangedCoordf64 = (*lo..*hi).into();
                let points = range.key_points(BoldPoints(wanted.max(2)));
                let step = points.windows(2).map(|w| w[1] - w[0]).next().unwrap_or(hi - lo);
                points.into_iter().map(|v| (V::Num(v), number(v, step))).collect()
            }
            Scale::Log(lo, hi) => {
                let decades = |marks: &[f64]| {
                    let mut out = Vec::new();
                    for e in (lo.log10().floor() as i32)..=(hi.log10().ceil() as i32) {
                        for m in marks {
                            let v = m * 10f64.powi(e);
                            if v >= lo * (1. - 1e-9) && v <= hi * (1. + 1e-9) {
                                out.push(v);
                            }
                        }
                    }
                    out
                };
                let mut points = decades(&[1.]);
                if points.len() < 2 {
                    points = decades(&[1., 2., 5.]);
                }
                if points.len() < 2 {
                    points = vec![*lo, *hi];
                }
                let every = points.len().div_ceil(8).max(1);
                points.into_iter().step_by(every).map(|v| (V::Num(v), short(v))).collect()
            }
            Scale::Time(lo, hi) => dates(*lo, *hi, wanted),
        }
    }
}

/// Ticks on calendar steps: years, months, days or hours.
fn dates(lo: f64, hi: f64, wanted: usize) -> Vec<(V, String)> {
    let day = 86_400.;
    let span = hi - lo;
    let at = |t: f64| DateTime::from_timestamp(t as i64, 0).map(|d| d.naive_utc());
    let Some(first) = at(lo) else { return Vec::new() };
    let mut out = Vec::new();
    if span > 75. * day {
        let months = (span / (30.44 * day) / wanted.max(1) as f64).ceil() as i32;
        let step = [1, 2, 3, 6, 12, 24, 60, 120, 240, 600, 1200].into_iter().find(|s| *s >= months).unwrap_or(1200);
        let mut m = (first.year() * 12 + first.month0() as i32).div_euclid(step) * step;
        while let Some(date) = NaiveDate::from_ymd_opt(m.div_euclid(12), m.rem_euclid(12) as u32 + 1, 1) {
            let Some(t) = date.and_hms_opt(0, 0, 0).map(|d| d.and_utc().timestamp() as f64) else { break };
            if t > hi || out.len() > 64 {
                break;
            }
            if t >= lo {
                let format = if step >= 12 { "%Y" } else if date.month() == 1 { "%b %Y" } else { "%b" };
                out.push((V::Num(t), date.format(format).to_string()));
            }
            m += step;
        }
    } else {
        let want = span / wanted.max(1) as f64;
        let step = [60., 300., 900., 1800., 3600., 3. * 3600., 6. * 3600., 12. * 3600., day, 2. * day, 7. * day, 14. * day, 28. * day]
            .into_iter()
            .find(|s| *s >= want)
            .unwrap_or(28. * day);
        let mut t = (lo / step).ceil() * step;
        while t <= hi && out.len() <= 64 {
            let Some(d) = at(t) else { break };
            let format = if step >= day || (t % day) == 0. { "%b %-d" } else { "%H:%M" };
            out.push((V::Num(t), d.format(format).to_string()));
            t += step;
        }
    }
    out
}

fn decimals(step: f64) -> usize {
    if step >= 1. || step <= 0. { 0 } else { (-step.log10()).ceil().clamp(0., 6.) as usize }
}

fn number(v: f64, step: f64) -> String {
    if v.abs() >= 1e4 {
        return short(v);
    }
    let s = format!("{v:.*}", decimals(step));
    if s == "-0" { "0".into() } else { s }
}

/// A number in at most a few characters: 12k, 3.5M.
fn short(v: f64) -> String {
    let (scaled, suffix) = match v.abs() {
        a if a >= 1e12 => (v / 1e12, "T"),
        a if a >= 1e9 => (v / 1e9, "B"),
        a if a >= 1e6 => (v / 1e6, "M"),
        a if a >= 1e4 => (v / 1e3, "k"),
        _ => (v, ""),
    };
    let s = format!("{scaled:.3}");
    format!("{}{suffix}", s.trim_end_matches('0').trim_end_matches('.'))
}

/// The estimated width of `s` at `size` points; wide (East Asian) characters count double.
fn width_of(s: &str, size: f64) -> f64 {
    let em = |c: char| match c {
        c if c >= '\u{2E80}' => 1.1,
        'M' | 'W' | 'm' | 'w' | '@' | '%' => 0.9,
        'A'..='Z' => 0.7,
        _ => 0.58,
    };
    s.chars().map(em).sum::<f64>() * size
}

fn truncate(s: &str, size: f64, room: f64) -> String {
    if width_of(s, size) <= room {
        return s.to_owned();
    }
    let mut out = String::new();
    for c in s.chars() {
        out.push(c);
        if width_of(&out, size) + size * 0.6 > room {
            out.pop();
            break;
        }
    }
    out + "…"
}

const MAX_CATEGORY_ROWS: usize = 200;

fn band(list: Vec<String>) -> Scale {
    let at = list.iter().enumerate().map(|(i, c)| (c.clone(), i)).collect();
    Scale::Band(list, at)
}

/// The values of one axis: its scale from every layer that uses it.
fn axis(layers: &[Prepared], along_x: bool) -> Result<(Scale, Option<Channel>), String> {
    let channel = |p: &Prepared| if along_x { p.layer.encoding.x.clone() } else { p.layer.encoding.y.clone() };
    let used: Vec<&Prepared> = layers.iter().filter(|p| channel(p).is_some()).collect();
    let Some(first) = used.first().and_then(|p| channel(p)) else { return Ok((band(vec![String::new()]), None)) };
    let places: Vec<Place> = used.iter().map(|p| if along_x { p.x } else { p.y }).collect();
    let settings = |f: &dyn Fn(&Channel) -> bool| used.iter().filter_map(|p| channel(p)).any(|c| f(&c));

    if places.iter().any(|p| p.banded()) {
        let mut list: Vec<(V, f64)> = Vec::new();
        let mut found: HashMap<String, usize> = HashMap::new();
        for p in &used {
            for pt in &p.points {
                let Some(v) = (if along_x { &pt.x } else { &pt.y }) else { continue };
                let size = (if along_x { &pt.y } else { &pt.x }).as_ref().and_then(V::num).unwrap_or(0.);
                let i = *found.entry(v.key()).or_insert_with(|| {
                    list.push((v.clone(), 0.));
                    list.len() - 1
                });
                list[i].1 += size;
            }
        }
        // Categories down the side make the chart taller, one row each; across it they only get thinner.
        if !along_x && list.len() > MAX_CATEGORY_ROWS {
            return Err(format!("{} categories down the side, and at most {MAX_CATEGORY_ROWS} are drawn", list.len()));
        }
        let by_value = |a: &(V, f64), b: &(V, f64)| {
            let (a, b) = (a.0.key(), b.0.key());
            match (a.parse::<f64>(), b.parse::<f64>()) {
                (Ok(a), Ok(b)) => a.total_cmp(&b),
                _ => a.cmp(&b),
            }
        };
        // Dates on a band are in time order, whatever text they were written as.
        match &first.sort {
            Sort::Data => {}
            Sort::Default | Sort::Ascending if first.kind == Some(Kind::Temporal) => list.sort_by(|a, b| seconds(&a.0.key()).partial_cmp(&seconds(&b.0.key())).unwrap_or(std::cmp::Ordering::Equal)),
            Sort::Default | Sort::Ascending => list.sort_by(by_value),
            Sort::Descending => list.sort_by(|a, b| by_value(b, a)),
            Sort::ByMeasure { descending: false } => list.sort_by(|a, b| a.1.total_cmp(&b.1)),
            Sort::ByMeasure { descending: true } => list.sort_by(|a, b| b.1.total_cmp(&a.1)),
            Sort::List(order) => list.sort_by_key(|c| order.iter().position(|o| *o == c.0.key()).unwrap_or(order.len())),
        }
        return Ok((band(list.into_iter().map(|c| c.0.key()).collect()), Some(first)));
    }

    let time = places.contains(&Place::Time);
    if time && places.contains(&Place::Number) {
        return Err("layers mix dates and numbers on one axis".into());
    }
    let log = settings(&|c| c.log);
    let mut seen: Vec<f64> = Vec::new();
    let mut from_zero = false;
    for p in &used {
        let measure_here = p.sideways == along_x;
        let filled = matches!(p.layer.mark, Mark::Bar | Mark::Area) && measure_here;
        from_zero |= filled;
        for pt in &p.points {
            if filled {
                seen.extend([pt.span.0, pt.span.1].into_iter().filter(|v| !log || *v != 0.));
                continue;
            }
            let (v, v2) = if along_x { (&pt.x, &pt.x2) } else { (&pt.y, &pt.y2) };
            seen.extend(v.iter().chain(v2).filter_map(V::num));
            if measure_here {
                seen.extend(pt.values.iter().copied());
                if let (Some(v), Some(e)) = (v.as_ref().and_then(V::num), pt.error) {
                    seen.extend([v - e, v + e]);
                }
            }
        }
    }
    let domain = used.iter().filter_map(|p| channel(p)).find_map(|c| c.domain.clone());
    let end = |v: &Value| if time { v.as_str().and_then(seconds) } else { v.as_f64() };
    let fixed = match &domain {
        Some((a, b)) => match (end(a), end(b)) {
            (Some(a), Some(b)) if a < b => Some((a, b)),
            _ => return Err("scale domain must be a low and a higher end".into()),
        },
        None => None,
    };
    if log {
        if time || seen.iter().chain(fixed.iter().flat_map(|(a, b)| [a, b])).any(|v| *v <= 0.) {
            return Err("a log scale needs values above zero".into());
        }
    }
    let mut lo = seen.iter().copied().fold(f64::INFINITY, f64::min);
    let mut hi = seen.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if !lo.is_finite() || !hi.is_finite() {
        (lo, hi) = if log { (1., 10.) } else { (0., 1.) };
    }
    if let Some((a, b)) = fixed {
        (lo, hi) = (a, b);
    } else if log {
        lo = 10f64.powf(lo.log10().floor());
        hi = 10f64.powf(hi.log10().ceil());
        if hi <= lo {
            hi = lo * 10.;
        }
    } else {
        let zero = used.iter().filter_map(|p| channel(p)).find_map(|c| c.zero).unwrap_or(!time);
        if zero || from_zero {
            (lo, hi) = (lo.min(0.), hi.max(0.));
        }
        if hi <= lo {
            hi = lo + if time { 86_400. } else { 1. };
        }
        if !time {
            // Round both ends out to the tick step.
            let raw = (hi - lo) / 5.;
            let mag = 10f64.powf(raw.log10().floor());
            let step = [1., 2., 5., 10.].iter().map(|m| m * mag).find(|s| *s >= raw).unwrap_or(10. * mag);
            (lo, hi) = ((lo / step).floor() * step, (hi / step).ceil() * step);
        }
    }
    if !(hi - lo).is_finite() || !lo.is_finite() || !hi.is_finite() {
        return Err("the values are too large to draw".into());
    }
    let scale = if time { Scale::Time(lo, hi) } else if log { Scale::Log(lo, hi) } else { Scale::Linear(lo, hi) };
    Ok((scale, Some(first)))
}

fn title_of(c: &Channel) -> String {
    if c.axis_hidden {
        return String::new();
    }
    c.title.clone().unwrap_or_else(|| match (c.aggregate, &c.field) {
        (Some(Aggregate::Count), _) => "count".into(),
        (Some(a), Some(f)) => format!("{a:?} of {f}").to_lowercase(),
        (_, Some(f)) => f.clone(),
        _ => String::new(),
    })
}

/// The names in a colour domain, in the order they take series colours.
fn series_of(layers: &[Prepared]) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for p in layers {
        for pt in &p.points {
            if !pt.color.is_empty() && !names.contains(&pt.color) {
                names.push(pt.color.clone());
            }
        }
    }
    let sort = layers.iter().find_map(|p| p.layer.encoding.color.as_ref()).map(|c| c.sort.clone()).unwrap_or(Sort::Default);
    match sort {
        Sort::Data => {}
        Sort::List(order) => names.sort_by_key(|n| order.iter().position(|o| o == n).unwrap_or(order.len())),
        Sort::Descending => names.sort_by(|a, b| b.cmp(a)),
        _ => names.sort(),
    }
    names
}

/// The colour a layer gives a point: the one it named, else its series, else by role.
fn paint(p: &Prepared, pt: &Pt, nth: usize, series: &[String]) -> Color {
    let named = p.layer.color.or_else(|| {
        colour(p.layer.encoding.color.as_ref()?.constant.as_ref()?).ok()
    });
    if let Some(c) = named {
        return Color::Rgb(c);
    }
    if let Some(i) = series.iter().position(|s| *s == pt.color) {
        return Color::Series(i as u32);
    }
    match p.layer.mark {
        Mark::Rule | Mark::Text | Mark::Errorbar => Color::Text,
        _ => Color::Series(nth as u32),
    }
}

fn describe(pt: &Pt, dim: &str, value: f64) -> String {
    let lead = if pt.color.is_empty() { String::new() } else { format!("{}, ", pt.color) };
    let v = short(value);
    if dim.is_empty() { format!("{lead}{v}") } else { format!("{lead}{dim}: {v}") }
}

fn pie(spec: &Spec, p: &Prepared, series: &[String], scene: &mut Scene, top: f64) {
    let (cx, cy) = (scene.width / 2., top + (scene.height - top) / 2.);
    let r = (scene.width.min(scene.height - top) / 2. - 4.).max(8.);
    let inner = spec.layers[0].inner_radius.min(r * 0.9);
    let total: f64 = p.points.iter().map(|pt| pt.theta.max(0.)).sum();
    let mut order: Vec<&Pt> = p.points.iter().collect();
    order.sort_by_key(|pt| series.iter().position(|s| *s == pt.color));
    let mut from = 0.;
    for (i, pt) in order.into_iter().enumerate() {
        let part = pt.theta.max(0.) / total.max(f64::MIN_POSITIVE);
        if part <= 0. {
            continue;
        }
        let at = |turn: f64, radius: f64| {
            let a = turn * std::f64::consts::TAU;
            (cx + radius * a.sin(), cy - radius * a.cos())
        };
        let steps = (part * 120.).ceil().max(2.) as usize;
        let mut points: Vec<(f64, f64)> = (0..=steps).map(|s| at(from + part * s as f64 / steps as f64, r)).collect();
        if inner > 0. {
            points.extend((0..=steps).rev().map(|s| at(from + part * s as f64 / steps as f64, inner)));
        } else {
            points.push((cx, cy));
        }
        let color = if pt.color.is_empty() { Color::Series(i as u32) } else { paint(p, pt, 0, series) };
        scene.items.push(Item::Polygon { points, color, opacity: 1. });
        let (mx, my) = at(from + part / 2., (r + inner) / 2.);
        scene.data.push(Datum { label: describe(pt, "", pt.theta), x: mx - 10., y: my - 10., w: 20., h: 20. });
        from += part;
    }
}

pub fn layout(spec: &Spec, width: f64, height: f64, size: f64) -> Result<Scene, String> {
    if !(width.is_finite() && height.is_finite() && size.is_finite()) {
        return Err("the chart has no size".into());
    }
    let (width, size) = (width.clamp(80., 4000.), size.clamp(6., 40.));
    let mut height = spec.height.unwrap_or(height).clamp(80., 800.);
    let mut layers = spec.layers.iter().map(prepare).collect::<Result<Vec<_>, _>>()?;
    band_dates(&mut layers);
    let series = series_of(&layers);
    for p in &mut layers {
        stack(p, &series)?;
    }
    let legend_hidden = spec.layers.iter().any(|l| l.encoding.color.as_ref().is_some_and(|c| c.legend_hidden));
    let mut scene = Scene {
        width,
        height,
        items: Vec::new(),
        legend: series.iter().filter(|_| !legend_hidden).enumerate().map(|(i, name)| LegendEntry { name: name.clone(), color: Color::Series(i as u32) }).collect(),
        data: Vec::new(),
        marks: layers.iter().map(|p| p.layer.mark.name()).collect(),
        categories: Vec::new(),
        rows: spec.layers.iter().map(|l| l.rows.len()).max().unwrap_or(0),
        description: spec.description.clone().or_else(|| spec.title.clone()).unwrap_or_default(),
    };
    let line = size * 1.4;
    let mut top = 4.;
    if let Some(t) = &spec.title {
        scene.items.push(Item::Text { x: 4., y: top + line / 2., text: truncate(t, size * 1.15, width - 8.), size: size * 1.15, anchor: Anchor::Start, color: Color::Text });
        top += line * 1.2;
    }
    if layers.iter().any(|p| p.layer.mark == Mark::Arc) {
        if layers.len() > 1 {
            return Err("an arc layered with another mark is not drawn".into());
        }
        pie(spec, &layers[0], &series, &mut scene, top);
        return Ok(scene);
    }

    let (xs, xc) = axis(&layers, true)?;
    let (ys, yc) = axis(&layers, false)?;
    let shown = |c: &Option<Channel>| c.as_ref().is_some_and(|c| !c.axis_hidden);
    let y_title = yc.as_ref().map(title_of).unwrap_or_default();
    let x_title = xc.as_ref().map(title_of).unwrap_or_default();
    if !y_title.is_empty() {
        top += line;
    }
    top += size / 2.;
    let bottom_room = if shown(&xc) { size + 8. } else { 4. } + if x_title.is_empty() { 0. } else { line };
    if let Scale::Band(list, _) = &ys {
        let offsets = layers.iter().flat_map(|p| p.points.iter().map(|pt| pt.offset.as_str())).collect::<std::collections::BTreeSet<_>>().len().max(1);
        let each = (size * 1.8).max(offsets as f64 * size * 0.8);
        height = height.max(list.len() as f64 * each + top + bottom_room);
        scene.height = height;
    }
    let y_ticks = ys.ticks(((height - top - bottom_room) / (size * 3.)).floor().max(2.) as usize);
    let left = if shown(&yc) { y_ticks.iter().map(|t| width_of(&t.1, size)).fold(0., f64::max).min(width * 0.4) + 8. } else { 4. };
    let (right, bottom) = (width - 10., height - bottom_room);
    if right - left < 20. || bottom - top < 20. {
        return Err("there is no room to draw the chart".into());
    }
    let px = |v: &V| left + xs.fraction(v) * (right - left);
    // Categories read from the top down; numbers grow from the bottom up.
    let py = |v: &V| {
        let up = ys.fraction(v) * (bottom - top);
        if matches!(ys, Scale::Band(..)) { top + up } else { bottom - up }
    };

    if !y_title.is_empty() {
        scene.items.push(Item::Text { x: 4., y: top - size / 2. - line / 2., text: truncate(&y_title, size, width - 8.), size, anchor: Anchor::Start, color: Color::Dim });
    }
    for (v, label) in &y_ticks {
        let y = py(v);
        if !matches!(ys, Scale::Band(..)) {
            let zero = v.num() == Some(0.);
            scene.items.push(Item::Line { points: vec![(left, y), (right, y)], color: if zero { Color::Axis } else { Color::Grid }, width: 1., dashed: false });
        }
        if shown(&yc) {
            scene.items.push(Item::Text { x: left - 6., y, text: truncate(label, size, left - 7.), size, anchor: Anchor::End, color: Color::Dim });
        }
    }
    let x_ticks = xs.ticks(((right - left) / (size * 7.)).floor().max(2.) as usize);
    let widest = x_ticks.iter().map(|t| width_of(&t.1, size)).fold(0., f64::max);
    let band = (right - left) / x_ticks.len().max(1) as f64;
    // Labels that would be cut too short are thinned instead.
    let every = if matches!(xs, Scale::Band(..)) && band < widest.min(size * 4.) { (widest.min(size * 4.) / band).ceil().max(1.) as usize } else { 1 };
    for (i, (v, label)) in x_ticks.iter().enumerate() {
        let x = px(v);
        if !matches!(xs, Scale::Band(..)) {
            let zero = v.num() == Some(0.) && !matches!(xs, Scale::Time(..));
            scene.items.push(Item::Line { points: vec![(x, top), (x, bottom)], color: if zero { Color::Axis } else { Color::Grid }, width: 1., dashed: false });
        }
        if shown(&xc) && i % every == 0 {
            let room = if matches!(xs, Scale::Band(..)) { band * every as f64 - 2. } else { width };
            let text = truncate(label, size, room);
            let half = width_of(&text, size) / 2.;
            scene.items.push(Item::Text { x: x.clamp(half, width - half.min(width / 2.)), y: bottom + 4. + size / 2., text, size, anchor: Anchor::Middle, color: Color::Dim });
        }
    }
    if !x_title.is_empty() {
        scene.items.push(Item::Text { x: (left + right) / 2., y: height - line / 2., text: truncate(&x_title, size, width - 8.), size, anchor: Anchor::Middle, color: Color::Dim });
    }
    if let Scale::Band(list, _) = &xs {
        scene.categories = list.clone();
    } else if let Scale::Band(list, _) = &ys {
        scene.categories = list.clone();
    }

    let mut ramp_range = None;
    for p in &layers {
        let values = p.points.iter().filter_map(|pt| pt.ramp);
        let lo = values.clone().fold(f64::INFINITY, f64::min);
        let hi = values.fold(f64::NEG_INFINITY, f64::max);
        if lo.is_finite() {
            ramp_range = Some((lo, hi));
        }
    }
    if let Some((lo, hi)) = ramp_range.filter(|_| !legend_hidden) {
        scene.legend.push(LegendEntry { name: short(lo), color: Color::Ramp(0.) });
        scene.legend.push(LegendEntry { name: short(hi), color: Color::Ramp(1.) });
    }
    let ramp = |v: f64| {
        let (lo, hi) = ramp_range.unwrap_or((0., 1.));
        Color::Ramp(if hi > lo { (v - lo) / (hi - lo) } else { 1. })
    };

    for (nth, p) in layers.iter().enumerate() {
        let sideways = p.sideways;
        let offsets: Vec<&str> = p.points.iter().map(|pt| pt.offset.as_str()).collect::<std::collections::BTreeSet<_>>().into_iter().collect();
        let dim_length = if sideways { bottom - top } else { right - left };
        let dim_scale = if sideways { &ys } else { &xs };
        let bands = match dim_scale {
            Scale::Band(l, _) => l.len().max(1),
            _ => p.points.len().max(1),
        };
        let slot = dim_length / bands as f64 * 0.7 / offsets.len().max(1) as f64;
        // A point's centre along the dimension, moved to its offset slot.
        let along = |pt: &Pt| {
            let v = if sideways { &pt.y } else { &pt.x };
            let centre = v.as_ref().map(|v| if sideways { py(v) } else { px(v) }).unwrap_or(if sideways { (top + bottom) / 2. } else { (left + right) / 2. });
            let k = offsets.iter().position(|o| *o == pt.offset).unwrap_or(0) as f64;
            centre + (k - (offsets.len() as f64 - 1.) / 2.) * slot
        };
        let measure = |v: f64| if sideways { px(&V::Num(v)) } else { py(&V::Num(v)) };
        let base = match if sideways { &xs } else { &ys } {
            Scale::Log(lo, _) => *lo,
            Scale::Linear(lo, hi) => 0f64.clamp(*lo, *hi),
            _ => 0.,
        };
        let point = |dim: f64, value: f64| if sideways { (value, dim) } else { (dim, value) };
        let dim_of = |pt: &Pt| (if sideways { &pt.y } else { &pt.x }).as_ref().map(V::key).unwrap_or_default();
        let rect = |a: (f64, f64), b: (f64, f64), color: Color, radius: f64| Item::Rect { x: a.0.min(b.0), y: a.1.min(b.1), w: (a.0 - b.0).abs(), h: (a.1 - b.1).abs(), color, radius };

        match p.layer.mark {
            Mark::Bar => {
                for pt in &p.points {
                    let (from, to) = pt.span;
                    let from = if from == 0. { base } else { from };
                    let (mut a, b) = (measure(from), measure(to));
                    if (a - b).abs() < 1. && to != from {
                        a = b + if sideways { -1. } else { 1. };
                    }
                    let at = along(pt);
                    let color = paint(p, pt, nth, &series);
                    let item = rect(point(at - slot / 2., a), point(at + slot / 2., b), color, 0.);
                    if let Item::Rect { x, y, w, h, .. } = item {
                        scene.data.push(Datum { label: describe(pt, &dim_of(pt), to - pt.span.0), x, y, w, h });
                    }
                    scene.items.push(item);
                }
            }
            Mark::Line | Mark::Area | Mark::Point => {
                let mut names: Vec<&str> = p.points.iter().map(|pt| pt.color.as_str()).collect();
                names.sort();
                names.dedup();
                for name in names {
                    let mut run: Vec<&Pt> = p.points.iter().filter(|pt| pt.color == name && pt.x.is_some() && pt.y.is_some()).collect();
                    let area = p.layer.mark == Mark::Area;
                    let down = sideways || (p.y.banded() && !p.x.banded());
                    let height_of = |pt: &Pt| if area { pt.span.1 } else { (if sideways { &pt.x } else { &pt.y }).as_ref().and_then(V::num).unwrap_or(0.) };
                    // A category on the measure side (a line or point over two categories) is placed as written.
                    let spot = |pt: &Pt| match (&pt.x, &pt.y) {
                        (Some(x), Some(y)) if !area => (px(x), py(y)),
                        _ => point(along(pt), measure(height_of(pt))),
                    };
                    if p.layer.mark != Mark::Point {
                        run.sort_by(|a, b| if down { spot(a).1.total_cmp(&spot(b).1) } else { spot(a).0.total_cmp(&spot(b).0) });
                    }
                    let Some(first) = run.first() else { continue };
                    let color = paint(p, first, nth, &series);
                    let top_edge: Vec<(f64, f64)> = run.iter().map(|pt| spot(pt)).collect();
                    if area && run.len() > 1 {
                        let mut points = top_edge.clone();
                        points.extend(run.iter().rev().map(|pt| point(along(pt), measure(if pt.span.0 == 0. { base } else { pt.span.0 }))));
                        scene.items.push(Item::Polygon { points, color, opacity: 0.45 });
                    }
                    if p.layer.mark != Mark::Point && run.len() > 1 {
                        scene.items.push(Item::Line { points: top_edge.clone(), color, width: 2., dashed: false });
                    }
                    let dots = p.layer.mark == Mark::Point || p.layer.points || run.len() == 1;
                    for (pt, &(x, y)) in run.iter().zip(&top_edge) {
                        if dots {
                            scene.items.push(Item::Circle { cx: x, cy: y, r: 3.5, color });
                        }
                        let (across, up) = if down { (&pt.y, &pt.x) } else { (&pt.x, &pt.y) };
                        let dim = across.as_ref().map(|v| match (if down { &ys } else { &xs }, v) {
                            (Scale::Time(..), V::Num(t)) => DateTime::from_timestamp(*t as i64, 0).map(|d| d.format("%b %-d %Y").to_string()).unwrap_or_default(),
                            _ => v.key(),
                        });
                        let value = if area { pt.span.1 - pt.span.0 } else { up.as_ref().and_then(V::num).unwrap_or(0.) };
                        scene.data.push(Datum { label: describe(pt, &dim.unwrap_or_default(), value), x: x - 6., y: y - 6., w: 12., h: 12. });
                    }
                }
            }
            Mark::Rule => {
                for pt in &p.points {
                    let color = paint(p, pt, nth, &series);
                    let (a, b) = match (&pt.x, &pt.y) {
                        (Some(x), None) => ((px(x), top), (px(x), bottom)),
                        (None, Some(y)) => ((left, py(y)), (right, py(y))),
                        (Some(x), Some(y)) => match (&pt.x2, &pt.y2) {
                            (Some(x2), _) => ((px(x), py(y)), (px(x2), py(y))),
                            (_, Some(y2)) => ((px(x), py(y)), (px(x), py(y2))),
                            _ => ((px(x), bottom), (px(x), py(y))),
                        },
                        (None, None) => continue,
                    };
                    scene.items.push(Item::Line { points: vec![a, b], color, width: 1.5, dashed: pt.x.is_none() || pt.y.is_none() });
                    let value = pt.y.as_ref().or(pt.x.as_ref()).map(V::key).unwrap_or_default();
                    scene.data.push(Datum { label: format!("line at {value}"), x: a.0.min(b.0), y: a.1.min(b.1) - 3., w: (a.0 - b.0).abs().max(6.), h: (a.1 - b.1).abs().max(6.) });
                }
            }
            Mark::Text => {
                for pt in &p.points {
                    let x = pt.x.as_ref().map(px).unwrap_or(right - width_of(&pt.text, size) / 2.);
                    let y = pt.y.as_ref().map(py).unwrap_or(top + size);
                    let text = truncate(&pt.text, size, width / 2.);
                    let half = width_of(&text, size) / 2.;
                    scene.items.push(Item::Text { x: x.clamp(half, width - half), y: (y - size * 0.8).max(size / 2.), text, size, anchor: Anchor::Middle, color: paint(p, pt, nth, &series) });
                }
            }
            Mark::Rect => {
                let (Scale::Band(cols, _), Scale::Band(rows, _)) = (&xs, &ys) else { return Err("a rect needs categories on both axes".into()) };
                let (w, h) = ((right - left) / cols.len().max(1) as f64, (bottom - top) / rows.len().max(1) as f64);
                for pt in &p.points {
                    let (Some(x), Some(y)) = (&pt.x, &pt.y) else { continue };
                    let (cx, cy) = (px(x), py(y));
                    let color = match pt.ramp {
                        Some(v) => ramp(v),
                        None => paint(p, pt, nth, &series),
                    };
                    scene.items.push(Item::Rect { x: cx - w / 2. + 0.5, y: cy - h / 2. + 0.5, w: (w - 1.).max(1.), h: (h - 1.).max(1.), color, radius: 2. });
                    let value = pt.ramp.map(short).unwrap_or_else(|| pt.color.clone());
                    scene.data.push(Datum { label: format!("{}, {}: {value}", x.key(), y.key()), x: cx - w / 2., y: cy - h / 2., w, h });
                }
            }
            Mark::Boxplot => {
                for pt in &p.points {
                    let v = &pt.values;
                    if v.is_empty() {
                        continue;
                    }
                    let (q1, mid, q3) = (quantile(v, 0.25), quantile(v, 0.5), quantile(v, 0.75));
                    let reach = 1.5 * (q3 - q1);
                    let low = v.iter().copied().find(|x| *x >= q1 - reach).unwrap_or(q1);
                    let high = v.iter().rev().copied().find(|x| *x <= q3 + reach).unwrap_or(q3);
                    let at = along(pt);
                    let color = paint(p, pt, nth, &series);
                    scene.items.push(Item::Line { points: vec![point(at, measure(low)), point(at, measure(high))], color: Color::Dim, width: 1., dashed: false });
                    let item = rect(point(at - slot / 2., measure(q1)), point(at + slot / 2., measure(q3)), color, 2.);
                    if let Item::Rect { x, y, w, h, .. } = item {
                        let label = format!("{}: median {}, quartiles {} to {}, from {} to {}", dim_of(pt), short(mid), short(q1), short(q3), short(low), short(high));
                        scene.data.push(Datum { label, x, y, w, h });
                    }
                    scene.items.push(item);
                    scene.items.push(Item::Line { points: vec![point(at - slot / 2., measure(mid)), point(at + slot / 2., measure(mid))], color: Color::Text, width: 2., dashed: false });
                    for x in v.iter().filter(|x| **x < low || **x > high) {
                        let (cx, cy) = point(at, measure(*x));
                        scene.items.push(Item::Circle { cx, cy, r: 2.5, color });
                    }
                }
            }
            Mark::Errorbar => {
                for pt in &p.points {
                    let given = (if sideways { &pt.x } else { &pt.y }).as_ref().and_then(V::num);
                    let second = (if sideways { &pt.x2 } else { &pt.y2 }).as_ref().and_then(V::num);
                    let (low, high) = match (given, second, pt.error) {
                        (Some(a), Some(b), _) => (a, b),
                        (Some(a), None, Some(e)) => (a - e, a + e),
                        _ if !pt.values.is_empty() => {
                            let v = &pt.values;
                            let n = v.len() as f64;
                            let mean = v.iter().sum::<f64>() / n;
                            let spread = (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / (n - 1.).max(1.)).sqrt();
                            match p.layer.extent {
                                Extent::Iqr => (quantile(v, 0.25), quantile(v, 0.75)),
                                Extent::Stdev => (mean - spread, mean + spread),
                                Extent::Stderr => (mean - spread / n.sqrt(), mean + spread / n.sqrt()),
                            }
                        }
                        _ => continue,
                    };
                    let at = along(pt);
                    let color = paint(p, pt, nth, &series);
                    let cap = (slot / 4.).min(6.);
                    let (a, b) = (point(at, measure(low)), point(at, measure(high)));
                    scene.items.push(Item::Line { points: vec![a, b], color, width: 1.5, dashed: false });
                    for end in [low, high] {
                        scene.items.push(Item::Line { points: vec![point(at - cap, measure(end)), point(at + cap, measure(end))], color, width: 1.5, dashed: false });
                    }
                    scene.data.push(Datum { label: format!("{}: from {} to {}", dim_of(pt), short(low), short(high)), x: a.0.min(b.0) - cap, y: a.1.min(b.1), w: (a.0 - b.0).abs().max(2. * cap), h: (a.1 - b.1).abs().max(2. * cap) });
                }
            }
            Mark::Arc => {}
        }
    }
    Ok(scene)
}
