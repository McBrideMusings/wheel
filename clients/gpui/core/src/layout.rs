//! wheeld's split tree (`Node` in proto/src/lib.rs) and its placement into rectangles.
use std::collections::HashMap;
use wheel_proto::{Node, PaneKind, PaneStatus, ServerMsg, SessionInfo, SpaceInfo};

/// Width or height of a divider between two panes, in points.
pub const GAP: f32 = 8.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Leaf {
    pub id: String,
    /// The kind's wire name (`empty`, `terminal`, `web`, `browser`, `agent`, or one this build
    /// does not know).
    pub kind: String,
    pub label: String,
    pub term: Option<String>,
    /// A browser pane's page.
    pub url: Option<String>,
    /// A web pane's artifact scope (`project` or `machine`); its name is the label.
    pub scope: Option<String>,
    /// An agent pane's agent and the harness it runs (`claude`, `codex`, `pi`).
    pub agent: Option<String>,
    pub harness: Option<String>,
    /// What the pane asks of the person, as the daemon last said: in the `status` listing, then
    /// `status_changed`; a `spaces` broadcast carries none and the client keeps what it holds.
    pub status: Option<PaneStatus>,
    /// The name a person or an agent gave the pane, and the title its program set.
    pub name: Option<String>,
    pub title: Option<String>,
    /// Set on a mirror (`PaneKind::Mirror`): every other field then describes the source it draws.
    pub mirror: Option<Mirror>,
    /// The conversations a coding agent in the pane has shown, oldest first, the last being the
    /// one it shows now: an agent pane's as wheeld's `visited` lists them, a terminal's agent's
    /// current one alone; empty from a wheeld that does not keep them.
    pub visited: Vec<String>,
    /// The pane sends no push of its own (`pane_push`).
    pub quiet: bool,
    /// A client keeps the pane's page loaded while no window shows it (`pane_pin`).
    pub pinned: bool,
    /// The program holding a terminal pane's foreground, as wheeld last sampled it.
    pub program: Option<wheel_proto::TermProgram>,
    /// A Files pane's real folder and, for a one-file pane, the real file in it.
    pub files: Option<(String, Option<String>, bool)>,
    /// The web page a plugin pane shows in place of a script (ADR-0080): its path under
    /// `/artifacts/<pane>/`.
    pub page: Option<String>,
}

/// What a mirror pane says about its source.
#[derive(Clone, Debug, PartialEq)]
pub struct Mirror {
    /// The source pane's id.
    pub source: String,
    /// `<source space> · <source pane's name>`, the mirror's header title.
    pub title: String,
}
#[derive(Clone, Debug, PartialEq)]
// Boxing Leaf would change every `Tree::Pane(leaf)` pattern; a tree holds few nodes.
#[allow(clippy::large_enum_variant)]
pub enum Tree {
    Pane(Leaf),
    Split { id: String, horizontal: bool, ratio: f64, a: Box<Tree>, b: Box<Tree> },
}

/// One split on the way from a tree's root down to a pane (`Tree::splits_to`).
#[derive(Clone, Debug, PartialEq)]
pub struct SplitStep {
    pub id: String,
    /// Whether the pane is in the split's first side.
    pub first: bool,
    pub ratio: f64,
    /// Whether the split lays its sides out left and right, so its ratio sets the pane's width.
    pub horizontal: bool,
}

impl Tree {
    /// Whether `pane` is one of this tree's panes.
    pub fn holds(&self, pane: &str) -> bool {
        self.leaf(pane).is_some()
    }
    fn leaf(&self, pane: &str) -> Option<&Leaf> {
        match self {
            Tree::Pane(leaf) => (leaf.id == pane).then_some(leaf),
            Tree::Split { a, b, .. } => a.leaf(pane).or_else(|| b.leaf(pane)),
        }
    }
    /// The splits from the root down to `pane`. None when the pane is not in this tree.
    pub fn splits_to(&self, pane: &str) -> Option<Vec<SplitStep>> {
        match self {
            Tree::Pane(leaf) => (leaf.id == pane).then(Vec::new),
            Tree::Split { id, horizontal, ratio, a, b } => {
                let (first, rest) = match a.splits_to(pane) {
                    Some(rest) => (true, rest),
                    None => (false, b.splits_to(pane)?),
                };
                let mut out = vec![SplitStep { id: id.clone(), first, ratio: *ratio, horizontal: *horizontal }];
                out.extend(rest);
                Some(out)
            }
        }
    }
}

/// One space as the daemon lists it.
#[derive(Clone, Debug, PartialEq)]
pub struct Space {
    pub id: String,
    pub name: String,
    /// The directory each pane holds, by pane id. The space has none of its own.
    pub dirs: HashMap<String, String>,
    pub root: Tree,
    /// The highest status among its panes, as the daemon computed it.
    pub status: Option<PaneStatus>,
    /// The trees popped out of the grid, each drawn as a card over it (`crate::popped`), and the
    /// panes in its tray, which nothing draws.
    pub popped: Vec<Tree>,
    pub backgrounded: Vec<Tree>,
    /// Where wheeld says each pane's card sits, by pane id, in grid coordinates (`SpaceInfo::frames`).
    pub frames: HashMap<String, Rect>,
    /// The space sends no pushes.
    pub muted: bool,
}

/// The directory each pane of `space` holds, by pane id, the grid's, the popped trees' and the tray's.
fn pane_dirs(space: &SpaceInfo) -> HashMap<String, String> {
    fn walk(node: &Node, out: &mut HashMap<String, String>) {
        match node {
            Node::Pane { id, cwd: Some(cwd), .. } => {
                out.insert(id.clone(), cwd.clone());
            }
            Node::Pane { .. } => {}
            Node::Split { a, b, .. } => {
                walk(a, out);
                walk(b, out);
            }
        }
    }
    let mut out = HashMap::new();
    for tree in space.trees() {
        walk(tree, &mut out);
    }
    out
}

impl Space {
    /// The directory `pane` holds; None for a pane that holds none (a browser, a mirror).
    pub fn pane_dir(&self, pane: &str) -> Option<&str> {
        self.dirs.get(pane).map(String::as_str)
    }
    /// The space's folder as the person sees it: its first pane's directory (the top left, first
    /// in reading order), empty when that pane holds none.
    pub fn dir(&self) -> &str {
        leaves_of(&self.root).first().and_then(|l| self.pane_dir(&l.id)).unwrap_or_default()
    }
    /// Every pane the space holds: the grid's, the popped trees' and the tray's.
    pub fn all(&self) -> impl Iterator<Item = &Leaf> {
        self.trees().flat_map(leaves_of)
    }
    fn trees(&self) -> impl Iterator<Item = &Tree> {
        self.shown_trees().chain(&self.backgrounded)
    }
    fn shown_trees(&self) -> impl Iterator<Item = &Tree> {
        std::iter::once(&self.root).chain(&self.popped)
    }
    /// Every tree the space holds, to change: the grid, the popped trees and the tray's.
    pub fn trees_mut(&mut self) -> impl Iterator<Item = &mut Tree> {
        std::iter::once(&mut self.root).chain(self.popped.iter_mut()).chain(self.backgrounded.iter_mut())
    }
    /// Every pane this space draws: the grid's, then each popped tree's.
    pub fn shown(&self) -> impl Iterator<Item = &Leaf> {
        self.shown_trees().flat_map(leaves_of)
    }
    /// Where `pane` is in this space: `grid`, `popped` or `backgrounded`; none when it is not here.
    pub fn site_of(&self, pane: &str) -> Option<wheel_proto::PaneSite> {
        let holds = |t: &Tree| t.holds(pane);
        if holds(&self.root) {
            Some(wheel_proto::PaneSite::Grid)
        } else if self.popped.iter().any(holds) {
            Some(wheel_proto::PaneSite::Popped)
        } else if self.backgrounded.iter().any(holds) {
            Some(wheel_proto::PaneSite::Backgrounded)
        } else {
            None
        }
    }
}

/// A server's spaces and where each pane and agent is in them. The list changes only through this
/// type, so the places always match it.
#[derive(Default)]
pub struct Spaces {
    list: Vec<Space>,
    /// Each pane's space, by pane id.
    panes: HashMap<String, usize>,
    /// The panes that show each agent, mirrors included, in layout order.
    agents: HashMap<String, Vec<String>>,
}

impl std::ops::Deref for Spaces {
    type Target = [Space];
    fn deref(&self) -> &[Space] {
        &self.list
    }
}

impl From<Vec<Space>> for Spaces {
    fn from(list: Vec<Space>) -> Self {
        let (mut panes, mut agents) = (HashMap::new(), HashMap::<String, Vec<String>>::new());
        for (at, space) in list.iter().enumerate() {
            for leaf in space.all() {
                panes.entry(leaf.id.clone()).or_insert(at);
                if let Some(agent) = &leaf.agent {
                    agents.entry(agent.clone()).or_default().push(leaf.id.clone());
                }
            }
        }
        Self { list, panes, agents }
    }
}

impl Spaces {
    /// The space holding `pane`: in its grid, popped out or in its tray.
    pub fn holding(&self, pane: &str) -> Option<&Space> {
        self.panes.get(pane).map(|at| &self.list[*at])
    }
    pub fn pane(&self, pane: &str) -> Option<&Leaf> {
        self.holding(pane)?.trees().find_map(|t| t.leaf(pane))
    }
    /// `pane`, unless it is in a tray, which nothing draws.
    pub fn shown_pane(&self, pane: &str) -> Option<&Leaf> {
        self.holding(pane)?.shown_trees().find_map(|t| t.leaf(pane))
    }
    pub fn site_of(&self, pane: &str) -> Option<wheel_proto::PaneSite> {
        self.holding(pane)?.site_of(pane)
    }
    /// The panes that show `agent`, in layout order.
    pub fn showing<'a>(&'a self, agent: &str) -> impl Iterator<Item = &'a Leaf> {
        self.agents.get(agent).into_iter().flatten().filter_map(|pane| self.pane(pane))
    }
    /// The first pane drawn that shows `agent`: none when every one is in a tray.
    pub fn shown_agent(&self, agent: &str) -> Option<&Leaf> {
        self.showing(agent).find(|l| self.shown_pane(&l.id).is_some())
    }
    pub fn holds_agent(&self, agent: &str) -> bool {
        self.agents.contains_key(agent)
    }
    pub fn all(&self) -> impl Iterator<Item = &Leaf> {
        self.list.iter().flat_map(Space::all)
    }
    pub fn shown(&self) -> impl Iterator<Item = &Leaf> {
        self.list.iter().flat_map(Space::shown)
    }
    pub fn apply_status(&mut self, space: &str, pane: Option<&str>, status: Option<PaneStatus>, space_status: Option<PaneStatus>) {
        apply_status(&mut self.list, space, pane, status, space_status);
    }
    pub fn clear_statuses(&mut self) {
        clear_statuses(&mut self.list);
    }
    /// The card holding `panes` sits at `frame` in `space`.
    pub fn set_frame(&mut self, space: &str, panes: &[&Leaf], frame: Rect) {
        if let Some(s) = self.list.iter_mut().find(|s| s.id == space) {
            s.frames.extend(panes.iter().map(|l| (l.id.clone(), frame)));
        }
    }
}

/// Every pane of the spaces `ids` names.
pub fn panes_in(spaces: &[Space], ids: &[String]) -> Vec<String> {
    spaces.iter().filter(|s| ids.contains(&s.id)).flat_map(|s| s.all().map(|l| l.id.clone())).collect()
}

/// The daemon's split tree as the view draws it.
impl From<&Node> for Tree {
    fn from(node: &Node) -> Self {
        match node {
            Node::Split { id, axis, ratio, a, b, .. } => Tree::Split {
                id: id.clone(),
                horizontal: *axis == wheel_proto::Axis::Horizontal,
                ratio: *ratio,
                a: Box::new(Tree::from(a.as_ref())),
                b: Box::new(Tree::from(b.as_ref())),
            },
            Node::Pane { id, kind, status, name, title, quiet, pinned, cwd, .. } => {
                let mut leaf = Leaf { id: id.clone(), kind: String::new(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: None, status: status.clone(), name: name.clone(), title: title.clone(), visited: vec![], mirror: None, quiet: *quiet, pinned: *pinned, program: None, files: None, page: None };
                leaf.show(kind, cwd.as_deref());
                Tree::Pane(leaf)
            }
        }
    }
}

/// A page wheeld serves for a pane: whose browser storage it keeps, and where it opens under
/// `/artifacts/<pane>/`.
#[derive(Clone, Debug, PartialEq)]
pub struct ServedPage {
    /// An artifact's name, or `plugin/<plugin>`, which no artifact can be called.
    pub name: String,
    pub scope: String,
    pub path: String,
}

impl Leaf {
    /// The page wheeld serves for this pane: a web pane's artifact, or the page a plugin pane's
    /// manifest names. None for a pane that shows neither.
    pub fn served_page(&self) -> Option<ServedPage> {
        match (self.kind.as_str(), &self.page) {
            ("web", _) => Some(ServedPage { name: self.label.clone(), scope: self.scope.clone().unwrap_or_else(|| "project".into()), path: String::new() }),
            ("plugin", Some(path)) => {
                let plugin = self.label.split('/').next().unwrap_or_default();
                Some(ServedPage { name: format!("plugin/{plugin}"), scope: "project".into(), path: path.clone() })
            }
            _ => None,
        }
    }

    /// Fill in what the pane shows from its kind. A mirror is `mirror` until [`resolve_mirrors`]
    /// fills it in from its source.
    fn show(&mut self, kind: &PaneKind, cwd: Option<&str>) {
        let leaf = self;
                match kind {
                    PaneKind::Empty { .. } => leaf.kind = "empty".into(),
                    PaneKind::Terminal { term, agent, program, .. } => {
                        leaf.kind = "terminal".into();
                        leaf.term = Some(term.clone());
                        leaf.program = program.as_deref().cloned();
                        // The coding agent the shell runs, as its harness.
                        leaf.harness = agent.as_ref().map(|a| a.name.clone());
                        leaf.visited = agent.iter().map(|a| a.conversation.clone()).collect();
                        leaf.label = cwd.unwrap_or_default().to_string();
                    }
                    PaneKind::Web { artifact, .. } => {
                        leaf.kind = "web".into();
                        leaf.label = artifact.name().to_owned();
                        leaf.scope = Some(scope_name(artifact.scope()));
                    }
                    PaneKind::Browser { url, .. } => {
                        leaf.kind = "browser".into();
                        leaf.label = url.clone();
                        leaf.url = Some(url.clone());
                    }
                    PaneKind::Agent { agent, harness, visited, .. } => {
                        leaf.kind = "agent".into();
                        leaf.agent = Some(agent.clone());
                        leaf.harness = Some(harness.clone());
                        leaf.visited = visited.clone();
                    }
                    PaneKind::Plugin { plugin, pane, page, .. } => {
                        leaf.kind = "plugin".into();
                        leaf.page = page.clone();
                        leaf.label = format!("{plugin}/{pane}");
                    }
                    PaneKind::Mirror { .. } => leaf.kind = "mirror".into(),
                    PaneKind::Settings { .. } => {
                        leaf.kind = "settings".into();
                        leaf.label = "Settings".into();
                    }
                    PaneKind::Files { root, file, free, .. } => {
                        leaf.kind = "files".into();
                        leaf.label = file.clone().unwrap_or_else(|| root.clone());
                        leaf.files = Some((root.clone(), file.clone(), *free));
                    }
                    PaneKind::Unknown(pane) => leaf.kind = pane.kind().to_owned(),
                }
    }
}

/// Draw each mirror as its source: the source's kind, terminal, agent, page or artifact, with the
/// mirror's own id, so its views attach to the source's content and its header names the source.
/// A mirror whose source is gone stays kind `mirror`, which draws as an unknown pane.
fn resolve_mirrors(trees: &mut Tree, wire: &[SpaceInfo]) {
    match trees {
        Tree::Split { a, b, .. } => {
            resolve_mirrors(a, wire);
            resolve_mirrors(b, wire);
        }
        Tree::Pane(leaf) if leaf.kind == "mirror" => {
            let Some((source, kind)) = wheel_proto::shown_pane(wire, &leaf.id).filter(|(s, _)| *s != leaf.id) else { return };
            let space = wire.iter().find(|s| s.site_of(source).is_some());
            let named = space.and_then(|s| s.trees().find_map(|t| named_in(t, source)));
            let shown = named.unwrap_or_else(|| wire_kind(kind));
            leaf.show(kind, space.and_then(|s| s.pane_cwd(source)));
            leaf.mirror = Some(Mirror { source: source.to_owned(), title: format!("{} · {shown}", space.map(|s| s.name.as_str()).unwrap_or_default()) });
        }
        Tree::Pane(_) => {}
    }
}

/// The name or title of leaf `pane` in `node`.
fn named_in(node: &Node, pane: &str) -> Option<String> {
    match node {
        Node::Pane { id, name, title, .. } if id == pane => name.clone().or_else(|| title.clone()),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => named_in(a, pane).or_else(|| named_in(b, pane)),
    }
}

/// The wire name of a kind, for a header with no name to show.
fn wire_kind(kind: &PaneKind) -> String {
    serde_json::to_value(kind).ok().and_then(|v| v["kind"].as_str().map(str::to_owned)).unwrap_or_default()
}

/// An artifact scope's wire name (`project`, `machine`).
fn scope_name(scope: wheel_proto::ArtifactScope) -> String {
    match scope {
        wheel_proto::ArtifactScope::Project => "project".into(),
        wheel_proto::ArtifactScope::Machine => "machine".into(),
    }
}

/// A named, ordered group of spaces (ADR-0021).
#[derive(Clone, Debug, PartialEq)]
pub struct Session {
    pub id: String,
    pub name: String,
    /// Its spaces' ids, in order.
    pub spaces: Vec<String>,
}

/// What wheeld holds: the spaces and the sessions that group them.
#[derive(Clone, Debug, Default)]
pub struct Layout {
    pub spaces: Vec<Space>,
    pub sessions: Vec<Session>,
}

impl Layout {
    fn new(spaces: &[SpaceInfo], sessions: &[SessionInfo]) -> Self {
        let mut layout = Self {
            spaces: spaces.iter().map(|s| Space { id: s.id.clone(), name: s.name.clone(), dirs: pane_dirs(s), root: Tree::from(&s.root), status: s.status.clone(), popped: s.popped.iter().map(Tree::from).collect(), backgrounded: s.backgrounded.iter().map(Tree::from).collect(), frames: s.frames.iter().map(|(p, f)| (p.clone(), Rect { x: f.x as f32, y: f.y as f32, w: f.w as f32, h: f.h as f32 })).collect(), muted: s.muted }).collect(),
            sessions: sessions.iter().map(|s| Session { id: s.id.clone(), name: s.name.clone(), spaces: s.spaces.clone() }).collect(),
        };
        for space in &mut layout.spaces {
            for tree in space.trees_mut() {
                resolve_mirrors(tree, spaces);
            }
        }
        layout
    }
}

impl Layout {
    /// A `spaces` broadcast carries no statuses (they change without the layout changing), so a
    /// space or pane still there keeps the status `old` held for it.
    pub fn keep_statuses(&mut self, old: &[Space]) {
        for space in &mut self.spaces {
            let Some(was) = old.iter().find(|o| o.id == space.id) else { continue };
            if space.status.is_none() {
                space.status = was.status.clone();
            }
            let held: HashMap<&str, &Option<PaneStatus>> = was.all().map(|l| (l.id.as_str(), &l.status)).collect();
            for tree in space.trees_mut() {
                set_leaf_status(tree, &|leaf| {
                    if leaf.status.is_none() && let Some(status) = held.get(leaf.id.as_str()) {
                        leaf.status = (*status).clone();
                    }
                });
            }
        }
    }
}

/// Whether `new` is `old` but for the programs in front of terminals, which wheeld samples every
/// two seconds and which no pane body draws.
pub fn only_programs_differ(old: &[Space], new: &[Space]) -> bool {
    let without = |spaces: &[Space]| {
        let mut spaces = spaces.to_vec();
        for space in &mut spaces {
            for tree in space.trees_mut() {
                set_leaf_status(tree, &|leaf| leaf.program = None);
            }
        }
        spaces
    };
    old != new && without(old) == without(new)
}

/// Apply a `status_changed` to `spaces`: `pane` is none when only the space's status changed.
pub fn apply_status(spaces: &mut [Space], space: &str, pane: Option<&str>, status: Option<PaneStatus>, space_status: Option<PaneStatus>) {
    let Some(s) = spaces.iter_mut().find(|s| s.id == space) else { return };
    s.status = space_status;
    if let Some(pane) = pane {
        for tree in s.trees_mut() {
            set_leaf_status(tree, &|leaf| {
                if leaf.id == pane {
                    leaf.status = status.clone();
                }
            });
        }
    }
}

/// Drop every status: the server that reported them has stopped, so nothing they name still runs.
pub fn clear_statuses(spaces: &mut [Space]) {
    for space in spaces {
        space.status = None;
        for tree in space.trees_mut() {
            set_leaf_status(tree, &|leaf| leaf.status = None);
        }
    }
}

fn set_leaf_status(tree: &mut Tree, f: &dyn Fn(&mut Leaf)) {
    match tree {
        Tree::Pane(leaf) => f(leaf),
        Tree::Split { a, b, .. } => {
            set_leaf_status(a, f);
            set_leaf_status(b, f);
        }
    }
}

/// The layout in a `status` reply or a `spaces` broadcast.
pub fn parse_layout(message: &ServerMsg) -> Option<Layout> {
    match message {
        ServerMsg::Status { spaces, sessions, .. } | ServerMsg::Spaces { spaces, sessions, .. } => Some(Layout::new(spaces, sessions)),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}
pub struct Divider {
    pub split: String,
    pub horizontal: bool,
    pub rect: Rect,
    /// The area of the split this divider belongs to; a drag measures its ratio against it.
    pub parent: Rect,
}
#[derive(Clone)]
pub struct Placed {
    pub leaf: Leaf,
    pub rect: Rect,
}

/// Binary split tree to rectangles. `ratio` is the share of the area less one gap that `a`
/// takes; `overrides` holds ratios being dragged and not yet confirmed by the daemon.
pub fn place(tree: &Tree, rect: Rect, overrides: &HashMap<String, f64>, leaves: &mut Vec<Placed>, dividers: &mut Vec<Divider>) {
    match tree {
        Tree::Pane(leaf) => leaves.push(Placed { leaf: leaf.clone(), rect }),
        Tree::Split { id, horizontal, ratio, a, b } => {
            let ratio = overrides.get(id).copied().unwrap_or(*ratio) as f32;
            if *horizontal {
                let aw = ((rect.w - GAP) * ratio).round();
                place(a, Rect { w: aw, ..rect }, overrides, leaves, dividers);
                dividers.push(Divider { split: id.clone(), horizontal: true, rect: Rect { x: rect.x + aw, w: GAP, ..rect }, parent: rect });
                place(b, Rect { x: rect.x + aw + GAP, w: rect.w - aw - GAP, ..rect }, overrides, leaves, dividers);
            } else {
                let ah = ((rect.h - GAP) * ratio).round();
                place(a, Rect { h: ah, ..rect }, overrides, leaves, dividers);
                dividers.push(Divider { split: id.clone(), horizontal: false, rect: Rect { y: rect.y + ah, h: GAP, ..rect }, parent: rect });
                place(b, Rect { y: rect.y + ah + GAP, h: rect.h - ah - GAP, ..rect }, overrides, leaves, dividers);
            }
        }
    }
}

/// Every pane of a tree, in layout order.
pub fn leaves_of(tree: &Tree) -> Vec<&Leaf> {
    // One list for the whole tree: this runs many times a frame.
    fn push<'a>(tree: &'a Tree, out: &mut Vec<&'a Leaf>) {
        match tree {
            Tree::Pane(leaf) => out.push(leaf),
            Tree::Split { a, b, .. } => {
                push(a, out);
                push(b, out);
            }
        }
    }
    let mut out = vec![];
    push(tree, &mut out);
    out
}

/// The ratio a resize key's `step` asks of a split at `ratio`, within the daemon's 0.1 to 0.9
/// range. None when that range would move the divider the other way or not at all: balancing
/// leaves a split of many panes outside it.
pub fn stepped_ratio(ratio: f64, step: f64) -> Option<f64> {
    let to = (ratio + step).clamp(0.1, 0.9);
    ((to - ratio) * step > 0.0).then_some(to)
}

/// The ratio a pointer at `(x, y)` asks of a split, within the daemon's 0.1 to 0.9 range.
pub fn drag_ratio(horizontal: bool, parent: Rect, x: f32, y: f32) -> f64 {
    let ratio = if horizontal { (x - parent.x) / (parent.w - GAP) } else { (y - parent.y) / (parent.h - GAP) };
    f64::from(ratio).clamp(0.1, 0.9)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_program_in_a_terminal_is_the_only_difference_a_body_need_not_draw() {
        let space = |program: Option<&str>, name: Option<&str>| {
            let mut leaf = Leaf { id: "p1".into(), kind: "terminal".into(), label: String::new(), term: Some("t1".into()), url: None, scope: None, agent: None, harness: None, status: None, name: name.map(Into::into), title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None };
            leaf.program = program.map(|p| wheel_proto::TermProgram { name: p.into(), path: String::new(), argv0: String::new(), script: None });
            vec![Space { id: "s1".into(), name: "one".into(), dirs: Default::default(), root: Tree::Pane(leaf), status: None, popped: vec![], backgrounded: vec![], frames: Default::default(), muted: false }]
        };
        assert!(only_programs_differ(&space(Some("bash"), None), &space(Some("sleep"), None)));
        assert!(!only_programs_differ(&space(Some("bash"), None), &space(Some("bash"), None)));
        assert!(!only_programs_differ(&space(Some("bash"), None), &space(Some("sleep"), Some("build"))));
    }

    #[test]
    fn a_plugin_pane_with_a_page_is_served_and_one_with_a_script_is_not() {
        let leaf = |more: &str| {
            let node: Node = serde_json::from_str(&format!(r#"{{"node":"pane","id":"p1","kind":"plugin","plugin":"demo","pane":"main"{more}}}"#)).unwrap();
            let Tree::Pane(leaf) = Tree::from(&node) else { panic!("a pane is a leaf") };
            leaf
        };
        assert_eq!(leaf("").served_page(), None);
        let page = leaf(r#","page":"web/index.html""#).served_page().unwrap();
        assert_eq!((page.name.as_str(), page.path.as_str()), ("plugin/demo", "web/index.html"));
    }

    #[test]
    fn spaces_find_a_pane_and_an_agent_wherever_they_are() {
        let agent = |id: &str, agent: &str| node(json!({"node":"pane","id":id,"kind":"agent","agent":agent,"harness":"claude"}));
        let space = |id: &str, root, popped, backgrounded| Space { id: id.into(), name: id.into(), dirs: Default::default(), root, status: None, popped, backgrounded, frames: Default::default(), muted: false };
        let mut spaces = Spaces::from(vec![space("s1", tree(), vec![agent("p4", "w1")], vec![agent("p5", "w2")]), space("s2", agent("p6", "w1"), vec![], vec![])]);
        let holder = |pane: &str| spaces.holding(pane).map(|s| s.id.as_str());
        assert_eq!([holder("p3"), holder("p5"), holder("p6"), holder("p9")], [Some("s1"), Some("s1"), Some("s2"), None]);
        assert_eq!(spaces.site_of("p4"), Some(wheel_proto::PaneSite::Popped));
        assert_eq!(spaces.pane("p2").map(|l| l.kind.as_str()), Some("terminal"));
        assert!(spaces.pane("p5").is_some() && spaces.shown_pane("p5").is_none(), "a tray's pane is held and not shown");
        assert_eq!(spaces.showing("w1").map(|l| l.id.as_str()).collect::<Vec<_>>(), ["p4", "p6"]);
        assert!(spaces.shown_agent("w2").is_none() && spaces.holds_agent("w2") && !spaces.holds_agent("w3"));
        spaces.apply_status("s2", Some("p6"), Some(PaneStatus::Done), None);
        assert_eq!(spaces.pane("p6").and_then(|l| l.status.clone()), Some(PaneStatus::Done));
    }

    #[test]
    fn a_stopped_server_leaves_no_status() {
        let leaf = |status| Tree::Pane(Leaf { id: "p1".into(), kind: "agent".into(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: None, status, name: None, title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None });
        let working = Some(PaneStatus::Working { progress: None, note: None, phase: Default::default() });
        let mut spaces = vec![Space { id: "s1".into(), name: "s".into(), dirs: Default::default(), root: leaf(working.clone()), status: working.clone(), popped: vec![leaf(working)], backgrounded: vec![], frames: Default::default(), muted: false }];
        clear_statuses(&mut spaces);
        assert!(spaces[0].status.is_none() && spaces[0].all().all(|l| l.status.is_none()));
    }
    use serde_json::json;

    /// A tree as wheeld sends it, read through the proto crate.
    fn node(wire: serde_json::Value) -> Tree {
        Tree::from(&serde_json::from_value::<Node>(wire).unwrap())
    }
    fn tree() -> Tree {
        node(json!({"node":"split","id":"x1","axis":"horizontal","ratio":0.5,
            "a":{"node":"pane","id":"p1","kind":"web","scope":"project","name":"page"},
            "b":{"node":"split","id":"x2","axis":"vertical","ratio":0.25,
                "a":{"node":"pane","id":"p2","kind":"terminal","term":"t1","cwd":"/tmp"},
                "b":{"node":"pane","id":"p3","kind":"browser","url":"about:blank"}}}))
    }
    fn scene(overrides: &HashMap<String, f64>) -> (Vec<Placed>, Vec<Divider>) {
        let (mut leaves, mut dividers) = (vec![], vec![]);
        place(&tree(), Rect { x: 0., y: 10., w: 1008., h: 508. }, overrides, &mut leaves, &mut dividers);
        (leaves, dividers)
    }

    #[test]
    fn places_every_leaf_and_divider() {
        let (leaves, dividers) = scene(&HashMap::new());
        let rects: Vec<_> = leaves.iter().map(|p| (p.leaf.id.as_str(), p.rect)).collect();
        assert_eq!(rects[0], ("p1", Rect { x: 0., y: 10., w: 500., h: 508. }));
        assert_eq!(rects[1], ("p2", Rect { x: 508., y: 10., w: 500., h: 125. }));
        assert_eq!(rects[2], ("p3", Rect { x: 508., y: 143., w: 500., h: 375. }));
        assert_eq!(dividers.len(), 2);
        assert_eq!(dividers[0].rect, Rect { x: 500., y: 10., w: GAP, h: 508. });
        assert_eq!(dividers[1].rect, Rect { x: 508., y: 135., w: 500., h: GAP });
    }

    #[test]
    fn every_kind_keeps_what_the_view_draws() {
        let leaves: Vec<_> = leaves_of(&tree()).into_iter().cloned().collect();
        assert_eq!(leaves[0], Leaf { id: "p1".into(), kind: "web".into(), label: "page".into(), term: None, url: None, scope: Some("project".into()), agent: None, harness: None, status: None, name: None, title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None });
        assert_eq!(leaves[1], Leaf { id: "p2".into(), kind: "terminal".into(), label: "/tmp".into(), term: Some("t1".into()), url: None, scope: None, agent: None, harness: None, status: None, name: None, title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None });
        assert_eq!(leaves[2], Leaf { id: "p3".into(), kind: "browser".into(), label: "about:blank".into(), term: None, url: Some("about:blank".into()), scope: None, agent: None, harness: None, status: None, name: None, title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None });
        let agent = node(json!({"node":"pane","id":"p4","kind":"agent","agent":"w1","harness":"claude"}));
        assert_eq!(agent, Tree::Pane(Leaf { id: "p4".into(), kind: "agent".into(), label: String::new(), term: None, url: None, scope: None, agent: Some("w1".into()), harness: Some("claude".into()), status: None, name: None, title: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None }));
        // A shell running a coding agent carries the agent as its harness.
        let shell = node(json!({"node":"pane","id":"p5","kind":"terminal","term":"t2","agent":{"name":"codex","conversation":"c1"}}));
        assert_eq!(shell, Tree::Pane(Leaf { id: "p5".into(), kind: "terminal".into(), label: String::new(), term: Some("t2".into()), url: None, scope: None, agent: None, harness: Some("codex".into()), status: None, name: None, title: None, visited: vec!["c1".into()], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None }));
        // A pane made quiet (`pane_push`) says so; one that sends pushes omits the field.
        let Tree::Pane(quiet) = node(json!({"node":"pane","id":"p6","kind":"empty","quiet":true})) else { panic!() };
        assert!(quiet.quiet);
    }

    #[test]
    fn leaves_and_gaps_tile_the_area_without_overlap() {
        let (leaves, _) = scene(&HashMap::new());
        let (a, b) = (leaves[0].rect, leaves[1].rect);
        assert_eq!(a.x + a.w + GAP, b.x);
    }

    #[test]
    fn a_resize_key_never_moves_a_divider_the_other_way() {
        assert_eq!(stepped_ratio(0.5, 0.25), Some(0.75));
        assert_eq!(stepped_ratio(0.09, -0.05), None);
        assert!(stepped_ratio(0.09, 0.05).is_some_and(|r| r > 0.09));
        assert_eq!(stepped_ratio(0.9, 0.05), None);
    }

    #[test]
    fn an_override_replaces_the_daemon_ratio() {
        let (leaves, _) = scene(&HashMap::from([("x1".to_owned(), 0.8)]));
        assert_eq!(leaves[0].rect.w, 800.);
        assert_eq!(leaves[1].rect.x, 808.);
    }

    #[test]
    fn a_drag_stays_inside_the_daemons_range() {
        let parent = Rect { x: 0., y: 0., w: 1008., h: 508. };
        assert_eq!(drag_ratio(true, parent, -50., 0.), 0.1);
        assert_eq!(drag_ratio(true, parent, 5000., 0.), 0.9);
        assert_eq!(drag_ratio(true, parent, 500., 0.), 0.5);
        assert_eq!(drag_ratio(false, parent, 0., 250.), 0.5);
    }

    #[test]
    fn a_mirror_draws_its_source_and_names_it() {
        let spaces: Vec<SpaceInfo> = serde_json::from_value(json!([
            {"id":"s1","name":"kennel","cwd":"/k","root":{"node":"pane","id":"p1","kind":"terminal","term":"t1","pane_name":"codex"}},
            {"id":"s2","name":"orch","cwd":"/o","root":{"node":"split","id":"x1","axis":"horizontal","ratio":0.5,
                "a":{"node":"pane","id":"p2","kind":"mirror","source":"p1"},
                "b":{"node":"pane","id":"p3","kind":"mirror","source":"p9"}}}
        ])).unwrap();
        let layout = Layout::new(&spaces, &[]);
        let leaves = leaves_of(&layout.spaces[1].root);
        assert_eq!((leaves[0].id.as_str(), leaves[0].kind.as_str(), leaves[0].term.as_deref()), ("p2", "terminal", Some("t1")));
        assert_eq!(leaves[0].mirror, Some(Mirror { source: "p1".into(), title: "kennel · codex".into() }));
        // A mirror whose source is gone stays a mirror, drawn as a kind this client cannot show.
        assert_eq!((leaves[1].kind.as_str(), leaves[1].mirror.is_none()), ("mirror", true));
    }

    #[test]
    fn unknown_kinds_survive_parsing() {
        let leaf = node(json!({"node":"pane","id":"p9","kind":"hologram"}));
        assert_eq!(leaf, Tree::Pane(Leaf { id: "p9".into(), kind: "hologram".into(), label: String::new(), term: None, url: None, scope: None, agent: None, harness: None, name: None, title: None, status: None, visited: vec![], mirror: None, quiet: false, pinned: false, program: None, files: None, page: None }));
    }

    #[test]
    fn a_spaces_broadcast_round_trips_and_gives_the_layout() {
        let wire = json!({"ev":"spaces","rev":0,"spaces":[{"id":"s1","name":"wheel","root":{"node":"pane","id":"p1","kind":"empty"}}],
            "sessions":[{"id":"n1","name":"Main","spaces":["s1"]}]});
        let message: ServerMsg = serde_json::from_value(wire.clone()).unwrap();
        assert_eq!(serde_json::to_value(&message).unwrap(), wire);
        let layout = parse_layout(&message).unwrap();
        assert_eq!(layout.spaces[0].name, "wheel");
        assert_eq!(layout.sessions, [Session { id: "n1".into(), name: "Main".into(), spaces: vec!["s1".into()] }]);
    }

    #[test]
    fn the_layout_comes_from_status_and_broadcast_only() {
        let status = crate::daemon::tests::status_frame(wheel_proto::COMPAT);
        let message: ServerMsg = serde_json::from_str(&status).unwrap();
        assert!(matches!(&message, ServerMsg::Status { protocol, .. } if *protocol == wheel_proto::PROTOCOL_VERSION));
        assert_eq!(serde_json::from_str::<serde_json::Value>(&serde_json::to_string(&message).unwrap()).unwrap()["spaces"], serde_json::from_str::<serde_json::Value>(&status).unwrap()["spaces"]);
        assert_eq!(parse_layout(&message).unwrap().spaces[0].id, "s1");
        assert!(parse_layout(&ServerMsg::SpaceFocused { space: "s1".into(), pane: None }).is_none());
    }

    #[test]
    fn statuses_come_from_the_listing_survive_a_broadcast_and_follow_status_changed() {
        let agent = |status: serde_json::Value| json!({"node":"pane","id":"p4","kind":"agent","agent":"w1","harness":"claude","status":status});
        let listing = |status: serde_json::Value| serde_json::from_value::<Vec<SpaceInfo>>(json!([{"id":"s1","name":"w","cwd":"/w","root":agent(status),"status":{"kind":"working"}}])).unwrap();
        let mut layout = Layout::new(&listing(json!({"kind":"working"})), &[]);
        assert_eq!(leaves_of(&layout.spaces[0].root)[0].status, Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        assert_eq!(layout.spaces[0].status, Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        // A broadcast carries none: the client keeps what it held.
        let mut broadcast = Layout::new(&serde_json::from_value::<Vec<SpaceInfo>>(json!([{"id":"s1","name":"w","cwd":"/w","root":{"node":"pane","id":"p4","kind":"agent","agent":"w1","harness":"claude"}}])).unwrap(), &[]);
        broadcast.keep_statuses(&layout.spaces);
        assert_eq!(leaves_of(&broadcast.spaces[0].root)[0].status, Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        assert_eq!(broadcast.spaces[0].status, Some(PaneStatus::Working { progress: None, note: None, phase: None }));
        apply_status(&mut layout.spaces, "s1", Some("p4"), Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("Bash: rm".into()) }), Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("Bash: rm".into()) }));
        assert_eq!(leaves_of(&layout.spaces[0].root)[0].status, Some(PaneStatus::NeedsYou { waiting: 1, reason: Some("Bash: rm".into()) }));
        apply_status(&mut layout.spaces, "s1", None, None, None);
        assert_eq!(layout.spaces[0].status, None);
        assert!(leaves_of(&layout.spaces[0].root)[0].status.is_some());
    }

    #[test]
    fn a_popped_or_backgrounded_pane_follows_status_changed_and_keeps_it_through_a_broadcast() {
        let pane = |id: &str| json!({"node":"pane","id":id,"kind":"agent","agent":id,"harness":"claude"});
        let listing = serde_json::from_value::<Vec<SpaceInfo>>(json!([{"id":"s1","name":"w","cwd":"/w","root":pane("p1"),"popped":[pane("p2")],"backgrounded":[pane("p3")]}])).unwrap();
        let mut layout = Layout::new(&listing, &[]);
        let asks = Some(PaneStatus::NeedsYou { waiting: 1, reason: None });
        for p in ["p2", "p3"] {
            apply_status(&mut layout.spaces, "s1", Some(p), asks.clone(), asks.clone());
        }
        let status_of = |l: &Layout, p: &str| l.spaces[0].all().find(|leaf| leaf.id == p).and_then(|leaf| leaf.status.clone());
        assert_eq!((status_of(&layout, "p2"), status_of(&layout, "p3")), (asks.clone(), asks.clone()));
        let mut broadcast = Layout::new(&listing, &[]);
        broadcast.keep_statuses(&layout.spaces);
        assert_eq!((status_of(&broadcast, "p1"), status_of(&broadcast, "p2"), status_of(&broadcast, "p3")), (None, asks.clone(), asks));
    }
}

/// The pane folder picker's card over the pane at `pane`, whose title line is `top` high, in a
/// window `win_w` by `win_h`: under the title and inside the pane, past it only where the pane is
/// too small to hold a usable picker, and never past the window.
pub fn picker_card(pane: Rect, top: f32, win_w: f32, win_h: f32) -> Rect {
    let w = (pane.w - 12.).clamp(360., 560.).min(win_w - 16.).max(0.);
    let h = (pane.h - top - 16.).clamp(200., 420.).min(win_h - 16.).max(0.);
    let x = (pane.x + (pane.w - w) / 2.).min(win_w - 8. - w).max(8.);
    let y = (pane.y + top + 8.).min(win_h - 8. - h).max(8.);
    Rect { x, y, w, h }
}

#[cfg(test)]
mod picker_card_tests {
    use super::*;

    #[test]
    fn the_card_stays_in_its_pane_and_in_the_window() {
        let at = |x, y, w, h| {
            let r = picker_card(Rect { x, y, w, h }, 22., 1200., 800.);
            (r.x, r.y, r.w, r.h)
        };
        assert_eq!(at(600., 30., 600., 700.), (620., 60., 560., 420.));
        assert_eq!(at(0., 30., 400., 300.), (8., 60., 388., 262.));
        // Too small to hold it: the card keeps a usable size and stays on screen.
        assert_eq!(at(1000., 700., 200., 80.), (832., 592., 360., 200.));
    }
}
