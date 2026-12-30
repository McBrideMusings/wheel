//! Spaces: one per project, each a split tree of panes (after Ghostty's SplitTree). The daemon
//! owns the layout (ADR-0001), saves it after every change, and broadcasts it to every client.
//! Every caller — a client op or the CLI — changes it through the `AppState`
//! methods here.

use crate::balance;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use wheel_proto::{
    AgentPermissions, ArtifactRef, ArtifactScope, Axis, ContextUse, Dir, Extra, MoveTarget,
    NewPaneKind, Node, PaneKind, PaneSite, PluginPaneRef, ServerMsg, AgentState, SessionInfo, SpaceInfo, StartKind,
};

use crate::pty::Term;
use crate::reload::Before;
use crate::render::Side;
use crate::resume::Harness;
use crate::server::{AgentStart, AppState, Owner, Unfinisheds};
use crate::settings::{page, HOMEPAGE, PLACEMENT, SESSIONS_CLOSE_EMPTY};

/// A pane's place in `AppState::agent_starts` while its agent starts; dropping it frees the pane.
struct StartClaim<'a> {
    starts: &'a Mutex<HashSet<String>>,
    pane: String,
}

impl<'a> StartClaim<'a> {
    fn take(
        starts: &'a Mutex<HashSet<String>>,
        pane: &str,
    ) -> Result<Self, String> {
        if !starts.lock().unwrap().insert(pane.to_string()) {
            return Err(format!("pane {pane} is already starting an agent"));
        }
        Ok(Self {
            starts,
            pane: pane.to_string(),
        })
    }
}

impl Drop for StartClaim<'_> {
    fn drop(&mut self) {
        self.starts.lock().unwrap().remove(&self.pane);
    }
}

/// Every space, in tab order, and which one is showing. Also the saved file's format.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Spaces {
    pub spaces: Vec<SpaceInfo>,
    /// The sessions in order, each holding its spaces' ids in order (ADR-0021). Every space is in
    /// exactly one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sessions: Vec<SessionInfo>,
}

impl Spaces {
    pub(crate) fn index(&self, id: &str) -> Result<usize, String> {
        self.spaces
            .iter()
            .position(|s| s.id == id)
            .ok_or_else(|| format!("no space {id}"))
    }

    /// The index of the space holding `pane`.
    pub(crate) fn holding(&self, pane: &str) -> Result<usize, String> {
        self.spaces
            .iter()
            .position(|s| space_find(s, pane).is_some())
            .ok_or_else(|| format!("no pane {pane}"))
    }

    /// The index of the session `text` names: an id, else a name only one session has.
    pub(crate) fn session_index(&self, text: &str) -> Result<usize, String> {
        if let Some(i) = self.sessions.iter().position(|s| s.id == text) {
            return Ok(i);
        }
        let named: Vec<usize> = (0..self.sessions.len())
            .filter(|&i| self.sessions[i].name == text)
            .collect();
        match named.as_slice() {
            [one] => Ok(*one),
            [] => Err(format!("no session {text}")),
            _ => Err(format!("more than one session is named {text}; use its id")),
        }
    }

    /// The index of the session holding space `id`.
    pub(crate) fn session_holding(&self, id: &str) -> Option<usize> {
        self.sessions
            .iter()
            .position(|s| s.spaces.iter().any(|x| x == id))
    }

    /// Take space `id` out of whichever session holds it.
    fn detach(&mut self, id: &str) {
        for session in &mut self.sessions {
            session.spaces.retain(|x| x != id);
        }
    }

    /// Make the sessions agree with the spaces: a session names only spaces that exist, each at
    /// most once, and a space no session names joins the first session. With no session at all,
    /// `make_id` names one new session, "Main", to hold them. Returns whether anything changed.
    pub(crate) fn heal(&mut self, mut make_id: impl FnMut() -> String) -> bool {
        let before = self.sessions.clone();
        let mut seen = std::collections::HashSet::new();
        let known: std::collections::HashSet<&str> =
            self.spaces.iter().map(|s| s.id.as_str()).collect();
        for session in &mut self.sessions {
            session
                .spaces
                .retain(|id| known.contains(id.as_str()) && seen.insert(id.clone()));
        }
        let orphans: Vec<String> = self
            .spaces
            .iter()
            .filter(|s| !seen.contains(&s.id))
            .map(|s| s.id.clone())
            .collect();
        if !orphans.is_empty() {
            if self.sessions.is_empty() {
                self.sessions.push(SessionInfo {
                    id: make_id(),
                    name: "Main".into(),
                    spaces: Vec::new(),
                });
            }
            self.sessions[0].spaces.extend(orphans);
        }
        self.sessions != before
    }

    /// Remove a space from the list and from its session.
    fn remove(&mut self, index: usize) -> SpaceInfo {
        let space = self.spaces.remove(index);
        self.detach(&space.id);
        space
    }
}

/// How many directories the recent list keeps.
pub const RECENT_LIMIT: usize = 50;

/// The saved file: the layout, the id counter so a restarted daemon never hands out an id it gave
/// before — not a closed pane's, not a terminal's a client may still remember. A top-level key this build does not know — one a
/// newer build wrote — rides in `extra` and is written back, as an unknown pane kind is.
#[derive(Serialize, Deserialize)]
struct Saved {
    #[serde(flatten)]
    layout: Spaces,
    next_id: u64,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    recent: Vec<wheel_proto::RecentDir>,
    /// The panes whose agent was in a turn at this save ([`AppState::mid_turn_panes`]), so a
    /// restore tells each one that the turn ended.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    mid_turn: Vec<String>,
    /// By pane, the messages its agent had not finished ([`AppState::unfinished_messages`]), so a
    /// restore sends again each one the harness never saved.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    unfinished: Unfinisheds,
    #[serde(flatten)]
    extra: serde_json::Map<String, serde_json::Value>,
}

impl Saved {
    /// The layout of a first start: no spaces.
    fn empty() -> Self {
        Saved {
            layout: Spaces::default(),
            next_id: 1,
            recent: Vec::new(),
            mid_turn: Vec::new(),
            unfinished: Default::default(),
            extra: Default::default(),
        }
    }
}

/// Where an unreadable layout is moved: beside it, named for the second it was found.
fn unreadable_path(path: &Path) -> PathBuf {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".unreadable-{secs}"));
    path.with_file_name(name)
}

pub fn find_pane<'a>(node: &'a Node, pane: &str) -> Option<&'a PaneKind> {
    match node {
        Node::Pane { id, kind, .. } => (id == pane).then_some(kind),
        Node::Split { a, b, .. } => find_pane(a, pane).or_else(|| find_pane(b, pane)),
    }
}

/// Whether `pane` is an agent pane in some space of `spaces`.
pub(crate) fn is_agent_pane(spaces: &Spaces, pane: &str) -> bool {
    spaces
        .spaces
        .iter()
        .find_map(|s| space_find(s, pane))
        .is_some_and(|kind| matches!(kind, PaneKind::Agent { .. }))
}

fn find_pane_mut<'a>(node: &'a mut Node, pane: &str) -> Option<&'a mut PaneKind> {
    match node {
        Node::Pane { id, kind, .. } => (id == pane).then_some(kind),
        Node::Split { a, b, .. } => match find_pane_mut(a, pane) {
            Some(kind) => Some(kind),
            None => find_pane_mut(b, pane),
        },
    }
}

/// The top-left pane.
pub fn first_pane(node: &Node) -> &str {
    match node {
        Node::Pane { id, .. } => id,
        Node::Split { a, .. } => first_pane(a),
    }
}

/// The bottom-right pane.
pub(crate) fn last_pane(node: &Node) -> &str {
    match node {
        Node::Pane { id, .. } => id,
        Node::Split { b, .. } => last_pane(b),
    }
}

/// Every pane with its kind, top-left first.
pub fn panes(node: &Node) -> Vec<(&str, &PaneKind)> {
    match node {
        Node::Pane { id, kind, .. } => vec![(id, kind)],
        Node::Split { a, b, .. } => {
            let mut all = panes(a);
            all.extend(panes(b));
            all
        }
    }
}

/// Where a split that names no side puts the new pane: `panes.placement`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Along the pane's longer side.
    Dwindle,
    /// Always to the right.
    Off,
    /// The first pane keeps the left half; the rest share one column on the right.
    MainStack,
    /// Every pane in the squarest rows of equal sizes.
    Grid,
}

impl Placement {
    /// The strategy a `panes.placement` value names.
    pub fn parse(value: &str) -> Option<Placement> {
        match value {
            "dwindle" => Some(Placement::Dwindle),
            "off" => Some(Placement::Off),
            "main-stack" => Some(Placement::MainStack),
            "grid" => Some(Placement::Grid),
            _ => None,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Placement::Dwindle => "dwindle",
            Placement::Off => "off",
            Placement::MainStack => "main-stack",
            Placement::Grid => "grid",
        }
    }
}

/// Split `pane` by `strategy`, the new empty pane `new_id` going where it puts it, and say which
/// side that was. `size` is the pane's terminal grid, columns by rows; a pane with none splits
/// right. A terminal cell is about twice as tall as wide, so a pane is wider than tall when it
/// has more than twice as many columns as rows. False when no pane matches.
pub fn place(
    node: &mut Node,
    pane: &str,
    strategy: Placement,
    size: Option<(u16, u16)>,
    split_id: &str,
    new_id: &str,
) -> Option<Dir> {
    if matches!(strategy, Placement::MainStack | Placement::Grid) {
        find_leaf(node, pane)?;
        return Some(rebuild(node, strategy, split_id, new_id));
    }
    let dir = match (strategy, size) {
        (Placement::Dwindle, Some((cols, rows))) if u32::from(cols) <= 2 * u32::from(rows) => {
            Dir::Down
        }
        _ => Dir::Right,
    };
    split(node, pane, dir, split_id, new_id).then_some(dir)
}

/// Rebuild the tree of a space from its panes in reading order plus the new empty pane `new_id`
/// last, arranged by `strategy`. Every leaf keeps its id and what it shows; only the splits and
/// their ratios change. The old splits' ids are reused, and `split_id` covers the one more split
/// the extra pane needs. Says which side of its neighbour the new pane ended up on.
fn rebuild(node: &mut Node, strategy: Placement, split_id: &str, new_id: &str) -> Dir {
    let held = balance::placed_between(node);
    let mut leaves = Vec::new();
    let mut ids = Vec::new();
    collect(node, &mut leaves, &mut ids);
    ids.push(split_id.to_string());
    leaves.push(Node::Pane {
        id: new_id.to_string(),
        status: None,
        work: None,
        name: None,
        title: None,
        quiet: false,
        pinned: false,
        cwd: None,
        kind: PaneKind::empty(),
    });
    let n = leaves.len();
    let mut ids = ids.into_iter();
    let side = match strategy {
        Placement::MainStack => {
            let main = leaves.remove(0);
            let column = chain_nodes(leaves, Axis::Vertical, &mut ids);
            *node = Node::Split {
                placed: false,
                id: ids
                    .next()
                    .expect("the old splits and the new one cover the tree"),
                axis: Axis::Horizontal,
                ratio: 0.5,
                a: Box::new(main),
                b: Box::new(column),
            };
            if n == 2 {
                Dir::Right
            } else {
                Dir::Down
            }
        }
        _ => {
            let columns = (1..=n).find(|c| c * c >= n).unwrap_or(1);
            let mut leaves = leaves.into_iter();
            let mut rows = Vec::new();
            let mut left = n;
            let mut last = 1;
            while left > 0 {
                last = columns.min(left);
                left -= last;
                let row: Vec<Node> = leaves.by_ref().take(last).collect();
                rows.push(chain_nodes(row, Axis::Horizontal, &mut ids));
            }
            *node = chain_nodes(rows, Axis::Vertical, &mut ids);
            if last > 1 {
                Dir::Right
            } else {
                Dir::Down
            }
        }
    };
    balance::balance_rebuilt(node, &held);
    side
}

/// The leaves of `node` in reading order, and its split ids in pre-order.
fn collect(node: &Node, leaves: &mut Vec<Node>, ids: &mut Vec<String>) {
    match node {
        Node::Pane { .. } => leaves.push(node.clone()),
        Node::Split { id, a, b, .. } => {
            ids.push(id.clone());
            collect(a, leaves, ids);
            collect(b, leaves, ids);
        }
    }
}

/// `nodes` in equal shares along `axis`: the first takes 1/len, the rest nest.
fn chain_nodes(mut nodes: Vec<Node>, axis: Axis, ids: &mut impl Iterator<Item = String>) -> Node {
    let first_ids: Vec<String> = ids.by_ref().take(nodes.len() - 1).collect();
    let mut result = nodes.pop().expect("a chain holds a node");
    let total = nodes.len() + 1;
    for (index, (node, id)) in nodes.into_iter().zip(first_ids).enumerate().rev() {
        result = Node::Split {
            placed: false,
            id,
            axis,
            ratio: 1.0 / (total - index) as f64,
            a: Box::new(node),
            b: Box::new(result),
        };
    }
    result
}

/// Replace pane `pane` with a split holding it and a new empty pane on the `dir` side, and
/// balance the tree. False when no pane matches.
pub fn split(node: &mut Node, pane: &str, dir: Dir, split_id: &str, new_id: &str) -> bool {
    let new = Node::Pane {
        id: new_id.to_string(),
        status: None,
        work: None,
        name: None,
        title: None,
        quiet: false,
        pinned: false,
        cwd: None,
        kind: PaneKind::empty(),
    };
    insert_beside(node, pane, dir, split_id, new).is_ok()
}

/// Replace pane `target` with a split holding it and `leaf`, `leaf` on the `dir` side, and
/// balance the tree. Gives `leaf` back when no pane matches.
fn insert_beside(
    node: &mut Node,
    target: &str,
    dir: Dir,
    split_id: &str,
    leaf: Node,
) -> Result<(), Box<Node>> {
    let held = balance::placed(node);
    insert_at(node, target, dir, split_id, leaf)?;
    balance::balance(node, &held);
    Ok(())
}

fn insert_at(
    node: &mut Node,
    target: &str,
    dir: Dir,
    split_id: &str,
    leaf: Node,
) -> Result<(), Box<Node>> {
    match node {
        Node::Pane { id, .. } if id == target => {
            let old = std::mem::replace(node, leaf_placeholder());
            let (axis, a, b) = match dir {
                Dir::Right => (Axis::Horizontal, old, leaf),
                Dir::Left => (Axis::Horizontal, leaf, old),
                Dir::Down => (Axis::Vertical, old, leaf),
                Dir::Up => (Axis::Vertical, leaf, old),
            };
            *node = Node::Split {
                id: split_id.to_string(),
                axis,
                ratio: 0.5,
                placed: false,
                a: Box::new(a),
                b: Box::new(b),
            };
            Ok(())
        }
        Node::Pane { .. } => Err(Box::new(leaf)),
        Node::Split { a, b, .. } => match insert_at(a, target, dir, split_id, leaf) {
            Ok(()) => Ok(()),
            Err(leaf) => insert_at(b, target, dir, split_id, *leaf),
        },
    }
}

/// Put `leaf` at the end of the tree: a split of the whole area with the old tree on the left.
fn append_end(node: &mut Node, split_id: &str, leaf: Node) {
    let held = balance::placed(node);
    let old = std::mem::replace(node, leaf_placeholder());
    *node = Node::Split {
        id: split_id.to_string(),
        axis: Axis::Horizontal,
        ratio: 0.5,
        placed: false,
        a: Box::new(old),
        b: Box::new(leaf),
    };
    balance::balance(node, &held);
}

/// `dir` resolved through symlinks, unchanged when it cannot be: a client finds a space by comparing
/// its folder with a path wheeld reports resolved, so a space holds the real one.
pub(crate) fn real_dir(dir: &str) -> String {
    std::fs::canonicalize(dir).map_or_else(|_| dir.to_string(), |p| p.display().to_string())
}

/// The home directory of wheeld's machine.
pub(crate) fn home_dir() -> String {
    crate::dirs::expand_home("~")
}

/// The folders that hold a wheeld's machine-wide `wheel.toml` (the instance directory). That file is
/// never a project's, so the walk up from a pane's folder passes it by.
static MACHINE_FOLDERS: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

pub(crate) fn note_machine_folder(dir: &Path) {
    let mut folders = MACHINE_FOLDERS.lock().unwrap();
    if !folders.iter().any(|d| d == dir) {
        folders.push(dir.to_path_buf());
    }
}

/// `path` with symlinks resolved as far as it exists: the nearest existing ancestor resolved, the
/// rest kept, so a folder made later still compares equal to the resolved folders above it.
fn resolve_existing(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    for ancestor in path.ancestors() {
        if let Ok(real) = std::fs::canonicalize(ancestor) {
            return rest.iter().rev().fold(real, |p, part| p.join(part));
        }
        if let Some(name) = ancestor.file_name() {
            rest.push(name.to_owned());
        }
    }
    path.to_path_buf()
}

/// The project a directory belongs to: the folder holding the nearest `wheel.toml` at or above it,
/// else the git root above it, else the directory itself (which has no `wheel.toml`, so only the
/// machine's artifacts and plugins apply there).
pub(crate) fn project_root(dir: &str) -> String {
    let resolved = resolve_existing(Path::new(dir));
    let start = resolved.as_path();
    let up = || start.ancestors();
    let machine = MACHINE_FOLDERS.lock().unwrap().clone();
    up().find(|d| d.join("wheel.toml").is_file() && !machine.iter().any(|m| m == d))
        .or_else(|| up().find(|d| crate::checkout::is_checkout_root(d)))
        .unwrap_or(start)
        .display()
        .to_string()
}

/// The `wheel.toml` files that configure the project at `dir`, nearest first: `dir`'s own, where a
/// project write goes whether or not it exists yet, then each one in a folder above it. The
/// machine's file is never among them. Every reader that lays a project's file over the machine's
/// reads these, farthest first, so a parent folder's entries apply below it and the nearest file
/// wins a name.
pub(crate) fn project_files(dir: &str) -> Vec<PathBuf> {
    let own = Path::new(dir).join(crate::settings::FILE);
    let resolved = resolve_existing(Path::new(dir));
    let machine = MACHINE_FOLDERS.lock().unwrap().clone();
    let above = resolved
        .ancestors()
        .skip(1)
        .filter(|d| !machine.iter().any(|m| m == d))
        .map(|d| d.join(crate::settings::FILE))
        .filter(|f| f.is_file());
    std::iter::once(own).chain(above).collect()
}

/// The project a request reads. The space holds no directory: a request about the space as a whole
/// reads the project of its first pane's folder (home when it has none), and a request about one
/// pane reads that pane's.
pub(crate) trait SpaceDir {
    fn dir(&self) -> String;
    fn pane_project(&self, pane: &str) -> String;
}

impl SpaceDir for SpaceInfo {
    fn dir(&self) -> String {
        project_root(self.first_cwd().unwrap_or(&home_dir()))
    }

    fn pane_project(&self, pane: &str) -> String {
        self.pane_cwd(pane).map_or_else(|| self.dir(), project_root)
    }
}

/// A space's name: `name` trimmed, else the last component of its directory, else the directory.
fn space_name(name: Option<&str>, cwd: &str) -> String {
    name.map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .or_else(|| {
            Path::new(cwd)
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
        })
        .unwrap_or_else(|| cwd.to_string())
}

fn next_space_name_in(spaces: &Spaces) -> String {
    (1..)
        .map(|n| format!("Space {n}"))
        .find(|n| !spaces.spaces.iter().any(|s| &s.name == n))
        .expect("an unused number exists")
}

/// The id of the first leaf of `node`, left to right and top to bottom.
fn first_leaf(node: &Node) -> &str {
    match node {
        Node::Pane { id, .. } => id,
        Node::Split { a, .. } => first_leaf(a),
    }
}

fn leaf_placeholder() -> Node {
    Node::Pane {
        id: String::new(),
        status: None,
        work: None,
        name: None,
        title: None,
        quiet: false,
        pinned: false,
        cwd: None,
        kind: PaneKind::empty(),
    }
}

/// The leaf of pane `pane`, whole: its id and what it shows.
fn find_leaf<'a>(node: &'a Node, pane: &str) -> Option<&'a Node> {
    match node {
        Node::Pane { id, .. } if id == pane => Some(node),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => find_leaf(a, pane).or_else(|| find_leaf(b, pane)),
    }
}

pub(crate) fn find_leaf_mut<'a>(node: &'a mut Node, pane: &str) -> Option<&'a mut Node> {
    match node {
        Node::Pane { id, .. } if id == pane => Some(node),
        Node::Pane { .. } => None,
        Node::Split { a, b, .. } => find_leaf_mut(a, pane).or_else(|| find_leaf_mut(b, pane)),
    }
}

/// Whether `pane` is the space's grid and nothing is popped out or backgrounded beside it.
fn is_only_pane(space: &SpaceInfo, pane: &str) -> bool {
    matches!(&space.root, Node::Pane { id, .. } if id == pane) && space.popped.is_empty() && space.backgrounded.is_empty()
}

/// Take pane `pane` out of whichever tree of `space` holds it, whole, and give the leaf back. The
/// grid left with no pane gets one new empty pane named by `fresh`; a popped tree left with none
/// is gone; a tray leaf leaves the tray.
pub(crate) fn take_leaf(
    space: &mut SpaceInfo,
    pane: &str,
    fresh: &mut dyn FnMut() -> String,
) -> Option<Node> {
    let leaf = space.trees().find_map(|t| find_leaf(t, pane)).cloned()?;
    match space.site_of(pane)? {
        PaneSite::Grid => {
            let root = std::mem::replace(&mut space.root, leaf_placeholder());
            space.root = match remove(root, pane) {
                Removal::Removed { rest, .. } | Removal::NotFound(rest) => rest,
                Removal::Last(_) => Node::Pane {
                    id: fresh(),
                    status: None,
                    work: None,
                    name: None,
                    title: None,
                    quiet: false,
                    pinned: false,
                    cwd: None,
                    kind: PaneKind::empty(),
                },
            };
        }
        PaneSite::Popped => {
            let at = space.popped.iter().position(|t| t.holds(pane))?;
            let tree = space.popped.remove(at);
            match remove(tree, pane) {
                Removal::Removed { rest, .. } | Removal::NotFound(rest) => {
                    space.popped.insert(at, rest)
                }
                Removal::Last(_) => {}
            }
        }
        PaneSite::Backgrounded => space.backgrounded.retain(|t| !t.holds(pane)),
    }
    Some(leaf)
}

/// Exchange the places of panes `x` and `y`; each keeps its id, its manager and what it shows.
/// False, with the tree unchanged, when either is missing or they are one pane.
pub fn swap(node: &mut Node, x: &str, y: &str) -> bool {
    if x == y {
        return false;
    }
    let (Some(x_leaf), Some(y_leaf)) = (find_leaf(node, x).cloned(), find_leaf(node, y).cloned())
    else {
        return false;
    };
    // Ids are unique, so each slot is found by id while it still holds its own pane: x's slot
    // parks a placeholder, y's takes x, and the placeholder takes y.
    if let Some(slot) = find_leaf_mut(node, x) {
        *slot = leaf_placeholder();
    }
    if let Some(slot) = find_leaf_mut(node, y) {
        *slot = x_leaf;
    }
    if let Some(slot) = find_leaf_mut(node, "") {
        *slot = y_leaf;
    }
    true
}

/// Take pane `pane` out of the tree and put it on the `dir` side of pane `target`, in a new
/// split `split_id`; the split the pane left collapses and the tree is balanced. An error
/// leaves the tree as it was.
pub fn move_pane(
    node: &mut Node,
    pane: &str,
    target: &str,
    dir: Dir,
    split_id: &str,
) -> Result<(), String> {
    if pane == target {
        return Err(format!("{pane} cannot move beside itself"));
    }
    let Some(leaf) = find_leaf(node, pane).cloned() else {
        return Err(format!("no pane {pane}"));
    };
    if find_leaf(node, target).is_none() {
        return Err(format!("no pane {target}"));
    }
    let root = std::mem::replace(node, leaf_placeholder());
    let Removal::Removed { rest, .. } = remove(root, pane) else {
        unreachable!("{pane} was found above and the tree holds more than it")
    };
    *node = rest;
    insert_beside(node, target, dir, split_id, leaf).map_err(|_| format!("no pane {target}"))
}

/// What taking a pane out of a tree left.
#[derive(Debug, PartialEq)]
pub enum Removal {
    /// No pane matched; the tree, unchanged.
    NotFound(Node),
    /// The pane was the whole tree.
    Last(PaneKind),
    Removed { rest: Node, kind: PaneKind },
}

/// Take pane `pane` out of the tree; its sibling takes the parent split's place, and what is
/// left is balanced.
pub fn remove(node: Node, pane: &str) -> Removal {
    let held = balance::placed(&node);
    match detach(node, pane) {
        Removal::Removed { mut rest, kind } => {
            balance::balance(&mut rest, &held);
            Removal::Removed { rest, kind }
        }
        other => other,
    }
}

fn detach(node: Node, pane: &str) -> Removal {
    match node {
        Node::Pane { id, kind, .. } if id == pane => Removal::Last(kind),
        leaf @ Node::Pane { .. } => Removal::NotFound(leaf),
        Node::Split {
            id,
            axis,
            ratio,
            placed,
            a,
            b,
        } => {
            let rebuild = |a: Node, b: Node| Node::Split {
                id,
                axis,
                ratio,
                placed,
                a: Box::new(a),
                b: Box::new(b),
            };
            match detach(*a, pane) {
                Removal::Last(kind) => Removal::Removed { rest: *b, kind },
                Removal::Removed { rest, kind } => Removal::Removed {
                    rest: rebuild(rest, *b),
                    kind,
                },
                Removal::NotFound(a) => match detach(*b, pane) {
                    Removal::Last(kind) => Removal::Removed { rest: a, kind },
                    Removal::Removed { rest, kind } => Removal::Removed {
                        rest: rebuild(a, rest),
                        kind,
                    },
                    Removal::NotFound(b) => Removal::NotFound(rebuild(a, b)),
                },
            }
        }
    }
}

/// Put split `split`'s divider at `value`, where it then stays as panes open and close. False
/// when no split matches.
pub fn set_ratio(node: &mut Node, split: &str, value: f64) -> bool {
    match node {
        Node::Pane { .. } => false,
        Node::Split {
            id, ratio, placed, a, b, ..
        } => {
            if id == split {
                *ratio = value;
                *placed = true;
                true
            } else {
                set_ratio(a, split, value) || set_ratio(b, split, value)
            }
        }
    }
}

/// Default size for a pane's shell until a client attaches and resizes it.
pub(crate) const PANE_COLS: u16 = 80;
pub(crate) const PANE_ROWS: u16 = 24;

/// How long a browser pane's saved page waits for the next one before it is written. A person
/// browsing reports a page per load, per redirect and per in-page navigation, and the state file
/// is a convenience for the next start rather than a record of where they have been: writing it
/// once per burst keeps the last page without writing the whole layout dozens of times a minute.
/// Every other change to the layout still writes it at once, and any such write takes a page
/// waiting here with it.
const SAVE_COALESCE: Duration = Duration::from_millis(400);

/// The most characters of a waiting agent's reason a pane keeps.
const REASON_MAX: usize = 300;

/// How often each terminal pane's directory and agent are sampled.
const TERMINAL_SAMPLE: Duration = Duration::from_secs(2);

/// How long a new shell may show no agent without its pane forgetting one it was just told to
/// resume.
const RESUME_GRACE: Duration = Duration::from_secs(30);

/// What `pane_start` is given beyond where to start: for an agent pane a first message, the agent
/// (by name, else the `agent.default` setting), a model and its permissions. A terminal takes none.
#[derive(Debug, Default)]
pub struct StartOptions {
    pub message: Option<String>,
    pub agent: Option<String>,
    pub model: Option<String>,
    pub permissions: AgentPermissions,
    /// The directory the pane starts in, instead of the one it holds.
    pub dir: Option<String>,
}

/// The conversation a forked agent copies, and where and under which account it was kept.
struct ForkSource {
    conversation: String,
    turns: usize,
    cwd: Option<String>,
    home: Option<String>,
}

/// What `pane_start` returns: the pane, and for an agent its agent and state.
#[derive(Debug, Serialize)]
pub struct Started {
    pub pane: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub state: Option<AgentState>,
}

impl AppState {
    pub(crate) fn new_id(&self, prefix: char) -> String {
        format!("{prefix}{}", self.next_id.fetch_add(1, Ordering::SeqCst))
    }

    /// The directory `pane` is in: the one it holds, else the home directory of wheeld's machine
    /// for a pane saved without one.
    pub(crate) fn pane_dir(&self, pane: &str) -> Result<String, String> {
        let spaces = self.spaces.lock().unwrap();
        let space = &spaces.spaces[spaces.holding(pane)?];
        Ok(space.pane_cwd(pane).map_or_else(home_dir, str::to_string))
    }

    /// The project `pane` is in: the nearest `wheel.toml`, else the git root, above its directory.
    pub(crate) fn pane_project(&self, pane: &str) -> Result<String, String> {
        self.pane_dir(pane).map(|d| project_root(&d))
    }

    /// The folder empty pane `pane` is about to open in (`ClientMsg::PaneSetDir`).
    pub(crate) async fn pane_set_dir(&self, pane: &str, dir: &str) -> Result<(), String> {
        {
            let spaces = self.spaces.lock().unwrap();
            let space = &spaces.spaces[spaces.holding(pane)?];
            if !matches!(space_find(space, pane), Some(PaneKind::Empty { .. })) {
                return Err(format!("{pane} is not an empty pane"));
            }
        }
        self.pane_change_dir(pane, dir, false, false).await
    }

    /// Move `pane` to folder `dir` (`ClientMsg::PaneChangeDir`). A terminal with nothing running is
    /// sent `cd`; a terminal running something, and an agent pane, end what they hold and start the
    /// same kind again in `dir`, which the client has asked the person about. A files pane shows
    /// `dir`; a web, browser or plugin pane is reloaded there; an empty pane only keeps it.
    pub(crate) async fn pane_change_dir(&self, pane: &str, dir: &str, force: bool, by_child: bool) -> Result<(), String> {
        let expanded = crate::dirs::expand_home(dir.trim());
        let path = Path::new(&expanded);
        if !path.is_absolute() || !path.is_dir() {
            return Err(format!("no folder at {expanded}"));
        }
        let dir = real_dir(&expanded);
        let (space, kind) = {
            let spaces = self.spaces.lock().unwrap();
            let space = &spaces.spaces[spaces.holding(pane)?];
            let kind = space_find(space, pane).cloned().ok_or_else(|| format!("no pane {pane}"))?;
            (space.id.clone(), kind)
        };
        // Read once, so the refusal and the `cd` below agree on whether the shell is busy.
        let busy = !self.pane_running(&[pane.to_string()]).is_empty();
        if busy && !force {
            return Err(format!("{pane} is running something, so it was not moved"));
        }
        let restart = |kind, agent, model, permissions| {
            let options = StartOptions { message: None, agent, model, permissions, dir: Some(dir.clone()) };
            (kind, options)
        };
        let (kind, options) = match kind {
            PaneKind::Terminal { term, .. } => {
                let held = self.term(&term).filter(|t| t.info().alive);
                match held {
                    Some(held) if !busy => {
                        // The line editor reads a control character as a key press, quoted or not.
                        if dir.contains(char::is_control) {
                            return Err(format!("{dir:?} holds a control character, so it cannot be typed into a shell"));
                        }
                        // ^E^U first: bash's ^U keeps what follows the cursor, which would run after the `cd`.
                        let line = format!("\x05\x15cd -- '{}'\r", dir.replace('\'', "'\\''"));
                        if let Some(why) = by_child.then(|| self.child_typing_refusal(&held.id)).flatten() {
                            return Err(why.to_string());
                        }
                        held.write(line.into_bytes()).map_err(|e| e.to_string())?;
                        self.set_pane_cwd(pane, &dir);
                        tracing::info!(%pane, term = %term, %dir, "pane folder changed: typed cd at the prompt");
                        return Ok(());
                    }
                    _ => restart(StartKind::Terminal, None, None, Default::default()),
                }
            }
            PaneKind::Agent { harness, model, permissions, .. } => restart(StartKind::Agent, Some(harness), model, permissions.map(|p| *p).unwrap_or_default()),
            PaneKind::Mirror { source, .. } => return Err(format!("{pane} is a mirror; move its source, {source}")),
            PaneKind::Settings { .. } | PaneKind::Unknown(_) => return Err(format!("{pane} has no folder to change")),
            other => {
                if matches!(other, PaneKind::Files { .. }) {
                    let mut spaces = self.spaces.lock().unwrap();
                    let index = spaces.holding(pane)?;
                    if let Some(PaneKind::Files { root, file, .. }) = space_find_mut(&mut spaces.spaces[index], pane) {
                        *root = dir.clone();
                        *file = None;
                    }
                }
                self.set_pane_cwd(pane, &dir);
                match other {
                    PaneKind::Web { artifact, .. } => {
                        self.pane_set_kind(pane, NewPaneKind::Web, Some(artifact.name().to_string()), Some(artifact.scope()), None, None).await?;
                    }
                    PaneKind::Browser { .. } | PaneKind::Plugin { .. } => {
                        self.reload_page(pane);
                        // The plugin of the new folder may be another copy.
                        self.plugin_page_told(pane);
                    }
                    _ => {}
                }
                tracing::info!(%pane, %dir, "pane folder changed");
                return Ok(());
            }
        };
        tracing::info!(%pane, %dir, ?kind, "pane folder changed: starting again there");
        self.pane_start(&space, Some(pane.to_string()), kind, options).await.map(|_| ())
    }

    /// The project of `pane` when it is one `space` holds, else `fallback`: a pane named beside
    /// another space's id is not the one asked about.
    pub(crate) fn project_of(&self, space: &str, pane: Option<&str>, fallback: String) -> Result<String, String> {
        let Some(pane) = pane else { return Ok(fallback) };
        let held = {
            let spaces = self.spaces.lock().unwrap();
            spaces.holding(pane).ok().map(|i| spaces.spaces[i].id == space)
        };
        if held == Some(true) { self.pane_project(pane) } else { Ok(fallback) }
    }

    /// Store `dir` as the directory of `pane`, which is where it already is: a terminal's shell
    /// moved, an agent's conversation came over from a terminal. The recent list is left alone; a
    /// space nobody renamed follows its first pane's folder.
    pub(crate) fn put_pane_cwd(&self, pane: &str, dir: &str) {
        let real = real_dir(dir);
        let dir = real.as_str();
        let mut spaces = self.spaces.lock().unwrap();
        if let Some(Node::Pane { cwd, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        {
            if cwd.as_deref() == Some(dir) {
                return;
            }
            *cwd = Some(dir.to_string());
        }
        if let Ok(index) = spaces.holding(pane) {
            let space = &mut spaces.spaces[index];
            if !space.renamed && first_leaf(&space.root) == pane {
                space.name = space_name(None, dir);
            }
        }
        self.changed(&mut spaces);
    }

    /// Open `pane` in `dir`: store it, put it at the top of the recent list, and, when the pane is
    /// the first of a space nobody renamed, name the space after the folder.
    pub(crate) fn set_pane_cwd(&self, pane: &str, dir: &str) {
        let real = real_dir(dir);
        let dir = real.as_str();
        let mut spaces = self.spaces.lock().unwrap();
        if let Some(Node::Pane { cwd, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        {
            *cwd = Some(dir.to_string());
        }
        if let Ok(index) = spaces.holding(pane) {
            let space = &mut spaces.spaces[index];
            if !space.renamed && first_leaf(&space.root) == pane {
                space.name = space_name(None, dir);
            }
        }
        self.changed(&mut spaces);
        drop(spaces);
        self.record_recent(dir);
    }

    pub fn spaces(&self) -> Spaces {
        self.spaces.lock().unwrap().clone()
    }

    /// The id of the space that holds `pane`.
    pub fn space_holding(&self, pane: &str) -> Result<String, String> {
        let spaces = self.spaces.lock().unwrap();
        Ok(spaces.spaces[spaces.holding(pane)?].id.clone())
    }

    /// The layout for a reader that asks (`status`): every agent pane
    /// carries its agent's state beside the agent's name, and every pane and space its
    /// status. The saved layout and the broadcast leave them out, since they change without the
    /// layout changing.
    pub fn listing(&self) -> Spaces {
        self.listing_at().0
    }

    /// [`AppState::listing`] with the layout's number, both read under one lock.
    pub fn listing_at(&self) -> (Spaces, u64) {
        let (mut spaces, rev) = {
            let held = self.spaces.lock().unwrap();
            (held.clone(), self.layout_rev.load(Ordering::SeqCst))
        };
        for space in &mut spaces.spaces {
            each_space_kind_mut(space, &mut |kind| {
                if let PaneKind::Agent {
                    agent,
                    harness,
                    conversation,
                    state,
                    model,
                    context,
                    steps,
                    permissions,
                    place,
                    login,
                    ..
                } = kind
                {
                    let running = self.agent(agent).ok();
                    *state = running.as_ref().map(|s| Box::new(s.state()));
                    *model = running.as_ref().and_then(|s| s.model());
                    *context = running.as_ref().and_then(|s| s.context());
                    *steps = running.as_ref().map(|s| s.steps()).unwrap_or_default();
                    // The saved id waits for the conversation to reach disk; a reader asking now
                    // wants the one the agent is in, as `pane info` reports it.
                    if let Some(live) = running.as_ref().and_then(|s| s.conversation_id()) {
                        *conversation = Some(live);
                    }
                    if let Some(running) = &running {
                        *permissions = self.current_permissions(running);
                    }
                    // An agent not running yet shows the home it picked, which it starts with.
                    let picked = Harness::parse(harness)
                        .and_then(|h| place.as_ref()?.env.get(h.home_var()))
                        .filter(|h| !h.is_empty())
                        .map(std::path::Path::new);
                    let home = match &running {
                        Some(r) => r.home(),
                        None => picked,
                    };
                    *login = self.agent_login(harness, home).map(Box::new);
                }
            });
        }
        (self.with_statuses(spaces), rev)
    }

    /// The permissions `running` is in now: the mode a person may have changed since the start.
    fn current_permissions(&self, running: &crate::agent::Agent) -> Option<Box<AgentPermissions>> {
        let p = running.permissions();
        AgentPermissions::boxed(p.permission_mode, p.sandbox, p.approvals_reviewer, p.permission_profile)
    }

    /// Keep effective permissions in the layout before the running agent map is drained.
    /// A late client/disconnect save must not replace the last saved controls with launch defaults.
    pub(crate) fn keep_agent_permissions(&self) {
        let mut spaces = self.spaces.lock().unwrap();
        for space in &mut spaces.spaces {
            each_space_kind_mut(space, &mut |kind| {
                if let PaneKind::Agent { agent, permissions, .. } = kind {
                    if let Ok(running) = self.agent(agent) {
                        *permissions = self.current_permissions(&running);
                    }
                }
            });
        }
    }

    /// Write the saved state — the layout and the id counter. The one place that touches the file.
    /// Each running agent's pane is saved with the mode its agent is in now, so a restart starts
    /// it there and not in the mode it was first started with.
    pub(crate) fn save_state(&self, spaces: &Spaces) {
        let Some(path) = self.state_file.lock().unwrap().clone() else {
            return;
        };
        if self.layout_final.load(Ordering::SeqCst) {
            return;
        }
        let mut spaces = spaces.clone();
        for space in &mut spaces.spaces {
            each_space_kind_mut(space, &mut |kind| {
                if let PaneKind::Agent {
                    agent,
                    permissions,
                    login,
                    ..
                } = kind
                {
                    // The login is the listing's, read fresh each time; a layout never holds it.
                    *login = None;
                    if let Ok(running) = self.agent(agent) {
                        *permissions = self.current_permissions(&running);
                    }
                }
            });
        }
        let spaces = &spaces;
        let mid_turn = self.mid_turn_panes(spaces);
        let unfinished = self.unfinished_messages(spaces);
        let extra = self.saved_extra.lock().unwrap().clone();
        let recent = self.recent.lock().unwrap().clone();
        match save(
            &path,
            spaces,
            self.next_id.load(Ordering::SeqCst),
            recent,
            mid_turn.clone(),
            unfinished.clone(),
            extra,
        ) {
            Ok(()) => {
                *self.saved_mid_turn.lock().unwrap() = mid_turn;
                *self.saved_unfinished.lock().unwrap() = unfinished;
                self.saves.fetch_add(1, Ordering::SeqCst);
                tracing::debug!(path = %path.display(), spaces = spaces.spaces.len(), "spaces saved")
            }
            Err(e) => tracing::error!(path = %path.display(), error = %e, "spaces save failed"),
        }
    }

    /// What each agent pane of `spaces` has not finished: read from its agent, or as the last
    /// wheeld saved it while that agent is still to be spawned.
    pub(crate) fn unfinished_messages(&self, spaces: &Spaces) -> Unfinisheds {
        let kept = self.unfinished.lock().unwrap().clone();
        spaces
            .spaces
            .iter()
            .flat_map(|space| space_panes(space))
            .filter_map(|(pane, kind)| {
                let PaneKind::Agent { agent, .. } = kind else { return None };
                let messages = self.agent(agent).map_or_else(|_| kept.get(pane).cloned().unwrap_or_default(), |a| a.unfinished());
                (!messages.is_empty()).then(|| (pane.to_string(), messages))
            })
            .collect()
    }

    /// The panes of `spaces` whose agent is in a turn now, read live: an agent pane's agent in a
    /// turn ([`crate::agent::Agent::in_turn`]) or running background tasks, a terminal's agent
    /// reporting it works or waits on the person; and those a restore has still to tell their turn
    /// ended. Sorted, so an unchanged set writes the same file.
    pub(crate) fn mid_turn_panes(&self, spaces: &Spaces) -> Vec<String> {
        let pending = self.turn_ended.lock().unwrap().clone();
        let reports = self.reports.lock().unwrap().clone();
        let mut panes: Vec<String> = spaces
            .spaces
            .iter()
            .flat_map(|space| space_panes(space))
            .filter(|(pane, kind)| {
                pending.contains_key(*pane)
                    || match kind {
                        PaneKind::Agent { agent, .. } => self
                            .agent(agent)
                            .is_ok_and(|a| a.in_turn() || a.background() > 0 || a.owes_turn_ended()),
                        PaneKind::Terminal { term, agent: Some(_), .. } => reports.get(term).is_some_and(|r| {
                            matches!(r.status, wheel_proto::ReportedStatus::Working | wheel_proto::ReportedStatus::NeedsYou)
                        }),
                        _ => false,
                    }
            })
            .map(|(pane, _)| pane.to_string())
            .collect();
        panes.sort();
        panes
    }

    /// Write the layout now, and let go of a coalesced save that was scheduled: the daemon is
    /// stopping, and a page a person navigated to in the last moment must be in the file they come
    /// back to. It is the last write: a coalesced save still sleeping, or one asked for as the
    /// agents and shells end with the process, writes nothing, so the file keeps which panes were
    /// in a turn.
    pub fn save_layout_now(&self) {
        self.sample_terminals();
        self.save_pending.store(false, Ordering::SeqCst);
        // Before the save reads them, so none is accepted that the file lacks.
        self.agents.lock().unwrap().values().for_each(|a| a.refuse_messages());
        let spaces = self.spaces.lock().unwrap();
        self.save_state(&spaces);
        self.layout_final.store(true, Ordering::SeqCst);
    }

    /// [`AppState::save_soon`] from a caller that does not hold the spaces lock.
    pub(crate) fn save_layout_soon(&self) {
        let _spaces = self.spaces.lock().unwrap();
        self.save_soon();
    }

    /// Save the layout a moment from now, coalescing whatever else asks in the meantime into one
    /// write. For a change that happens as often as a person loads a page; everything else saves
    /// at once through [`AppState::save_state`], and such a save carries a page waiting here with
    /// it, because both write the same whole layout.
    ///
    /// Call with the spaces lock held: this takes no lock itself, and the task it spawns takes the
    /// lock only after the caller has let go. Call from inside the tokio runtime.
    pub(crate) fn save_soon(&self) {
        // One task per burst: the first caller schedules the write and the rest ride on it, which
        // is what makes twenty navigations in a second one write rather than twenty.
        if self.save_pending.swap(true, Ordering::SeqCst) {
            return;
        }
        let me = self.me.clone();
        tokio::spawn(async move {
            tokio::time::sleep(SAVE_COALESCE).await;
            let Some(state) = me.upgrade() else {
                return;
            };
            state.save_pending.store(false, Ordering::SeqCst);
            // Whatever the layout says *now*, which is the last page reported rather than the one
            // that scheduled this.
            let spaces = state.spaces.lock().unwrap();
            state.save_state(&spaces);
        });
    }

    /// Save and broadcast the layout. Called with the spaces lock held, so clients see changes in
    /// the order they happened.
    pub(crate) fn changed(&self, spaces: &mut Spaces) {
        self.term_ended.notify_waiters();
        self.close_lost_mirrors(spaces);
        spaces.spaces.iter_mut().for_each(sync_frames);
        self.save_state(spaces);
        self.broadcast_layout(spaces);
        self.sync_settings_watch_with(spaces);
        self.sync_plugin_watch();
    }

    /// Close every mirror whose source is no longer a pane of any space, or is itself a mirror: a
    /// mirror never shows a dead pane. Runs on every layout change ([`AppState::changed`]), so a
    /// source that closes, or leaves with its space, takes its mirrors.
    fn close_lost_mirrors(&self, spaces: &mut Spaces) {
        loop {
            let lost = spaces.spaces.iter().find_map(|space| {
                space_panes(space).into_iter().find_map(|(pane, kind)| {
                    let PaneKind::Mirror { source, .. } = kind else { return None };
                    let alive = spaces.spaces.iter().any(|other| {
                        space_find(other, source).is_some_and(|k| !matches!(k, PaneKind::Mirror { .. }))
                    });
                    (!alive).then(|| (space.id.clone(), pane.to_string(), source.clone()))
                })
            });
            let Some((space_id, pane, source)) = lost else { return };
            let Ok(index) = spaces.index(&space_id) else { return };
            let last = spaces.spaces[index].site_of(&pane) == Some(PaneSite::Grid) && is_only_pane(&spaces.spaces[index], &pane);
            take_leaf(&mut spaces.spaces[index], &pane, &mut || self.new_id('p'));
            tracing::info!(space = %space_id, %pane, %source, "mirror closed with its source");
            if last {
                self.close_emptied(spaces, &space_id);
            }
        }
    }

    /// Send the layout to every client without writing it: for a change a restart need not keep,
    /// such as an agent's context figure, which the next save carries and the agent reports again.
    fn broadcast_layout(&self, spaces: &Spaces) {
        self.announce_title_buttons(&spaces.spaces);
        let _ = self.global.send(ServerMsg::Spaces {
            spaces: spaces.spaces.clone(),
            sessions: spaces.sessions.clone(),
            rev: self.layout_rev.fetch_add(1, Ordering::SeqCst) + 1,
        });
        self.publish_builtin_feeds(spaces);
    }

    /// End what a closed or replaced pane showed: kill its terminal or agent, or stop watching its
    /// artifact and remove the data directory it was given. Whatever was uploaded to the pane goes
    /// too; switching a pane between its chat and its terminal view comes nowhere near here, so the
    /// conversation keeps its files.
    fn drop_content(&self, pane: &str, kind: &PaneKind, page_stays: bool) {
        self.drop_uploads(pane);
        self.drop_embed_pages(pane, 0);
        // A client keeps a page it already shows and does not fetch its files again.
        if !page_stays {
            self.forget_page_links(pane);
        }
        match kind {
            PaneKind::Terminal { term, .. } => {
                self.streams.pane_dropped(pane);
                if let Some(held) = self.terms.lock().unwrap().remove(term) {
                    tracing::info!(term = %term, "pty killed");
                    held.term.kill();
                }
            }
            PaneKind::Web { .. } => self.drop_artifact(pane),
            PaneKind::Browser { .. } => {
                for (side, count) in self.console.lock().unwrap().forget(pane) {
                    let on = side.as_str();
                    tracing::info!(%pane, %on, count, "browser pane console lines dropped from the log");
                }
            }
            PaneKind::Agent { agent, .. } => {
                self.end_agent(agent);
                // The caller holds the spaces lock, so the sweep that deletes this agent's
                // artifacts waits for the layout without the pane.
                if let Ok(runtime) = tokio::runtime::Handle::try_current() {
                    let me = self.me.clone();
                    runtime.spawn_blocking(move || {
                        if let Some(state) = me.upgrade() {
                            state.artifact_sweep();
                        }
                    });
                }
            }
            // A browser pane holds only its console messages (dropped above): no folder, no
            // data directory, no watch, no refresh, no terminal. The client's web view goes
            // with the pane.
            // A plugin pane owns no process: a client runs its script, or its package's backend
            // serves its page. The page's data directory goes with it.
            PaneKind::Plugin { .. } => self.drop_artifact(pane),
            // A mirror holds only its source's id; the source keeps what it shows.
            // A files pane's watches belong to the connections that asked for them.
            PaneKind::Mirror { .. }
            | PaneKind::Files { .. }
            | PaneKind::Settings { .. }
            | PaneKind::Empty { .. }
            | PaneKind::Unknown(_) => {}
        }
    }

    /// Make a space for `cwd`, with one empty pane.
    pub fn space_create(
        &self,
        cwd: Option<String>,
        name: Option<String>,
        from_pane: Option<&str>,
        session: Option<&str>,
    ) -> Result<SpaceInfo, String> {
        if let Some(cwd) = &cwd {
            let path = Path::new(cwd);
            if !path.is_absolute() || !path.is_dir() {
                return Err(format!("{cwd} is not an absolute path to a directory"));
            }
        }
        let asked = cwd.as_deref().map(real_dir);
        let cwd = asked.clone().unwrap_or_else(home_dir);
        let renamed = name.as_deref().is_some_and(|n| !n.trim().is_empty());
        let (id, pane) = (self.new_id('s'), self.new_id('p'));
        let name = match (&asked, renamed) {
            (_, true) => space_name(name.as_deref(), &cwd),
            (Some(dir), false) => space_name(None, dir),
            (None, false) => self.next_space_name(),
        };
        let space = SpaceInfo {
            id: id.clone(),
            name: name.clone(),
            renamed,
            root: Node::Pane {
                id: pane.clone(),
                status: None,
                work: None,
                name: None,
                title: None,
                quiet: false,
                pinned: false,
                cwd: Some(cwd.clone()),
                kind: PaneKind::empty(),
            },
            status: None,
            popped: Vec::new(),
            frames: Default::default(),
            backgrounded: Vec::new(),
            muted: false,
        };
        let mut spaces = self.spaces.lock().unwrap();
        let joined = self.session_to_join(&mut spaces, from_pane, session)?;
        spaces.sessions[joined].spaces.push(id.clone());
        spaces.spaces.push(space.clone());
        tracing::info!(space = %id, %name, %cwd, "space created");
        if asked.is_some() {
            self.record_recent(&cwd);
        }
        self.changed(&mut spaces);
        Ok(space)
    }

    /// The index of the session a new space joins: the one named, else the pane's, else the
    /// first. With no session, "Main" is made.
    fn session_to_join(
        &self,
        spaces: &mut Spaces,
        pane: Option<&str>,
        session: Option<&str>,
    ) -> Result<usize, String> {
        // A session named outright wins over the pane the caller happens to run in.
        if let Some(session) = session {
            return spaces.session_index(session);
        }
        if let Some(pane) = pane {
            // A pane that has since closed (a stale `$WHEEL_PANE`) falls through to the first
            // session rather than failing the new space.
            match spaces.holding(pane) {
                Ok(at) => {
                    let space = spaces.spaces[at].id.clone();
                    if let Some(i) = spaces.session_holding(&space) {
                        return Ok(i);
                    }
                }
                Err(_) => tracing::warn!(%pane, "the pane a new space asked to join no longer exists"),
            }
        }
        if !spaces.sessions.is_empty() {
            return Ok(0);
        }
        let id = self.new_id('n');
        spaces.sessions.push(SessionInfo {
            id,
            name: "Main".into(),
            spaces: Vec::new(),
        });
        Ok(spaces.sessions.len() - 1)
    }

    /// Make a session named `name`; with `dir`, one space at that folder holding one empty pane,
    /// else none.
    pub fn session_new(&self, name: &str, dir: Option<&str>) -> Result<String, String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a session needs a name".into());
        }
        let id = self.new_id('n');
        let mut spaces = self.spaces.lock().unwrap();
        spaces.sessions.push(SessionInfo {
            id: id.clone(),
            name: name.to_string(),
            spaces: Vec::new(),
        });
        tracing::info!(session = %id, %name, dir = dir.unwrap_or("-"), "session created");
        let Some(dir) = dir else {
            self.changed(&mut spaces);
            return Ok(id);
        };
        drop(spaces);
        let asked = crate::dirs::expand_home(dir);
        let cwd = if Path::new(&asked).is_absolute() && Path::new(&asked).is_dir() {
            asked
        } else {
            crate::dirs::expand_home("~")
        };
        if let Err(e) = self.space_create(Some(cwd), None, None, Some(&id)) {
            let _ = self.session_close(&id);
            return Err(e);
        }
        Ok(id)
    }

    /// Give a session the name `name`, trimmed; an empty name is refused.
    pub fn session_rename(&self, session: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a session needs a name".into());
        }
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.session_index(session)?;
        let from = std::mem::replace(&mut spaces.sessions[index].name, name.to_string());
        tracing::info!(session = %spaces.sessions[index].id, %from, to = %name, "session renamed");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Close a session: every space in it closes with its panes, then the session goes.
    pub fn session_close(&self, session: &str) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.session_index(session)?;
        let id = spaces.sessions[index].id.clone();
        for space in spaces.sessions[index].spaces.clone() {
            if let Ok(at) = spaces.index(&space) {
                self.close_locked(&mut spaces, at);
            }
        }
        spaces.sessions.retain(|s| s.id != id);
        tracing::info!(session = %id, "session closed");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Put a session at `index` among the sessions, clamped to the last position.
    pub fn session_reorder(&self, session: &str, index: usize) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let from = spaces.session_index(session)?;
        let moved = spaces.sessions.remove(from);
        let to = index.min(spaces.sessions.len());
        tracing::info!(session = %moved.id, from, to, "session reordered");
        spaces.sessions.insert(to, moved);
        self.changed(&mut spaces);
        Ok(())
    }

    /// Move a space into a session, at `index` among its spaces (the end when none). Nothing in
    /// the space stops.
    pub fn session_move(
        &self,
        space: &str,
        session: &str,
        index: Option<usize>,
    ) -> Result<(), String> {
        let close_empty = self.closes_empty_sessions();
        let mut spaces = self.spaces.lock().unwrap();
        let space = spaces.spaces[spaces.index(space)?].id.clone();
        let to = spaces.session_index(session)?;
        let from = spaces.session_holding(&space);
        spaces.detach(&space);
        let held = &mut spaces.sessions[to].spaces;
        let at = index.unwrap_or(held.len()).min(held.len());
        held.insert(at, space.clone());
        tracing::info!(%space, session = %spaces.sessions[to].id, at, "space moved to a session");
        if close_empty {
            self.close_if_empty(&mut spaces, from);
        }
        self.changed(&mut spaces);
        Ok(())
    }

    /// `Space N` for the smallest N no open space is named.
    fn next_space_name(&self) -> String {
        next_space_name_in(&self.spaces.lock().unwrap())
    }

    /// Put `dir` at the top of the recent list, dropping its older row and the rows past the limit.
    pub(crate) fn record_recent(&self, dir: &str) {
        // A linked worktree is a place work happens, not a project to come back to.
        if crate::checkout::is_linked_worktree(Path::new(dir)) {
            return;
        }
        let opened_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        let mut recent = self.recent.lock().unwrap();
        recent.retain(|r| r.dir != dir);
        recent.insert(
            0,
            wheel_proto::RecentDir {
                dir: dir.to_string(),
                opened_ms,
            },
        );
        recent.truncate(RECENT_LIMIT);
        tracing::info!(%dir, opened_ms, rows = recent.len(), "space recent recorded");
    }

    /// Give a space the name `name`, trimmed. An empty name is refused, so a space is never
    /// nameless; the folder on disk is untouched.
    pub fn space_rename(&self, id: &str, name: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("a space needs a name".into());
        }
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.index(id)?;
        spaces.spaces[index].renamed = true;
        let from = std::mem::replace(&mut spaces.spaces[index].name, name.to_string());
        tracing::info!(space = %id, %from, to = %name, "space renamed");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Name a pane, or with an empty name clear it. The name is one line.
    pub fn pane_rename(&self, pane: &str, name: &str) -> Result<(), String> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        let name: String = name.chars().take(wheel_proto::PANE_NAME_CHARS).collect();
        let new = (!name.is_empty()).then_some(name);
        let mut spaces = self.spaces.lock().unwrap();
        let Some(Node::Pane { name: held, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        else {
            return Err(format!("no pane {pane}"));
        };
        if *held == new {
            return Ok(());
        }
        tracing::info!(%pane, from = ?held, to = ?new, "pane renamed");
        *held = new;
        self.changed(&mut spaces);
        Ok(())
    }

    /// Let `pane` send pushes of its own, or with `on` false make it quiet.
    pub fn pane_push(&self, pane: &str, on: bool) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let Some(Node::Pane { quiet, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        else {
            return Err(format!("no pane {pane}"));
        };
        if *quiet == !on {
            return Ok(());
        }
        *quiet = !on;
        tracing::info!(%pane, push = on, "pane push");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Pin `pane`, so a client keeps its page loaded while no window shows it (`pane_pin`).
    pub fn pane_pin(&self, pane: &str, on: bool) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let Some(Node::Pane { pinned, .. }) = spaces.spaces.iter_mut().find_map(|s| space_leaf_mut(s, pane)) else {
            return Err(format!("no pane {pane}"));
        };
        if *pinned == on {
            return Ok(());
        }
        *pinned = on;
        tracing::info!(%pane, pinned = on, "pane pin");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Whether `pane` sends no push of its own (`pane_push`).
    pub(crate) fn pane_quiet(&self, pane: &str) -> bool {
        let spaces = self.spaces.lock().unwrap();
        let quiet = spaces
            .spaces
            .iter()
            .find_map(|s| s.trees().find_map(|t| find_leaf(t, pane)).map(|leaf| s.muted || matches!(leaf, Node::Pane { quiet: true, .. })))
            .unwrap_or(false);
        quiet
    }

    /// Put the title a program set on every pane `shows` picks, and tell every client. Not saved
    /// on its own: the restore drops titles, and the program sets its title again.
    pub(crate) fn retitle(&self, title: Option<String>, shows: impl Fn(&str, &PaneKind) -> bool) {
        let spaces = &mut *self.spaces.lock().unwrap();
        let mut changed = false;
        for space in &mut spaces.spaces {
            for tree in space.trees_mut() {
                each_leaf_mut(tree, &mut |leaf| {
                    if let Node::Pane { id, title: held, kind, .. } = leaf {
                        if shows(id, kind) && *held != title {
                            tracing::info!(pane = %id, title = title.as_deref().unwrap_or("-"), "pane title");
                            *held = title.clone();
                            changed = true;
                        }
                    }
                });
            }
        }
        if changed {
            self.broadcast_layout(spaces);
        }
    }

    /// Set the `page` of every plugin pane `shows` picks, and tell every client when one changed.
    pub(crate) fn mark_page(&self, page: Option<String>, shows: impl Fn(&str, &PaneKind) -> bool) {
        let spaces = &mut *self.spaces.lock().unwrap();
        let mut changed = false;
        for tree in spaces.spaces.iter_mut().flat_map(|s| s.trees_mut()) {
            each_leaf_mut(tree, &mut |leaf| {
                let Node::Pane { id, kind, .. } = leaf else { return };
                if !shows(id, kind) {
                    return;
                }
                if let PaneKind::Plugin { page: held, .. } = kind {
                    if *held != page {
                        tracing::info!(pane = %id, page = page.as_deref().unwrap_or("-"), "plugin pane page");
                        *held = page.clone();
                        changed = true;
                        if page.is_none() {
                            self.forget_page_links(id);
                        }
                    }
                }
            });
        }
        if changed {
            self.changed(spaces);
        }
    }

    /// Close a space and every pane in it. With `if_empty`, only while it holds one empty pane.
    pub fn space_close(&self, id: &str, if_empty: bool) -> Result<(), String> {
        let close_empty = self.closes_empty_sessions();
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.index(id)?;
        let held = &spaces.spaces[index];
        let empty_grid = matches!(&held.root, Node::Pane { kind: PaneKind::Empty { .. }, .. });
        // An empty grid beside backgrounded panes shows them instead of closing the space.
        if if_empty && empty_grid && !held.backgrounded.is_empty() {
            self.tray_to_grid(&mut spaces.spaces[index]);
            self.changed(&mut spaces);
            return Ok(());
        }
        let held = &spaces.spaces[index];
        if if_empty
            && (!held.popped.is_empty()
                || !held.backgrounded.is_empty()
                || !matches!(
                    &held.root,
                    Node::Pane {
                        kind: PaneKind::Empty { .. },
                        ..
                    }
                ))
        {
            tracing::info!(space = %id, "space close refused: it no longer holds just one empty pane");
            return Err(format!("space {id} is no longer empty; not closed"));
        }
        let session = spaces.session_holding(id);
        self.close_locked(&mut spaces, index);
        if close_empty {
            self.close_if_empty(&mut spaces, session);
        }
        self.changed(&mut spaces);
        Ok(())
    }

    /// Close space `id` after its last pane left it, and its session when that empties it. A
    /// space with a running stream stays: the stream is its, with or without a pane.
    fn close_emptied(&self, spaces: &mut Spaces, id: &str) {
        let Ok(index) = spaces.index(id) else { return };
        if self.streams.runs_in(id) {
            return;
        }
        let session = spaces.session_holding(id);
        tracing::info!(space = %id, "space closing: its last pane is gone");
        self.close_locked(spaces, index);
        if self.closes_empty_sessions() {
            self.close_if_empty(spaces, session);
        }
    }

    /// Mute or unmute a space's pushes.
    pub fn space_push(&self, id: &str, on: bool) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.index(id)?;
        spaces.spaces[index].muted = !on;
        tracing::info!(space = %id, push = on, "space push set");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Whether `sessions.close_empty` is on.
    fn closes_empty_sessions(&self) -> bool {
        self.setting(SESSIONS_CLOSE_EMPTY, None).is_ok_and(|v| v == "true")
    }

    /// Drop the session at `index` when it holds no space, unless it is the last one, which
    /// stays so there is always a session for a new space to join.
    fn close_if_empty(&self, spaces: &mut Spaces, index: Option<usize>) {
        let Some(index) = index else { return };
        if spaces.sessions.len() > 1 && spaces.sessions[index].spaces.is_empty() {
            let gone = spaces.sessions.remove(index);
            tracing::info!(session = %gone.id, name = %gone.name, "empty session closed");
        }
    }

    /// Remove the space at `index` and end what its panes showed. The caller holds the lock and
    /// announces the change.
    fn close_locked(&self, spaces: &mut Spaces, index: usize) {
        let space = spaces.remove(index);
        self.streams.close_space(&space.id);
        let mut gone = vec![(wheel_proto::StoreScope::Space, space.id.clone())];
        for (pane, kind) in space_panes(&space) {
            self.drop_content(pane, kind, false);
            gone.push((wheel_proto::StoreScope::Pane, pane.to_string()));
        }
        self.store_forget(gone);
        tracing::info!(space = %space.id, "space closed");
    }

    /// Ask every client to show a space, or a pane in it. The daemon keeps no view: nothing
    /// changes here, and each client decides what it shows and reports it with `view`.
    pub fn focus_requested(&self, space: Option<&str>, pane: Option<&str>) -> Result<(), String> {
        let spaces = self.spaces.lock().unwrap();
        let (space, pane) = match (space, pane) {
            (_, Some(pane)) => {
                let index = spaces.holding(pane)?;
                let held = &spaces.spaces[index].id;
                if space.is_some_and(|s| s != held) {
                    return Err(format!(
                        "pane {pane} is not in space {}",
                        space.unwrap_or_default()
                    ));
                }
                (held.clone(), Some(pane.to_string()))
            }
            (Some(space), None) => (spaces.spaces[spaces.index(space)?].id.clone(), None),
            (None, None) => return Err("focus needs a space or a pane".into()),
        };
        drop(spaces);
        tracing::info!(%space, pane = ?pane, "show requested");
        let _ = self.global.send(ServerMsg::SpaceFocused { space, pane });
        Ok(())
    }

    /// Ask every client to show `pane` in the space that holds it.
    pub fn show_pane(&self, pane: &str) {
        let _ = self.focus_requested(None, Some(pane));
    }

    /// Split `pane`, putting a new empty pane on the `dir` side.
    ///
    /// With no `dir`, `panes.placement` (as it resolves for the pane's space) chooses the side;
    /// the strategy's name comes back with the new pane's id.
    pub fn pane_split(
        &self,
        pane: &str,
        dir: Option<Dir>,
        site: Option<PaneSite>,
    ) -> Result<(String, Option<Placement>), String> {
        let created_apart = matches!(site, Some(PaneSite::Popped | PaneSite::Backgrounded));
        if created_apart && dir.is_some() {
            return Err("a popped or backgrounded pane has no side".into());
        }
        let strategy = match dir {
            Some(_) => None,
            None if created_apart => None,
            None => {
                let space_id = {
                    let spaces = self.spaces.lock().unwrap();
                    spaces.spaces[spaces.holding(pane)?].id.clone()
                };
                let value = self.setting(PLACEMENT, Some(&space_id))?;
                Some(Placement::parse(&value).unwrap_or(Placement::Dwindle))
            }
        };
        let size = match strategy {
            Some(Placement::Dwindle) => self.pane_grid(pane),
            _ => None,
        };
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.holding(pane)?;
        let (split_id, new_id) = (self.new_id('x'), self.new_id('p'));
        let space = &mut spaces.spaces[index];
        // The new pane starts in the directory of the pane it was made from.
        let inherited = space.pane_cwd(pane).map(str::to_string);
        if created_apart {
            let leaf = Node::Pane {
                id: new_id.clone(),
                status: None,
                work: None,
                name: None,
                title: None,
                quiet: false,
                pinned: false,
                cwd: inherited,
                kind: PaneKind::empty(),
            };
            let placed = match site {
                Some(PaneSite::Popped) => {
                    space.popped.push(leaf);
                    PaneSite::Popped
                }
                _ => {
                    space.backgrounded.push(leaf);
                    PaneSite::Backgrounded
                }
            };
            tracing::info!(space = %space.id, %pane, new = %new_id, site = placed.name(), "pane created apart from the grid");
            self.changed(&mut spaces);
            return Ok((new_id, None));
        }
        if space.site_of(pane) == Some(PaneSite::Backgrounded) {
            return Err(format!("{pane} is backgrounded; return it before splitting it"));
        }
        let tree = space
            .trees_mut()
            .find(|t| t.holds(pane))
            .ok_or_else(|| format!("no pane {pane}"))?;
        let dir = match (dir, strategy) {
            (Some(dir), _) => {
                split(tree, pane, dir, &split_id, &new_id);
                dir
            }
            (None, Some(strategy)) => place(tree, pane, strategy, size, &split_id, &new_id)
                .ok_or_else(|| format!("no pane {pane}"))?,
            (None, None) => unreachable!("a missing side always has a strategy"),
        };
        if let Some(Node::Pane { cwd, .. }) = space_leaf_mut(space, &new_id) {
            *cwd = inherited;
        }
        let space_id = space.id.clone();
        tracing::info!(space = %space_id, %pane, ?dir, placed_by = strategy.map(Placement::name), ?size, split = %split_id, new = %new_id, "pane split");
        self.changed(&mut spaces);
        Ok((new_id, strategy))
    }

    /// The terminal grid of `pane`, columns by rows, when it shows a terminal the daemon holds.
    pub(crate) fn pane_grid(&self, pane: &str) -> Option<(u16, u16)> {
        let info = self.pane_term(pane)?.info();
        (info.cols > 0 && info.rows > 0).then_some((info.cols, info.rows))
    }

    /// The terminal `pane` shows, when it is a terminal pane the daemon holds.
    pub(crate) fn pane_term(&self, pane: &str) -> Option<Arc<Term>> {
        let term = {
            let spaces = self.spaces.lock().unwrap();
            let index = spaces.holding(pane).ok()?;
            space_panes(&spaces.spaces[index])
                .into_iter()
                .find_map(|(id, kind)| match kind {
                    PaneKind::Terminal { term, .. } if id == pane => Some(term.clone()),
                    _ => None,
                })?
        };
        self.term(&term)
    }

    /// Whether any space holds `pane`.
    pub(crate) fn pane_exists(&self, pane: &str) -> bool {
        self.spaces.lock().unwrap().holding(pane).is_ok()
    }

    /// Swap the places of panes `pane` and `with`, which share a space.
    pub fn pane_swap(&self, pane: &str, with: &str) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.holding(pane)?;
        if spaces.holding(with)? != index {
            return Err(format!("{pane} and {with} are in different spaces"));
        }
        let space = &mut spaces.spaces[index];
        let tree = space
            .trees_mut()
            .find(|t| t.holds(pane) && t.holds(with))
            .ok_or_else(|| format!("{pane} and {with} are not in the same place"))?;
        if !swap(tree, pane, with) {
            return Err(format!("{pane} cannot swap with itself"));
        }
        tracing::info!(space = %space.id, %pane, %with, "panes swapped");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Move `pane` to `to`, keeping its id, its process and its scrollback. Beside a pane in its
    /// own space, the split `pane` left collapses and a new one holds `pane` and the target.
    /// Across spaces (beside a pane, at the end of a space, or in a new space after its own) the
    /// source space shows its remaining panes, and closes when it has none left; a target space
    /// whose only pane is empty loses that empty pane. An error changes nothing.
    pub fn pane_move(&self, pane: &str, to: MoveTarget) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let from = spaces.holding(pane)?;
        let split_id = self.new_id('x');
        let dest = match &to {
            MoveTarget::Beside { pane: target, .. } => {
                if target == pane {
                    return Err(format!("{pane} cannot move beside itself"));
                }
                let held = spaces.holding(target)?;
                if spaces.spaces[held].site_of(target) == Some(PaneSite::Backgrounded) {
                    return Err(format!("{target} is backgrounded; nothing can be put beside it"));
                }
                Some(held)
            }
            MoveTarget::End { space } => Some(spaces.index(space)?),
            MoveTarget::NewSpace { .. } => None,
        };
        if let (Some(dest), MoveTarget::Beside { pane: target, dir }) = (dest, &to) {
            if dest == from {
                let space = &mut spaces.spaces[from];
                let one_tree = space.trees().any(|t| t.holds(pane) && t.holds(target));
                if one_tree {
                    let tree = space
                        .trees_mut()
                        .find(|t| t.holds(pane))
                        .expect("the tree was found above");
                    move_pane(tree, pane, target, *dir, &split_id)?;
                } else {
                    let mut fresh = || self.new_id('p');
                    let leaf = take_leaf(space, pane, &mut fresh)
                        .ok_or_else(|| format!("no pane {pane}"))?;
                    let tree = space
                        .trees_mut()
                        .find(|t| t.holds(target))
                        .ok_or_else(|| format!("no pane {target}"))?;
                    if insert_beside(tree, target, *dir, &split_id, leaf).is_err() {
                        unreachable!("{target} was found in its space above");
                    }
                }
                tracing::info!(space = %space.id, %pane, %target, ?dir, split = %split_id, "pane moved");
                self.changed(&mut spaces);
                return Ok(());
            }
        }
        let alone = matches!(&spaces.spaces[from].root, Node::Pane { .. })
            && spaces.spaces[from].site_of(pane) == Some(PaneSite::Grid);
        if alone && dest == Some(from) {
            return Err(format!("{pane} is already the whole of its space"));
        }
        let new_space = match &to {
            MoveTarget::NewSpace { name, .. } => {
                let dir = spaces.spaces[from].pane_cwd(pane).map(str::to_string);
                let renamed = name.as_deref().is_some_and(|n| !n.trim().is_empty());
                let name = match (&dir, renamed) {
                    (Some(dir), _) => space_name(name.as_deref(), dir),
                    (None, true) => name.clone().unwrap_or_default().trim().to_string(),
                    (None, false) => next_space_name_in(&spaces),
                };
                Some((self.new_id('s'), name, renamed))
            }
            _ => None,
        };
        // Everything that can refuse has; from here the tree changes.
        let fresh = alone.then(|| self.new_id('p'));
        let source = &mut spaces.spaces[from];
        let leaf = take_leaf(source, pane, &mut || {
            fresh.clone().expect("a lone pane was counted above")
        })
        .ok_or_else(|| format!("no pane {pane}"))?;
        let from_id = source.id.clone();
        let frame = source.frames.remove(pane);
        let dest_id = match (dest, new_space) {
            (Some(dest), _) => {
                let space = &mut spaces.spaces[dest];
                let lone_empty = matches!(
                    &space.root,
                    Node::Pane {
                        kind: PaneKind::Empty { .. },
                        ..
                    }
                ) && match &to {
                    MoveTarget::Beside { pane: target, .. } => {
                        space.site_of(target) == Some(PaneSite::Grid)
                    }
                    _ => true,
                };
                if lone_empty {
                    space.root = leaf;
                } else {
                    match &to {
                        MoveTarget::Beside { pane: target, dir } => {
                            let tree = space
                                .trees_mut()
                                .find(|t| t.holds(target))
                                .expect("the target was found in its space above");
                            if insert_beside(tree, target, *dir, &split_id, leaf).is_err() {
                                unreachable!("{target} was found in its space above");
                            }
                        }
                        _ => append_end(&mut space.root, &split_id, leaf),
                    }
                }
                space.id.clone()
            }
            (None, Some((id, name, renamed))) => {
                spaces.spaces.insert(
                    from + 1,
                    SpaceInfo {
                        id: id.clone(),
                        name,
                        renamed,
                        root: leaf,
                        status: None,
                        popped: Vec::new(),
                        frames: Default::default(),
                        backgrounded: Vec::new(),
                        muted: false,
                    },
                );
                match spaces.session_holding(&from_id) {
                    Some(session) => {
                        let held = &mut spaces.sessions[session].spaces;
                        let at = held.iter().position(|x| *x == from_id).map_or(held.len(), |i| i + 1);
                        held.insert(at, id.clone());
                    }
                    None => {
                        let joined = self.session_to_join(&mut spaces, None, None)?;
                        spaces.sessions[joined].spaces.push(id.clone());
                    }
                }
                id
            }
            (None, None) => unreachable!("a move without a space goes to a new one"),
        };
        // The pane's floating window goes with it, so popped out there it opens where it was.
        if let (Some(frame), Ok(index)) = (frame, spaces.index(&dest_id)) {
            spaces.spaces[index].frames.insert(pane.to_owned(), frame);
        }
        if let Some(fresh) = &fresh {
            // The moved pane was the whole grid; with nothing popped or backgrounded, the space goes.
            if spaces.index(&from_id).is_ok_and(|i| is_only_pane(&spaces.spaces[i], fresh)) {
                self.close_emptied(&mut spaces, &from_id);
            }
        }
        tracing::info!(from = %from_id, to = %dest_id, %pane, split = %split_id, "pane moved to another space");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Close a pane. A space that loses its last pane closes, and with it a session left with no
    /// space; a grid emptied while panes are popped out or backgrounded gets one new empty pane.
    /// A popped tree that loses its last pane is gone; a backgrounded pane leaves the tray.
    pub fn pane_close(&self, pane: &str) -> Result<(), String> {
        self.close_pane(pane, true)
    }

    /// Make the space's grid hold every backgrounded tree side by side, emptying the tray.
    fn tray_to_grid(&self, space: &mut SpaceInfo) {
        let trees = std::mem::take(&mut space.backgrounded);
        let mut ids = std::iter::repeat_with(|| self.new_id('x'));
        space.root = chain_nodes(trees, Axis::Horizontal, &mut ids);
    }

    /// `pane_close` for a stream ending its own run pane: the space stays, with an empty pane.
    pub(crate) fn pane_close_keeping_space(&self, pane: &str) -> Result<(), String> {
        self.close_pane(pane, false)
    }

    fn close_pane(&self, pane: &str, close_space: bool) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.holding(pane)?;
        let space = &mut spaces.spaces[index];
        let site = space.site_of(pane).expect("holding found the pane");
        let last = site == PaneSite::Grid && is_only_pane(space, pane);
        // The last grid pane closing while panes are backgrounded shows them in the grid.
        let shows_tray = site == PaneSite::Grid
            && !space.backgrounded.is_empty()
            && matches!(&space.root, Node::Pane { id, .. } if id == pane);
        // Kept, a space whose whole is one empty pane is already what closing it would leave.
        if !close_space && last && matches!(&space.root, Node::Pane { kind: PaneKind::Empty { .. }, .. }) {
            return Ok(());
        }
        let kind = space_find(space, pane).cloned().expect("holding found the pane");
        let fresh = self.new_id('p');
        take_leaf(space, pane, &mut || fresh.clone());
        if shows_tray {
            self.tray_to_grid(space);
        }
        self.drop_content(pane, &kind, false);
        self.store_forget(vec![(wheel_proto::StoreScope::Pane, pane.to_string())]);
        tracing::info!(space = %space.id, %pane, site = site.name(), "pane closed");
        if close_space && last {
            let id = space.id.clone();
            self.close_emptied(&mut spaces, &id);
        }
        self.changed(&mut spaces);
        Ok(())
    }

    /// Make a mirror of `source` in space `space` (`pane_mirror`): it takes the space's lone empty
    /// pane, else goes where `panes.placement` splits the space's last grid pane. The source may be
    /// in any space of any session; one that is a mirror is refused. Returns the mirror's id.
    pub fn pane_mirror(&self, source: &str, space: &str) -> Result<String, String> {
        let (lone_empty, last) = {
            let spaces = self.spaces.lock().unwrap();
            let target = spaces.index(space)?;
            let from = spaces.holding(source)?;
            if matches!(space_find(&spaces.spaces[from], source), Some(PaneKind::Mirror { .. })) {
                return Err(format!("{source} is a mirror; mirror its source instead"));
            }
            let root = &spaces.spaces[target].root;
            let lone_empty = match root {
                Node::Pane { id, kind: PaneKind::Empty { .. }, .. } => Some(id.clone()),
                _ => None,
            };
            (lone_empty, last_pane(root).to_string())
        };
        if lone_empty.as_deref() == Some(source) {
            return Err(format!("{source} is space {space}'s only pane; a pane cannot mirror itself"));
        }
        let pane = match lone_empty {
            Some(empty) => empty,
            None => self.pane_split(&last, None, None)?.0,
        };
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.holding(&pane)?;
        let slot = space_find_mut(&mut spaces.spaces[index], &pane).ok_or_else(|| format!("no pane {pane}"))?;
        if !matches!(slot, PaneKind::Empty { .. }) {
            return Err(format!("{pane} changed while the mirror was made; try again"));
        }
        *slot = PaneKind::Mirror {
            source: source.to_string(),
            extra: Extra::default(),
        };
        self.changed(&mut spaces);
        // The source may have closed while the slot was made; then the change closed the mirror too.
        if !matches!(spaces.holding(&pane).map(|i| space_find(&spaces.spaces[i], &pane)), Ok(Some(PaneKind::Mirror { .. }))) {
            return Err(format!("{source} closed while its mirror was made"));
        }
        tracing::info!(%space, %pane, %source, "mirror made");
        Ok(pane)
    }

    /// Split `pane` and show a page or an artifact in the new pane: a browser pane on `url`, or a
    /// web pane on `artifact` (one of the two). A pane that cannot show it is closed again, so a
    /// refusal leaves the layout as it was. Returns the new pane's id.
    pub async fn pane_open(
        &self,
        pane: &str,
        dir: Option<Dir>,
        site: Option<PaneSite>,
        url: Option<String>,
        artifact: Option<String>,
        scope: Option<ArtifactScope>,
        files: Option<wheel_proto::FilesPath>,
    ) -> Result<String, String> {
        let kind = match (&url, &artifact, &files) {
            (Some(_), None, None) => NewPaneKind::Browser,
            (None, Some(_), None) => NewPaneKind::Web,
            (None, None, Some(_)) => NewPaneKind::Files,
            _ => return Err("pane_open needs a url, an artifact or files, and only one".into()),
        };
        if files.is_some() && scope.is_some() {
            return Err("scope is only for a web pane, not a files pane".into());
        }
        let new = self.pane_split(pane, dir, site)?.0;
        let set = match &files {
            Some(target) => self.pane_set_files(&new, target).map(|_| ()),
            None => self
                .pane_set_kind(&new, kind, artifact, scope, url, None)
                .await
                .map(|_| ()),
        };
        if let Err(e) = set {
            let _ = self.pane_close(&new);
            return Err(e);
        }
        Ok(new)
    }

    /// Change what a pane shows. A terminal or an agent starts in the space's directory; a web
    /// pane shows the artifact `artifact` names in `scope` (or, with no scope, in the first scope
    /// that has an entry by that name), which only it takes; a browser pane opens `url`, or the
    /// `browser.homepage` setting as it resolves for the pane's space when no URL is given; a
    /// plugin pane shows a pane of a plugin that resolves for the space. Whatever the pane showed before goes. Returns what the pane shows now.
    pub async fn pane_set_kind(
        &self,
        pane: &str,
        kind: NewPaneKind,
        artifact: Option<String>,
        scope: Option<ArtifactScope>,
        url: Option<String>,
        plugin: Option<PluginPaneRef>,
    ) -> Result<PaneKind, String> {
        let only_for = |ok: bool, given: bool, what: &str, only: &str| {
            if given && !ok {
                Err(format!("{what} only for a {only} pane, not {kind:?}").to_lowercase())
            } else {
                Ok(())
            }
        };
        only_for(kind == NewPaneKind::Plugin, plugin.is_some(), "plugin is", "plugin")?;
        only_for(kind == NewPaneKind::Web, artifact.is_some() || scope.is_some(), "artifact and scope are", "web")?;
        only_for(kind == NewPaneKind::Browser, url.is_some(), "url is", "browser")?;
        // A web pane's artifact and its space's directory, kept for the watch the swap below sets.
        let mut watching = None;
        let new = match (kind, artifact) {
            (NewPaneKind::Web, Some(name)) => {
                let cwd = self.pane_project(pane)?;
                let artifact = self.pane_artifact_ref(scope, &name, &cwd)?;
                // An entry that names a page rather than a folder opens a browser pane on it; a
                // web pane cannot show http from its own origin (ADR-0005).
                // A registry that cannot be read leaves the pane a web pane, which reports it.
                match self
                    .artifact_entry(&artifact, &cwd)
                    .ok()
                    .flatten()
                    .and_then(|e| e.url)
                {
                    Some(url) => PaneKind::Browser {
                        url: page(&url)?,
                        extra: Extra::default(),
                    },
                    None => {
                        watching = Some((artifact.clone(), cwd));
                        PaneKind::Web {
                            artifact,
                            extra: Extra::default(),
                        }
                    }
                }
            }
            (NewPaneKind::Web, None) => {
                return Err("a web pane needs artifact, the name of an artifact".into())
            }
            (NewPaneKind::Plugin, _) => {
                let Some(PluginPaneRef { plugin, pane: plugin_pane }) = plugin else {
                    return Err("a plugin pane needs plugin, a plugin's id and the id of its pane".into());
                };
                let cwd = self.pane_project(pane)?;
                let state = self.me.upgrade().ok_or("wheeld is shutting down")?;
                let (check_plugin, check_pane) = (plugin.clone(), plugin_pane.clone());
                let page = tokio::task::spawn_blocking(move || state.plugin_check(&cwd, &check_plugin, &check_pane))
                    .await
                    .map_err(|e| format!("plugin check failed: {e}"))??;
                PaneKind::Plugin {
                    plugin,
                    pane: plugin_pane,
                    page,
                    extra: Extra::default(),
                }
            }
            (NewPaneKind::Browser, _) => {
                let space = {
                    let spaces = self.spaces.lock().unwrap();
                    spaces.spaces[spaces.holding(pane)?].id.clone()
                };
                // `url` is the pane's home (a caller's `home`, else its page), else the homepage
                // setting as it reads for this pane's own space (a project that sets its own
                // opens that and every other project opens the machine's). A page given is read
                // as an address field reads typed text, so `example.com` opens https.
                let url = match url {
                    Some(url) => {
                        let user_home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
                        wheel_proto::page_typed(&url, &user_home)?
                    }
                    None => self.setting(HOMEPAGE, Some(&space))?,
                };
                PaneKind::Browser {
                    url: page(&url)?,
                    extra: Extra::default(),
                }
            }
            (NewPaneKind::Files, _) => return Err("a files pane is set with pane_set_files".into()),
            (NewPaneKind::Empty, _) => PaneKind::empty(),
            (NewPaneKind::Settings, _) => PaneKind::Settings { extra: Extra::default() },
            (NewPaneKind::Terminal, _) => self.new_terminal_kind(pane, None).await?,
        };
        let shown = self.install(pane, new, watching);
        if kind == NewPaneKind::Terminal && shown.is_ok() {
            if let Some(why) = self.pane_term(pane).and_then(|term| term.crashed()) {
                return Err(why);
            }
        }
        if shown.is_ok() && kind == NewPaneKind::Plugin {
            // The watch is up before the reply, so a save right after it is seen.
            self.sync_plugin_watch_now().await;
        }
        shown
    }

    /// A terminal pane's kind with a new terminal in the pane's directory: its shell, or with
    /// `exec` that command as the terminal's process.
    async fn new_terminal_kind(&self, pane: &str, exec: Option<&str>) -> Result<PaneKind, String> {
        let cwd = self.pane_dir(pane)?;
        let shell = self.shell_in(&cwd);
        self.record_recent(&cwd);
        let term = self
            .open_term(
                cwd.clone(),
                shell,
                (PANE_COLS, PANE_ROWS),
                Owner::Pane,
                Some((pane, &cwd)),
                &Default::default(),
                exec,
            )
            .await?;
        Ok(PaneKind::Terminal {
            term: term.id.clone(),
            agent: None,
            env: Default::default(),
            command: None,
            command_root: false,
            program: None,
            exec: exec.map(|command| Box::new(wheel_proto::TermExec { command: command.into(), end: None })),
            extra: Extra::default(),
        })
    }

    /// Make `pane` a Files pane on `target`, a folder or one file, a relative path read against
    /// the space's directory (ADR-0068). Returns what the pane shows now.
    pub(crate) fn pane_set_files(
        &self,
        pane: &str,
        target: &wheel_proto::FilesPath,
    ) -> Result<PaneKind, String> {
        let cwd = self.pane_dir(pane)?;
        let (root, file) = crate::fs_pane::resolve_target(target, &cwd)?;
        self.set_pane_cwd(pane, &root);
        self.install(
            pane,
            PaneKind::Files {
                root,
                file,
                free: matches!(target, wheel_proto::FilesPath::Browse(_)),
                extra: Extra::default(),
            },
            None,
        )
    }

    /// Put `new` in `pane`, ending what it showed, and return what it shows now. `watching` is a
    /// web pane's artifact and its space's directory, for the watch the swap sets.
    pub(crate) fn install(
        &self,
        pane: &str,
        new: PaneKind,
        watching: Option<(ArtifactRef, String)>,
    ) -> Result<PaneKind, String> {
        let mut spaces = self.spaces.lock().unwrap();
        // The pane may have closed while the shell started.
        let Some(slot) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_find_mut(s, pane))
        else {
            self.drop_content(pane, &new, false);
            return Err(format!("no pane {pane}"));
        };
        let old = std::mem::replace(slot, new);
        let page_stays = match (&old, &*slot) {
            (PaneKind::Web { artifact: was, .. }, PaneKind::Web { artifact: now, .. }) => was == now,
            (
                PaneKind::Plugin { plugin: was, pane: was_pane, page: was_page @ Some(_), .. },
                PaneKind::Plugin { plugin: now, pane: now_pane, page: now_page, .. },
            ) => (was, was_pane, was_page) == (now, now_pane, now_page),
            _ => false,
        };
        self.drop_content(pane, &old, page_stays);
        if let Some(Node::Pane { work, title, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        {
            if work.take().is_some() {
                tracing::info!(%pane, "pane kind changed; its declared work is cleared");
            }
            *title = None;
        }
        if let Some((artifact, cwd)) = &watching {
            self.show_artifact(pane, artifact, cwd);
        }
        // A new agent may have its conversation id already.
        self.sync_conversations(&mut spaces);
        let now = space_find(&spaces.spaces[spaces.holding(pane)?], pane)
            .cloned()
            .ok_or_else(|| format!("no pane {pane}"))?;
        tracing::info!(%pane, kind = ?now, "pane kind");
        self.changed(&mut spaces);
        Ok(now)
    }

    /// Start a terminal or an agent in `pane` of `space` (or, with no pane, in a new pane split
    /// right of the space's last one), whatever the
    /// pane showed going. An agent gets
    /// `message` as its first message and the call waits up to `AgentTiming::start_wait` for it to be
    /// ready: an error when it gave up, otherwise its state, `starting` or `failed` when the
    /// wait ran out first. A message and an `agent` (by name, else the `agent.default` setting)
    /// are only for an agent.
    pub async fn pane_start(
        &self,
        space: &str,
        pane: Option<String>,
        kind: StartKind,
        options: StartOptions,
    ) -> Result<Started, String> {
        let StartOptions {
            message,
            agent,
            model,
            permissions,
            dir,
        } = options;
        if let Some(dir) = &dir {
            let path = std::path::Path::new(dir);
            if !path.is_absolute() {
                return Err(format!("dir {dir} is not an absolute path"));
            }
            if !path.is_dir() {
                return Err(format!("dir {dir} is not an existing directory"));
            }
        }
        if kind == StartKind::Terminal && message.is_some() {
            return Err("a first message is only for an agent pane".into());
        }
        if kind == StartKind::Terminal && agent.is_some() {
            return Err("an agent name is only for an agent pane".into());
        }
        if kind == StartKind::Terminal && model.is_some() {
            return Err("a model is only for an agent pane".into());
        }
        if kind == StartKind::Terminal
            && (permissions.permission_mode.is_some() || permissions.sandbox.is_some())
        {
            return Err("a permission mode and a sandbox are only for an agent pane".into());
        }
        // Refused before any pane is made or changed, so a program that is missing leaves the
        // layout as it was.
        let agent = agent.unwrap_or_else(|| self.agent_default());
        if kind == StartKind::Agent {
            self.agent_ready(&agent)?;
            let harness = Harness::parse(&agent).ok_or_else(|| format!("no agent {agent}"))?;
            crate::driver::check_permissions(
                harness,
                permissions.permission_mode.as_deref(),
                permissions.sandbox.as_deref(),
            )?;
        }
        let pane = {
            let spaces = self.spaces.lock().unwrap();
            let held = &spaces.spaces[spaces.index(space)?];
            match pane {
                Some(pane) if space_find(held, &pane).is_none() => {
                    return Err(format!("pane {pane} is not in space {space}"))
                }
                Some(pane) => Ok(pane),
                None => Err(last_pane(&held.root).to_string()),
            }
        };
        let (pane, split) = match pane {
            Ok(pane) => (pane, false),
            Err(last) => (self.pane_split(&last, Some(Dir::Right), None)?.0, true),
        };
        if let Some(dir) = &dir {
            self.set_pane_cwd(&pane, dir);
        }
        let started = match kind {
            StartKind::Terminal => self
                .pane_set_kind(&pane, NewPaneKind::Terminal, None, None, None, None)
                .await
                .map(|_| None)
                .map_err(|e| (e, false)),
            StartKind::Agent => self
                .start_agent(space, &pane, &agent, message, model, permissions, None)
                .await
                .map(Some),
        };
        match started {
            Ok(agent) => Ok(Started {
                pane,
                agent: agent.as_ref().map(|(agent, _)| agent.clone()),
                state: agent.map(|(_, state)| state),
            }),
            Err((e, kept)) => {
                // A pane made only for this start goes with it, unless it now holds an agent
                // that failed to come up: that pane stays open showing the error.
                if split && !kept {
                    let _ = self.pane_close(&pane);
                }
                Err(e)
            }
        }
    }

    /// Fork agent `agent`'s conversation through its first `turns` turns into a new agent pane
    /// split right of the agent's own, with the agent's harness, model, permissions and account.
    /// The agent's own conversation goes on untouched. Refused for an agent whose harness cannot
    /// fork, or that has no conversation yet; a pane made for this that fails to start is closed.
    pub async fn pane_fork(&self, agent: &str, turns: usize) -> Result<Started, String> {
        let (space, space_cwd, pane, agent, harness, model, permissions) = {
            let spaces = self.spaces.lock().unwrap();
            spaces
                .spaces
                .iter()
                .find_map(|held| {
                    space_panes(held)
                        .into_iter()
                        .find_map(|(pane, kind)| match kind {
                            PaneKind::Agent {
                                agent: a,
                                harness,
                                model,
                                permissions,
                                ..
                            } if a == agent || pane == agent => Some((
                                held.id.clone(),
                                held.pane_cwd(pane).map_or_else(home_dir, str::to_string),
                                pane.to_string(),
                                a.clone(),
                                harness.clone(),
                                model.clone(),
                                permissions.as_deref().cloned().unwrap_or_default(),
                            )),
                            _ => None,
                        })
                })
                .ok_or_else(|| format!("no agent pane holds agent {agent}"))?
        };
        if turns == 0 {
            return Err("a fork holds at least one turn".into());
        }
        let conversation = self
            .agent(&agent)?
            .conversation_id()
            .ok_or_else(|| format!("agent {agent} has no conversation to fork yet"))?;
        // Refused before a pane is made: Claude Code's transcript says at once whether it holds
        // that many turns. Codex says so when its fork starts.
        // The home the agent runs with, where its conversation is kept; the fork picks it.
        let source_home = self.agent(&agent)?.home().map(|h| h.display().to_string());
        if Harness::parse(&harness) == Some(Harness::Claude) {
            let home = crate::claude::store(source_home.as_deref().map(std::path::Path::new))
                .ok_or("the agent's configuration directory is not known")?;
            let cwd = space_cwd.clone();
            let source = conversation.clone();
            tokio::task::spawn_blocking(move || {
                crate::claude::fork_point(&home, std::path::Path::new(&cwd), &source, turns)
            })
            .await
            .map_err(|e| e.to_string())??;
        }
        // The fork starts on the model picked in the agent it copies; a Codex chat keeps its own.
        let model = match Harness::parse(&harness) {
            Some(Harness::Codex) => model,
            _ => self.agent(&agent)?.launch_model(),
        };
        let (new, _) = self.pane_split(&pane, Some(Dir::Right), None)?;
        let source = ForkSource {
            conversation,
            turns,
            cwd: Some(space_cwd),
            home: source_home,
        };
        match self
            .start_agent(
                &space,
                &new,
                &harness,
                None,
                model,
                permissions,
                Some(source),
            )
            .await
        {
            Ok((started, state)) => Ok(Started {
                pane: new,
                agent: Some(started),
                state: Some(state),
            }),
            // A fork that did not start is no use as an error pane: the pane goes with it.
            Err((e, _)) => {
                let _ = self.pane_close(&new);
                Err(e)
            }
        }
    }

    /// Run `command` in a new terminal pane split right of `pane`, in its space's directory, and
    /// return that pane. Typed into the pane's shell, so the shell stays open and
    /// shows the output; with `exec` it is instead the terminal's process (ADR-0078), which a
    /// restart never runs again. A pane that cannot start a terminal is closed again.
    pub async fn pane_run(
        &self,
        pane: &str,
        command: &str,
        site: Option<PaneSite>,
        exec: bool,
    ) -> Result<String, String> {
        if command.trim().is_empty() {
            return Err("there is no command to run".into());
        }
        let apart = matches!(site, Some(PaneSite::Popped | PaneSite::Backgrounded));
        let new = self
            .pane_split(pane, (!apart).then_some(Dir::Right), site)?
            .0;
        let mut started = if exec {
            match self.new_terminal_kind(&new, Some(command)).await {
                Ok(kind) => self.install(&new, kind, None).map(|_| ()),
                Err(e) => Err(e),
            }
        } else {
            self.pane_set_kind(&new, NewPaneKind::Terminal, None, None, None, None)
                .await
                .and_then(|_| self.start_command(&new, command, true))
        };
        // It can die between its start and this reply.
        if let Some(why) = self.pane_term(&new).and_then(|term| term.crashed()) {
            started = Err(why);
        }
        if let Err(e) = started {
            let _ = self.pane_close(&new);
            return Err(e);
        }
        tracing::info!(%pane, new = %new, %command, "pane run");
        Ok(new)
    }

    /// Type `command` into terminal pane `pane`'s shell. With `keep`, also keep it as the pane's
    /// command, saved with the layout, so a restored pane types it again while it was still
    /// running ([`Self::sample_terminals`] drops it once the shell is back at its prompt) and
    /// [`crate::retype`] lets it.
    pub(crate) fn start_command(&self, pane: &str, command: &str, keep: bool) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.holding(pane)?;
        let Some(PaneKind::Terminal { term, command: kept, command_root, .. }) = space_find_mut(&mut spaces.spaces[index], pane) else {
            return Err(format!("pane {pane} did not start a terminal"));
        };
        // Every caller names a pane it just opened, so no agent waits here; the check keeps it so.
        if let Some(why) = self.child_typing_refusal(term) {
            return Err(why.to_string());
        }
        self.term(term)
            .ok_or_else(|| format!("no terminal {term}"))?
            .type_line(command)
            .map_err(|e| e.to_string())?;
        if keep {
            *kept = Some(command.to_string());
            *command_root = false;
            self.changed(&mut spaces);
        }
        Ok(())
    }

    /// The home each saved agent pane of `spaces` starts with, by pane: the value the pane picked
    /// for its harness's home variable, else what the login shell gives in the directory the agent
    /// runs in, as for a new pane. The shell is asked once per harness and directory, every
    /// question at once, so a restore waits for the slowest answer rather than their sum.
    pub(crate) async fn saved_agent_homes(
        &self,
        spaces: &[SpaceInfo],
    ) -> HashMap<String, Result<Option<String>, String>> {
        let mut homes = HashMap::new();
        let mut asks: HashMap<(String, String), Vec<String>> = HashMap::new();
        for space in spaces {
            for saved in agent_panes(space) {
                match self.known_agent_home(space, &saved) {
                    Some(home) => {
                        homes.insert(saved.pane, Ok(home));
                    }
                    None => {
                        let cwd = space
                            .pane_cwd(&saved.pane)
                            .map_or_else(home_dir, str::to_string);
                        asks.entry((saved.harness, cwd))
                            .or_default()
                            .push(saved.pane);
                    }
                }
            }
        }
        let answers = futures_util::future::join_all(
            asks.keys().map(|(harness, cwd)| self.shell_agent_home(harness, cwd)),
        )
        .await;
        for (panes, answer) in asks.into_values().zip(answers) {
            for pane in panes {
                homes.insert(pane, answer.clone());
            }
        }
        homes
    }

    /// The home the saved agent pane `saved` of `space` starts with when it is known without asking
    /// the login shell: the value the pane picked for its harness's home variable (empty is no
    /// override), else none when a home setting applies or the harness is unknown. `None` means
    /// only the login shell can say ([`Self::shell_agent_home`]).
    fn known_agent_home(&self, space: &SpaceInfo, saved: &AgentPane) -> Option<Option<String>> {
        let Some(harness) = Harness::parse(&saved.harness) else {
            return Some(None);
        };
        if let Some(home) = saved_place(space, &saved.pane).env.get(harness.home_var()) {
            return Some((!home.is_empty()).then(|| home.clone()));
        }
        self.agent_home(&saved.harness).is_some().then_some(None)
    }

    /// Start the agent of a saved agent pane under its saved name, loading its saved conversation,
    /// in the directory its pane holds, in a space whose layout is `root`, with config directory
    /// `home` ([`Self::saved_agent_homes`]).
    fn start_saved_agent(
        &self,
        root: &SpaceInfo,
        saved: AgentPane,
        home: Result<Option<String>, String>,
    ) -> Result<(), String> {
        let home = home?;
        // A conversation switched over from a terminal runs where Claude Code ran it.
        let place = saved_place(root, &saved.pane);
        let cwd = root
            .pane_cwd(&saved.pane)
            .map_or_else(home_dir, str::to_string);
        let permissions = match space_find(root, &saved.pane) {
            Some(PaneKind::Agent { permissions, .. }) => permissions.as_deref().cloned().unwrap_or_default(),
            _ => AgentPermissions::default(),
        };
        // A hand-edited layout can name a mode the agent does not have; say so here rather than
        // let the agent fail at spawn.
        let harness =
            Harness::parse(&saved.harness).ok_or_else(|| format!("no agent {}", saved.harness))?;
        crate::driver::check_permissions(
            harness,
            permissions.permission_mode.as_deref(),
            permissions.sandbox.as_deref(),
        )?;
        self.spawn_agent(
            &saved.agent,
            (&saved.pane, &saved.harness),
            &cwd,
            AgentStart {
                conversation: saved.conversation,
                fork: None,
                home,
                context: saved.context,
                steps: saved.steps,
                model: saved.model,
                permissions,
                env: picked_besides_home(place.env, harness),
            },
        )?;
        Ok(())
    }

    /// Start the agent panes a restore kept as saved: one whose home only the login shell can say,
    /// one whose program was not yet found, or one whose shell gave no answer for its home. Called
    /// only while holding `starting_kept_agents` ([`Self::start_kept_agents`]), so never two at
    /// once, nor before a restore has set its layout. Returns how many are still kept because the
    /// shell gave no answer for their home.
    pub(crate) async fn start_unstarted_agents(&self) -> usize {
        let kept = std::mem::take(&mut *self.kept_agents.lock().unwrap());
        let waiting: Vec<(String, SpaceInfo, AgentPane)> = {
            let spaces = self.spaces.lock().unwrap();
            spaces
                .spaces
                .iter()
                .flat_map(|space| {
                    agent_panes(space)
                        .into_iter()
                        .filter(|a| kept.contains(&a.agent))
                        .map(|a| (space.id.clone(), space.clone(), a))
                })
                .collect()
        };
        let roots: Vec<SpaceInfo> = waiting.iter().map(|(_, root, _)| root.clone()).collect();
        let mut homes = self.saved_agent_homes(&roots).await;
        let mut no_home_left = 0;
        for (space, root, saved) in waiting {
            let (pane, agent) = (saved.pane.clone(), saved.agent.clone());
            // The shell was asked without the lock: a pane closed, or started by hand, meanwhile is
            // left as it is now.
            let still = {
                let spaces = self.spaces.lock().unwrap();
                spaces.spaces.iter().any(|s| {
                    matches!(space_find(s, &pane), Some(PaneKind::Agent { agent: a, .. }) if *a == agent)
                }) && self.agent(&agent).is_err()
            };
            if !still {
                continue;
            }
            let home = homes.remove(&pane).unwrap_or(Ok(None));
            let no_home = home.is_err();
            match self.start_saved_agent(&root, saved, home) {
                Ok(()) => tracing::info!(%space, %pane, %agent, "kept agent started"),
                Err(e) => {
                    tracing::warn!(%space, %pane, %agent, error = %e, "agent still cannot start");
                    self.kept_agents.lock().unwrap().insert(agent);
                    no_home_left += usize::from(no_home);
                }
            }
        }
        no_home_left
    }

    /// Make `pane` an agent pane, send its agent `message` if there is one, and wait for it to
    /// be ready. Returns the agent's name and state; an error carries whether the pane is now
    /// an agent pane, which a caller that made the pane for this start keeps.
    #[allow(clippy::too_many_arguments)]
    async fn start_agent(
        &self,
        space: &str,
        pane: &str,
        harness: &str,
        message: Option<String>,
        model: Option<String>,
        permissions: AgentPermissions,
        fork: Option<ForkSource>,
    ) -> Result<(String, AgentState), (String, bool)> {
        // A second start on a pane whose first has not heard back from its agent would `install`
        // over that agent and end it, so it is refused; the claim is held through the wait for
        // the agent to be ready, because the second start of a double click lands in that wait.
        let _starting = StartClaim::take(&self.agent_starts, pane).map_err(|e| (e, false))?;
        // A fork runs where the conversation it copies was kept, with the account that kept it;
        // otherwise in the pane's directory.
        let named = fork.as_ref().and_then(|f| f.cwd.clone());
        let held = self.pane_dir(pane).map_err(|e| (e, false))?;
        let cwd = named.clone().unwrap_or_else(|| held.clone());
        let name = self.new_id('w');
        let home = match &fork {
            Some(fork) => fork.home.clone(),
            None => self
                .shell_agent_home(harness, &cwd)
                .await
                .map_err(|e| (e, false))?,
        };
        self.spawn_agent(
            &name,
            (pane, harness),
            &cwd,
            AgentStart {
                fork: fork.as_ref().map(|f| (f.conversation.clone(), f.turns)),
                home: home.clone(),
                model: model.clone(),
                permissions: permissions.clone(),
                ..Default::default()
            },
        )
        .map_err(|e| (e, false))?;
        let picked: std::collections::BTreeMap<String, String> = match (&fork, Harness::parse(harness)) {
            (Some(_), Some(h)) => [(h.home_var().to_string(), home.unwrap_or_default())].into(),
            _ => Default::default(),
        };
        let new = PaneKind::Agent {
            agent: name.clone(),
            harness: harness.to_string(),
            conversation: None,
            visited: Vec::new(),
            state: None,
            model,
            context: None,
            steps: Vec::new(),
            // A fork picks the account its conversation is kept in, so a restart finds it there;
            // a home the login shell gave is asked for again on restart.
            place: wheel_proto::AgentPlace::boxed(picked),
            permissions: AgentPermissions::boxed(
                permissions.permission_mode,
                permissions.sandbox,
                permissions.approvals_reviewer,
                permissions.permission_profile,
            ),
            login: None,
            extra: Extra::default(),
        };
        // A pane that closed while the agent spawned ends the agent it was given.
        self.install(pane, new, None).map_err(|e| (e, false))?;
        if cwd != held {
            self.set_pane_cwd(pane, &cwd);
        }
        let live = self.agent(&name).map_err(|e| (e, true))?;
        let could_not_start = |e: String| {
            tracing::warn!(%space, %pane, %name, error = %e, "agent could not start");
            (
                format!(
                    "agent {name} in pane {pane} could not start: {e}. Its pane stays open showing the error; wheel pane close removes it"
                ),
                true,
            )
        };
        if let Some(message) = message {
            if let Err(e) = live.send(message) {
                // A start the agent refused can give up before its first message reaches it; the
                // refusal is why the start failed. Giving up settles the start right after.
                if matches!(live.state(), AgentState::GaveUp { .. }) {
                    if let Err(why) = live.started().await {
                        return Err(could_not_start(why));
                    }
                }
                return Err((e, true));
            }
        }
        tracing::info!(%space, %pane, %name, "agent started");
        let start_wait = self.agent_timing.lock().unwrap().start_wait;
        match tokio::time::timeout(start_wait, live.started()).await {
            Ok(Ok(())) => tracing::info!(%name, "agent ready"),
            Ok(Err(e)) => return Err(could_not_start(e)),
            Err(_) => {
                tracing::info!(%name, wait_ms = start_wait.as_millis() as u64, "agent still starting")
            }
        }
        Ok((name, live.state()))
    }

    /// The copy of browser pane `pane`'s page that `side` draws wrote `entries` to its console.
    /// `reset` means that copy just loaded, so what was kept for it goes first; the other side's
    /// messages stay. Every message is kept; wheeld's log takes a bounded share of them
    /// (`ConsoleBuffers::log_share`) and says how many it left out.
    pub fn pane_console(
        &self,
        pane: &str,
        side: Side,
        reset: bool,
        mut entries: Vec<wheel_proto::ConsoleEntry>,
    ) -> Result<(), String> {
        self.browser_pane(pane)?;
        let on = side.as_str();
        if reset {
            self.console.lock().unwrap().clear(pane, side);
            tracing::info!(%pane, %on, "browser pane console cleared by a page load");
        }
        if entries.is_empty() {
            return Ok(());
        }
        for e in &mut entries {
            // A page can write any amount; the buffer, the log and every client get a bounded line.
            if let Some((at, _)) = e.text.char_indices().nth(crate::console::MAX_TEXT) {
                e.text.truncate(at);
                e.text.push('…');
            }
        }
        let mut console = self.console.lock().unwrap();
        let share = console.log_share(pane, side, std::time::Instant::now(), entries.len());
        if share.dropped > 0 {
            tracing::info!(%pane, %on, count = share.dropped, "browser pane console lines dropped from the log");
        }
        for e in &entries[..share.lines] {
            tracing::info!(%pane, %on, time = e.time, level = %e.level, text = %e.text, url = ?e.url, line = ?e.line, "browser pane console");
        }
        console.append(pane, side, entries.clone());
        drop(console);
        let _ = self.global.send(ServerMsg::PaneConsoleAppended {
            pane: pane.to_string(),
            on: on.to_string(),
            entries,
        });
        Ok(())
    }

    /// The console messages `side`'s copy of browser pane `pane`'s page wrote since its last load.
    pub fn pane_console_read(
        &self,
        pane: &str,
        side: Side,
        since: Option<u64>,
    ) -> Result<Vec<wheel_proto::ConsoleEntry>, String> {
        self.browser_pane(pane)?;
        Ok(self.console.lock().unwrap().read(pane, side, since))
    }

    pub(crate) fn browser_pane(&self, pane: &str) -> Result<(), String> {
        let spaces = self.spaces.lock().unwrap();
        let kind = spaces
            .spaces
            .iter()
            .find_map(|s| space_find(s, pane))
            .ok_or_else(|| format!("no such pane {pane}"))?;
        match kind {
            PaneKind::Browser { .. } => Ok(()),
            _ => Err(format!("{pane} is not a browser pane")),
        }
    }

    /// Whether `op` of `wheel pane inspect` can run on `pane`: every op on a browser pane, and on a
    /// plugin pane the ones that read or act on its view (`observe`, `click`, `type`, `set`, `scroll`).
    pub(crate) fn inspectable_pane(&self, pane: &str, op: &str) -> Result<(), String> {
        let spaces = self.spaces.lock().unwrap();
        let kind = spaces
            .spaces
            .iter()
            .find_map(|s| space_find(s, pane))
            .ok_or_else(|| format!("no such pane {pane}"))?;
        match kind {
            PaneKind::Browser { .. } => Ok(()),
            PaneKind::Plugin { page: Some(_), .. } => Err(format!("{pane} is a plugin pane showing a web page, and {op} works on a browser pane or a pane script")),
            PaneKind::Plugin { .. } if matches!(op, "observe" | "click" | "type" | "set" | "scroll") => Ok(()),
            PaneKind::Plugin { .. } => Err(format!("{pane} is a plugin pane, which takes observe, click, type, set and scroll, not {op}")),
            _ => Err(format!("{pane} is not a browser pane")),
        }
    }

    /// Whether some browser pane, in any space, is on a page of this machine's loopback at `port`
    /// (`http://localhost:<port>/…` and the like), which is what `/loopback/<port>` may reach.
    pub(crate) fn browser_on_loopback(&self, port: u16) -> bool {
        fn walk(node: &Node, port: u16) -> bool {
            match node {
                Node::Pane {
                    kind: PaneKind::Browser { url, .. },
                    ..
                } => crate::proxy::loopback_port(url) == Some(port),
                Node::Pane { .. } => false,
                Node::Split { a, b, .. } => walk(a, port) || walk(b, port),
            }
        }
        let spaces = self.spaces.lock().unwrap();
        spaces
            .spaces
            .iter()
            .any(|space| space.trees().any(|tree| walk(tree, port)))
    }

    /// Record what the agent in terminal pane `pane` says it is doing, and tell clients if the
    /// pane's status changed.
    pub fn pane_report(
        &self,
        pane: &str,
        status: wheel_proto::ReportedStatus,
        reason: Option<String>,
    ) -> Result<(), String> {
        // Only a waiting agent has a reason, and one line of it is what any client shows.
        let reason = reason
            .filter(|_| status == wheel_proto::ReportedStatus::NeedsYou)
            .map(|r| crate::submit::one_line(r.trim(), REASON_MAX))
            .filter(|r| !r.is_empty());
        let term = {
            let spaces = self.spaces.lock().unwrap();
            let kind = spaces
                .spaces
                .iter()
                .flat_map(|s| space_panes(s))
                .find(|(id, _)| *id == pane)
                .map(|(_, kind)| kind)
                .ok_or_else(|| format!("no pane {pane}"))?;
            let PaneKind::Terminal { term, agent, .. } = kind else {
                return Err(format!("{pane} is not a terminal pane"));
            };
            // A report from an agent the sampler has not seen, or has seen quit, would outlive
            // it and show on whatever runs here next.
            if agent.is_none() {
                tracing::debug!(%pane, ?status, "terminal agent report ignored; no agent runs here");
                return Ok(());
            }
            term.clone()
        };
        if status == wheel_proto::ReportedStatus::NeedsYou {
            self.waiting.add(&term);
        }
        let new = crate::server::Report { status, reason };
        let old = self.reports.lock().unwrap().insert(term.clone(), new.clone());
        if let Some(term) = self.term(&term) {
            use wheel_proto::ReportedStatus::{Idle, NeedsYou, Working};
            match (old.as_ref().map(|r| r.status), status) {
                (before @ (None | Some(Idle)), Working) => term.turn_started(before.is_none()),
                (_, NeedsYou) => term.prompted(),
                _ => {}
            }
        }
        if old.as_ref() != Some(&new) {
            // The reason can quote a command, token and all, so only its length goes in the info line.
            let reason_chars = new.reason.as_ref().map(|r| r.chars().count());
            tracing::info!(%pane, %term, old = ?old.as_ref().map(|r| r.status), new = ?status, ?reason_chars, "terminal agent reported");
            tracing::debug!(%pane, reason = ?new.reason, "terminal agent's reason");
            self.refresh_statuses();
        }
        Ok(())
    }

    /// Input typed into terminal `term` can end what its agent reported, which no hook tells.
    /// Enter while the agent waits on the person submits the prompt's choice, so the agent is
    /// working again: Claude Code has no hook for a granted permission, and the next one,
    /// PostToolUse, fires only when the tool call ends. A denial is followed by Stop, which
    /// reports idle. Esc or Ctrl-C alone while the agent works, or while it waits on the person
    /// (refusing the prompt), interrupts its turn, and Claude Code runs no Stop hook for an
    /// interrupt, so the agent is idle; if the key did not interrupt, the next PostToolUse reports
    /// working again. Arrows, digits and the terminal's own replies
    /// (focus, mouse, cursor position) contain neither, so they change nothing.
    pub fn term_input_answers_prompt(&self, term: &str, bytes: &[u8]) {
        use wheel_proto::ReportedStatus::{Idle, NeedsYou, Working};
        let mut reports = self.reports.lock().unwrap();
        let next = match (reports.get(term).map(|r| r.status), bytes) {
            (Some(NeedsYou), b) if b.iter().any(|b| matches!(b, b'\r' | b'\n')) => Working,
            // As a byte, or as the kitty protocol spells them.
            (Some(Working | NeedsYou), [0x1b | 0x03] | b"\x1b[27u" | b"\x1b[99;5u") => Idle,
            _ => return,
        };
        reports.insert(
            term.to_string(),
            crate::server::Report {
                status: next,
                reason: None,
            },
        );
        drop(reports);
        tracing::info!(%term, status = ?next, "terminal input changed what the agent reported");
        self.refresh_statuses();
    }

    /// Keep what the agent in `pane` says it is working on. No items, stage or note clears it.
    pub fn work_set(
        &self,
        pane: &str,
        items: Vec<wheel_proto::WorkItem>,
        stage: Option<wheel_proto::WorkStage>,
        note: Option<String>,
    ) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let Some(Node::Pane { work, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_leaf_mut(s, pane))
        else {
            return Err(format!("no pane {pane}"));
        };
        let note = note.filter(|n| !n.trim().is_empty());
        let new = (!items.is_empty() || stage.is_some() || note.is_some())
            .then(|| Box::new(wheel_proto::PaneWork { items, stage, note }));
        if *work == new {
            return Ok(());
        }
        tracing::info!(%pane, old = ?work, new = ?new, "pane work declared");
        *work = new;
        self.changed(&mut spaces);
        Ok(())
    }

    /// Record how full the context window of the agent in terminal pane `pane` is, as the agent
    /// says; the terminal sampler puts it on the pane at its next tick. Kept before the sampler
    /// has seen the agent too: an agent's first report can beat it.
    pub fn pane_report_context(&self, pane: &str, context: ContextUse) -> Result<(), String> {
        let term = {
            let spaces = self.spaces.lock().unwrap();
            let kind = spaces
                .spaces
                .iter()
                .flat_map(|s| space_panes(s))
                .find(|(id, _)| *id == pane)
                .map(|(_, kind)| kind)
                .ok_or_else(|| format!("no pane {pane}"))?;
            let PaneKind::Terminal { term, .. } = kind else {
                return Err(format!("{pane} is not a terminal pane"));
            };
            term.clone()
        };
        let old = self
            .context_reports
            .lock()
            .unwrap()
            .insert(term.clone(), context);
        if old != Some(context) {
            tracing::debug!(%pane, %term, old = ?old, new = ?context, "terminal agent reported its context");
        }
        Ok(())
    }

    /// Claude Code in a terminal pane says it is in conversation `agent` now. The next sample
    /// saves it as the pane's agent, so a view switch resumes this conversation.
    pub fn pane_report_conversation(&self, pane: &str, conversation: &str, pid: u32) -> Result<(), String> {
        let term = {
            let spaces = self.spaces.lock().unwrap();
            let kind = spaces
                .spaces
                .iter()
                .flat_map(|s| space_panes(s))
                .find(|(id, _)| *id == pane)
                .map(|(_, kind)| kind)
                .ok_or_else(|| format!("no pane {pane}"))?;
            let PaneKind::Terminal { term, .. } = kind else {
                return Err(format!("{pane} is not a terminal pane"));
            };
            term.clone()
        };
        // Only the Claude Code the terminal runs may say which conversation it is in: a hook of a
        // Claude Code that a tool in the pane started (`claude -p`) is not it.
        let foreground = self.term(&term).and_then(|t| t.foreground());
        let reporter = crate::resume::claude_ancestor(pid);
        let is_foreground = |claude: u32| {
            // SAFETY: getpgid reads the kernel's process table and touches no memory of ours.
            let group = unsafe { libc::getpgid(claude as libc::pid_t) };
            Some(claude) == foreground || (group > 0 && Some(group as u32) == foreground)
        };
        if !reporter.is_some_and(is_foreground) {
            tracing::warn!(%pane, %term, %pid, ?reporter, ?foreground, "agent report ignored; it is not from the terminal's Claude Code");
            return Err(format!(
                "{pane}'s foreground program did not send this report"
            ));
        }
        let old = self
            .conversation_reports
            .lock()
            .unwrap()
            .insert(term.clone(), conversation.to_string());
        if old.as_deref() != Some(conversation) {
            tracing::info!(%pane, %term, old = ?old, new = %conversation, "terminal agent reported its conversation");
        }
        Ok(())
    }

    /// The page a person means by `text`, typed into browser pane `pane`'s address field: read by
    /// [`wheel_proto::page_typed`] against this daemon's home and checked by [`page`]. Moves no
    /// browser and stores nothing; the caller sends the page where it should go.
    pub fn pane_browser_open(&self, pane: &str, text: &str) -> Result<String, String> {
        self.browser_pane(pane)?;
        let home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let url = page(&wheel_proto::page_typed(text, &home)?)?;
        tracing::info!(%pane, typed = %text, %url, "browser pane resolved typed text");
        Ok(url)
    }

    /// The home of browser pane `pane`: the page its Mac and phone browsers open at, which is the
    /// pane's `url` in the layout. With `set`, read as an address field reads typed text and
    /// refused when it names no page a pane may open, the home becomes that page and is saved
    /// with the layout; `by` names the client that asked, for the log. No browser is asked to go.
    pub fn pane_home(&self, pane: &str, set: Option<&str>, by: &str) -> Result<String, String> {
        self.browser_pane(pane)?;
        let mut spaces = self.spaces.lock().unwrap();
        let Some(PaneKind::Browser { url, .. }) = spaces
            .spaces
            .iter_mut()
            .find_map(|s| space_find_mut(s, pane))
        else {
            return Err(format!("{pane} is not a browser pane"));
        };
        let Some(text) = set else {
            return Ok(url.clone());
        };
        let user_home = std::env::var("HOME").unwrap_or_else(|_| "/".into());
        let new = page(&wheel_proto::page_typed(text, &user_home)?)?;
        if *url != new {
            *url = new.clone();
            self.changed(&mut spaces);
        }
        tracing::info!(%pane, client = %by, home = %new, "browser pane home set");
        Ok(new)
    }

    /// Even every pane of `space`'s grid and popped-out windows, letting go of placed dividers.
    pub fn space_equalize(&self, space: &str) -> Result<(), String> {
        let mut spaces = self.spaces.lock().unwrap();
        let index = spaces.index(space)?;
        spaces.spaces[index].trees_mut().for_each(balance::equalize);
        tracing::info!(%space, "panes equalized");
        self.changed(&mut spaces);
        Ok(())
    }

    pub fn split_ratio(&self, split: &str, ratio: f64) -> Result<(), String> {
        if !(0.1..=0.9).contains(&ratio) {
            return Err(format!("ratio {ratio} is outside 0.1 to 0.9"));
        }
        let mut spaces = self.spaces.lock().unwrap();
        if !spaces
            .spaces
            .iter_mut()
            .any(|s| s.trees_mut().any(|t| set_ratio(t, split, ratio)))
        {
            return Err(format!("no split {split}"));
        }
        tracing::info!(%split, ratio, "split ratio");
        self.changed(&mut spaces);
        Ok(())
    }

    /// Load the layout saved at `path` (none yet is an empty layout) and save every change there
    /// from now on. Shells do not outlive the daemon, so each terminal pane gets a new one in its
    /// space's directory, which types again the command the pane was started with while it still
    /// ran. Each agent the file names as in a turn is told first that the turn ended. An agent
    /// pane whose home only the login shell can say is kept as saved and started by a start of
    /// kept agents ([`Self::start_kept_agents`]) once the restore returns; a start of kept agents
    /// waits until then.
    pub async fn restore_spaces(&self, path: PathBuf) -> anyhow::Result<()> {
        self.restore_layout(path).await
    }

    async fn restore_layout(&self, path: PathBuf) -> anyhow::Result<()> {
        self.sweep_removed_pane_dirs();
        let Saved {
            layout: mut loaded,
            next_id,
            recent,
            mid_turn,
            unfinished,
            mut extra,
        } = match std::fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Saved>(&bytes) {
                Ok(saved) => saved,
                // Moved aside rather than fatal: a layout that never parses would stop every
                // start, and launchd would restart wheeld forever.
                Err(e) => {
                    let aside = unreadable_path(&path);
                    std::fs::rename(&path, &aside).map_err(|r| {
                        anyhow::anyhow!(
                            "{} is not a saved layout ({e}) and cannot be moved to {}: {r}",
                            path.display(),
                            aside.display()
                        )
                    })?;
                    tracing::error!(path = %path.display(), moved_to = %aside.display(), error = %e, "the saved layout is unreadable; starting with an empty one");
                    Saved::empty()
                }
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Saved::empty(),
            Err(e) => return Err(anyhow::anyhow!("read {}: {e}", path.display())),
        };
        self.next_id.fetch_max(next_id, Ordering::SeqCst);
        // A title is the running program's; the programs started now set their own, and a
        // terminal the last wheeld left running keeps the one its program set.
        let carried_titles: HashMap<String, Option<String>> = self
            .carried
            .lock()
            .unwrap()
            .iter()
            .map(|(id, c)| (id.clone(), c.term.title.clone()))
            .collect();
        for space in &mut loaded.spaces {
            for tree in space.trees_mut() {
                each_leaf_mut(tree, &mut |leaf| {
                    if let Node::Pane { cwd, title, kind, .. } = leaf {
                        if let Some(dir) = cwd {
                            *dir = real_dir(dir);
                        }
                        *title = match kind {
                            PaneKind::Terminal { term, .. } => carried_titles.get(term).cloned().flatten(),
                            _ => None,
                        };
                    }
                });
            }
        }
        // The global active space this file once held is gone (ADR-0022).
        extra.remove("active");
        for key in extra.keys() {
            tracing::warn!(%key, "unknown saved key; kept as is");
        }
        *self.saved_extra.lock().unwrap() = extra;
        tracing::info!(rows = recent.len(), "space recent restored");
        let mut recent = recent;
        recent.retain(|r| !crate::checkout::is_linked_worktree(Path::new(&r.dir)));
        // Newest first, so the row kept for a folder saved under two spellings is its latest.
        let mut seen = std::collections::HashSet::new();
        recent.retain_mut(|r| {
            r.dir = real_dir(&r.dir);
            seen.insert(r.dir.clone())
        });
        *self.recent.lock().unwrap() = recent;
        let (mut respawned, mut agents) = (0, 0);
        let mut resumed_conversations = std::collections::HashSet::new();
        // Every agent that was in a turn when the last wheeld stopped takes this first.
        let turn_ended = turn_ended_message(jiff::Timestamp::now());
        if !mid_turn.is_empty() {
            tracing::info!(panes = ?mid_turn, "panes whose agent was in a turn when wheeld stopped");
        }
        *self.unfinished.lock().unwrap() = unfinished.into_iter().collect();
        *self.turn_ended.lock().unwrap() = mid_turn
            .into_iter()
            .map(|pane| (pane, turn_ended.clone()))
            .collect();
        let named_web: Vec<String> = loaded
            .spaces
            .iter()
            .flat_map(|space| {
                // A pane this build cannot read is kept whole, so its data directory stays too.
                let web = crate::web::web_panes(space)
                    .into_iter()
                    .map(|(p, _)| p);
                let pages = space_panes(space)
                    .into_iter()
                    .filter(|(_, kind)| matches!(kind, PaneKind::Plugin { page: Some(_), .. }))
                    .map(|(p, _)| p);
                web.chain(pages).chain(unknown_panes(space).into_iter().map(|(p, _)| p))
            })
            .map(str::to_string)
            .collect();
        let named_all: Vec<String> = loaded
            .spaces
            .iter()
            .flat_map(|space| space_panes(space).into_iter().map(|(p, _)| p.to_string()))
            .collect();
        self.sweep_uploads(&named_all.iter().map(String::as_str).collect());
        self.page_reloads.keep(&named_all.iter().map(String::as_str).collect());
        // Held until the restore returns, so a start of kept agents meanwhile (the login shell's
        // PATH arriving late) never takes the agents kept here before their panes are in a space.
        let held = self.starting_kept_agents.lock().await;
        let mut ask_shell = false;
        for space in &mut loaded.spaces {
            let mut outcomes: HashMap<String, String> = HashMap::new();
            for (pane, kind) in unknown_panes(space) {
                tracing::warn!(space = %space.id, %pane, %kind, "unknown pane kind; kept as is");
            }
            // A restored web pane keeps its artifact whether or not the folder is there: the watch
            // waits for a missing one to appear, as it does for a folder removed while watched.
            for (pane, artifact) in crate::web::web_panes(space) {
                let dir = space.pane_cwd(pane).map_or_else(home_dir, str::to_string);
                self.show_artifact(pane, artifact, &dir);
            }
            let mut ids = Vec::new();
            collect_terminal_panes(space, &mut ids);
            for pane in ids {
                // A terminal the last wheeld left running is taken over as it is: same id, shell,
                // screen and job; the pane keeps everything it saved.
                let carried = match space_find(space, &pane) {
                    Some(PaneKind::Terminal { term, .. }) if self.carried.lock().unwrap().contains_key(term) => Some(term.clone()),
                    _ => None,
                };
                if let Some(term) = carried {
                    if let Some((adopted, _)) = self.adopt_term(&term).await {
                        respawned += 1;
                        self.turn_ended.lock().unwrap().remove(&pane);
                        outcomes.insert(pane, format!("kept running as {term} (pid {:?}) across the re-exec", adopted.pid));
                        continue;
                    }
                }
                let (before, picked) = match space_find(space, &pane) {
                    Some(PaneKind::Terminal {
                        agent,
                        env,
                        command,
                        command_root,
                        ..
                    }) => (
                        Before {
                            cwd: space.pane_cwd(&pane).map(str::to_string),
                            agent: agent.clone(),
                            command: command.clone(),
                            command_root: *command_root,
                            message: self.turn_ended.lock().unwrap().remove(&pane),
                        },
                        env.clone(),
                    ),
                    _ => Default::default(),
                };
                let opened = self
                    .reopen_shell(&pane, before, &picked, &mut resumed_conversations)
                    .await;
                let space_id = space.id.clone();
                let Some(Node::Pane {
                    kind: slot,
                    cwd: leaf_cwd,
                    ..
                }) = space_leaf_mut(space, &pane)
                else {
                    continue;
                };
                let outcome = match opened {
                    // Only the shell is new; the pane keeps the rest of what was saved.
                    Ok(shell) => {
                        if let PaneKind::Terminal {
                            term: id,
                            agent,
                            command,
                            command_root,
                            exec,
                            ..
                        } = slot
                        {
                            // The exec process does not outlive the daemon and is never started
                            // again: the pane is a plain shell, and its record says it was lost.
                            if let Some(exec) = exec.as_mut().filter(|e| e.end.is_none()) {
                                exec.end = Some(wheel_proto::TermEnd { how: wheel_proto::TermEndHow::Lost, code: None, signal: None });
                            }
                            respawned += 1;
                            *id = shell.term.id.clone();
                            *leaf_cwd = Some(shell.dir);
                            *agent = shell.agent;
                            *command = shell.command;
                            *command_root = shell.command_root;
                        }
                        shell.outcome
                    }
                    Err(e) => {
                        tracing::warn!(space = %space_id, %pane, error = %e, "could not restart the pane's shell; it is empty now");
                        *slot = PaneKind::empty();
                        format!("empty: {e}")
                    }
                };
                outcomes.insert(pane, outcome);
            }
            // Agents do not outlive the daemon: each agent pane's agent starts again under
            // its saved name, and loads its saved conversation where the agent can. One whose home
            // only the login shell can say is kept as saved and started once the restore returns,
            // so a slow shell never holds wheeld from serving.
            for saved in agent_panes(space) {
                let (pane, agent) = (saved.pane.clone(), saved.agent.clone());
                let Some(home) = self.known_agent_home(space, &saved) else {
                    ask_shell = true;
                    self.kept_agents.lock().unwrap().insert(agent.clone());
                    outcomes.insert(
                        pane,
                        format!("agent {agent} kept as saved until the login shell gives its home"),
                    );
                    continue;
                };
                let told = self.turn_ended.lock().unwrap().contains_key(&pane);
                match self.start_saved_agent(space, saved, Ok(home)) {
                    Ok(()) => {
                        agents += 1;
                        let told = if told { ", taking over its turn once ready" } else { "" };
                        outcomes.insert(
                            pane,
                            format!("agent {agent} started, loading its saved conversation{told}"),
                        );
                    }
                    // Kept as saved, so a later start with an agent command runs it again.
                    Err(e) => {
                        tracing::warn!(space = %space.id, %pane, %agent, error = %e, "could not restart the pane's agent");
                        self.kept_agents.lock().unwrap().insert(agent.clone());
                        outcomes.insert(
                            pane,
                            format!("agent {agent} kept as saved, not started: {e}"),
                        );
                    }
                }
            }
            // One line per pane, so a log read afterwards says what each came back as and why.
            for (pane, kind) in space_panes(space) {
                let outcome = outcomes.remove(pane).unwrap_or_else(|| match kind {
                    PaneKind::Web { artifact, .. } => format!(
                        "showing artifact {} again, watching its folder",
                        artifact.name()
                    ),
                    PaneKind::Browser { url, .. } => format!("back on {url}"),
                    PaneKind::Empty { .. } => "empty".into(),
                    PaneKind::Unknown(_) => "kept as saved, which this build cannot draw".into(),
                    _ => "restored".into(),
                });
                tracing::info!(space = %space.id, %pane, kind = pane_kind_name(kind), %outcome, "pane restored");
            }
        }
        self.finish_handoff().await;
        self.sweep_pane_data(&named_web.iter().map(String::as_str).collect());
        self.sweep_child_tokens(&loaded.spaces.iter().flat_map(space_panes).map(|(id, _)| id).collect());
        tracing::info!(path = %path.display(), spaces = loaded.spaces.len(), respawned, agents, carried = self.terms_carried.load(Ordering::SeqCst), "spaces restored");
        *self.state_file.lock().unwrap() = Some(path);
        {
            let mut spaces = self.spaces.lock().unwrap();
            *spaces = loaded;
            // A layout saved before sessions, or one a crash left disagreeing, is grouped here.
            if spaces.heal(|| self.new_id('n')) {
                tracing::info!(sessions = spaces.sessions.len(), "sessions grouped on restore");
            }
            self.sync_conversations(&mut spaces);
            self.changed(&mut spaces);
        }
        self.watch_terminals();
        drop(held);
        if ask_shell {
            self.start_kept_agents_soon();
        }
        Ok(())
    }

    /// Sample every terminal pane's directory and agent every few seconds, so the saved layout
    /// is never far behind what the panes are doing. Stops when the daemon is dropped.
    fn watch_terminals(&self) {
        let me = self.me.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(TERMINAL_SAMPLE).await;
                let Some(state) = me.upgrade() else { return };
                let _ = tokio::task::spawn_blocking(move || {
                    state.sample_terminals();
                    state.record_term_ends();
                })
                .await;
            }
        });
    }

    /// Write into each `exec` pane whose process has ended how it ended, so the layout keeps it
    /// across a re-exec and a restart, and wake the callers of `pane_exit` that wait.
    pub(crate) fn record_term_ends(&self) {
        {
            let mut spaces = self.spaces.lock().unwrap();
            let held = self.terms.lock().unwrap();
            let mut recorded = false;
            for space in &mut spaces.spaces {
                for tree in space.trees_mut() {
                    each_leaf_mut(tree, &mut |leaf| {
                        let Node::Pane { kind: PaneKind::Terminal { term, exec: Some(exec), .. }, .. } = leaf else {
                            return;
                        };
                        if exec.end.is_some() {
                            return;
                        }
                        if let Some(end) = held.get(term.as_str()).and_then(|h| h.term.end()) {
                            tracing::info!(%term, ?end, "exec pane's process ended");
                            exec.end = Some(end);
                            recorded = true;
                        }
                    });
                }
            }
            drop(held);
            if recorded {
                self.changed(&mut spaces);
            }
        }
        self.term_ended.notify_waiters();
    }

    /// How terminal pane `pane`'s process ended, or that it runs, or that the pane is gone. With
    /// `wait`, waits that long for it to end first.
    pub async fn pane_exit(&self, pane: &str, wait: Option<std::time::Duration>) -> Result<wheel_proto::PaneExit, String> {
        let deadline = wait.map(|w| tokio::time::Instant::now() + w);
        loop {
            let notified = self.term_ended.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            let now = self.pane_exit_now(pane)?;
            // An end a caller is told is in the saved layout first, so no restart forgets it.
            if matches!(now, wheel_proto::PaneExit::Ended(_)) {
                self.record_term_ends();
            }
            let Some(deadline) = deadline.filter(|_| now == wheel_proto::PaneExit::Running) else {
                return Ok(now);
            };
            if tokio::time::timeout_at(deadline, notified).await.is_err() {
                return Ok(now);
            }
        }
    }

    fn pane_exit_now(&self, pane: &str) -> Result<wheel_proto::PaneExit, String> {
        use wheel_proto::PaneExit;
        let spaces = self.spaces.lock().unwrap();
        let Ok(index) = spaces.holding(pane) else {
            return Ok(PaneExit::Gone);
        };
        let Some(PaneKind::Terminal { term, exec, .. }) = space_find(&spaces.spaces[index], pane) else {
            return Err(format!("pane {pane} is not a terminal"));
        };
        let end = exec
            .as_ref()
            .and_then(|e| e.end.clone())
            .or_else(|| self.terms.lock().unwrap().get(term.as_str()).and_then(|h| h.term.end()));
        Ok(end.map_or(PaneExit::Running, PaneExit::Ended))
    }

    /// Record, in each terminal pane, the directory its shell is in and the coding agent running
    /// in it, and save the layout when either changed. A pane whose agent has ended forgets it,
    /// except in a terminal's first seconds before any program has run there, when a resumed
    /// agent has not started yet.
    pub(crate) fn sample_terminals(&self) -> bool {
        let (terms, saved): (Vec<Arc<Term>>, HashMap<String, wheel_proto::TermAgent>) = {
            let spaces = self.spaces.lock().unwrap();
            let held = self.terms.lock().unwrap();
            let mut terms = Vec::new();
            let mut saved = HashMap::new();
            for (_, kind) in spaces.spaces.iter().flat_map(|space| space_panes(space)) {
                if let PaneKind::Terminal { term, agent, .. } = kind {
                    if let Some(h) = held.get(term) {
                        terms.push(h.term.clone());
                    }
                    if let Some(agent) = agent {
                        saved.insert(term.clone(), (**agent).clone());
                    }
                }
            }
            (terms, saved)
        };
        let samples: HashMap<String, (crate::resume::Sample, bool, bool, Option<wheel_proto::TermProgram>)> = terms
            .iter()
            .filter(|t| t.info().alive)
            .map(|t| {
                t.end_ended_programs();
                let claimed = self.claimed_agents(&t.id);
                let reported = self.context_reports.lock().unwrap().get(&t.id).copied();
                let reported_conversation = self.conversation_reports.lock().unwrap().get(&t.id).cloned();
                let sample = crate::resume::sample(
                    t.pid,
                    t.foreground(),
                    saved.get(&t.id),
                    &claimed,
                    reported,
                    reported_conversation.as_deref(),
                );
                if sample.agent.is_some() {
                    t.saw_job();
                }
                // Once a program has run here, an agent that is not running has quit; before that
                // it may still be starting, from a resume command typed into a new shell.
                let settled = t.job_seen() || t.age() > RESUME_GRACE;
                let program = t.foreground().and_then(crate::program::program_of);
                (t.id.clone(), (sample, settled, t.at_prompt(), program))
            })
            .collect();
        // The foreground group of each pane command not yet seen as root.
        let mut unrooted: HashMap<String, u32> = HashMap::new();
        for space in &self.spaces.lock().unwrap().spaces {
            for (_, kind) in space_panes(space) {
                if let PaneKind::Terminal { term, command: Some(_), command_root: false, .. } = kind {
                    if let Some(group) = terms.iter().find(|t| t.id == *term).and_then(|t| t.foreground()) {
                        unrooted.insert(term.clone(), group);
                    }
                }
            }
        }
        let root = crate::retype::root_groups(&unrooted.values().copied().collect());
        let mut changed = false;
        let mut context_changed = false;
        let mut spaces = self.spaces.lock().unwrap();
        for space in &mut spaces.spaces {
            for tree in space.trees_mut() {
                each_leaf_mut(tree, &mut |leaf| {
                    let Node::Pane { cwd, kind, .. } = leaf else {
                        return;
                    };
                    let PaneKind::Terminal {
                        term,
                        agent,
                        command,
                        command_root,
                        program,
                        ..
                    } = kind
                    else {
                        return;
                    };
                    let Some((sample, settled, at_prompt, found)) = samples.get(term.as_str())
                    else {
                        return;
                    };
                    // Live like a title: sent to clients for the pane's tile, never a reason to save.
                    if program.as_deref() != found.as_ref() {
                        tracing::info!(%term, program = found.as_ref().map_or("-", |p| p.name.as_str()), "terminal program");
                        *program = found.clone().map(Box::new);
                        context_changed = true;
                    }
                    if command.is_some() && !*command_root && unrooted.get(term.as_str()).is_some_and(|g| root.contains(g)) {
                        tracing::info!(%term, "terminal pane's command runs as root; a restore will not run it again unless a rule allows it");
                        *command_root = true;
                        changed = true;
                    }
                    // The pane's command ended once the shell has its prompt back, read the way an
                    // agent's end is: after a program has held the terminal, or after the grace a new
                    // shell gets to read the line. A command that ended is not typed again on restore.
                    if *settled && *at_prompt {
                        if let Some(ended) = command.take() {
                            tracing::info!(%term, command = %ended, "terminal pane's command ended; a restore will not run it again");
                            *command_root = false;
                            changed = true;
                        }
                    }
                    let new_cwd = sample.cwd.clone().or_else(|| cwd.clone());
                    let new_agent = match &sample.agent {
                        Some(found) => Some(Box::new(found.clone())),
                        None if *settled => None,
                        None => agent.clone(),
                    };
                    // An agent's first report can beat the sampler to it, so a report waits through
                    // the terminal's first seconds; once settled with no agent, it is stale.
                    if *settled
                        && sample.agent.is_none()
                        && self.context_reports.lock().unwrap().remove(term).is_some()
                    {
                        tracing::info!(%term, "terminal agent context report dropped; no agent runs here");
                    }
                    if *settled
                        && sample.agent.is_none()
                        && self
                            .conversation_reports
                            .lock()
                            .unwrap()
                            .remove(term)
                            .is_some()
                    {
                        tracing::info!(%term, "terminal agent report dropped; no agent runs here");
                    }
                    // The context figure moves with every turn; the save cares about where the pane
                    // is and which conversation it is in.
                    let without_context = |agent: &Option<Box<wheel_proto::TermAgent>>| {
                        agent.as_ref().map(|agent| wheel_proto::TermAgent {
                            context: None,
                            ..(**agent).clone()
                        })
                    };
                    if new_cwd == *cwd
                        && new_agent != *agent
                        && without_context(&new_agent) == without_context(agent)
                    {
                        *agent = new_agent;
                        context_changed = true;
                    } else if new_cwd != *cwd || new_agent != *agent {
                        tracing::info!(%term, cwd = ?new_cwd, agent = ?new_agent, "terminal pane saves its directory and agent");
                        // The agent quit: what it last reported goes with it.
                        if new_agent.is_none() {
                            self.waiting.remove(term);
                        }
                        if new_agent.is_none()
                            && self.reports.lock().unwrap().remove(term).is_some()
                        {
                            tracing::info!(%term, "terminal agent report dropped; the agent is gone");
                        }
                        *cwd = new_cwd;
                        *agent = new_agent;
                        changed = true;
                    }
                });
            }
        }
        // A closed terminal's report goes with it.
        let live: std::collections::HashSet<&str> = spaces
            .spaces
            .iter()
            .flat_map(|space| space_panes(space))
            .filter_map(|(_, kind)| match kind {
                PaneKind::Terminal { term, .. } => Some(term.as_str()),
                _ => None,
            })
            .collect();
        self.waiting.retain(&live);
        self.reports
            .lock()
            .unwrap()
            .retain(|term, _| live.contains(term.as_str()));
        self.context_reports
            .lock()
            .unwrap()
            .retain(|term, _| live.contains(term.as_str()));
        self.conversation_reports
            .lock()
            .unwrap()
            .retain(|term, _| live.contains(term.as_str()));
        if changed {
            self.changed(&mut spaces);
        } else if context_changed {
            self.broadcast_layout(&spaces);
        }
        changed
    }

    /// An agent pane's agent gave its agent a new conversation id: save it in the pane.
    pub(crate) fn conversations_changed(&self) {
        let mut spaces = self.spaces.lock().unwrap();
        if self.sync_conversations(&mut spaces) {
            self.changed(&mut spaces);
        }
    }

    /// Copy each running agent's conversation id into its agent pane; true when one changed.
    /// Agents run while the spaces lock is free, so a pane takes its agent's id here, under the
    /// lock, whichever of the two comes first.
    pub(crate) fn sync_conversations(&self, spaces: &mut Spaces) -> bool {
        let mut changed = false;
        for space in &mut spaces.spaces {
            self.sync_titles(space);
            each_space_kind_mut(space, &mut |kind| {
                if let PaneKind::Agent {
                    agent, context, steps, ..
                } = kind
                {
                    if let Ok((used, listed)) = self.agent(agent).map(|s| (s.context(), s.steps())) {
                        if *context != used || *steps != listed {
                            *context = used;
                            *steps = listed;
                            changed = true;
                        }
                    }
                }
                let PaneKind::Agent {
                    agent,
                    conversation,
                    visited,
                    ..
                } = kind
                else {
                    return;
                };
                let Ok(running) = self.agent(agent).map(|s| s.saved_conversation()) else {
                    return;
                };
                if *conversation != running {
                    tracing::info!(%agent, conversation = ?running, "agent pane saves its conversation");
                    *conversation = running;
                    changed = true;
                }
                if let Some(id) = conversation {
                    changed |= visit(visited, id);
                }
            });
        }
        changed
    }
}

impl AppState {
    /// Copy each running program's title onto its pane: an agent's conversation title, a
    /// terminal's last OSC title, which it may have set before the pane took the terminal. A
    /// title is live, so a change here is broadcast and never itself a reason to save.
    fn sync_titles(&self, space: &mut SpaceInfo) {
        let terms = self.terms.lock().unwrap();
        for tree in space.trees_mut() {
            each_leaf_mut(tree, &mut |leaf| match leaf {
                Node::Pane { title, kind: PaneKind::Agent { agent, .. }, .. } => {
                    if let Ok(running) = self.agent(agent).map(|s| s.title()) {
                        *title = running;
                    }
                }
                Node::Pane { title, kind: PaneKind::Terminal { term, .. }, .. } => {
                    if let Some(held) = terms.get(term) {
                        *title = held.term.title();
                    }
                }
                _ => {}
            });
        }
    }

    /// Follow agents' conversation titles onto their panes as they change.
    pub(crate) fn follow_agent_titles(self: &Arc<Self>) {
        let mut events = self.global.subscribe();
        let me = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                let event = events.recv().await;
                let Some(state) = me.upgrade() else { return };
                match event {
                    Ok(ServerMsg::AgentTitle { agent, title }) => state.retitle(title, |_, kind| {
                        matches!(kind, PaneKind::Agent { agent: a, .. } if *a == agent)
                    }),
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        let spaces = &mut *state.spaces.lock().unwrap();
                        for space in &mut spaces.spaces {
                            state.sync_titles(space);
                        }
                        state.broadcast_layout(spaces);
                    }
                    Ok(_) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
                }
            }
        });
    }
}

/// What an agent that was in a turn when wheeld stopped is told first once wheeld, restarted at
/// `restarted`, starts it again.
pub(crate) fn turn_ended_message(restarted: jiff::Timestamp) -> String {
    format!(
        "wheeld restarted at {} UTC. The turn you were in ended when it stopped, and every process you ran stopped with it. Check what you were waiting on, start again what you still need, and continue.",
        restarted.strftime("%Y-%m-%d %H:%M:%S")
    )
}

fn pane_kind_name(kind: &PaneKind) -> &str {
    match kind {
        PaneKind::Empty { .. } => "empty",
        PaneKind::Terminal { .. } => "terminal",
        PaneKind::Web { .. } => "web",
        PaneKind::Browser { .. } => "browser",
        PaneKind::Plugin { .. } => "plugin",
        PaneKind::Agent { .. } => "agent",
        PaneKind::Mirror { .. } => "mirror",
        PaneKind::Files { .. } => "files",
        PaneKind::Settings { .. } => "settings",
        PaneKind::Unknown(unknown) => unknown.kind(),
    }
}

/// Each pane of a kind this build does not know, with that kind's name.
fn unknown_panes(space: &SpaceInfo) -> Vec<(&str, &str)> {
    space.trees().flat_map(unknown_in).collect()
}

fn unknown_in(node: &Node) -> Vec<(&str, &str)> {
    match node {
        Node::Pane {
            id,
            kind: PaneKind::Unknown(unknown),
            ..
        } => vec![(id, unknown.kind())],
        Node::Pane { .. } => vec![],
        Node::Split { a, b, .. } => {
            let mut all = unknown_in(a);
            all.extend(unknown_in(b));
            all
        }
    }
}

/// Note that a pane shows conversation `id` now: it goes last in `visited`, moved there when the
/// pane showed it before. True when `visited` changed.
pub(crate) fn visit(visited: &mut Vec<String>, id: &str) -> bool {
    if visited.last().map(String::as_str) == Some(id) {
        return false;
    }
    visited.retain(|seen| seen != id);
    visited.push(id.to_string());
    true
}

/// An agent pane as saved: its agent id, the program it runs and the conversation it keeps.
pub(crate) struct AgentPane {
    pub pane: String,
    pub agent: String,
    pub harness: String,
    pub conversation: Option<String>,
    pub context: Option<ContextUse>,
    pub steps: Vec<wheel_proto::PlanItem>,
    pub model: Option<String>,
}

/// Each agent pane in `node`.
pub(crate) fn agent_panes(space: &SpaceInfo) -> Vec<AgentPane> {
    space_panes(space)
        .into_iter()
        .filter_map(|(id, kind)| match kind {
            PaneKind::Agent {
                agent,
                harness,
                conversation,
                context,
                steps,
                model,
                ..
            } => Some(AgentPane {
                pane: id.to_string(),
                agent: agent.clone(),
                harness: harness.clone(),
                conversation: conversation.clone(),
                context: *context,
                steps: steps.clone(),
                model: model.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// The values of `picked` other than `harness`'s home variable, which an agent gets as its home.
pub(crate) fn picked_besides_home(
    mut picked: std::collections::BTreeMap<String, String>,
    harness: Harness,
) -> std::collections::BTreeMap<String, String> {
    picked.remove(harness.home_var());
    picked
}

/// Where saved agent pane `pane` of `space` runs: its own directory and picked environment.
fn saved_place(space: &SpaceInfo, pane: &str) -> wheel_proto::AgentPlace {
    match space_find(space, pane) {
        Some(PaneKind::Agent {
            place: Some(place), ..
        }) => (**place).clone(),
        _ => Default::default(),
    }
}

/// Every pane of a space, wherever it is: the grid, a popped tree or the tray.
/// The space and kind of what `pane` shows: its own, or for a mirror its source's. A plugin or
/// agent view drawn in a mirror resolves its plugin in the source's space.
pub(crate) fn shown_in<'a>(spaces: &'a Spaces, pane: &str) -> Option<(&'a SpaceInfo, &'a PaneKind, String)> {
    let (shown, kind) = wheel_proto::shown_pane(&spaces.spaces, pane)?;
    let space = spaces.spaces.iter().find(|s| s.site_of(shown).is_some())?;
    Some((space, kind, space.pane_project(shown)))
}

/// Keep `space.frames` true to its trees: drop the frames of panes the space no longer holds, and
/// give every pane of a popped tree the tree's frame (its first pane's that has one), so two trees
/// merged by a move draw and list as one.
fn sync_frames(space: &mut SpaceInfo) {
    let held: Vec<String> = space.frames.keys().filter(|p| space.site_of(p).is_some()).cloned().collect();
    space.frames.retain(|p, _| held.contains(p));
    for tree in &space.popped {
        let ids: Vec<&str> = panes(tree).into_iter().map(|(id, _)| id).collect();
        if let Some(frame) = ids.iter().find_map(|id| space.frames.get(*id).copied()) {
            for id in ids {
                space.frames.insert(id.to_owned(), frame);
            }
        }
    }
}

pub fn space_panes(space: &SpaceInfo) -> Vec<(&str, &PaneKind)> {
    space.trees().flat_map(panes).collect()
}

pub fn space_find<'a>(space: &'a SpaceInfo, pane: &str) -> Option<&'a PaneKind> {
    space.trees().find_map(|tree| find_pane(tree, pane))
}

pub(crate) fn space_find_mut<'a>(space: &'a mut SpaceInfo, pane: &str) -> Option<&'a mut PaneKind> {
    space.trees_mut().find_map(|tree| find_pane_mut(tree, pane))
}

pub(crate) fn space_leaf_mut<'a>(space: &'a mut SpaceInfo, pane: &str) -> Option<&'a mut Node> {
    space.trees_mut().find_map(|tree| find_leaf_mut(tree, pane))
}

fn each_space_kind_mut(space: &mut SpaceInfo, f: &mut impl FnMut(&mut PaneKind)) {
    for tree in space.trees_mut() {
        each_kind_mut(tree, f);
    }
}

/// Call `f` on every pane.
fn each_leaf_mut(node: &mut Node, f: &mut impl FnMut(&mut Node)) {
    if let Node::Split { a, b, .. } = node {
        each_leaf_mut(a, f);
        each_leaf_mut(b, f);
    } else {
        f(node);
    }
}

/// Call `f` on every pane's kind.
fn each_kind_mut(node: &mut Node, f: &mut impl FnMut(&mut PaneKind)) {
    match node {
        Node::Pane { kind, .. } => f(kind),
        Node::Split { a, b, .. } => {
            each_kind_mut(a, f);
            each_kind_mut(b, f);
        }
    }
}

fn collect_terminal_panes(space: &SpaceInfo, out: &mut Vec<String>) {
    for tree in space.trees() {
        collect_terminals_in(tree, out);
    }
}

fn collect_terminals_in(node: &Node, out: &mut Vec<String>) {
    match node {
        Node::Pane {
            id,
            kind: PaneKind::Terminal { .. },
            ..
        } => out.push(id.clone()),
        Node::Pane { .. } => {}
        Node::Split { a, b, .. } => {
            collect_terminals_in(a, out);
            collect_terminals_in(b, out);
        }
    }
}

/// Write the layout owner-only through a staging file, so a crash mid-write leaves the old one:
/// it holds each pane's command, env and agent conversation ids.
fn save(
    path: &Path,
    layout: &Spaces,
    next_id: u64,
    recent: Vec<wheel_proto::RecentDir>,
    mid_turn: Vec<String>,
    unfinished: Unfinisheds,
    extra: serde_json::Map<String, serde_json::Value>,
) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let saved = Saved {
        layout: layout.clone(),
        next_id,
        recent,
        mid_turn,
        unfinished,
        extra,
    };
    crate::private_file::write(path, &serde_json::to_vec_pretty(&saved)?)
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[tokio::test(flavor = "multi_thread")]
    async fn no_request_waits_for_a_stream_to_start() {
        use wheel_proto::{ArtifactRef, ArtifactScope, PaneKind};
        let scratch = crate::test_support::scratch().canonicalize().unwrap();
        let state = crate::server::AppState::new("/dev/null".into(), "t".into(), scratch.join("inst"), "/bin/false".into());
        let held = crate::fswatch::hold();
        let (asking, cwd, runtime) = (state.clone(), scratch.display().to_string(), tokio::runtime::Handle::current());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let _in = runtime.enter();
            asking.space_create(Some(cwd.clone()), None, None, None).unwrap();
            let pane = super::space_panes(&asking.listing().spaces[0])[0].0.to_string();
            let artifact = ArtifactRef::new(ArtifactScope::Machine, "x").unwrap();
            let web = PaneKind::Web { artifact: artifact.clone(), extra: Default::default() };
            asking.install(&pane, web, Some((artifact, cwd))).unwrap();
            // A whole status, which scans each agent's skills and watches their folders.
            runtime.block_on(asking.build_status());
            let shown = super::space_find(&asking.listing().spaces[0], &pane).cloned();
            tx.send(matches!(shown, Some(PaneKind::Web { .. })))
        });
        let answered = rx.recv_timeout(crate::test_support::HANG);
        drop(held);
        assert_eq!(answered, Ok(true), "a new space, a web pane or a status waited for a stream");
    }

    #[test]
    fn a_projects_files_are_its_own_then_every_one_above_it_but_the_machines() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("wheel-files-{}", std::process::id()));
        let child = root.join("grand/parent/child");
        std::fs::create_dir_all(child.join("deeper")).unwrap();
        for d in [root.join("grand"), root.join("grand/parent")] {
            std::fs::write(d.join("wheel.toml"), "").unwrap();
        }
        let files = |d: &std::path::Path| super::project_files(&d.display().to_string());
        let want = |dirs: &[&str]| dirs.iter().map(|d| root.join(d).join("wheel.toml")).collect::<Vec<_>>();
        assert_eq!(files(&child), want(&["grand/parent/child", "grand/parent", "grand"]), "its own first, existing or not");
        super::note_machine_folder(&root.join("grand"));
        assert_eq!(files(&child), want(&["grand/parent/child", "grand/parent"]), "the machine's folder is never a project's");
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_project_is_the_nearest_wheel_toml_else_the_git_root_else_the_folder() {
        let root = std::fs::canonicalize(std::env::temp_dir()).unwrap().join(format!("wheel-project-{}", std::process::id()));
        let repo = root.join("repo");
        let nested = repo.join("a/b");
        let apps = repo.join("apps/web");
        let bare = root.join("bare");
        for d in [&nested, &apps, &bare] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::write(repo.join(".git/HEAD"), "ref: refs/heads/main\n").unwrap();
        std::fs::write(repo.join("apps/wheel.toml"), "").unwrap();
        let of = |d: &std::path::Path| super::project_root(&d.display().to_string());
        assert_eq!(of(&nested), repo.display().to_string(), "the git root when no wheel.toml is above");
        assert_eq!(of(&apps), repo.join("apps").display().to_string(), "the nearest wheel.toml wins over the git root");
        std::fs::write(repo.join("wheel.toml"), "").unwrap();
        assert_eq!(of(&nested), repo.display().to_string());
        assert_eq!(of(&bare), bare.display().to_string(), "neither: the folder itself");
        std::fs::remove_dir_all(&root).unwrap();
    }

    use super::*;

    fn leaf(id: &str) -> Node {
        Node::Pane {
            id: id.into(),
            status: None,
            work: None,
            name: None,
            title: None,
            quiet: false,
            pinned: false,
            cwd: None,
            kind: PaneKind::empty(),
        }
    }

    /// `H` or `V`, the ratio, and the two halves; a pane is its id.
    fn shape(node: &Node) -> String {
        match node {
            Node::Pane { id, .. } => id.clone(),
            Node::Split {
                axis, ratio, a, b, ..
            } => {
                let axis = if *axis == Axis::Horizontal { 'H' } else { 'V' };
                format!("{axis}{ratio:.2}({},{})", shape(a), shape(b))
            }
        }
    }

    fn split_ids(node: &Node, out: &mut Vec<String>) {
        if let Node::Split { id, a, b, .. } = node {
            out.push(id.clone());
            split_ids(a, out);
            split_ids(b, out);
        }
    }

    /// The tree after each of panes 2 to 5 is placed by `strategy`, splitting the newest pane.
    fn placed_sequence(strategy: Placement) -> Vec<String> {
        let mut root = leaf("p1");
        let mut shapes = vec![shape(&root)];
        for n in 2..=5 {
            let target = format!("p{}", n - 1);
            let dir = place(
                &mut root,
                &target,
                strategy,
                None,
                &format!("x{n}"),
                &format!("p{n}"),
            );
            assert!(dir.is_some());
            let mut ids = Vec::new();
            split_ids(&root, &mut ids);
            ids.sort();
            ids.dedup();
            assert_eq!(ids.len(), n - 1, "every split keeps its own id");
            let names: Vec<&str> = panes(&root).into_iter().map(|(id, _)| id).collect();
            let want: Vec<String> = (1..=n).map(|i| format!("p{i}")).collect();
            assert_eq!(names, want, "reading order, newest last");
            shapes.push(shape(&root));
        }
        shapes
    }

    #[test]
    fn main_stack_keeps_the_first_pane_left_and_stacks_the_rest() {
        assert_eq!(
            placed_sequence(Placement::MainStack),
            [
                "p1",
                "H0.50(p1,p2)",
                "H0.50(p1,V0.50(p2,p3))",
                "H0.50(p1,V0.33(p2,V0.50(p3,p4)))",
                "H0.50(p1,V0.25(p2,V0.33(p3,V0.50(p4,p5))))",
            ]
        );
    }

    #[test]
    fn grid_arranges_the_squarest_rows_in_reading_order() {
        assert_eq!(
            placed_sequence(Placement::Grid),
            [
                "p1",
                "H0.50(p1,p2)",
                "V0.50(H0.50(p1,p2),p3)",
                "V0.50(H0.50(p1,p2),H0.50(p3,p4))",
                "V0.50(H0.33(p1,H0.50(p2,p3)),H0.50(p4,p5))",
            ]
        );
    }

    #[test]
    fn a_rebuild_with_an_unknown_pane_changes_nothing() {
        let mut root = leaf("p1");
        assert_eq!(
            place(&mut root, "p9", Placement::Grid, None, "x2", "p2"),
            None
        );
        assert_eq!(shape(&root), "p1");
    }

    #[test]
    fn split_puts_the_new_pane_on_the_named_side() {
        let mut root = leaf("p1");
        assert!(split(&mut root, "p1", Dir::Left, "x2", "p3"));
        let Node::Split {
            axis, ratio, a, b, ..
        } = &root
        else {
            panic!("split")
        };
        assert_eq!((*axis, *ratio), (Axis::Horizontal, 0.5));
        assert_eq!((first_pane(a), first_pane(b)), ("p3", "p1"));
        assert!(
            !split(&mut root, "p9", Dir::Down, "x4", "p5"),
            "unknown pane"
        );
    }

    #[test]
    fn removing_a_pane_lets_its_sibling_take_the_split() {
        // p1 | (p3 / p5)
        let mut root = leaf("p1");
        split(&mut root, "p1", Dir::Right, "x2", "p3");
        split(&mut root, "p3", Dir::Down, "x4", "p5");
        let Removal::Removed { rest, kind, .. } = remove(root, "p3") else {
            panic!("removed")
        };
        assert_eq!(kind, PaneKind::empty());
        let Node::Split { id, a, b, .. } = &rest else {
            panic!("split")
        };
        assert_eq!(
            (id.as_str(), first_pane(a), first_pane(b)),
            ("x2", "p1", "p5")
        );
        let Removal::NotFound(rest) = remove(rest, "p9") else {
            panic!("unknown pane leaves the tree")
        };
        let Removal::Removed { rest, .. } = remove(rest, "p1") else {
            panic!("removed")
        };
        assert_eq!(remove(rest, "p5"), Removal::Last(PaneKind::empty()));
    }

    /// A top-level key a newer build added to the saved file survives a load and save by this
    /// build, so a downgrade does not drop what the newer build keeps there.
    #[test]
    fn an_unknown_top_level_key_survives_a_load_and_save() {
        let newer =
            r#"{"spaces":[],"next_id":3,"lead2":{"conversation":"zzz"},"schema":9}"#;
        let loaded: Saved = serde_json::from_str(newer).unwrap();
        assert_eq!(loaded.extra.len(), 2, "{:?}", loaded.extra);
        let back: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&loaded).unwrap()).unwrap();
        let want: serde_json::Value = serde_json::from_str(newer).unwrap();
        assert_eq!(back, want);
    }
}
