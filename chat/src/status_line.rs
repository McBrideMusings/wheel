//! What an agent pane's footer and the usage strip show (ADR-0035), from what wheeld publishes:
//! the pane's [`wheel_proto::AgentFooter`], the usage board and the `chat.footer.items` setting.
//! Each app draws the returned records itself and fits them to its own width.

use wheel_proto::{UsageBoard, UsageKind};

use crate::items::{Item, ItemBody, ItemPress};

/// The most metered windows one login's entry draws, one per line.
const STRIP_LINES: usize = 2;
/// The bar's track, which a stale reading's fill also takes.
pub const TRACK: u32 = 0x2c3d34;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardWindow {
    pub id: String,
    pub pct: f64,
    pub resets_at: Option<String>,
    pub length_secs: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardReading {
    pub billing: Option<String>,
    pub email: Option<String>,
    pub read_at_ms: u64,
    pub windows: Vec<BoardWindow>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardAccount {
    pub id: String,
    pub name: String,
    pub fresh: bool,
    pub stale: bool,
    pub why: Option<String>,
    pub reading: Option<BoardReading>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardAgent {
    pub id: String,
    pub name: String,
    pub shown: bool,
    pub why: Option<String>,
    pub accounts: Vec<BoardAccount>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BoardMeter {
    pub agent: String,
    pub window: String,
}

/// The usage board as the strip reads it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Board {
    pub agents: Vec<BoardAgent>,
    pub meters: Vec<BoardMeter>,
    pub labels: Vec<String>,
    /// Whether a forced read is running.
    pub reading: bool,
}

impl From<&UsageBoard> for Board {
    fn from(b: &UsageBoard) -> Self {
        Self {
            agents: b.agents.iter().map(|a| BoardAgent {
                id: a.id.clone(),
                name: a.name.clone(),
                shown: a.shown,
                why: a.why.clone(),
                accounts: a.accounts.iter().map(|c| BoardAccount {
                    id: c.id.clone(),
                    name: c.name.clone(),
                    fresh: c.usage.kind == UsageKind::Fresh,
                    stale: c.usage.kind == UsageKind::Stale,
                    why: c.usage.why.clone(),
                    reading: c.usage.reading.as_ref().map(|r| BoardReading {
                        billing: r.billing.clone(),
                        email: r.email.clone(),
                        read_at_ms: r.read_at,
                        windows: r.windows.iter().map(|w| BoardWindow { id: w.id.clone(), pct: w.pct, resets_at: w.resets_at.clone(), length_secs: w.length_secs }).collect(),
                    }),
                }).collect(),
            }).collect(),
            meters: b.meters.iter().map(|m| BoardMeter { agent: m.agent.clone(), window: m.window.clone() }).collect(),
            labels: b.labels.clone(),
            reading: b.reading,
        }
    }
}

/// What the footer under one agent pane is drawn from.
#[derive(Clone, Debug, Default, uniffi::Record)]
pub struct FooterFacts {
    /// `chat.footer.items`, in the order written.
    pub items: Vec<String>,
    pub harness: String,
    pub directory: String,
    /// The home folder on the agent's machine, written `~`.
    pub user_home: Option<String>,
    pub branch: Option<String>,
    pub added: u32,
    pub removed: u32,
    pub shells: u32,
    pub agents: u32,
    /// The login's account name, sent while the harness has two or more logins.
    pub profile: Option<String>,
    /// What pays: the login's billing, or the provider of the model pi runs.
    pub billing: Option<String>,
}

/// The help of the `…` that stands for the items that do not fit.
pub const MORE_HELP: &str = "More items don't fit in this width";

fn with_tilde(path: &str, home: &str) -> String {
    match path.strip_prefix(home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => format!("~{rest}"),
        _ => path.to_owned(),
    }
}

/// The footer's items, each with something to show. `context` is the composer's ring, not one of these.
#[uniffi::export]
pub fn footer_items(facts: &FooterFacts) -> Vec<Item> {
    let item = |id: &str, icon: Option<&str>, text: String, help: &str, press: Option<ItemPress>| {
        let mut item = Item::text(id, text).tooltip(help);
        if let Some(icon) = icon {
            item = item.icon(icon);
        }
        item.press = press;
        item
    };
    let said = |text: &Option<String>| text.clone().filter(|t| !t.is_empty());
    facts.items.iter().filter_map(|id| match id.as_str() {
        "background" => {
            let count = |n: u32, one: &str| (n > 0).then(|| if n == 1 { format!("1 {one}") } else { format!("{n} {one}s") });
            let parts: Vec<String> = [count(facts.shells, "shell"), count(facts.agents, "agent")].into_iter().flatten().collect();
            (!parts.is_empty()).then(|| item(id, Some("gearshape.2"), parts.join(" · "), "Background tasks the agent has running", None))
        }
        "directory" => {
            let text = with_tilde(&facts.directory, facts.user_home.as_deref().unwrap_or_default());
            if text.is_empty() {
                return None;
            }
            let help = format!("Show {text} in Finder");
            Some(item(id, Some("folder"), text, &help, Some(ItemPress::Reveal { path: facts.directory.clone() })))
        }
        "branch" => {
            let branch = said(&facts.branch)?;
            Some(item(id, Some("arrow.triangle.branch"), branch.clone(), "Copy the branch name", Some(ItemPress::Copy { text: branch })))
        }
        "changes" => (facts.branch.is_some() && facts.added + facts.removed > 0)
            .then(|| item(id, None, format!("+{} \u{2212}{}", facts.added, facts.removed), "Lines added and removed against HEAD, untracked files not counted", None)),
        "profile" => said(&facts.profile).map(|name| {
            item(id, Some("person.crop.circle"), name, &format!("The {} login this pane runs under", facts.harness), None)
        }),
        "billing" => said(&facts.billing).map(|text| {
            let help = if facts.harness == "pi" { "The provider of the model pi runs" } else { "What pays for this login, from its usage reading" };
            item(id, Some("creditcard"), text, help, None)
        }),
        _ => None,
    }).collect()
}

/// The usage strip at `now` (Unix seconds) for the machine named `machine`: its name, the
/// `usage ↻ age` button, then one item per login with a divider between logins.
pub fn usage_strip(board: &Board, now: i64, machine: &str) -> Vec<Item> {
    // Ages and countdowns move a minute at a time.
    let now = now - now.rem_euclid(60);
    let shown = || board.agents.iter().filter(|a| a.shown);
    let oldest = shown().flat_map(|a| &a.accounts).filter_map(|c| c.reading.as_ref()).map(|r| now - (r.read_at_ms / 1000) as i64).max().unwrap_or(0).max(0);
    let stale = shown().flat_map(|a| &a.accounts).any(|c| !c.fresh);
    let age = if board.reading { "reading…".to_owned() } else if stale { format!("{} old", age_short(oldest as u64)) } else { age_short(oldest as u64) };
    let glyph = if board.reading { "arrow.triangle.2.circlepath" } else { "arrow.clockwise" };
    let age = Item::text("age", age).color(if stale { "orange" } else { "secondary" });
    let refresh = Item::new("usage-refresh", ItemBody::Row {
        items: vec![Item::text("", "usage").color("secondary"), Item::text("", "").icon(glyph).color("secondary"), age],
        gap: Some(4.),
    })
    .tooltip(format!("Read every login on {machine} now"))
    .press(ItemPress::RefreshUsage)
    .width(112.)
    .keep();
    let mut strip = vec![Item::text("machine", machine).pad(3.).keep(), refresh];
    let mut logins = Vec::new();
    for agent in shown() {
        if agent.accounts.is_empty() {
            let text = format!("{}: {}", agent.name, agent.why.as_deref().unwrap_or("no reading"));
            logins.push(Item::text(format!("note-{}", agent.id), text).color("secondary"));
        }
        for account in &agent.accounts {
            let reading = account.reading.as_ref();
            let mut folder = None;
            let mut rest = Vec::new();
            for label in &board.labels {
                match label.as_str() {
                    "folder" if agent.accounts.len() >= 2 => folder = Some(account.name.clone()),
                    "billing" => rest.extend(reading.and_then(|r| r.billing.clone())),
                    "email" => rest.extend(reading.and_then(|r| r.email.clone())),
                    _ => {}
                }
            }
            let mut name = vec![Item::text("name", folder.unwrap_or_else(|| agent.name.clone()))];
            if !rest.is_empty() {
                name.push(Item::text("plan", rest.join(" · ")).color("secondary").size(10.));
            }
            let mut parts = vec![Item::new("", ItemBody::Column { items: name, gap: None })];
            match reading {
                None => {
                    let why = account.why.as_deref().unwrap_or_default().split(':').next().unwrap_or_default();
                    parts.push(Item::text("warn", format!("{why} · sign in")).color("orange"));
                }
                Some(r) => {
                    let rows: Vec<Vec<Item>> = board.meters.iter().filter(|m| m.agent == agent.id)
                        .filter_map(|m| r.windows.iter().find(|w| w.id == m.window))
                        .take(STRIP_LINES)
                        .map(|w| meter(w, account.stale, now))
                        .collect();
                    if !rows.is_empty() {
                        parts.push(Item::new("windows", ItemBody::Grid { rows, gap: Some(4.) }));
                    }
                }
            }
            logins.push(Item::new(format!("{}-{}", agent.id, account.id), ItemBody::Row { items: parts, gap: Some(8.) }));
        }
    }
    for (i, login) in logins.into_iter().enumerate() {
        if i > 0 {
            strip.push(Item::new("", ItemBody::Divider));
            strip.push(login);
        } else {
            // The first login shows however narrow the window is.
            strip.push(login.keep());
        }
    }
    strip
}

/// One metered window's cells: its name, bar, percentage, pace and the time to its reset.
fn meter(window: &BoardWindow, stale: bool, now: i64) -> Vec<Item> {
    let share = pace(window.resets_at.as_deref(), window.length_secs, now);
    let points = pace_points(window.pct, share).filter(|_| !stale);
    let pct = format!("{}{}%", if stale { "~" } else { "" }, (window.pct + 0.5).floor() as i64);
    let said = match points {
        None => "–".into(),
        Some(p) if p > 0 => format!("+{p}"),
        Some(p) if p < 0 => format!("\u{2212}{}", -p),
        Some(_) => "0".into(),
    };
    let bar = ItemBody::Bar {
        fill: window.pct.clamp(0., 100.) / 100.,
        color: Some(format!("#{:06x}", bar_fill(window.pct, stale))),
        tick: share.filter(|_| !stale),
    };
    vec![
        Item::text("label", window.id.clone()).color("secondary"),
        Item::new("bar", bar),
        Item::text("pct", pct).trailing().width(30.),
        Item::text("pace", said).color(if points.is_some_and(|p| p > 0) { "orange" } else { "secondary" }).trailing().width(26.),
        Item::text("countdown", countdown(window.resets_at.as_deref(), now).unwrap_or_default()).color("secondary"),
    ]
}

/// The bar's fill: neutral, orange from 80%, red from 95%, the track's colour when stale.
pub fn bar_fill(pct: f64, stale: bool) -> u32 {
    if stale {
        TRACK
    } else if pct >= 95. {
        0xff453a
    } else if pct >= 80. {
        0xff9f0a
    } else {
        0x9fb3a9
    }
}

/// The share of a window that has passed by `now`, from its reset time and length: 0 at the
/// window's start, 1 at its reset; None without a length or a reset time.
pub fn pace(resets_at: Option<&str>, length_secs: Option<u64>, now: i64) -> Option<f64> {
    let at = parse_rfc3339(resets_at?)?;
    let length = length_secs.filter(|l| *l > 0)? as f64;
    let elapsed = length - (at - now) as f64;
    Some((elapsed / length).clamp(0., 1.))
}

/// How far the percentage is past the share of the window that has gone by, in points: positive
/// while the window is being used faster than time passes. None without a pace.
pub fn pace_points(pct: f64, elapsed: Option<f64>) -> Option<i64> {
    elapsed.map(|e| (pct - e * 100. + 0.5).floor() as i64)
}

/// Time to reset as two units at most, no spaces: "31m", "5h12m", "2d9h"; "now" once it has passed;
/// None when the time is absent or unreadable.
pub fn countdown(iso: Option<&str>, now: i64) -> Option<String> {
    let secs = parse_rfc3339(iso?)? - now;
    Some(if secs <= 0 {
        "now".into()
    } else if secs < 3600 {
        format!("{}m", (secs / 60).max(1))
    } else if secs < 86_400 {
        format!("{}h{}m", secs / 3600, secs % 3600 / 60)
    } else {
        format!("{}d{}h", secs / 86_400, secs % 86_400 / 3600)
    })
}

/// How old a reading is, in one unit: "0s", "14m", "3h", "2d".
pub fn age_short(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        format!("{}h", secs / 3600)
    } else {
        format!("{}d", secs / 86_400)
    }
}

/// An RFC 3339 time (`2026-10-17T20:00:00Z`, `…T20:00:00.5+02:00`) as seconds since the Unix epoch.
pub fn parse_rfc3339(text: &str) -> Option<i64> {
    text.trim().parse::<jiff::Timestamp>().ok().map(jiff::Timestamp::as_second)
}

/// A run of a command's line drawn one way.
#[derive(Clone, Debug, Default, PartialEq, uniffi::Record)]
pub struct AnsiRun {
    pub text: String,
    /// One of the 16 colours of the terminal's palette.
    pub index: Option<u8>,
    /// Any other colour, as `0xRRGGBB`.
    pub rgb: Option<u32>,
    pub bold: bool,
    pub faint: bool,
}

#[derive(Default)]
struct Ansi {
    pen: AnsiRun,
    runs: Vec<AnsiRun>,
}

impl anstyle_parse::Perform for Ansi {
    fn print(&mut self, c: char) {
        match self.runs.last_mut() {
            Some(r) if (r.index, r.rgb, r.bold, r.faint) == (self.pen.index, self.pen.rgb, self.pen.bold, self.pen.faint) => r.text.push(c),
            _ => self.runs.push(AnsiRun { text: c.into(), ..self.pen.clone() }),
        }
    }

    fn execute(&mut self, byte: u8) {
        // A tab runs to the next multiple of eight columns, as in the terminal.
        if byte == b'\t' {
            let column: usize = self.runs.iter().map(|r| r.text.chars().count()).sum();
            for _ in column % 8..8 {
                self.print(' ');
            }
        }
    }

    fn csi_dispatch(&mut self, params: &anstyle_parse::Params, _: &[u8], _: bool, action: u8) {
        if action != b'm' {
            return;
        }
        let mut codes = params.iter().flatten().copied();
        let mut any = false;
        while let Some(code) = codes.next() {
            any = true;
            match code {
                0 => self.pen = AnsiRun::default(),
                1 => self.pen.bold = true,
                2 => self.pen.faint = true,
                22 => (self.pen.bold, self.pen.faint) = (false, false),
                30..=37 => (self.pen.index, self.pen.rgb) = (Some(code as u8 - 30), None),
                90..=97 => (self.pen.index, self.pen.rgb) = (Some(code as u8 - 90 + 8), None),
                39 => (self.pen.index, self.pen.rgb) = (None, None),
                38 | 48 => {
                    let colour = match codes.next() {
                        Some(5) => codes.next().map(|n| indexed(n as u8)),
                        Some(2) => {
                            let (r, g, b) = (codes.next(), codes.next(), codes.next());
                            r.zip(g).zip(b).map(|((r, g), b)| (None, Some(u32::from(r & 255) << 16 | u32::from(g & 255) << 8 | u32::from(b & 255))))
                        }
                        _ => None,
                    };
                    // 48 sets a background, which the line does not draw.
                    if let (38, Some((index, rgb))) = (code, colour) {
                        (self.pen.index, self.pen.rgb) = (index, rgb);
                    }
                }
                _ => {}
            }
        }
        if !any {
            self.pen = AnsiRun::default();
        }
    }
}

/// Colour `n` of the 256-colour table: the palette's first 16, the colour cube, then the greys.
fn indexed(n: u8) -> (Option<u8>, Option<u32>) {
    let level = |v: u8| u32::from(if v == 0 { 0 } else { 55 + 40 * v });
    match n {
        0..=15 => (Some(n), None),
        16..=231 => {
            let c = n - 16;
            (None, Some(level(c / 36) << 16 | level(c / 6 % 6) << 8 | level(c % 6)))
        }
        _ => (None, Some(u32::from(8 + 10 * (n - 232)) * 0x01_01_01)),
    }
}

/// The runs of a line a command printed, its colours read and every other escape dropped.
#[uniffi::export]
pub fn ansi_runs(line: &str) -> Vec<AnsiRun> {
    let mut parser = anstyle_parse::Parser::<anstyle_parse::Utf8Parser>::new();
    let mut ansi = Ansi::default();
    for byte in line.bytes() {
        parser.advance(&mut ansi, byte);
    }
    ansi.runs
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_792_000_020;

    fn account(name: &str, stale: bool, pct: Option<f64>) -> BoardAccount {
        BoardAccount {
            id: name.into(),
            name: name.into(),
            fresh: !stale && pct.is_some(),
            stale,
            why: pct.is_none().then(|| "signed out: no token".into()),
            reading: pct.map(|pct| BoardReading {
                billing: Some("Max 20x".into()),
                email: None,
                read_at_ms: (NOW as u64 - 900) * 1000,
                windows: vec![BoardWindow { id: "5h".into(), pct, resets_at: Some("2026-10-14T02:00:00Z".into()), length_secs: Some(18_000) }],
            }),
        }
    }

    fn board(accounts: Vec<BoardAccount>) -> Board {
        Board {
            agents: vec![BoardAgent { id: "claude".into(), name: "Claude".into(), shown: true, why: None, accounts }],
            meters: vec![BoardMeter { agent: "claude".into(), window: "5h".into() }],
            labels: vec!["folder".into(), "billing".into()],
            reading: false,
        }
    }

    fn said(item: &Item) -> Vec<String> {
        match &item.body {
            ItemBody::Text { text, .. } => vec![text.clone()],
            ItemBody::Row { items, .. } | ItemBody::Column { items, .. } => items.iter().flat_map(said).collect(),
            ItemBody::Grid { rows, .. } => rows.iter().flatten().flat_map(said).collect(),
            ItemBody::Bar { fill, .. } => vec![format!("bar {fill}")],
            ItemBody::Divider => vec!["|".into()],
        }
    }

    #[test]
    fn the_footer_shows_each_item_only_when_it_has_something_to_say() {
        let all = "context,background,directory,branch,changes,profile,billing";
        let mut facts = FooterFacts { items: all.split(',').map(str::to_owned).collect(), harness: "claude".into(), directory: "/u/p/x".into(), user_home: Some("/u/p".into()), billing: Some("Max 20x".into()), ..Default::default() };
        let texts = |f: &FooterFacts| footer_items(f).iter().flat_map(said).collect::<Vec<_>>();
        assert_eq!(texts(&facts), ["~/x", "Max 20x"]);
        (facts.shells, facts.agents, facts.branch, facts.added, facts.profile) = (1, 2, Some("main".into()), 3, Some(".claude".into()));
        assert_eq!(texts(&facts), ["1 shell · 2 agents", "~/x", "main", "+3 \u{2212}0", ".claude", "Max 20x"]);
    }

    #[test]
    fn a_command_line_keeps_its_colours_and_loses_its_other_escapes() {
        let runs = ansi_runs("\u{1b}]0;title\u{7}\u{1b}[1;32mok\u{1b}[0m \u{1b}[38;5;208mhot\u{1b}[m\u{1b}[K");
        let said: Vec<_> = runs.iter().map(|r| (r.text.as_str(), r.index, r.rgb, r.bold)).collect();
        assert_eq!(said, [("ok", Some(2), None, true), (" ", None, None, false), ("hot", None, Some(0xff8700), false)]);
    }

    #[test]
    fn a_tab_runs_to_the_next_tab_stop() {
        let text: String = ansi_runs("main\t\u{1b}[32m+3\u{1b}[0m").into_iter().map(|r| r.text).collect();
        assert_eq!(text, "main    +3");
    }

    #[test]
    fn the_strip_reads_fresh_stale_signed_out_and_no_login() {
        let mut b = board(vec![account(".claude", false, Some(85.)), account(".claude-work", false, None)]);
        b.agents.push(BoardAgent { id: "codex".into(), name: "Codex".into(), shown: true, why: Some("not detected".into()), ..Default::default() });
        let s = usage_strip(&b, NOW, "mac");
        assert_eq!(said(&s[0]), ["mac"]);
        assert_eq!(said(&s[1]), ["usage", "", "15m old"]);
        assert_eq!(said(&s[2])[..5], [".claude", "Max 20x", "5h", "bar 0.85", "85%"]);
        assert_eq!(said(&s[4]), [".claude-work", "signed out · sign in"]);
        assert_eq!(said(&s[6]), ["Codex: not detected"]);
        assert_eq!(s.iter().map(|i| i.keep).collect::<Vec<_>>(), [true, true, true, false, false, false, false]);
        let stale = usage_strip(&board(vec![account(".claude", true, Some(99.))]), NOW, "mac");
        assert_eq!(said(&stale[2])[3..6], ["bar 0.99", "~99%", "–"]);
        b.reading = true;
        assert_eq!(said(&usage_strip(&b, NOW, "mac")[1])[2], "reading…");
    }
}
