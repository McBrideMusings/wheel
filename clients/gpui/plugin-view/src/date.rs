//! A DateTimeInput drawn as SwiftUI's DatePicker is on the Mac, AppKit's numeric date picker with
//! its stepper (`NSDatePicker`, `.textFieldAndStepper`): one segment per field of `11/6/2026, 2:30 PM`.
//! A click selects a segment and gives the field the keyboard; Up and Down (and the stepper) step it
//! by one unit, carrying into the next field as the calendar does; Left, Right and Tab move between
//! segments; digits type a segment's value. Each change writes the node's value in the ISO form
//! `Basics.swift` writes. The rules are the ones an en_US `NSDatePicker` showed when driven.
use crate::controls::CONTROL_BG;
use crate::draw::{ACCENT, Draw, Env, el_id};
use crate::embeds::embed_key;
use crate::prelude::*;
use serde_json::Value as Json;
use wheel_luau::tree::{ViewNode, text as json_text};

/// One field of the picker's text.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Seg {
    Month,
    Day,
    Year,
    Hour,
    Minute,
    AmPm,
}

const DATE: &[Seg] = &[Seg::Month, Seg::Day, Seg::Year];
const TIME: &[Seg] = &[Seg::Hour, Seg::Minute, Seg::AmPm];
const BOTH: &[Seg] = &[Seg::Month, Seg::Day, Seg::Year, Seg::Hour, Seg::Minute, Seg::AmPm];

/// The segments a picker with `date` and `time` shows, in order.
pub fn segs(date: bool, time: bool) -> &'static [Seg] {
    match (date, time) {
        (true, true) => BOTH,
        (false, true) => TIME,
        _ => DATE,
    }
}

impl Seg {
    pub fn tag(self) -> &'static str {
        match self {
            Seg::Month => "month",
            Seg::Day => "day",
            Seg::Year => "year",
            Seg::Hour => "hour",
            Seg::Minute => "minute",
            Seg::AmPm => "ampm",
        }
    }

    /// The segment's width, fixed so the field keeps its size as the values change.
    fn width(self) -> f32 {
        match self {
            Seg::Year => 31.,
            Seg::AmPm => 22.,
            _ => 16.,
        }
    }

    /// What the field shows between `self` and the segment after it.
    fn after(self) -> &'static str {
        match self {
            Seg::Month | Seg::Day => "/",
            Seg::Year => ", ",
            Seg::Hour => ":",
            Seg::Minute => " ",
            Seg::AmPm => "",
        }
    }

    /// The values a typed number may take in `m` and its most digits; None for AM/PM, typed by letter.
    fn range(self, m: &Moment) -> Option<(u32, u32, usize)> {
        Some(match self {
            Seg::Month => (1, 12, 2),
            Seg::Day => (1, month_days(m.y, m.mo), 2),
            Seg::Year => (1, 9999, 4),
            Seg::Hour => (1, 12, 2),
            Seg::Minute => (0, 59, 2),
            Seg::AmPm => return None,
        })
    }
}

/// A date and time with no zone, as the picker edits it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Moment {
    pub y: i32,
    pub mo: u32,
    pub d: u32,
    pub h: u32,
    pub mi: u32,
    pub s: u32,
}

fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

fn month_days(y: i32, mo: u32) -> u32 {
    match mo {
        2 if leap(y) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

fn numbers(s: &str, sep: char) -> Option<[u32; 3]> {
    let p: Vec<&str> = s.split(sep).collect();
    let n = |s: &str| (!s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())).then(|| s.parse().ok()).flatten();
    match p[..] {
        [a, b, c] => Some([n(a)?, n(b)?, n(c)?]),
        _ => None,
    }
}

impl Moment {
    /// `s` in one of the forms Swift reads: `yyyy-MM-dd'T'HH:mm:ss`, `yyyy-MM-dd`, `'T'HH:mm:ss` or
    /// `HH:mm:ss`; a time alone falls on 2000-01-01, as DateFormatter's does.
    pub fn parse(s: &str) -> Option<Moment> {
        let (date, time) = match s.split_once('T') {
            Some(("", t)) => (None, Some(t)),
            Some((d, t)) => (Some(d), Some(t)),
            None if s.contains(':') => (None, Some(s)),
            None => (Some(s), None),
        };
        let [y, mo, d] = match date {
            Some(d) => numbers(d, '-')?,
            None => [2000, 1, 1],
        };
        let [h, mi, sec] = match time {
            Some(t) => numbers(t, ':')?,
            None => [0, 0, 0],
        };
        let y = y as i32;
        ((1..=12).contains(&mo) && (1..=month_days(y, mo)).contains(&d) && h < 24 && mi < 60 && sec < 60).then_some(Moment { y, mo, d, h, mi, s: sec })
    }

    fn now() -> Moment {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as libc::time_t).unwrap_or(0);
        // SAFETY: localtime_r writes only into `tm`, which outlives the call.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        unsafe { libc::localtime_r(&now, &mut tm) };
        Moment { y: tm.tm_year + 1900, mo: tm.tm_mon as u32 + 1, d: tm.tm_mday as u32, h: tm.tm_hour as u32, mi: tm.tm_min as u32, s: tm.tm_sec as u32 }
    }

    /// The node's value as a moment, or now when it reads as none of the forms.
    pub fn of(value: &str) -> Moment {
        Moment::parse(value).unwrap_or_else(Moment::now)
    }

    /// The value Swift writes for a picker with `date` and `time`.
    pub fn format(&self, date: bool, time: bool) -> String {
        let (d, t) = (format!("{:04}-{:02}-{:02}", self.y, self.mo, self.d), format!("{:02}:{:02}:{:02}", self.h, self.mi, self.s));
        match (date, time) {
            (true, true) => format!("{d}T{t}"),
            (false, true) => format!("T{t}"),
            _ => d,
        }
    }

    fn clamp_day(mut self) -> Moment {
        self.d = self.d.min(month_days(self.y, self.mo));
        self
    }

    fn add_months(mut self, by: i32) -> Moment {
        let m = self.y * 12 + self.mo as i32 - 1 + by;
        (self.y, self.mo) = (m.div_euclid(12), m.rem_euclid(12) as u32 + 1);
        self.clamp_day()
    }

    fn add_days(mut self, up: bool) -> Moment {
        if up && self.d < month_days(self.y, self.mo) {
            self.d += 1;
        } else if up {
            self = Moment { d: 1, ..self.add_months(1) };
        } else if self.d > 1 {
            self.d -= 1;
        } else {
            self = self.add_months(-1);
            self.d = month_days(self.y, self.mo);
        }
        self
    }

    fn add_hours(mut self, up: bool) -> Moment {
        match (up, self.h) {
            (true, 23) => Moment { h: 0, ..self.add_days(true) },
            (false, 0) => Moment { h: 23, ..self.add_days(false) },
            _ => {
                self.h = if up { self.h + 1 } else { self.h - 1 };
                self
            }
        }
    }

    /// `seg` stepped once, carrying into the fields above it as NSDatePicker's arrows do: Dec 6
    /// steps to Jan 6 of the next year, Jan 31 a month up to Feb 28, 11 PM to 12 AM the next day.
    pub fn step(self, seg: Seg, up: bool) -> Moment {
        let by = if up { 1 } else { -1 };
        match seg {
            Seg::Month => self.add_months(by),
            Seg::Year => Moment { y: (self.y + by).clamp(1, 9999), ..self }.clamp_day(),
            Seg::Day => self.add_days(up),
            Seg::Hour => self.add_hours(up),
            Seg::Minute => match (up, self.mi) {
                (true, 59) => Moment { mi: 0, ..self.add_hours(true) },
                (false, 0) => Moment { mi: 59, ..self.add_hours(false) },
                _ => Moment { mi: if up { self.mi + 1 } else { self.mi - 1 }, ..self },
            },
            Seg::AmPm => Moment { h: (self.h + 12) % 24, ..self },
        }
    }

    /// `seg` set to the typed value `v`, which its range allows: an hour keeps AM or PM.
    fn with(self, seg: Seg, v: u32) -> Moment {
        match seg {
            Seg::Month => Moment { mo: v, ..self }.clamp_day(),
            Seg::Day => Moment { d: v, ..self },
            Seg::Year => Moment { y: v as i32, ..self }.clamp_day(),
            Seg::Hour => Moment { h: v % 12 + if self.h >= 12 { 12 } else { 0 }, ..self },
            Seg::Minute => Moment { mi: v, ..self },
            Seg::AmPm => self,
        }
    }

    /// The segment's text: `11`, `6`, `2026`, `2`, `30`, `PM`.
    pub fn text(&self, seg: Seg) -> String {
        match seg {
            Seg::Month => self.mo.to_string(),
            Seg::Day => self.d.to_string(),
            Seg::Year => self.y.to_string(),
            Seg::Hour => match self.h % 12 { 0 => 12, h => h }.to_string(),
            Seg::Minute => format!("{:02}", self.mi),
            Seg::AmPm => if self.h >= 12 { "PM" } else { "AM" }.into(),
        }
    }
}

/// The digits typed into `seg` after `digit`, or None when the digit cannot extend them (`9` then
/// `4` in an hour): NSDatePicker ignores it.
pub fn typed_digit(seg: Seg, m: &Moment, typed: &str, digit: char) -> Option<String> {
    let (_, max, len) = seg.range(m)?;
    let next = format!("{typed}{digit}");
    (next.len() <= len && next.parse::<u32>().is_ok_and(|v| v <= max)).then_some(next)
}

/// Whether no further digit can extend `typed`, so it is the segment's value at once.
pub fn typed_complete(seg: Seg, m: &Moment, typed: &str) -> bool {
    let Some((_, max, len)) = seg.range(m) else { return true };
    typed.len() >= len || typed.parse::<u32>().is_ok_and(|v| v * 10 > max)
}

/// `m` with the digits typed into `seg`, or None when they name no value it takes (an hour of 0).
pub fn typed_value(seg: Seg, m: &Moment, typed: &str) -> Option<Moment> {
    let (min, max, _) = seg.range(m)?;
    typed.parse::<u32>().ok().filter(|v| (min..=max).contains(v)).map(|v| m.with(seg, v))
}

/// A DateTimeInput's own state, as NSDatePicker keeps it: the segment selected, the digits typed
/// into it since it was, and when the last was typed.
#[derive(Default, Clone)]
pub struct DateEdit {
    pub segment: usize,
    pub typed: String,
    pub typed_at: Option<std::time::Instant>,
}

/// A digit typed this long after the last starts a new entry: NSDatePicker kept `9` `1` `0` as 9
/// with 0.5 s between keys and read them as 1 with 1.2 s between.
const TYPING_PAUSE: std::time::Duration = std::time::Duration::from_secs(1);

/// The digits a new digit extends: none once the last was typed `TYPING_PAUSE` or more before `now`.
pub fn typed_before(edit: &DateEdit, now: std::time::Instant) -> &str {
    match edit.typed_at {
        Some(at) if now.duration_since(at) < TYPING_PAUSE => &edit.typed,
        _ => "",
    }
}

impl<C: PluginClient> Draw<'_, C> {
    pub fn date_input(&self, n: &ViewNode, inner: Env, cx: &mut Context<C>) -> gpui::AnyElement {
        let (date, time) = (n.bool("enableDate").unwrap_or(true), n.bool("enableTime").unwrap_or(false));
        let segs = segs(date, time);
        let m = Moment::of(&n.value().map(json_text).unwrap_or_default());
        let edit = self.host.dates.get(&n.id).cloned().unwrap_or_default();
        let keyboard = self.host.focused_embed.as_deref() == Some(n.id.as_str());
        let mut field = div().flex().flex_row().items_center().h(px(22.)).px(px(4.)).rounded(px(5.)).bg(rgba(CONTROL_BG)).border_1()
            .border_color(if keyboard { rgb(ACCENT) } else { rgba(0) }).whitespace_nowrap().text_color(rgba(inner.color));
        for (i, &seg) in segs.iter().enumerate() {
            let lit = keyboard && i == edit.segment;
            let text = if lit && !edit.typed.is_empty() && !typed_complete(seg, &m, &edit.typed) { edit.typed.clone() } else { m.text(seg) };
            let mut cell = div().id(el_id(self.pane, &n.id, seg.tag())).relative().w(px(seg.width())).flex().flex_row().rounded(px(3.)).child(self.tight_words(n, seg.tag(), text, i > 0))
                .child(recorded(self.pane, &format!("{}#{}", n.id, seg.tag()), self.controls));
            cell = if seg == Seg::AmPm { cell.justify_center() } else { cell.justify_end() };
            if lit {
                cell = cell.bg(rgb(ACCENT)).text_color(rgb(0xffffff));
            }
            if !inner.disabled {
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                cell = cell.on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    // The pane's own press would take the keyboard back from the field.
                    cx.stop_propagation();
                    this.plugin_date_select(&pane, &id, i, cx);
                    cx.notify();
                }));
            }
            field = field.child(cell);
            if i + 1 < segs.len() {
                field = field.child(self.tight_words(n, &format!("{}-after", seg.tag()), seg.after(), true));
            }
        }
        let half = |up: bool, sym: &str, cx: &mut Context<C>| {
            let mut h = div().id(el_id(self.pane, &n.id, if up { "up" } else { "down" })).h(px(11.)).w(px(14.)).flex().items_center().justify_center()
                .children(self.symbol(sym, 7., inner.color >> 8));
            if !inner.disabled {
                let (pane, id) = (self.pane.to_owned(), n.id.clone());
                h = h.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.plugin_date_step(&pane, &id, up, cx);
                    cx.notify();
                }));
            }
            h
        };
        let arrows = div().flex().flex_col().rounded(px(4.)).bg(rgba(CONTROL_BG)).child(half(true, "chevron.up", cx)).child(half(false, "chevron.down", cx));
        div().flex().flex_row().items_center().gap(px(8.)).child(self.words(n, "label", n.string("label").unwrap_or("").to_owned()).whitespace_nowrap())
            .child(div().flex().flex_row().items_center().gap(px(3.)).child(field).child(arrows)).into_any_element()
    }
}

pub trait DateActions: PluginClient {
    /// DateTimeInput `id` of `pane`: its value, its segments and whether it shows a date and a time.
    fn date_of(&self, pane: &str, id: &str) -> Option<(Moment, &'static [Seg], bool, bool)> {
        let n = self.plugins().get(pane)?.pane.tree.node(id).filter(|n| n.component == "DateTimeInput")?;
        let (date, time) = (n.bool("enableDate").unwrap_or(true), n.bool("enableTime").unwrap_or(false));
        Some((Moment::of(&n.value().map(json_text).unwrap_or_default()), segs(date, time), date, time))
    }

    fn date_write(&mut self, pane: &str, id: &str, m: Moment, cx: &mut App) {
        let Some((_, _, date, time)) = self.date_of(pane, id) else { return };
        self.plugin_set(pane, id, Json::String(m.format(date, time)), cx);
    }

    /// Writes the digits typed into `id`'s selected segment that wait for another (`1` in a month)
    /// and clears them, as leaving the segment does.
    fn date_commit(&mut self, pane: &str, id: &str, cx: &mut App) {
        let Some((m, segs, ..)) = self.date_of(pane, id) else { return };
        let Some(edit) = self.plugins_mut().get_mut(pane).and_then(|h| h.dates.get_mut(id)) else { return };
        let (seg, typed) = (segs[edit.segment.min(segs.len() - 1)], std::mem::take(&mut edit.typed));
        if !typed.is_empty() && !typed_complete(seg, &m, &typed) && let Some(m) = typed_value(seg, &m, &typed) {
            self.date_write(pane, id, m, cx);
        }
    }

    /// A click on segment `segment` of DateTimeInput `id`: it is selected and the field holds the keyboard.
    fn plugin_date_select(&mut self, pane: &str, id: &str, segment: usize, cx: &mut App) {
        self.date_commit(pane, id, cx);
        if let Some(h) = self.plugins_mut().get_mut(pane) {
            h.dates.insert(id.to_owned(), DateEdit { segment, ..DateEdit::default() });
        }
        self.focus_pane(&embed_key(pane, id));
    }

    /// A press on DateTimeInput `id`'s stepper: its selected segment steps, and the field holds the keyboard.
    fn plugin_date_step(&mut self, pane: &str, id: &str, up: bool, cx: &mut App) {
        self.date_commit(pane, id, cx);
        let Some((m, segs, ..)) = self.date_of(pane, id) else { return };
        let segment = self.plugins_mut().get_mut(pane).map_or(0, |h| h.dates.entry(id.to_owned()).or_default().segment).min(segs.len() - 1);
        self.date_write(pane, id, m.step(segs[segment], up), cx);
        self.focus_pane(&embed_key(pane, id));
    }

    /// A key while DateTimeInput `id` holds the keyboard; false leaves it to the rest.
    fn plugin_date_key(&mut self, pane: &str, id: &str, k: &gpui::Keystroke, cx: &mut App) -> bool {
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt {
            return false;
        }
        let Some((m, segs, ..)) = self.date_of(pane, id) else { return false };
        let last = segs.len() - 1;
        let Some(edit) = self.plugins_mut().get_mut(pane).map(|h| h.dates.entry(id.to_owned()).or_default().clone()) else { return false };
        let at = edit.segment.min(last);
        let seg = segs[at];
        let moved = match (k.key.as_str(), k.modifiers.shift) {
            ("left", _) => Some(if at == 0 { last } else { at - 1 }),
            ("right", _) => Some(if at == last { 0 } else { at + 1 }),
            ("tab", false) => Some((at + 1).min(last)),
            ("tab", true) => Some(at.saturating_sub(1)),
            _ => None,
        };
        if let Some(to) = moved {
            self.date_commit(pane, id, cx);
            if let Some(e) = self.plugins_mut().get_mut(pane).and_then(|h| h.dates.get_mut(id)) {
                e.segment = to;
            }
            return true;
        }
        match k.key.as_str() {
            "up" | "down" => {
                self.date_commit(pane, id, cx);
                // The commit wrote the typed value first, so the step starts from it.
                let m = self.date_of(pane, id).map_or(m, |d| d.0);
                self.date_write(pane, id, m.step(seg, k.key == "up"), cx);
                true
            }
            "a" | "p" if seg == Seg::AmPm => {
                if (m.h >= 12) != (k.key == "p") {
                    self.date_write(pane, id, m.step(Seg::AmPm, true), cx);
                }
                true
            }
            key if key.len() == 1 && key.as_bytes()[0].is_ascii_digit() => {
                let now = std::time::Instant::now();
                let before = typed_before(&edit, now).to_owned();
                let m = if before.is_empty() && !edit.typed.is_empty() {
                    // After a pause the waiting digits are written and the new one starts afresh.
                    self.date_commit(pane, id, cx);
                    self.date_of(pane, id).map_or(m, |d| d.0)
                } else {
                    m
                };
                if let Some(typed) = typed_digit(seg, &m, &before, key.chars().next().unwrap()) {
                    let done = typed_complete(seg, &m, &typed);
                    if let Some(e) = self.plugins_mut().get_mut(pane).and_then(|h| h.dates.get_mut(id)) {
                        e.typed = typed.clone();
                        e.typed_at = Some(now);
                    }
                    if done && let Some(m) = typed_value(seg, &m, &typed) {
                        self.date_write(pane, id, m, cx);
                    }
                }
                true
            }
            _ => false,
        }
    }

    /// Writes what each DateTimeInput of `pane` that no longer holds the keyboard had typed and not yet written.
    fn commit_idle_dates(&mut self, pane: &str, cx: &mut App) {
        let Some(host) = self.plugins().get(pane) else { return };
        let idle: Vec<String> = host.dates.iter().filter(|(id, e)| !e.typed.is_empty() && host.focused_embed.as_deref() != Some(id.as_str())).map(|(id, _)| id.clone()).collect();
        for id in idle {
            self.date_commit(pane, &id, cx);
        }
    }
}

impl<C: PluginClient> DateActions for C {}

#[cfg(test)]
mod tests {
    use super::*;
    #[allow(unused_imports)]
    use crate::prelude::*;
    #[allow(unused_imports)]
    use serde_json::{Value as Json, json};

    fn at(s: &str) -> Moment {
        Moment::parse(s).unwrap()
    }

    #[test]
    fn a_date_steps_types_and_writes_as_ns_date_picker_does() {
        let m = at("2026-11-06T14:30:00");
        // Each segment steps by one, carrying into the fields above it.
        let up = |s: &str, seg| at(s).step(seg, true).format(true, true);
        let down = |s: &str, seg| at(s).step(seg, false).format(true, true);
        assert_eq!(up("2026-11-06T14:30:00", Seg::Day), "2026-11-07T14:30:00");
        assert_eq!(up("2026-12-06T14:30:00", Seg::Month), "2027-01-06T14:30:00");
        assert_eq!(up("2026-11-30T14:30:00", Seg::Day), "2026-12-01T14:30:00");
        assert_eq!(down("2026-11-01T14:30:00", Seg::Day), "2026-10-31T14:30:00");
        assert_eq!(up("2026-01-31T14:30:00", Seg::Month), "2026-02-28T14:30:00");
        assert_eq!(up("2028-02-29T14:30:00", Seg::Year), "2029-02-28T14:30:00");
        assert_eq!(up("2026-11-06T11:30:00", Seg::Hour), "2026-11-06T12:30:00");
        assert_eq!(up("2026-11-06T23:30:00", Seg::Hour), "2026-11-07T00:30:00");
        assert_eq!(up("2026-11-06T14:59:00", Seg::Minute), "2026-11-06T15:00:00");
        assert_eq!(down("2026-11-07T02:30:00", Seg::AmPm), "2026-11-07T14:30:00");
        assert_eq!(up("2026-11-06T14:30:00", Seg::AmPm), "2026-11-06T02:30:00");
        // Typed digits: a digit that cannot extend the value is ignored, an hour keeps PM.
        assert_eq!(typed_digit(Seg::Hour, &m, "", '9').as_deref(), Some("9"));
        assert!(typed_complete(Seg::Hour, &m, "9"));
        assert_eq!(typed_value(Seg::Hour, &m, "9").unwrap().format(true, true), "2026-11-06T21:30:00");
        assert_eq!(typed_digit(Seg::Hour, &m, "9", '4'), None);
        assert!(!typed_complete(Seg::Hour, &m, "1") && typed_digit(Seg::Hour, &m, "1", '5').is_none());
        assert_eq!(typed_value(Seg::Hour, &m, "0"), None);
        assert_eq!(typed_digit(Seg::Day, &m, "3", '1'), None);
        assert!(!typed_complete(Seg::Year, &m, "203") && typed_complete(Seg::Year, &m, "2030"));
        assert_eq!(typed_value(Seg::Minute, &m, "0").unwrap().mi, 0);
        // The four forms Swift reads, and the three it writes.
        assert_eq!(at("2026-11-06").format(true, false), "2026-11-06");
        assert_eq!(at("T14:30:00").format(false, true), "T14:30:00");
        assert_eq!(at("14:30:00"), at("2000-01-01T14:30:00"));
        assert_eq!(at("2026-11-06T14:30:00").format(true, true), "2026-11-06T14:30:00");
        assert_eq!(Moment::parse("2026-02-30"), None);
        assert_eq!(Moment::parse("soon"), None);
        // The text each segment shows: `11/6/2026, 12:05 AM`.
        let t = at("2026-11-06T00:05:00");
        let shown: Vec<String> = segs(true, true).iter().map(|&s| t.text(s)).collect();
        assert_eq!(shown, ["11", "6", "2026", "12", "05", "AM"]);
    }

    #[test]
    fn a_digit_after_a_pause_starts_a_new_entry() {
        let t0 = std::time::Instant::now();
        let edit = DateEdit { segment: 3, typed: "9".into(), typed_at: Some(t0) };
        assert_eq!(typed_before(&edit, t0 + std::time::Duration::from_millis(500)), "9");
        assert_eq!(typed_before(&edit, t0 + TYPING_PAUSE), "");
        // 9 then 1 within the pause cannot extend an hour; after it, 1 is the hour.
        let m = at("2026-11-07T21:30:00");
        assert_eq!(typed_digit(Seg::Hour, &m, "9", '1'), None);
        assert_eq!(typed_digit(Seg::Hour, &m, "", '1').as_deref(), Some("1"));
    }
}
