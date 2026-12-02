//! The session switcher the title row's session pill opens (ADR-0061), as rows and geometry: a
//! filter field, Orchestrator, a section per host (its heading with a new-session button, then its
//! sessions, the window's checked), then New Session, New Session on Host… and Add Remote Host….
//! The spaces are the title row's tabs, never rows here. The view draws what this places and the
//! hidden check reads it.
use crate::layout::Rect;

/// The card's content width, its padding and its border.
pub const CONTENT_W: f32 = 330.;
pub const PAD: f32 = 8.;
pub const BORDER: f32 = 1.;
pub const WIDTH: f32 = CONTENT_W + 2. * (PAD + BORDER);
/// The gap between children, and the filter field's height and the space under it.
pub const GAP: f32 = 2.;
pub const FIELD_H: f32 = 36.;
pub const FIELD_MARGIN: f32 = 6.;
pub const ORCHESTRATOR_H: f32 = 38.;
pub const HEADING_H: f32 = 32.;
pub const ENTRY_H: f32 = 36.;
pub const ACTION_H: f32 = 34.;
/// A separator's whole height with its margins: after Orchestrator, and before the actions.
pub const THIN: f32 = 7.;
pub const WIDE: f32 = 13.;
/// The heading's new-session button.
pub const BUTTON: f32 = 26.;
/// The card's gap under the host pill.
pub const BELOW: f32 = 5.;
/// The window's margin the card keeps from the bottom edge.
pub const EDGE: f32 = 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Orchestrator,
    /// A host's heading: never chosen, its button is.
    Heading,
    Session,
    NewSession,
    NewSessionOnHost,
    AddHost,
    /// The filter text as the name of a session to make.
    Create,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub kind: Kind,
    pub title: String,
    /// The row's trailing text: its shortcut as a menu prints it, or none.
    pub trailing: String,
    /// The SF Symbol: a host's mark, the row's glyph.
    pub icon: String,
    /// The host colour's name, for a heading's mark.
    pub color: Option<String>,
    pub checked: bool,
    pub enabled: bool,
    /// The separator drawn above the row: its whole height, 0 for none.
    pub divider: f32,
    /// A heading's new-session button: its id and whether it works.
    pub button: Option<(String, bool)>,
}

impl Row {
    fn new(id: impl Into<String>, kind: Kind, title: impl Into<String>) -> Self {
        Self { id: id.into(), kind, title: title.into(), trailing: String::new(), icon: String::new(), color: None, checked: false, enabled: true, divider: 0., button: None }
    }
    /// Whether the keyboard can land on the row.
    pub fn selectable(&self) -> bool {
        self.enabled && self.kind != Kind::Heading
    }
    pub fn height(&self) -> f32 {
        match self.kind {
            Kind::Orchestrator => ORCHESTRATOR_H,
            Kind::Heading => HEADING_H,
            Kind::Session => ENTRY_H,
            Kind::NewSession | Kind::NewSessionOnHost | Kind::AddHost | Kind::Create => ACTION_H,
        }
    }
}

/// One host and its sessions.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    pub key: String,
    pub name: String,
    pub icon: String,
    pub color: Option<String>,
    pub up: bool,
    /// The window's host.
    pub current: bool,
    /// (id, name) of the sessions the host holds, in wheeld's order.
    pub sessions: Vec<(String, String)>,
    /// The session the window shows, on the window's host.
    pub shown: Option<String>,
}

/// What the rows are made from.
pub struct Input<'a> {
    pub hosts: &'a [Host],
    pub orchestrator: bool,
    pub orchestrator_keys: String,
    pub new_session_keys: String,
    /// New Session makes a session on the window's host: whether it is up.
    pub can_create: bool,
}

/// Which list the card shows: the root, or the hosts a New Session on Host… picks from.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    #[default]
    Root,
    Hosts,
}

fn matches(filter: &str, name: &str) -> bool {
    filter.is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

/// The id of the row a new session on `host` is made from.
pub fn new_session_id(host: &str) -> String {
    format!("new-session:{host}")
}

/// The rows for `filter`, in order. A filter keeps the entries whose name has it (all of a host's
/// when its own name has it) and drops the actions; nothing left offers to make a session.
pub fn rows(input: &Input, stage: Stage, filter: &str) -> Vec<Row> {
    let filter = filter.trim();
    let mut rows: Vec<Row> = vec![];
    if stage == Stage::Hosts {
        for h in input.hosts {
            let mut r = Row::new(new_session_id(&h.key), Kind::NewSession, format!("New Session on {}", h.name));
            r.icon = h.icon.clone();
            r.enabled = h.up;
            if matches(filter, &h.name) {
                rows.push(r);
            }
        }
        return rows;
    }
    if input.orchestrator && matches(filter, "Orchestrator") {
        let mut r = Row::new("orchestrator", Kind::Orchestrator, "Orchestrator");
        r.trailing = input.orchestrator_keys.clone();
        r.icon = crate::header::MODES.iter().find(|m| m.0 == "orchestrator").map_or("", |m| m.2).into();
        rows.push(r);
    }
    for h in input.hosts {
        let all = matches(filter, &h.name);
        let sessions: Vec<&(String, String)> = h.sessions.iter().filter(|(_, name)| all || matches(filter, name)).collect();
        if sessions.is_empty() && !filter.is_empty() {
            continue;
        }
        let mut heading = Row::new(format!("host:{}", h.key), Kind::Heading, h.name.clone());
        heading.icon = h.icon.clone();
        heading.color = h.color.clone().filter(|_| h.up && input.hosts.len() > 1);
        heading.enabled = false;
        heading.divider = if rows.is_empty() { 0. } else { THIN };
        heading.button = Some((new_session_id(&h.key), h.up));
        rows.push(heading);
        for (id, name) in sessions {
            let mut r = Row::new(format!("session:{}:{id}", h.key), Kind::Session, name.clone());
            r.enabled = h.up;
            r.checked = h.shown.as_deref() == Some(id.as_str());
            rows.push(r);
        }
    }
    if filter.is_empty() {
        let mut new = Row::new("new-session", Kind::NewSession, "New Session");
        new.trailing = input.new_session_keys.clone();
        new.icon = "plus.rectangle.on.rectangle".into();
        new.enabled = input.can_create;
        new.divider = WIDE;
        rows.push(new);
        let mut on = Row::new("new-session-on-host", Kind::NewSessionOnHost, "New Session on Host…");
        on.icon = "plus.rectangle.on.rectangle".into();
        on.enabled = input.can_create;
        rows.push(on);
        let mut add = Row::new("add-server", Kind::AddHost, "Add Remote Host…");
        add.icon = "globe".into();
        add.divider = WIDE;
        rows.push(add);
    } else if rows.is_empty() {
        let mut create = Row::new("create", Kind::Create, format!("Create session “{filter}”"));
        create.icon = "plus".into();
        create.enabled = input.can_create;
        rows.push(create);
    }
    rows
}

/// The row the keyboard starts on: the shown session, else the first row it can land on.
pub fn first(rows: &[Row]) -> Option<String> {
    rows.iter().find(|r| r.checked).or_else(|| rows.iter().find(|r| r.selectable())).map(|r| r.id.clone())
}

/// The selectable row `delta` rows from `from`, stopping at the ends.
pub fn step(rows: &[Row], from: Option<&str>, delta: i32) -> Option<String> {
    let ids: Vec<&Row> = rows.iter().filter(|r| r.selectable()).collect();
    let at = from.and_then(|f| ids.iter().position(|r| r.id == f));
    let next = match at {
        Some(i) => (i as i32 + delta).clamp(0, ids.len() as i32 - 1),
        None => 0,
    };
    ids.get(next as usize).map(|r| r.id.clone())
}

/// The card as placed under the host pill.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub card: Rect,
    pub field: Rect,
    /// Each row's rectangle; a heading's button is at its right end.
    pub rows: Vec<Rect>,
    /// Each separator, above the row at the same index.
    pub dividers: Vec<Option<Rect>>,
    /// The area the rows scroll in when the card is cut by the window's height.
    pub list: Rect,
    /// The rows' whole height from `list`'s top.
    pub content: f32,
}

/// The heading's button at the right end of its row.
pub fn button_rect(row: Rect) -> Rect {
    Rect { x: row.x + row.w - 6. - BUTTON, y: row.y + (row.h - BUTTON) / 2., w: BUTTON, h: BUTTON }
}

pub fn place(rows: &[Row], anchor: Rect, viewport: (f32, f32)) -> Placed {
    let left = anchor.x.min(viewport.0 - WIDTH - 8.).max(0.);
    let top = anchor.y + anchor.h + BELOW;
    let x = left + BORDER + PAD;
    let field = Rect { x, y: top + BORDER + PAD, w: CONTENT_W, h: FIELD_H };
    let list_top = field.y + FIELD_H + FIELD_MARGIN + GAP;
    let mut y = list_top;
    let mut rects = vec![];
    let mut dividers = vec![];
    for row in rows {
        if row.divider > 0. {
            dividers.push(Some(Rect { x: x + 8., y: y + (row.divider - 1.) / 2., w: CONTENT_W - 16., h: 1. }));
            y += row.divider + GAP;
        } else {
            dividers.push(None);
        }
        rects.push(Rect { x, y, w: CONTENT_W, h: row.height() });
        y += row.height() + GAP;
    }
    let content = (y - GAP - list_top).max(0.);
    let room = (viewport.1 - EDGE - (list_top + PAD + BORDER)).max(ACTION_H);
    let shown = content.min(room);
    let list = Rect { x, y: list_top, w: CONTENT_W, h: shown };
    let card = Rect { x: left, y: top, w: WIDTH, h: list_top + shown + PAD + BORDER - top };
    Placed { card, field, rows: rects, dividers, list, content }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(key: &str, current: bool, sessions: &[&str], shown: Option<&str>) -> Host {
        let sessions = sessions.iter().map(|e| (format!("id-{e}"), (*e).to_owned())).collect();
        Host { key: key.into(), name: key.into(), icon: "laptopcomputer".into(), color: None, up: true, current, sessions, shown: shown.map(|s| format!("id-{s}")) }
    }
    fn input<'a>(hosts: &'a [Host]) -> Input<'a> {
        Input { hosts, orchestrator: true, orchestrator_keys: "⌘0".into(), new_session_keys: "⌘N".into(), can_create: true }
    }
    fn ids(rows: &[Row]) -> Vec<&str> {
        rows.iter().map(|r| r.id.as_str()).collect()
    }

    #[test]
    fn orchestrator_is_first_then_each_host_with_its_sessions_and_the_actions_last() {
        let hosts = [host("studio", true, &["main", "work", "lucid-grove"], Some("main"))];
        let rows = rows(&input(&hosts), Stage::Root, "");
        assert_eq!(ids(&rows), ["orchestrator", "host:studio", "session:studio:id-main", "session:studio:id-work", "session:studio:id-lucid-grove", "new-session", "new-session-on-host", "add-server"]);
        assert_eq!(rows[0].trailing, "⌘0");
        assert!(rows[2..5].iter().all(|r| r.trailing.is_empty() && r.kind == Kind::Session));
        assert_eq!(rows.iter().filter(|r| r.checked).map(|r| r.id.as_str()).collect::<Vec<_>>(), ["session:studio:id-main"]);
        assert_eq!(first(&rows).as_deref(), Some("session:studio:id-main"));
    }

    #[test]
    fn another_host_lists_its_sessions_unchecked() {
        let hosts = [host("studio", true, &["main"], Some("main")), host("pi", false, &["build"], None)];
        let rows = rows(&input(&hosts), Stage::Root, "");
        let session = rows.iter().find(|r| r.id.starts_with("session:pi:")).unwrap();
        assert_eq!((session.id.as_str(), session.checked), ("session:pi:id-build", false));
    }

    #[test]
    fn a_filter_keeps_matching_entries_and_drops_the_actions() {
        let hosts = [host("studio", true, &["main", "game-port", "logship"], Some("main"))];
        let rows = rows(&input(&hosts), Stage::Root, "GAME");
        assert_eq!(ids(&rows), ["host:studio", "session:studio:id-game-port"]);
    }

    #[test]
    fn nothing_matching_offers_to_make_a_session_named_by_the_text() {
        let hosts = [host("studio", true, &["main"], Some("main"))];
        let rows = rows(&input(&hosts), Stage::Root, " nope ");
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].kind, rows[0].title.as_str()), (Kind::Create, "Create session “nope”"));
    }

    #[test]
    fn the_keyboard_skips_headings_and_stops_at_the_ends() {
        let hosts = [host("studio", true, &["a", "b"], Some("a"))];
        let rows = rows(&input(&hosts), Stage::Root, "");
        assert_eq!(step(&rows, Some("orchestrator"), 1).as_deref(), Some("session:studio:id-a"));
        assert_eq!(step(&rows, Some("orchestrator"), -1).as_deref(), Some("orchestrator"));
        assert_eq!(step(&rows, Some("add-server"), 1).as_deref(), Some("add-server"));
    }

    #[test]
    fn the_card_sits_under_the_pill_and_rows_stack_inside_it() {
        let hosts = [host("studio", true, &["main", "work"], Some("main"))];
        let rows = rows(&input(&hosts), Stage::Root, "");
        let p = place(&rows, Rect { x: 76., y: 7., w: 150., h: 34. }, (1440., 900.));
        assert_eq!((p.card.x, p.card.y, p.card.w), (76., 46., 348.));
        assert!(p.rows.windows(2).all(|w| w[1].y >= w[0].y + w[0].h));
        assert!(p.rows.last().is_some_and(|r| r.y + r.h + PAD + BORDER <= p.card.y + p.card.h + 0.01));
    }

    #[test]
    fn a_tall_card_is_cut_at_the_window_and_scrolls() {
        let names: Vec<String> = (0..40).map(|n| format!("s{n}")).collect();
        let refs: Vec<&str> = names.iter().map(String::as_str).collect();
        let hosts = [host("studio", true, &refs, None)];
        let rows = rows(&input(&hosts), Stage::Root, "");
        let p = place(&rows, Rect { x: 76., y: 7., w: 150., h: 34. }, (1440., 600.));
        assert!(p.card.y + p.card.h <= 600. - EDGE + 0.01 && p.content > p.list.h);
    }
}
