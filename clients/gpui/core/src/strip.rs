//! The Usage window's words and figures. The strip along the window's bottom edge is
//! [`wheel_chat::status_line::usage_strip`].
pub use wheel_chat::status_line::{TRACK, bar_fill, countdown, pace, pace_points, parse_rfc3339};
use wheel_proto::{UsageAccount, UsageAgent, UsageBoard, UsageKind, UsageMeter, UsageMeterLevel};

/// The Usage window's bar height.
pub const BAR_H: f32 = 7.0;

/// The labels `usage.labels` may name, in the order Settings lists them.
pub const LABELS: [&str; 3] = ["billing", "folder", "email"];

/// The agents the strip shows: those `usage.agents` lists.
pub fn shown(board: &UsageBoard) -> Vec<&UsageAgent> {
    board.agents.iter().filter(|a| a.shown).collect()
}

/// Why an agent has no account, in place of accounts; None when it has one.
pub fn agent_note(agent: &UsageAgent) -> Option<String> {
    agent.accounts.is_empty().then(|| agent.why.clone().unwrap_or_else(|| "no reading".into()))
}

/// Why an account has no reading, in place of its bars; None when it has one.
pub fn account_note(account: &UsageAccount) -> Option<String> {
    account.usage.reading.is_none().then(|| account.usage.why.clone().unwrap_or_else(|| "no reading".into()))
}

pub fn is_stale(account: &UsageAccount) -> bool {
    account.usage.kind == UsageKind::Stale
}

/// The level `usage.meters` gives `window` of `agent`; None when the window is off.
pub fn level(board: &UsageBoard, agent: &str, window: &str) -> Option<UsageMeterLevel> {
    board.meters.iter().find(|m| m.agent == agent && m.window == window).map(|m| m.level)
}

/// The `usage.meters` value after giving `window` of `agent` the level `level`: a changed entry
/// keeps its place in the strip, a new one goes last, None removes it (off).
pub fn meters_setting(board: &UsageBoard, agent: &str, window: &str, level: Option<UsageMeterLevel>) -> String {
    let mut out = board.meters.clone();
    match (out.iter().position(|m| m.agent == agent && m.window == window), level) {
        (Some(at), Some(level)) => out[at] = UsageMeter { agent: agent.into(), window: window.into(), level },
        (Some(at), None) => {
            out.remove(at);
        }
        (None, Some(level)) => out.push(UsageMeter { agent: agent.into(), window: window.into(), level }),
        (None, None) => {}
    }
    out.iter().map(|m| format!("{}:{}:{}", m.agent, m.window, level_name(m.level))).collect::<Vec<_>>().join(",")
}

pub fn level_name(level: UsageMeterLevel) -> &'static str {
    match level {
        UsageMeterLevel::Meter => "meter",
        UsageMeterLevel::Full => "full",
    }
}

/// A percentage as the bars write it: whole numbers.
pub fn percent(pct: f64) -> String {
    format!("{}%", pct.round() as i64)
}

/// "4 min", "2 h": how old a stale reading is.
pub fn age(secs: u64) -> String {
    if secs < 60 {
        format!("{secs} s")
    } else if secs < 3600 {
        format!("{} min", secs / 60)
    } else if secs < 86_400 {
        format!("{} h", secs / 3600)
    } else {
        format!("{} d", secs / 86_400)
    }
}

/// "resets 4h", "resets 3d", "resets 25m"; None when the time is absent or unreadable.
pub fn resets(iso: Option<&str>, now: i64) -> Option<String> {
    let at = parse_rfc3339(iso?)?;
    let secs = at - now;
    Some(if secs <= 0 {
        "resets now".into()
    } else if secs < 3600 {
        format!("resets {}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("resets {}h", secs / 3600)
    } else {
        format!("resets {}d", secs / 86_400)
    })
}

pub struct LocalTime {
    pub hour: u32,
    pub minute: u32,
    pub weekday: &'static str,
    /// Days since the epoch in this Mac's time zone.
    pub day_number: i64,
    /// 0 for January.
    pub month: usize,
    pub mday: u32,
    pub year: i32,
    /// The zone's abbreviation at that time: "EDT".
    pub zone: String,
}

/// "7:00 PM".
pub fn clock(l: &LocalTime) -> String {
    format!("{}:{:02} {}", if l.hour.is_multiple_of(12) { 12 } else { l.hour % 12 }, l.minute, if l.hour < 12 { "AM" } else { "PM" })
}

/// `unix` broken into the local hour, minute and weekday through the C library.
pub fn local_time(unix: i64) -> LocalTime {
    let t: libc::time_t = unix as libc::time_t;
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    unsafe {
        libc::localtime_r(&t, &mut tm);
    }
    const DAYS: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    // SAFETY: `tm_zone` points at the C library's static zone name, or is null.
    let zone = if tm.tm_zone.is_null() { String::new() } else { unsafe { std::ffi::CStr::from_ptr(tm.tm_zone) }.to_string_lossy().into_owned() };
    LocalTime { hour: tm.tm_hour as u32, minute: tm.tm_min as u32, weekday: DAYS[(tm.tm_wday.clamp(0, 6)) as usize], day_number: (unix + tm.tm_gmtoff).div_euclid(86_400), month: tm.tm_mon.clamp(0, 11) as usize, mday: tm.tm_mday as u32, year: tm.tm_year + 1900, zone }
}

/// Each RFC 3339 time written in `text`, as (byte range, unix seconds). One with no zone is left
/// alone: its local time is unknown.
pub fn timestamps(text: &str) -> Vec<(std::ops::Range<usize>, i64)> {
    const SHAPE: &[u8] = b"0000-00-00?00:00";
    let b = text.as_bytes();
    let mut found = vec![];
    let mut at = 0;
    while at + SHAPE.len() < b.len() {
        let shaped = SHAPE.iter().zip(&b[at..]).all(|(s, c)| match s {
            b'0' => c.is_ascii_digit(),
            b'?' => matches!(c, b'T' | b't' | b' '),
            s => s == c,
        });
        if !shaped || (at > 0 && b[at - 1].is_ascii_digit()) {
            at += 1;
            continue;
        }
        let digits = |from: usize, n: usize| b.get(from..from + n).is_some_and(|d| d.iter().all(u8::is_ascii_digit));
        let mut end = at + SHAPE.len();
        let mut seconds = ":00";
        if b.get(end) == Some(&b':') && digits(end + 1, 2) {
            seconds = "";
            end += 3;
            if b.get(end) == Some(&b'.') {
                end += 1;
                while b.get(end).is_some_and(u8::is_ascii_digit) {
                    end += 1;
                }
            }
        }
        let zone_at = end;
        // The zone as `parse_rfc3339` reads it: `Z` or `+hh:mm`, ISO 8601 also writing `+hhmm` and `+hh`.
        let zone = match b.get(end) {
            Some(b'Z' | b'z') => {
                end += 1;
                Some("Z".to_owned())
            }
            Some(&sign @ (b'+' | b'-')) if digits(end + 1, 2) => {
                let hours = &text[end + 1..end + 3];
                let (minutes, len) = if b.get(end + 3) == Some(&b':') && digits(end + 4, 2) {
                    (&text[end + 4..end + 6], 6)
                } else if digits(end + 3, 2) {
                    (&text[end + 3..end + 5], 5)
                } else {
                    ("00", 3)
                };
                end += len;
                Some(format!("{}{hours}:{minutes}", sign as char))
            }
            _ => None,
        };
        match zone.and_then(|zone| parse_rfc3339(&format!("{}{seconds}{zone}", &text[at..zone_at]))) {
            Some(unix) => {
                found.push((at..end, unix));
                at = end;
            }
            None => at += 1,
        }
    }
    found
}

/// What hovering the time written as `written` says, `l` being it on this Mac: "12:04pm EDT",
/// with the day first when that is not the day written.
pub fn hover_time(written: &str, l: &LocalTime) -> String {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let hour = if l.hour.is_multiple_of(12) { 12 } else { l.hour % 12 };
    let time = format!("{hour}:{:02}{} {}", l.minute, if l.hour < 12 { "am" } else { "pm" }, l.zone);
    if written.get(5..10) == Some(format!("{:02}-{:02}", l.month + 1, l.mday).as_str()) {
        time
    } else {
        format!("{} {}, {time}", MONTHS[l.month], l.mday)
    }
}

#[cfg(test)]
mod time_tests {
    use super::*;

    #[test]
    fn finds_zoned_times_in_text() {
        let text = "é built 2026-10-28T16:04:58Z, again 2026-10-28 12:04:58.5-04:00. Not 2026-10-28T16:04:58 or 12026-10-28T16:04:58Z";
        let found: Vec<(&str, i64)> = timestamps(text).into_iter().map(|(r, t)| (&text[r], t)).collect();
        assert_eq!(found, [("2026-10-28T16:04:58Z", 1_793_203_498), ("2026-10-28 12:04:58.5-04:00", 1_793_203_498)]);
    }

    #[test]
    fn takes_the_other_ways_iso_8601_writes_a_zoned_time() {
        for written in ["2026-10-28T16:04Z", "2026-10-28T16:04:00+0000", "2026-10-28T11:04-05", "2026-10-28T21:34+05:30"] {
            assert_eq!(timestamps(written), [(0..written.len(), 1_793_203_440)], "{written}");
        }
    }

    #[test]
    fn says_the_time_and_the_day_only_when_it_differs() {
        let l = LocalTime { hour: 12, minute: 4, weekday: "Wed", day_number: 0, month: 9, mday: 28, year: 2026, zone: "EDT".into() };
        assert_eq!(hover_time("2026-10-28T16:04:58Z", &l), "12:04pm EDT");
        assert_eq!(hover_time("2026-10-29T01:04:00+09:00", &l), "Oct 28, 12:04pm EDT");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wheel_proto::{UsageInfo, UsageReading, UsageWindow};

    fn window(id: &str, pct: f64) -> UsageWindow {
        UsageWindow { id: id.into(), label: id.into(), pct, resets_at: Some("2026-10-17T20:00:00Z".into()), length_secs: Some(18_000) }
    }
    fn account(name: &str, windows: Vec<UsageWindow>, kind: UsageKind) -> UsageAccount {
        let reading = (kind != UsageKind::Missing).then(|| UsageReading { windows, billing: Some("Max 20x".into()), extra_usage: None, email: Some("a@b.c".into()), read_at: 0 });
        UsageAccount { id: name.into(), name: name.into(), dirs: vec![], usage: UsageInfo { kind, reading, age_secs: Some(400), why: (kind != UsageKind::Fresh).then(|| "HTTP 429".to_owned()), source: String::new() } }
    }
    fn agent(id: &str, accounts: Vec<UsageAccount>) -> UsageAgent {
        UsageAgent { id: id.into(), name: id.to_uppercase(), shown: true, readable: true, why: None, accounts }
    }
    fn meter(agent: &str, window: &str, level: UsageMeterLevel) -> UsageMeter {
        UsageMeter { agent: agent.into(), window: window.into(), level }
    }

    #[test]
    fn notes_ages_and_meter_settings_read_as_the_window_writes_them() {
        let board = UsageBoard {
            agents: vec![
                agent("claude", vec![account(".claude", vec![window("5h", 3.), window("weekly", 86.)], UsageKind::Fresh), account(".claude-work", vec![], UsageKind::Missing)]),
                agent("codex", vec![account(".codex-work", vec![window("weekly", 92.)], UsageKind::Stale)]),
                UsageAgent { id: "pi".into(), name: "pi".into(), shown: true, readable: false, why: Some("not detected".into()), accounts: vec![] },
                UsageAgent { id: "off".into(), name: "off".into(), shown: false, readable: true, why: None, accounts: vec![] },
            ],
            meters: vec![meter("claude", "5h", UsageMeterLevel::Meter), meter("claude", "weekly", UsageMeterLevel::Full), meter("codex", "5h", UsageMeterLevel::Meter), meter("codex", "weekly", UsageMeterLevel::Meter)],
            labels: vec!["folder".into(), "billing".into()],
            reading: false,
        };
        let (claude, codex) = (&board.agents[0], &board.agents[1]);
        assert_eq!(account_note(&claude.accounts[1]).as_deref(), Some("HTTP 429"));
        assert!(is_stale(&codex.accounts[0]));
        assert_eq!(age(account(".x", vec![], UsageKind::Stale).usage.age_secs.unwrap()), "6 min");
        assert_eq!(meters_setting(&board, "claude", "weekly", None), "claude:5h:meter,codex:5h:meter,codex:weekly:meter");
        assert_eq!(meters_setting(&board, "codex", "3d", Some(UsageMeterLevel::Full)), "claude:5h:meter,claude:weekly:full,codex:5h:meter,codex:weekly:meter,codex:3d:full");
        assert_eq!(meters_setting(&board, "claude", "5h", Some(UsageMeterLevel::Full)), "claude:5h:full,claude:weekly:full,codex:5h:meter,codex:weekly:meter");
    }

    #[test]
    fn the_times_and_figures_read_as_the_swift_views_write_them() {
        assert_eq!(parse_rfc3339("2026-10-17T20:00:00Z"), Some(1_792_267_200));
        assert_eq!(parse_rfc3339("2026-10-17T22:00:00.250+02:00"), Some(1_792_267_200));
        assert_eq!(parse_rfc3339("yesterday"), None);
        let now = 1_792_267_200 - 4 * 3600 - 30 * 60;
        assert_eq!(resets(Some("2026-10-17T20:00:00Z"), now).as_deref(), Some("resets 4h"));
        assert_eq!(resets(Some("2026-10-17T20:00:00Z"), now + 4 * 3600).as_deref(), Some("resets 30m"));
        assert_eq!(resets(Some("2026-10-17T20:00:00Z"), now - 3 * 86_400).as_deref(), Some("resets 3d"));
        assert_eq!(resets(Some("2026-10-17T20:00:00Z"), now + 86_400).as_deref(), Some("resets now"));
        assert_eq!(resets(None, now), None);
        assert!((pace(Some("2026-10-17T20:00:00Z"), Some(18_000), now).unwrap() - 0.1).abs() < 1e-9);
        assert_eq!(pace(Some("2026-10-17T20:00:00Z"), None, now), None);
        assert_eq!(pace(Some("2026-10-17T20:00:00Z"), Some(100), now), Some(0.));
        assert_eq!(percent(73.5), "74%");
        assert_eq!(pace_points(78., Some(0.66)), Some(12));
        assert_eq!(pace_points(0., Some(0.66)), Some(-66));
        assert_eq!(pace_points(78., None), None);
        assert_eq!(countdown(Some("2026-10-17T20:00:00Z"), now).as_deref(), Some("4h30m"));
        assert_eq!(countdown(Some("2026-10-17T20:00:00Z"), now + 4 * 3600 + 29 * 60).as_deref(), Some("1m"));
        assert_eq!(countdown(Some("2026-10-17T20:00:00Z"), now - 2 * 86_400).as_deref(), Some("2d4h"));
        assert_eq!(countdown(Some("2026-10-17T20:00:00Z"), now + 86_400).as_deref(), Some("now"));
        assert_eq!(countdown(None, now), None);
        assert_eq!(age(59), "59 s");
        assert_eq!(age(3_599), "59 min");
        assert_eq!(age(90_000), "1 d");
        assert_eq!(bar_fill(79.9, false), 0x9fb3a9);
        assert_eq!(bar_fill(80., false), 0xff9f0a);
        assert_eq!(bar_fill(95., false), 0xff453a);
        assert_eq!(bar_fill(99., true), TRACK);
    }
}
