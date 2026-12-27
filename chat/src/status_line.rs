//! What an agent pane's footer and the usage strip show (ADR-0035), from what wheeld publishes:
//! the pane's [`wheel_proto::AgentFooter`], the usage board and the `chat.footer.items` setting.
//! The Mac client draws the returned records and fits them to its width.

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
#[derive(Clone, Debug, Default)]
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
