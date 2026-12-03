//! The app's open windows, as `wheel window` sees them (AppModel+Windows.swift): every window
//! writes its record here (its name, the session and space it shows, its sidebar) and the one
//! wheeld forwards a window command to answers from these records and acts on the other windows
//! through their handles. Every window is still its own client of wheeld (ADR-0022); this is
//! the app-side list the Swift client keeps as `WindowLayout.windows`.
use crate::layout::{Session, Space};
use serde_json::{Value, json};
use std::cell::RefCell;

/// One open window as it last described itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Record {
    pub id: String,
    /// The wheeld whose session it shows, as `Endpoint::server` keys it: session and space ids
    /// are each wheeld's own, so every lookup by them is scoped to one server.
    pub server: String,
    /// The name given with Rename Window or `wheel window rename`; none shows the space's name.
    pub name: Option<String>,
    pub session: Option<String>,
    /// The space shown.
    pub active: Option<String>,
    pub sidebar: bool,
    /// The pin: the window floats over every other.
    pub pinned: bool,
}
impl Default for Record {
    fn default() -> Self {
        Self { id: String::new(), server: crate::daemon::LOCAL.into(), name: None, session: None, active: None, sidebar: false, pinned: false }
    }
}

/// One little window as it last described itself (WheelKit's LittleWindow): one space's grid
/// under a strip, with no tabs and no sidebar. Its id is its window's id.
#[derive(Clone, Debug, PartialEq)]
pub struct Little {
    pub id: String,
    pub server: String,
    pub space: String,
    /// The main window whose tab for `space` it dims; none when it belongs to none.
    pub owner: Option<String>,
    pub pinned: bool,
}
impl Default for Little {
    fn default() -> Self {
        Self { id: String::new(), server: crate::daemon::LOCAL.into(), space: String::new(), owner: None, pinned: false }
    }
}

/// The windows in the order they opened, and the one that was key last.
#[derive(Debug, Default)]
pub struct Registry {
    pub windows: Vec<Record>,
    pub focused: Option<String>,
    /// The little windows, in the order they opened.
    pub littles: Vec<Little>,
    /// Where each window's content was last measured on screen, by window id (saved.rs).
    pub frames: std::collections::HashMap<String, crate::saved::Frame>,
    /// Where the main window closed last was: the next new window opens there (saved.rs).
    pub last_closed: Option<crate::saved::Frame>,
    /// Told after every change to the windows: the menu bar item counts what no window shows.
    pub watchers: Vec<futures::channel::mpsc::UnboundedSender<()>>,
    /// The background spaces (`Space::background`) the app has placed in a window, as
    /// (server, space): each is a tab from then on (saved.rs keeps them across launches).
    pub placed: Vec<(String, String)>,
    /// The (server, space, empty pane) closes already sent (`Registry::claim_emptied`): every
    /// window of a server sees the same layout, and one close is enough.
    pub closing: Vec<(String, String, String)>,
}
impl Registry {
    /// Whether `server`'s `space` runs with no window: made in the background and never placed.
    pub fn unplaced(&self, server: &str, space: &Space) -> bool {
        space.background && !self.placed.iter().any(|(s, id)| s == server && id == &space.id)
    }
    /// Make `server`'s `space` a tab of whichever window shows its session.
    pub fn place(&mut self, server: &str, space: &str) {
        if self.placed.iter().any(|(s, id)| s == server && id == space) {
            return;
        }
        self.placed.push((server.to_owned(), space.to_owned()));
        self.changed();
    }
    /// Forget the placements of `server`'s spaces that are gone or no longer background ones.
    pub fn keep_placed(&mut self, server: &str, spaces: &[Space]) {
        self.placed.retain(|(s, id)| s != server || spaces.iter().any(|sp| &sp.id == id && sp.background));
    }
    /// Of `found` (`emptied`'s answer for `server`), the spaces no window has sent a close for
    /// yet, marked sent. Forgets the sends whose space `spaces` no longer holds.
    pub fn claim_emptied(&mut self, server: &str, spaces: &[Space], found: Vec<(String, String)>) -> Vec<String> {
        self.closing.retain(|(s, id, _)| s != server || spaces.iter().any(|sp| &sp.id == id));
        found
            .into_iter()
            .filter(|(space, pane)| {
                let key = (server.to_owned(), space.clone(), pane.clone());
                let fresh = !self.closing.contains(&key);
                if fresh {
                    self.closing.push(key);
                }
                fresh
            })
            .map(|(space, _)| space)
            .collect()
    }
    /// A channel that hears once after each change to the list, until its receiver drops.
    pub fn watch(&mut self) -> futures::channel::mpsc::UnboundedReceiver<()> {
        let (send, receive) = futures::channel::mpsc::unbounded();
        self.watchers.push(send);
        receive
    }
    fn changed(&mut self) {
        self.watchers.retain(|w| w.unbounded_send(()).is_ok());
    }
    pub fn put_little(&mut self, little: Little) {
        if self.littles.contains(&little) {
            return;
        }
        match self.littles.iter_mut().find(|l| l.id == little.id) {
            Some(held) => *held = little,
            None => self.littles.push(little),
        }
        self.changed();
    }
    /// Whether a main window shows `server`'s `session`.
    pub fn shows_session(&self, server: &str, session: &str) -> bool {
        self.windows.iter().any(|w| w.server == server && w.session.as_deref() == Some(session))
    }
    /// The little window showing `server`'s `space`, if one is open.
    pub fn little_showing(&self, server: &str, space: &str) -> Option<&Little> {
        self.littles.iter().find(|l| l.server == server && l.space == space)
    }
    /// The main windows on `server`, in the order they opened.
    pub fn on<'a>(&'a self, server: &'a str) -> impl Iterator<Item = &'a Record> {
        self.windows.iter().filter(move |w| w.server == server)
    }
    /// The main window holding `server`'s `space` (`sessions` being that server's): the focused
    /// one when its session holds it, else the first whose session does (WindowLayout.window(holding:)).
    pub fn window_holding(&self, server: &str, space: &str, sessions: &[Session]) -> Option<&Record> {
        let home = session_holding(sessions, space).map(|s| s.id.as_str())?;
        let holds = |w: &&Record| w.server == server && w.session.as_deref() == Some(home);
        self.focused().filter(holds).or_else(|| self.windows.iter().find(holds))
    }
    pub fn put(&mut self, record: Record) {
        if self.windows.contains(&record) {
            return;
        }
        match self.windows.iter_mut().find(|w| w.id == record.id) {
            Some(held) => *held = record,
            None => self.windows.push(record),
        }
        self.changed();
    }
    /// Window `id` moved or resized to `frame`.
    pub fn set_frame(&mut self, id: &str, frame: crate::saved::Frame) {
        if self.frames.get(id) == Some(&frame) {
            return;
        }
        self.frames.insert(id.to_owned(), frame);
        self.changed();
    }
    pub fn remove(&mut self, id: &str) {
        if self.windows.iter().any(|w| w.id == id)
            && let Some(frame) = self.frames.get(id)
        {
            self.last_closed = Some(*frame);
        }
        self.windows.retain(|w| w.id != id);
        self.littles.retain(|l| l.id != id);
        self.frames.remove(id);
        if self.focused.as_deref() == Some(id) {
            self.focused = None;
        }
        self.changed();
    }
    pub fn get(&self, id: &str) -> Option<&Record> {
        self.windows.iter().find(|w| w.id == id)
    }
    /// The window that was key last, else the newest.
    pub fn focused(&self) -> Option<&Record> {
        self.focused.as_deref().and_then(|id| self.get(id)).or(self.windows.last())
    }
}

thread_local! {
    /// Windows live on the main thread, and so does this list.
    static REGISTRY: RefCell<Registry> = RefCell::default();
}

/// The session whose spaces hold `space`, if one does.
pub fn session_holding<'a>(sessions: &'a [Session], space: &str) -> Option<&'a Session> {
    sessions.iter().find(|s| s.spaces.iter().any(|id| id == space))
}

/// Run `f` over the app's list of windows.
pub fn with<R>(f: impl FnOnce(&mut Registry) -> R) -> R {
    REGISTRY.with(|r| f(&mut r.borrow_mut()))
}

/// A window's title: its name, else the name of the space it shows, else "Wheel" (WindowLayout.title).
pub fn title(window: &Record, spaces: &[Space]) -> String {
    window.name.clone()
        .or_else(|| window.active.as_ref().and_then(|a| spaces.iter().find(|s| &s.id == a)).map(|s| s.name.clone()))
        .unwrap_or_else(|| "Wheel".into())
}

/// The item `text` names: its id, else its one name; else which there are, as the Swift app says.
fn resolve<T>(kind: &str, text: &str, items: &[T], id: impl Fn(&T) -> &str, name: impl Fn(&T) -> String) -> Result<String, String> {
    if items.iter().any(|i| id(i) == text) {
        return Ok(text.to_owned());
    }
    let named: Vec<&T> = items.iter().filter(|i| name(i) == text).collect();
    match named.len() {
        1 => Ok(id(named[0]).to_owned()),
        0 => Err(format!("no {kind} {text}; the {kind}s are {}", items.iter().map(|i| format!("{} ({})", name(i), id(i))).collect::<Vec<_>>().join(", "))),
        n => Err(format!("{n} {kind}s are named {text}; use one of their ids: {}", named.iter().map(|i| id(i)).collect::<Vec<_>>().join(", "))),
    }
}

/// The window on `server` a CLI argument names: its id, else its title (AppModel.windowID(named:)).
/// `spaces` are that server's, so a window on another server is never named from here.
pub fn window_id(registry: &Registry, server: &str, text: &str, spaces: &[Space]) -> Result<String, String> {
    let windows: Vec<&Record> = registry.on(server).collect();
    resolve("window", text, &windows, |w| &w.id, |w| title(w, spaces))
}

/// The space a CLI argument names: its id, else its name (AppModel.spaceID(named:)).
pub fn space_id(text: &str, spaces: &[Space]) -> Result<String, String> {
    resolve("space", text, spaces, |s| &s.id, |s| s.name.clone())
}

/// What `a space is always in a session` refuses `wheel window space-move <space> background` with.
pub const NO_BACKGROUND_MOVE: &str = "a space is always in a session; `wheel session move` puts it in one, and a session no window shows is the background";

/// The spaces of `session`, in its order.
fn spaces_of<'a>(session: Option<&str>, sessions: &[Session], spaces: &'a [Space]) -> Vec<&'a Space> {
    sessions.iter().find(|s| Some(s.id.as_str()) == session)
        .map(|s| s.spaces.iter().filter_map(|id| spaces.iter().find(|sp| &sp.id == id)).collect())
        .unwrap_or_default()
}

/// `server`'s spaces no window shows: those of its sessions no main window shows, then the
/// unplaced background spaces of the sessions one does, leaving out those in a little window
/// (WindowLayout.backgroundSpaces). `sessions` and `spaces` are `server`'s.
pub fn background<'a>(registry: &Registry, server: &str, sessions: &[Session], spaces: &'a [Space]) -> Vec<&'a Space> {
    let (hidden, shown): (Vec<&Session>, Vec<&Session>) = sessions.iter().partition(|s| !registry.shows_session(server, &s.id));
    let hidden = hidden.into_iter().flat_map(|s| spaces_of(Some(&s.id), sessions, spaces));
    let unplaced = shown.into_iter().flat_map(|s| spaces_of(Some(&s.id), sessions, spaces)).filter(|s| registry.unplaced(server, s));
    hidden.chain(unplaced).filter(|s| registry.little_showing(server, &s.id).is_none()).collect()
}

/// The background spaces whose last pane closed between the layouts `old` and `new`, with the
/// empty pane each now holds (WindowLayout.emptied): each is one no window shows (`background`),
/// was in `old`, and now holds only an empty pane `old` did not have, which is what wheeld puts in
/// a space when its last pane closes. A space that just appeared, or whose one pane became empty,
/// is not one; a space in a window keeps its empty pane (ADR-0014).
pub fn emptied(registry: &Registry, server: &str, sessions: &[Session], old: &[Space], new: &[Space]) -> Vec<(String, String)> {
    background(registry, server, sessions, new)
        .into_iter()
        .filter_map(|space| {
            let had = old.iter().find(|o| o.id == space.id)?;
            let crate::layout::Tree::Pane(leaf) = &space.root else { return None };
            let alone = space.popped.is_empty() && space.backgrounded.is_empty();
            (alone && leaf.kind == "empty" && !had.all().any(|l| l.id == leaf.id)).then(|| (space.id.clone(), leaf.id.clone()))
        })
        .collect()
}

/// `wheel window ls` asked through `server` (whose `sessions` and `spaces` these are): that
/// server's windows with their spaces, the background (the spaces of its sessions no window
/// shows) and its little windows, as the Swift client answers. Each carries its `server`.
pub fn ls(registry: &Registry, server: &str, sessions: &[Session], spaces: &[Space]) -> Value {
    let named = |s: &&Space| json!({"id": s.id, "name": s.name});
    let focused = registry.focused().map(|w| w.id.clone());
    let background: Vec<Value> = background(registry, server, sessions, spaces).iter().map(named).collect();
    let little = |l: &Little| {
        let space = match spaces.iter().find(|s| s.id == l.space) { Some(s) => json!({"id": s.id, "name": s.name}), None => json!({"id": l.space}) };
        json!({"id": l.id, "server": l.server, "space": space, "owner": l.owner})
    };
    json!({
        "windows": registry.on(server).map(|w| json!({
            "id": w.id,
            "server": w.server,
            "name": w.name,
            "title": title(w, spaces),
            "session": w.session,
            "spaces": spaces_of(w.session.as_deref(), sessions, spaces).iter().filter(|s| !registry.unplaced(server, s)).map(named).collect::<Vec<_>>(),
            "active": w.active,
            "sidebar": w.sidebar,
            "focused": Some(&w.id) == focused.as_ref(),
        })).collect::<Vec<_>>(),
        "background": background,
        "little": registry.littles.iter().filter(|l| l.server == server).map(little).collect::<Vec<_>>(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::LOCAL;
    use crate::layout::{Leaf, Tree};

    fn space(id: &str, name: &str, panes: usize) -> Space {
        let leaf = |n: usize| Tree::Pane(Leaf { id: format!("{id}p{n}"), kind: "terminal".into(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, program: None });
        let mut root = leaf(0);
        for n in 1..panes {
            root = Tree::Split { id: format!("{id}x{n}"), horizontal: true, ratio: 0.5, a: Box::new(root), b: Box::new(leaf(n)) };
        }
        Space { id: id.into(), name: name.into(), cwd: "/".into(), root, status: None, popped: vec![], backgrounded: vec![], frames: Default::default(), background: false }
    }
    fn session(id: &str, name: &str, spaces: &[&str]) -> Session {
        Session { id: id.into(), name: name.into(), spaces: spaces.iter().map(|s| s.to_string()).collect() }
    }
    fn window(id: &str, session: &str, active: &str) -> Record {
        Record { id: id.into(), session: Some(session.into()), active: Some(active.into()), sidebar: true, ..Default::default() }
    }
    fn fixture() -> (Registry, Vec<Session>, Vec<Space>) {
        let spaces = vec![space("s1", "wheel", 2), space("s2", "docs", 1), space("s3", "site", 3)];
        let sessions = vec![session("n1", "Main", &["s1", "s2"]), session("n2", "Side", &["s3"]), session("n3", "Empty", &[])];
        let mut registry = Registry::default();
        registry.put(window("w1", "n1", "s1"));
        registry.put(Record { name: Some("Notes".into()), ..window("w2", "n1", "s2") });
        (registry, sessions, spaces)
    }

    #[test]
    fn ls_lists_windows_with_their_spaces_and_the_background() {
        let (mut registry, sessions, spaces) = fixture();
        registry.focused = Some("w1".into());
        let answer = ls(&registry, LOCAL, &sessions, &spaces);
        assert_eq!(answer["windows"][0]["title"], "wheel");
        assert_eq!(answer["windows"][1]["title"], "Notes");
        assert_eq!(answer["windows"][1]["name"], "Notes");
        assert_eq!(answer["windows"][0]["name"], Value::Null);
        assert_eq!(answer["windows"][0]["spaces"], json!([{"id": "s1", "name": "wheel"}, {"id": "s2", "name": "docs"}]));
        assert_eq!(answer["windows"][0]["focused"], true);
        assert_eq!(answer["windows"][1]["focused"], false);
        assert_eq!(answer["background"], json!([{"id": "s3", "name": "site"}]));
        assert_eq!(answer["little"], json!([]));
    }

    #[test]
    fn a_background_space_stays_out_of_its_windows_tabs_until_placed() {
        let (mut registry, sessions, mut spaces) = fixture();
        spaces[1].background = true;
        let answer = ls(&registry, LOCAL, &sessions, &spaces);
        assert_eq!(answer["windows"][0]["spaces"], json!([{"id": "s1", "name": "wheel"}]));
        assert_eq!(answer["background"], json!([{"id": "s3", "name": "site"}, {"id": "s2", "name": "docs"}]));
        registry.place(LOCAL, "s2");
        assert!(!registry.unplaced(LOCAL, &spaces[1]));
        let answer = ls(&registry, LOCAL, &sessions, &spaces);
        assert_eq!(answer["windows"][0]["spaces"], json!([{"id": "s1", "name": "wheel"}, {"id": "s2", "name": "docs"}]));
        assert_eq!(answer["background"], json!([{"id": "s3", "name": "site"}]));
        registry.keep_placed(LOCAL, &spaces[..1]);
        assert!(registry.placed.is_empty());
    }

    #[test]
    fn only_a_background_space_whose_last_pane_closed_is_emptied() {
        let (mut registry, mut sessions, _) = fixture();
        sessions[1].spaces = vec!["s3".into(), "s4".into(), "s5".into(), "s6".into()];
        let with = |id: &str, pane: &str, kind: &str| {
            let mut sp = space(id, id, 1);
            if let Tree::Pane(leaf) = &mut sp.root {
                leaf.id = pane.into();
                leaf.kind = kind.into();
            }
            sp
        };
        // s1 is in a window; s3 lost its last pane; s4 is new; s5's pane only became empty;
        // s6 lost its grid pane but keeps one in the tray.
        let old = vec![with("s1", "p1", "terminal"), with("s3", "p3", "terminal"), with("s5", "p5", "terminal"), with("s6", "p6", "terminal")];
        let mut s6 = with("s6", "p16", "empty");
        s6.backgrounded = vec![with("x", "p7", "terminal").root];
        let new = vec![with("s1", "p11", "empty"), with("s3", "p13", "empty"), with("s4", "p4", "empty"), with("s5", "p5", "empty"), s6];
        let found = emptied(&registry, LOCAL, &sessions, &old, &new);
        assert_eq!(found, vec![("s3".to_string(), "p13".to_string())]);
        assert_eq!(registry.claim_emptied(LOCAL, &new, found.clone()), vec!["s3".to_string()]);
        assert!(registry.claim_emptied(LOCAL, &new, found.clone()).is_empty(), "a second window sends no second close");
        registry.claim_emptied(LOCAL, &new[..1], vec![]);
        assert!(registry.closing.is_empty());
        // A background space in a shown session counts too, until a window places it.
        let mut placed = vec![with("s2", "p2", "terminal")];
        placed[0].background = true;
        let mut now = vec![with("s2", "p12", "empty")];
        now[0].background = true;
        assert_eq!(emptied(&registry, LOCAL, &sessions, &placed, &now).len(), 1);
        registry.place(LOCAL, "s2");
        assert!(emptied(&registry, LOCAL, &sessions, &placed, &now).is_empty());
    }

    #[test]
    fn a_little_window_is_listed_and_leaves_the_background() {
        let (mut registry, sessions, spaces) = fixture();
        registry.focused = Some("w2".into());
        assert_eq!(registry.window_holding(LOCAL, "s1", &sessions).map(|w| w.id.as_str()), Some("w2"));
        assert_eq!(registry.window_holding(LOCAL, "s3", &sessions), None);
        registry.put_little(Little { id: "l1".into(), space: "s1".into(), owner: Some("w2".into()), ..Default::default() });
        registry.put_little(Little { id: "l2".into(), space: "s3".into(), pinned: true, ..Default::default() });
        let answer = ls(&registry, LOCAL, &sessions, &spaces);
        assert_eq!(answer["little"], json!([{"id": "l1", "server": "local", "space": {"id": "s1", "name": "wheel"}, "owner": "w2"}, {"id": "l2", "server": "local", "space": {"id": "s3", "name": "site"}, "owner": null}]));
        assert_eq!(answer["background"], json!([]));
        assert_eq!(registry.little_showing(LOCAL, "s3").map(|l| l.id.as_str()), Some("l2"));
        registry.remove("l2");
        assert!(registry.little_showing(LOCAL, "s3").is_none());
        assert_eq!(ls(&registry, LOCAL, &sessions, &spaces)["background"], json!([{"id": "s3", "name": "site"}]));
    }

    #[test]
    fn names_resolve_by_id_then_title_and_say_what_exists() {
        let (registry, _, spaces) = fixture();
        assert_eq!(window_id(&registry, LOCAL, "w2", &spaces), Ok("w2".into()));
        assert_eq!(window_id(&registry, LOCAL, "Notes", &spaces), Ok("w2".into()));
        assert_eq!(window_id(&registry, LOCAL, "nope", &spaces), Err("no window nope; the windows are wheel (w1), Notes (w2)".into()));
        assert_eq!(space_id("docs", &spaces), Ok("s2".into()));
        assert_eq!(space_id("s3", &spaces), Ok("s3".into()));
        let twice = vec![space("a", "x", 1), space("b", "x", 1)];
        assert_eq!(space_id("x", &twice), Err("2 spaces are named x; use one of their ids: a, b".into()));
        assert_eq!(space_id("y", &twice), Err("no space y; the spaces are x (a), x (b)".into()));
    }

    #[test]
    fn another_servers_window_with_the_same_ids_is_never_matched() {
        let (mut registry, sessions, spaces) = fixture();
        registry.put(Record { server: "dev".into(), ..window("w3", "n2", "s3") });
        registry.put_little(Little { id: "l3".into(), server: "dev".into(), space: "s1".into(), ..Default::default() });
        assert!(!registry.shows_session(LOCAL, "n2"));
        assert!(registry.shows_session("dev", "n2"));
        assert_eq!(registry.window_holding(LOCAL, "s3", &sessions), None);
        assert!(registry.little_showing(LOCAL, "s1").is_none());
        assert_eq!(window_id(&registry, LOCAL, "w3", &spaces), Err("no window w3; the windows are wheel (w1), Notes (w2)".into()));
        let answer = ls(&registry, LOCAL, &sessions, &spaces);
        assert_eq!(answer["windows"].as_array().map(Vec::len), Some(2));
        assert_eq!(answer["windows"][0]["server"], "local");
        assert_eq!(answer["background"], json!([{"id": "s3", "name": "site"}]));
        assert_eq!(answer["little"], json!([]));
        assert_eq!(ls(&registry, "dev", &sessions, &spaces)["windows"][0]["id"], "w3");
    }

    #[test]
    fn the_session_holding_a_space_is_found_by_its_spaces() {
        let (_, sessions, _) = fixture();
        assert_eq!(session_holding(&sessions, "s3").map(|s| s.id.as_str()), Some("n2"));
        assert!(session_holding(&sessions, "nowhere").is_none());
    }

    #[test]
    fn the_focused_window_is_the_last_key_else_the_newest() {
        let (mut registry, _, _) = fixture();
        assert_eq!(registry.focused().unwrap().id, "w2");
        registry.focused = Some("w1".into());
        assert_eq!(registry.focused().unwrap().id, "w1");
        registry.remove("w1");
        assert_eq!(registry.focused().unwrap().id, "w2");
    }
}
