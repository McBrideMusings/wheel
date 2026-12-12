//! A plugin pane's script run by wheel-luau and fed on this window's own wheeld connection
//! (ADR-0056, ADR-0052): the source, its feeds and its actions travel as `plugin_source`,
//! `feed_subscribe`, `feed_update` and `plugin_action`, and `plugin_draw.rs` draws the tree. Every
//! plugin pane runs this way, and so does an agent pane shown as its `agent/view` page.
use super::*;
use super::local_store;
use serde_json::Value as Json;
use wheel_luau::pane::{Effect, PluginPane};
use wheel_luau::same_params;

/// The plugin panes this window runs, by pane, and which changed since their bodies were last
/// asked to draw: every mutable reach into a host marks its pane, so a cached page body
/// (`body.rs`) draws again for its own pane's changes and not for every notify of the window.
#[derive(Default)]
pub struct PluginHosts {
    hosts: HashMap<String, PluginHost>,
    changed: HashSet<String>,
    /// Something every page reads changed (the layout, an image's bytes).
    all: bool,
}

impl std::ops::Deref for PluginHosts {
    type Target = HashMap<String, PluginHost>;
    fn deref(&self) -> &Self::Target {
        &self.hosts
    }
}


impl PluginHost {
    /// The script has its source and ran, and every feed it subscribed to has answered: what it
    /// draws now is what it shows, until its data changes.
    pub(super) fn settled(&self) -> bool {
        self.source_req.is_none() && self.feed_reqs.is_empty() && (self.pane.running() || self.pane.error().is_some())
    }
}

impl PluginHosts {
    pub fn get_mut(&mut self, pane: &str) -> Option<&mut PluginHost> {
        let host = self.hosts.get_mut(pane)?;
        self.changed.insert(pane.to_owned());
        Some(host)
    }
    pub fn insert(&mut self, pane: String, host: PluginHost) -> Option<PluginHost> {
        self.changed.insert(pane.clone());
        self.hosts.insert(pane, host)
    }
    pub fn remove(&mut self, pane: &str) -> Option<PluginHost> {
        self.changed.remove(pane);
        self.hosts.remove(pane)
    }
    /// Each host, marking each one it yields.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut PluginHost)> {
        let changed = &mut self.changed;
        self.hosts.iter_mut().inspect(move |(pane, _)| {
            changed.insert((*pane).clone());
        })
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut PluginHost> {
        self.iter_mut().map(|(_, host)| host)
    }
    /// Each host, unmarked: for the bookkeeping a frame does that changes nothing a page draws.
    pub(super) fn values_mut_unmarked(&mut self) -> impl Iterator<Item = &mut PluginHost> {
        self.hosts.values_mut()
    }
    /// `pane`'s page draws again on the next notify: something it shows changed outside its host.
    pub fn mark(&mut self, pane: &str) {
        self.changed.insert(pane.to_owned());
    }
    /// Each page whose host `reads` draws again on the next notify.
    pub fn mark_where(&mut self, reads: impl Fn(&PluginHost) -> bool) {
        let marked: Vec<String> = self.hosts.iter().filter(|(_, h)| reads(h)).map(|(p, _)| p.clone()).collect();
        self.changed.extend(marked);
    }
    /// Every page draws again on the next notify.
    pub fn mark_all(&mut self) {
        self.all = true;
    }
    /// Whether `pane`'s page changed since the last `take_changed`, which forgets every mark.
    pub fn take_changed(&mut self) -> impl Fn(&str) -> bool + use<> {
        let (all, changed) = (std::mem::take(&mut self.all), std::mem::take(&mut self.changed));
        move |pane| all || changed.contains(pane)
    }
    /// `pane`'s page just drew: what its draw changed is already drawn.
    pub fn drew(&mut self, pane: &str) {
        self.changed.remove(pane);
    }
}

/// One plugin pane run here: its script and the requests it waits on.
#[derive(Default)]
pub struct PluginHost {
    pub pane: PluginPane,
    /// The `<plugin>/<pane>` it runs and the directory of its pane's space: a pane that comes to name
    /// another, or to sit in another space, runs afresh.
    runs: (String, String),
    /// The `plugin_source` request in flight.
    source_req: Option<u64>,
    /// Each `feed_subscribe` in flight, as (feed, params).
    feed_reqs: HashMap<u64, (String, Json)>,
    /// Each `plugin_action` in flight, by its action's name.
    action_reqs: HashMap<u64, String>,
    /// Each TextField's input, by node id and the node's serial: a new node at the same id gets a
    /// new input, as Swift's draft goes with its node.
    pub(super) fields: HashMap<String, (u64, gpui::Entity<InputState>, String)>,
    /// When a Button's copy action last ran, by node id: its label shows a checkmark for 1.5 s.
    pub(super) copied: HashMap<String, std::time::Instant>,
    /// The List each `scrollTo` last scrolled, by node id, with the target it scrolled to.
    pub(super) scrolled: RefCell<HashMap<String, (gpui::ScrollHandle, Option<String>)>>,
    /// The pane's own scroll when the tree does not fill it.
    pub(super) scroll: gpui::ScrollHandle,
    /// What SwiftUI keeps in a view's own `@State`: the Modal sheets and Popovers open, each Tabs'
    /// tab, each Table's own sort (column key, ascending) and each ViewThatFits' last choice.
    pub(super) open: HashSet<String>,
    pub(super) tabs: HashMap<String, usize>,
    pub(super) sorts: HashMap<String, (String, bool)>,
    /// Each DateTimeInput's selected segment and the digits typed into it.
    pub(super) dates: HashMap<String, super::plugin_date::DateEdit>,
    /// Each split view's part sizes along it after a divider drag, by node id, which the parts
    /// keep in proportion; and the divider press a drag moves from.
    pub(super) splits: HashMap<String, Vec<f32>>,
    split_press: Option<SplitPress>,
    /// Each Table's column layout after a header drag (widths and order), by node id; the column
    /// resize in progress; and the Table whose layout changed since its `columnsAction` last ran.
    pub(super) cols: HashMap<String, super::plugin_controls::ColLayout>,
    col_press: Option<ColPress>,
    cols_dirty: Option<String>,
    /// Each drag or long-press gesture's press, by `<node id>#<modifier index>`.
    pub(super) presses: RefCell<HashMap<String, super::plugin_draw::Press>>,
    /// Each MagnifyGesture's pinch in progress, by `<node id>#<modifier index>`: the scale so far and where it began.
    pub(super) pinches: RefCell<HashMap<String, (f32, (f32, f32))>>,
    /// Each `opacity`, `offset` or `frame` an `animation` follows, by `<node id>#<modifier index>`: the tween it draws.
    pub(super) tweens: RefCell<HashMap<String, super::plugin_draw::Tween>>,
    /// The row each Table's last plain or ⌘ click selected, where a shift-click's range starts.
    pub(super) anchors: HashMap<String, String>,
    pub(super) fits: Rc<RefCell<HashMap<String, Fit>>>,
    /// The size each `aspectRatio` view's content last measured with nothing proposed, by node id and modifier.
    pub(super) naturals: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// The size each `onGeometryChange` view last raised, by node id and modifier, and each List's drawn size, by
    /// node id: the container a `containerRelativeFrame` inside it measures.
    pub(super) geometries: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// Whether a control took the click now going up the page, so a tap gesture around it raises nothing.
    pub(super) taken: std::cell::Cell<bool>,
    /// Whether a `gesture` DragGesture has taken the press now going down, so an outer one leaves it alone.
    pub(super) claimed: std::cell::Cell<bool>,
    pub(super) containers: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// Each Table's list scroll, by node id.
    tables: RefCell<HashMap<String, gpui::UniformListScrollHandle>>,
    /// Each vertical List's laid-out rows, by node id: only the rows near its viewport lay out.
    pub(super) lists: RefCell<HashMap<String, super::plugin_draw::LazyList>>,
    /// The width a check draws the page at instead of the pane's.
    pub(super) width: Option<f32>,
    /// The width the page was last drawn at.
    pub(super) drawn: std::cell::Cell<f32>,
    /// The pane's height, which a scene Canvas with `minHeight` and `reserve` sizes itself from.
    pub(super) viewport: std::cell::Cell<f32>,
    /// Each Canvas's camera, pointer, replayed commands and reported size, by node id.
    pub(super) canvases: RefCell<HashMap<String, Rc<RefCell<super::plugin_canvas::CanvasView>>>>,
    /// Each Terminal, AgentChat, WebView and Map embed's state, by node id, and the embed or
    /// DateTimeInput holding the keyboard while the pane has it.
    pub(super) embeds: HashMap<String, super::plugin_embeds::Embed>,
    pub(super) focused_embed: Option<String>,
    /// Whether this pane holds the window's keyboard, as of its last draw.
    pub(super) keyboard: std::cell::Cell<bool>,
    /// The `focused` view the script last heard holds the keyboard, and each `focused` view's `value` as the
    /// script last gave it (`Client::sync_plugin_focus`).
    pub(super) focus_heard: Option<String>,
    pub(super) focus_given: HashMap<String, bool>,
    /// The views whose `keyboardShortcut` the last build drew: a shortcut in content not shown (a closed sheet, an
    /// unchosen tab) takes no key, as SwiftUI never sees it.
    pub(super) shortcuts: RefCell<std::collections::BTreeSet<String>>,
    /// The keys whose press went to the page, so their release goes there too and no other.
    pub(super) keys_down: std::collections::HashSet<String>,
    /// Where each ZStack layer over the first last drew, by node id: cut out of the native embeds under it.
    pub(super) overlays: HashMap<String, super::plugin_embeds::Overlay>,
    /// The embeds' bodies built for this frame's draw (`sync_plugin_embeds`), which every build of the node draws.
    pub(super) embed_els: HashMap<String, super::plugin_embeds::EmbedBody>,
    /// The nodes with a hover highlight the pointer is over, and those the last draw lit (by the
    /// pointer or the script's held hover), as WheelUI's `PaneHoverProbe.lit`.
    pub(super) hovered: HashSet<String>,
    pub(super) lit: RefCell<std::collections::BTreeSet<String>>,
    pub(super) drew: Drew,
}

/// What GPUI has drawn of a pane since it opened here, for the `plugin` op's `perf`. GPUI
/// builds the whole page on each frame it draws the pane, so an event's cost is the frames it
/// causes and the nodes and Table cells those frames build.
#[derive(Default)]
pub(super) struct Drew {
    pub frames: std::cell::Cell<u64>,
    pub built: std::cell::Cell<u64>,
    pub cells: std::cell::Cell<u64>,
}

/// A press on a split view's divider: the split's node id, the divider, the pointer along the
/// split, and the parts' drawn sizes and minimums then.
struct SplitPress {
    id: String,
    divider: usize,
    at: f32,
    sizes: Vec<f32>,
    mins: Vec<f32>,
}

/// A press on a Table column's resize handle: the table's node id, the column's key, the pointer's x and the
/// column's drawn content width then.
struct ColPress {
    id: String,
    key: String,
    at: f32,
    width: f32,
}

/// The child a ViewThatFits drew, at what width, and that child's height there.
#[derive(Clone, Copy, Debug)]
pub struct Fit {
    pub choice: usize,
    pub width: f32,
    pub height: f32,
}

/// What a menu item a plugin pane opened does.
#[derive(Clone, Debug)]
pub enum Pick {
    Press(String),
    Set(String, Json),
    Raise(String, String, Json),
    Separator,
}

/// One item of a menu a plugin pane opens: its title, whether it shows a checkmark, what it does,
/// and the submenu it opens instead.
#[derive(Clone, Debug)]
pub struct Entry {
    pub title: String,
    pub on: bool,
    pub pick: Pick,
    pub submenu: Vec<Entry>,
}

impl Entry {
    pub fn new(title: String, on: bool, pick: Pick) -> Self {
        Self { title, on, pick, submenu: vec![] }
    }
}

/// `entries`' picks depth-first, each answering item's id its place in that order.
fn flatten(entries: &[Entry], out: &mut Vec<Pick>) {
    for e in entries {
        if e.submenu.is_empty() {
            if !matches!(e.pick, Pick::Separator) {
                out.push(e.pick.clone());
            }
        } else {
            flatten(&e.submenu, out);
        }
    }
}

/// `entries` as AppKit's menu items, numbered as [`flatten`] numbers their picks.
fn menu_items<'a>(entries: &'a [Entry], ids: &'a [String], next: &mut usize) -> Vec<crate::appkit::MenuItem<'a>> {
    entries.iter().map(|e| {
        if matches!(e.pick, Pick::Separator) && e.submenu.is_empty() {
            return crate::appkit::MenuItem { id: "-", title: "", enabled: false, on: false, submenu: vec![] };
        }
        if e.submenu.is_empty() {
            *next += 1;
            return crate::appkit::MenuItem { id: &ids[*next - 1], title: &e.title, enabled: true, on: e.on, submenu: vec![] };
        }
        crate::appkit::MenuItem { id: "", title: &e.title, enabled: true, on: false, submenu: menu_items(&e.submenu, ids, next) }
    }).collect()
}

/// The menus previewed panes open: the AppKit menus (built lazily, answers through `answers`) and
/// the last one opened, with its pane and its items.
#[derive(Default)]
pub struct Menus {
    dialogs: Option<crate::appkit::Dialogs>,
    open: Option<(String, Vec<Pick>)>,
    built: Vec<Json>,
}

/// The colour panel (made at the first ColorPicker opened, its picks answering through a channel)
/// and the ColorPicker it writes to as (pane, node id), and the share picker last opened with its
/// pane and ShareLink.
#[derive(Default)]
pub struct Panels {
    color: Option<crate::appkit::panels::ColorPanel>,
    color_for: Option<(String, String)>,
    share: crate::appkit::panels::Share,
    share_for: Option<(String, String)>,
}

/// A scroll of the pane's page asked from outside the pointer: to an edge, or by a distance in
/// points (positive is down).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum ScrollTo {
    Top,
    Bottom,
    By(f64),
}

impl ScrollTo {
    /// The `plugin` op's `scroll` arguments: a number `dy`, else `to` `top` or `bottom`.
    pub fn from_args(args: &Json) -> Option<Self> {
        if let Some(dy) = args.get("dy").and_then(Json::as_f64) {
            return Some(Self::By(dy));
        }
        match args.get("to").and_then(Json::as_str) {
            Some("top") => Some(Self::Top),
            Some("bottom") => Some(Self::Bottom),
            _ => None,
        }
    }

    /// The offset from the top this scroll ends at, from `offset` with `max` the most the page
    /// scrolls: never above the top or past the bottom, as SwiftUI's ScrollView holds it.
    pub fn target(self, offset: f64, max: f64) -> f64 {
        let max = max.max(0.);
        match self {
            Self::Top => 0.,
            Self::Bottom => max,
            Self::By(dy) => (offset + dy).clamp(0., max),
        }
    }
}

/// Where the pane's own scroll stands, in points, as SwiftUI's `onScrollGeometryChange` reports it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ScrollMetrics {
    pub offset: f64,
    pub content: f64,
    pub visible: f64,
}

impl ScrollMetrics {
    /// From GPUI's laid-out scroll: its offset (negative as it goes down), the most it scrolls and
    /// the height it shows. None before the first layout, when it shows nothing.
    pub fn from_layout(offset_y: f32, max_y: f32, visible: f32) -> Option<Self> {
        (visible > 0.).then(|| Self { offset: f64::from(-offset_y).max(0.), content: f64::from(visible + max_y.max(0.)), visible: f64::from(visible) })
    }

    pub fn json(&self) -> Json {
        serde_json::json!({"offset": self.offset, "content": self.content, "visible": self.visible})
    }
}

impl PluginHost {
    /// The pane's own scroll, or None when the view fills the pane (it has none) or has not laid out.
    pub fn scroll_metrics(&self) -> Option<ScrollMetrics> {
        if self.pane.fills_pane() {
            return None;
        }
        ScrollMetrics::from_layout(f32::from(self.scroll.offset().y), f32::from(self.scroll.max_offset().y), f32::from(self.scroll.bounds().size.height))
    }

    /// Moves the pane's own scroll; false when the view fills the pane, which has none.
    pub fn scroll_to(&self, to: ScrollTo) -> bool {
        // A page that fills the pane scrolls in its first vertical List.
        if self.pane.fills_pane() {
            let tree = &self.pane.tree;
            let lists = self.lists.borrow();
            let Some(list) = tree.all().filter(|n| n.component == "List").find_map(|n| lists.get(&n.id)) else { return false };
            match to {
                ScrollTo::Top => list.state.scroll_to(gpui::ListOffset::default()),
                ScrollTo::Bottom => list.state.scroll_to_end(),
                ScrollTo::By(dy) => list.state.scroll_by(px(dy as f32)),
            }
            return true;
        }
        let at = self.scroll_metrics().map_or(0., |m| m.offset);
        let y = to.target(at, f64::from(f32::from(self.scroll.max_offset().y)));
        self.scroll.set_offset(gpui::point(px(0.), px(-(y as f32))));
        true
    }

    /// Drops the view's own state for nodes the tree no longer holds, as SwiftUI's `@State` goes
    /// with its view: a node that comes back starts fresh.
    pub(super) fn prune_view_state(&mut self) {
        let tree = &self.pane.tree;
        self.open.retain(|id| tree.node(id).is_some());
        self.tabs.retain(|id, _| tree.node(id).is_some());
        self.sorts.retain(|id, _| tree.node(id).is_some());
        self.splits.retain(|id, _| tree.node(id).is_some());
        self.cols.retain(|id, _| tree.node(id).is_some());
        self.dates.retain(|id, _| tree.node(id).is_some_and(|n| n.component == "DateTimeInput"));
        self.anchors.retain(|id, _| tree.node(id).is_some());
        self.hovered.retain(|id| tree.node(id).is_some());
        self.fits.borrow_mut().retain(|id, _| tree.node(id).is_some());
        self.naturals.borrow_mut().retain(|key, _| key.rsplit_once('#').is_some_and(|(id, _)| tree.node(id).is_some()));
        self.geometries.borrow_mut().retain(|key, _| key.rsplit_once('#').is_some_and(|(id, _)| tree.node(id).is_some()));
        // A closed sheet or popover forgets its size, so it is measured afresh when it opens.
        self.containers.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| !matches!(n.component.as_str(), "Modal" | "Popover") || self.open.contains(id) || n.bool("presented") == Some(true)));
        self.tables.borrow_mut().retain(|id, _| tree.node(id).is_some());
        self.lists.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| n.component == "List"));
        self.canvases.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| n.component == "Canvas"));
        self.embeds.retain(|id, e| tree.node(id).is_some_and(|n| n.component == e.component));
        self.overlays = super::plugin_embeds::overlay_layers(tree).into_iter().map(|id| {
            let o = self.overlays.remove(&id).unwrap_or_default();
            (id, o)
        }).collect();
        if self.focused_embed.as_ref().is_some_and(|id| !self.embeds.contains_key(id) && !tree.node(id).is_some_and(|n| matches!(n.component.as_str(), "DateTimeInput" | "Table") || takes_focus(n))) {
            self.focused_embed = None;
        }
    }

    pub(super) fn table_scroll(&self, id: &str) -> gpui::UniformListScrollHandle {
        self.tables.borrow_mut().entry(id.to_owned()).or_default().clone()
    }
}

/// Node `n`'s `focused` modifier: its place in the list and its table.
fn focused_entry(n: &wheel_luau::tree::ViewNode) -> Option<(usize, &serde_json::Map<String, Json>)> {
    n.props.get("modifiers").and_then(Json::as_array)?.iter().enumerate()
        .find_map(|(i, m)| m.get("focused").and_then(Json::as_object).map(|f| (i, f)))
}

/// Whether node `id` lies in the child each ViewThatFits around it chose at its last layout: a ViewThatFits keeps
/// its other children, bindings and all, in the tree. True before a ViewThatFits around it has laid out.
pub(super) fn fits_shows(tree: &wheel_luau::tree::ViewTree, fits: &HashMap<String, Fit>, id: &str) -> bool {
    fits.iter().filter(|(f, _)| inside(id, f) && id != f.as_str()).all(|(f, fit)| {
        tree.node(f).and_then(|n| n.children.get(fit.choice)).is_none_or(|chosen| inside(id, &chosen.id))
    })
}

/// Whether node `id` is node `of` or lies inside it: a child's id adds `/<name>`, a component inside a property's `@<path>`.
pub(super) fn inside(id: &str, of: &str) -> bool {
    id == of || id.strip_prefix(of).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('@'))
}

/// Whether node `n` can hold the keyboard inside its pane: a TextField, which SwiftUI always lets focus, or any
/// view with `focusable = true`. A `focused` binding alone makes nothing focusable, as in SwiftUI.
pub(super) fn takes_focus(n: &wheel_luau::tree::ViewNode) -> bool {
    n.component == "TextField" || n.modifiers().any(|m| m.get("focusable").and_then(Json::as_bool) == Some(true))
}

/// The `<plugin>/<pane>` `leaf` runs: a plugin pane's own, or `agent/view` for an agent pane shown
/// as its view (`agent_view`); None for any other pane.
fn runs_of(leaf: &Leaf, agent_view: bool) -> Option<String> {
    match leaf.kind.as_str() {
        "plugin" => Some(leaf.label.clone()),
        "agent" if agent_view => Some("agent/view".to_owned()),
        _ => None,
    }
}

impl Client {
    /// What pane `pane` runs ([`runs_of`]) and the directory of its space, None when it runs no script.
    /// A view's address (`view:<space>/<plugin>/<view>`) runs the view's script while the window shows it.
    fn pane_runs(&self, pane: &str) -> Option<(String, String)> {
        if let Some(view) = self.shown_view().filter(|v| v.address == pane) {
            return Some((super::modes::view_mode(view), self.focused_dir().unwrap_or_default()));
        }
        self.spaces.iter().find_map(|s| s.all().find(|l| l.id == pane).map(|l| (s, l))).and_then(|(s, l)| Some((runs_of(l, self.agent_views.contains(pane))?, s.pane_dir(pane).unwrap_or_default().to_owned())))
    }

    /// Runs pane `pane`'s script in this client unless it runs it already: it asks wheeld for the
    /// source and draws the tree in the pane's body. False when `pane` runs no script.
    pub(super) fn host_plugin(&mut self, pane: &str) -> bool {
        let Some(runs) = self.pane_runs(pane) else { return false };
        // A pane that moved to another space keeps its id, and its script's `data.space` is the space it ran in.
        let in_space = self.pane_space(pane).map(|s| s.id.as_str());
        if self.plugins.get(pane).is_some_and(|h| h.runs == runs && h.pane.context.get("space").and_then(Json::as_str) == in_space) {
            return true;
        }
        self.preview_plugin(pane)
    }

    /// The space `pane` lives in: the one a view's address names, else the one whose layout holds it.
    fn pane_space(&self, pane: &str) -> Option<&Space> {
        let space_of = wheel_proto::parse_view_address(pane).map(|(space, _, _)| space);
        self.spaces.iter().find(|s| space_of.map_or_else(|| s.all().any(|l| l.id == pane), |id| s.id == id))
    }

    /// Runs pane `pane`'s script afresh, ending the run it had: a check's clean start. False when
    /// `pane` runs no script.
    pub fn preview_plugin(&mut self, pane: &str) -> bool {
        let Some(runs) = self.pane_runs(pane) else { return false };
        let Some(space) = self.pane_space(pane) else { return false };
        let mut host = PluginHost { runs: runs.clone(), ..Default::default() };
        // The context the script's `view` gets as `data`.
        let mut ids = runs.0.splitn(2, '/');
        let (plugin, plugin_pane) = (ids.next().map(str::to_owned), ids.next().map(str::to_owned));
        let cwd = self.pane_runs(pane).map(|r| r.1).filter(|d| !d.is_empty());
        for (k, v) in [("pane", Some(pane.to_owned())), ("space", Some(space.id.clone())), ("cwd", cwd), ("plugin", plugin), ("plugin_pane", plugin_pane)] {
            host.pane.context.insert(k.into(), v.map_or(Json::Null, Json::String));
        }
        if let Some(old) = self.plugins.insert(pane.to_owned(), host) {
            self.close_plugin(pane, old);
        }
        self.request_plugin_source(pane);
        true
    }

    /// Whether agent pane `pane` draws its `agent/view` page here: the person chose it and the
    /// script runs (the Agents surface draws the chat).
    pub(super) fn agent_view_shown(&self, pane: &str) -> bool {
        self.win.mode != "agents" && self.agent_views.contains(pane) && self.plugins.contains_key(pane)
    }

    /// Plugin pane `leaf`'s script error, shown beside its title; None for any other pane.
    pub(super) fn plugin_error(&self, leaf: &Leaf) -> Option<String> {
        (leaf.kind == "plugin").then(|| self.plugins.get(&leaf.id)?.pane.error().map(str::to_owned)).flatten()
    }

    /// Page `pane`'s cached body `size` big. When GPUI replays it, the embeds its last draw
    /// painted are painted again, though no paint of theirs runs.
    pub(super) fn page_view(&mut self, pane: &str, size: (f32, f32), cx: &mut Context<Self>) -> gpui::AnyElement {
        if let Some(host) = self.plugins.get(pane) {
            let last = Some(self.frames.saturating_sub(1));
            for e in host.embeds.values().filter(|e| e.drawn.get() == last) {
                e.drawn.set(Some(self.frames));
            }
            for o in host.overlays.values().filter(|o| o.drawn.get() == last) {
                o.drawn.set(Some(self.frames));
            }
        }
        self.bodies.page(pane, size, cx)
    }

    /// Page `pane` drawn `w` by `h` for its cached body: an embed counts as painted only when
    /// this draw paints it, and what the draw itself changed in the host is drawn.
    pub(super) fn draw_page(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        if let Some(host) = self.plugins.get(pane) {
            for e in host.embeds.values() {
                e.drawn.set(None);
            }
            for o in host.overlays.values() {
                o.drawn.set(None);
            }
        }
        self.bodies.drawing(pane);
        let body = self.plugin_body(pane, w, h, window, cx);
        self.bodies.drew();
        self.plugins.drew(pane);
        // A Button's copy checkmark shows for 1.5 s: the page draws again when the last one ends.
        let shown = std::time::Duration::from_millis(1500);
        if let Some(left) = self.plugins.get(pane).and_then(|h| h.copied.values().filter_map(|at| shown.checked_sub(at.elapsed())).max()) {
            let pane = pane.to_owned();
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(left).await;
                this.update(cx, |c, cx| {
                    c.plugins.mark(&pane);
                    cx.notify();
                }).ok();
            }).detach();
        }
        body
    }

    /// Pane `pane`'s page `w` by `h`, with `body` recording where it lies (the check's pictures and `pane shot`).
    pub(super) fn plugin_body(&mut self, pane: &str, w: f32, h: f32, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let el = self.plugin_element(pane, w, h, window, cx);
        div().relative().flex_none().w(px(w)).h(px(h)).overflow_hidden().children(el).child(recorded(pane, "body", &self.controls))
    }

    /// Ends pane `pane`'s script: its feeds are dropped with wheeld.
    pub fn end_plugin(&mut self, pane: &str) {
        if let Some(host) = self.plugins.remove(pane) {
            self.close_plugin(pane, host);
        }
    }

    /// Ends `host`'s script and drops its feeds with wheeld: `close` puts their unsubscribes in
    /// its outbox, which nothing else drains once the host is gone.
    fn close_plugin(&self, pane: &str, mut host: PluginHost) {
        host.pane.close();
        for effect in host.pane.take_effects() {
            if let Effect::Feeds { unsubscribe, .. } = effect {
                for (feed, params) in unsubscribe {
                    self.release_feed(pane, feed, params);
                }
            }
        }
    }

    /// Ends wheeld's forward of `feed` with `params` for `pane` once nothing here reads it. The
    /// pane's script and its view's badge share one forward, which wheeld keys by pane, feed and
    /// params, so whichever lets go first leaves it to the other.
    pub(super) fn release_feed(&self, pane: &str, feed: String, params: Json) {
        if feed == local_store::FEED {
            return;
        }
        let script_reads = self.plugins.get(pane).is_some_and(|h| h.pane.feeds().iter().any(|(f, p)| *f == feed && same_params(p, &params)));
        if script_reads || self.reads_badge(pane, &feed, &params) {
            return;
        }
        self.send(&ClientMsg::FeedUnsubscribe { req: None, pane: pane.into(), feed, params });
    }

    fn request_plugin_source(&mut self, pane: &str) {
        if self.link != Link::Up {
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.fail_message("no connection to wheeld");
            }
            return;
        }
        let req = self.req();
        if let Some(host) = self.plugins.get_mut(pane) {
            host.source_req = Some(req);
        }
        self.send(&ClientMsg::PluginSource { req: Some(req), pane: pane.into() });
    }

    /// Where pane `pane`'s device-local values are kept: this server, its plugin and its id.
    fn local_owner(&self, pane: &str) -> Option<local_store::Owner> {
        let plugin = self.plugins.get(pane)?.runs.0.split('/').next()?.to_owned();
        Some(local_store::Owner { server: self.server().to_owned(), plugin, pane: pane.to_owned() })
    }

    /// Gives the script the value of its `wheel.local` feed `{key}`, from this device: `{key, value}`, or null when none is saved.
    fn serve_local_feed(&mut self, pane: &str, feed: &str, params: &Json) {
        let Some(owner) = self.local_owner(pane) else { return };
        let key = params.get("key").and_then(Json::as_str).unwrap_or_default();
        let value = local_store::with(|s| s.get(&owner, key)).map(|v| serde_json::json!({"key": key, "value": v}));
        if let Some(host) = self.plugins.get_mut(pane) {
            host.pane.feed_update(feed, params, Some(&value.unwrap_or(Json::Null)), None, false);
        }
    }

    /// `wheel.local.put {key, value}` and `wheel.local.delete {key}`: saves or removes the value here, answers the
    /// script like wheeld's store does (`{key}`, and `{key, deleted}` for a delete), and gives each of the pane's
    /// readers of that key its new value.
    fn run_local_action(&mut self, pane: &str, name: &str, args: &Json) {
        let Some(owner) = self.local_owner(pane) else { return };
        let Some(key) = args.get("key").and_then(Json::as_str).map(str::to_owned) else {
            if let Some(host) = self.plugins.get_mut(pane) {
                host.pane.action_failed(name, &format!("{name} needs a text `key`"));
            }
            return;
        };
        let result = if name == local_store::PUT {
            local_store::with(|s| s.put(&owner, &key, args.get("value").cloned().unwrap_or(Json::Null)));
            serde_json::json!({"key": key})
        } else {
            let deleted = local_store::with(|s| s.delete(&owner, &key));
            serde_json::json!({"key": key, "deleted": deleted})
        };
        let readers: Vec<Json> = self.plugins.get(pane).map(|h| {
            h.pane.feeds().into_iter().filter(|(f, p)| f == local_store::FEED && p.get("key").and_then(Json::as_str) == Some(&key)).map(|(_, p)| p).collect()
        }).unwrap_or_default();
        for params in readers {
            self.serve_local_feed(pane, local_store::FEED, &params);
        }
        if let Some(host) = self.plugins.get_mut(pane) {
            host.pane.action_result(name, result);
        }
    }

    /// Sends what pane `pane`'s script asked for since the last call: its feed changes, its actions
    /// and the text its buttons copy.
    pub(super) fn drain_plugin(&mut self, pane: &str) {
        loop {
            let Some(effects) = self.plugins.get_mut(pane).map(|h| h.pane.take_effects()) else { return };
            if effects.is_empty() {
                return;
            }
            for effect in effects {
                match effect {
                    Effect::Feeds { subscribe, unsubscribe } => {
                        for (feed, params) in unsubscribe {
                            self.release_feed(pane, feed, params);
                        }
                        for (feed, params) in subscribe {
                            if feed == local_store::FEED {
                                self.serve_local_feed(pane, &feed, &params);
                                continue;
                            }
                            // With no connection nothing is sent: the reconnect subscribes every feed the pane holds.
                            if self.link != Link::Up {
                                continue;
                            }
                            let req = self.req();
                            self.plugins.get_mut(pane).unwrap().feed_reqs.insert(req, (feed.clone(), params.clone()));
                            self.send(&ClientMsg::FeedSubscribe { req: Some(req), pane: pane.into(), feed, params });
                        }
                    }
                    Effect::Action { name, args } if name == local_store::PUT || name == local_store::DELETE => {
                        self.run_local_action(pane, &name, &args);
                    }
                    Effect::Action { name, args } => {
                        if self.link == Link::Up {
                            let req = self.req();
                            self.plugins.get_mut(pane).unwrap().action_reqs.insert(req, name.clone());
                            self.send(&ClientMsg::PluginAction { req: Some(req), pane: pane.into(), action: name, args });
                        } else {
                            // Never from inside the script's own `update` or `view`: the loop above returned from it.
                            self.plugins.get_mut(pane).unwrap().pane.action_failed(&name, "no connection to wheeld");
                        }
                    }
                    Effect::Copy(text) => self.plugin_copied.push(text),
                }
            }
        }
    }

    /// A `plugin_source`, `feed_update`, `plugin_action` or `error` for a previewed plugin pane.
    /// Returns whether it was one; a `feed_update` for any other pane is left for the queue and
    /// the rest.
    pub fn on_plugin_message(&mut self, message: &ServerMsg) -> bool {
        if self.on_embed_message(message) {
            return true;
        }
        // A view's badge reads the same feed as its script may: both take the update.
        let badge = self.on_badge_update(message);
        let pane = match message {
            ServerMsg::PluginSource { req, pane, chunk, source, modules, .. } => {
                let Some(host) = self.plugins.get_mut(pane) else { return false };
                if req.is_some() && *req == host.source_req {
                    host.source_req = None;
                }
                host.pane.load(source, modules.clone().into_iter().collect(), chunk);
                pane.clone()
            }
            ServerMsg::FeedUpdate { req, pane, feed, params, value, patch, stale } => {
                // Only a feed the script reads: the same pane may carry another reader's feed (the queue's).
                let Some(host) = self.plugins.get_mut(pane).filter(|h| {
                    req.is_some_and(|r| h.feed_reqs.contains_key(&r)) || h.pane.feeds().iter().any(|(f, p)| f == feed && same_params(p, params))
                }) else { return badge };
                if let Some(req) = req {
                    host.feed_reqs.remove(req);
                }
                host.pane.feed_update(feed, params, value.as_ref(), patch.as_ref(), *stale);
                pane.clone()
            }
            ServerMsg::PluginAction { req, pane, result, .. } => {
                let Some(host) = self.plugins.get_mut(pane) else { return false };
                let Some(action) = host.action_reqs.remove(req) else { return false };
                host.pane.action_result(&action, result.clone());
                pane.clone()
            }
            ServerMsg::Error { req: Some(req), message, .. } => {
                let Some((pane, host)) = self.plugins.iter_mut().find(|(_, h)| h.source_req == Some(*req) || h.feed_reqs.contains_key(req) || h.action_reqs.contains_key(req)) else { return false };
                if let Some(action) = host.action_reqs.remove(req) {
                    host.pane.action_failed(&action, message);
                } else if let Some((feed, params)) = host.feed_reqs.remove(req) {
                    host.pane.feed_failed(&feed, &params, message);
                } else {
                    host.source_req = None;
                    host.pane.fail_message(message);
                }
                pane.clone()
            }
            _ => return false,
        };
        self.drain_plugin(&pane);
        true
    }

    /// Puts what previewed panes' Buttons copied on the pasteboard, the last copy winning.
    pub(super) fn flush_plugin_copies(&mut self, cx: &mut App) {
        let last = self.plugin_copied.pop();
        self.plugin_copied.clear();
        if let Some(text) = last {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
        }
    }

    /// `pane_reload` for a previewed pane: its script runs from the top with the source read again.
    pub fn reload_plugin(&mut self, pane: &str) -> bool {
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.pane.restart();
        self.request_plugin_source(pane);
        true
    }

    /// The connection came up again: wheeld forgot every request and subscription with the old one,
    /// so each previewed pane asks for its script again, keeping its state, and subscribes again.
    pub(super) fn plugin_link_up(&mut self) {
        // wheeld forgot the badges' subscriptions too: the next frame subscribes them again.
        self.view_badges.clear();
        let panes: Vec<String> = self.plugins.keys().cloned().collect();
        for pane in panes {
            self.request_plugin_source(&pane);
            let feeds = self.plugins[&pane].pane.feeds();
            for (feed, params) in feeds.into_iter().filter(|(f, _)| f != local_store::FEED) {
                let req = self.req();
                self.plugins.get_mut(&pane).unwrap().feed_reqs.insert(req, (feed.clone(), params.clone()));
                self.send(&ClientMsg::FeedSubscribe { req: Some(req), pane: pane.clone(), feed, params });
            }
        }
    }

    /// The connection dropped: answers to what was asked on it never come.
    pub(super) fn plugin_link_down(&mut self, reason: &str) {
        for host in self.plugins.values_mut() {
            host.source_req = None;
            host.feed_reqs.clear();
            for action in std::mem::take(&mut host.action_reqs).into_values() {
                host.pane.action_failed(&action, "lost the connection to wheeld");
            }
            host.pane.fail_message(&format!("lost the connection to wheeld ({reason}), retrying"));
        }
    }

    /// The scripts of panes that run none any more end: a pane gone, of another kind, or an agent
    /// pane back on its native view.
    pub(super) fn prune_plugins(&mut self) {
        let gone: Vec<String> = self.plugins.keys().filter(|p| self.pane_runs(p).is_none()).cloned().collect();
        for pane in gone {
            // A pane no space holds any more is closed: its device-local values go with it.
            if self.link == Link::Up && !self.spaces.is_empty() && self.pane_space(&pane).is_none() {
                if let Some(owner) = self.local_owner(&pane) {
                    local_store::with(|s| s.forget(&owner));
                }
            }
            self.end_plugin(&pane);
        }
    }

    // MARK: what the person (or a check) does

    /// A control of plugin pane `pane` took the click going up the page: a tap gesture around it raises nothing for it.
    pub(super) fn plugin_taken(&self, pane: &str) {
        if let Some(h) = self.plugins.get(pane) {
            h.taken.set(true);
        }
    }

    /// A press begins in plugin pane `pane`: no control has taken it yet.
    pub(super) fn plugin_untaken(&self, pane: &str) {
        if let Some(h) = self.plugins.get(pane) {
            h.taken.set(false);
        }
    }

    /// Whether a control took the click that just went up the page of plugin pane `pane`.
    pub(super) fn plugin_taken_by_control(&self, pane: &str) -> bool {
        self.plugins.get(pane).is_some_and(|h| h.taken.get())
    }

    /// Presses node `id` of previewed pane `pane` as its button would.
    pub fn plugin_press(&mut self, pane: &str, id: &str, cx: &mut App) -> bool {
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        let copies = host.pane.tree.node(id).is_some_and(|n| n.props.get("action").and_then(|a| a.get("copy")).and_then(|c| c.get("text")).is_some_and(Json::is_string));
        let ok = host.pane.press(id);
        if ok && copies {
            host.copied.insert(id.to_owned(), std::time::Instant::now());
        }
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Writes control `id`'s value as the control would.
    pub fn plugin_set(&mut self, pane: &str, id: &str, value: Json, cx: &mut App) -> bool {
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        let ok = host.pane.set(id, value);
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Raises the action at `key` of node `id` with the event's fields in `context`.
    pub fn plugin_raise(&mut self, pane: &str, id: &str, key: &str, context: &Json, cx: &mut App) -> bool {
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        let ok = host.pane.raise(id, key, context);
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Hands the size command Canvas `key` measured to the script, which draws again when it changed.
    pub fn plugin_canvas_size(&mut self, pane: &str, key: &str, width: f64, height: f64) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        host.pane.canvas_size(key, width, height);
        self.drain_plugin(pane);
    }

    /// Opens or closes Modal sheet or Popover `id`, which SwiftUI keeps in the view's own state.
    pub fn plugin_toggle_open(&mut self, pane: &str, id: &str) {
        if let Some(h) = self.plugins.get_mut(pane) && !h.open.remove(id) {
            h.open.insert(id.to_owned());
        }
    }

    /// A press at `at` along split view `id` on its divider `divider`: the drag that follows
    /// moves from the parts' sizes as last drawn.
    pub fn plugin_split_press(&mut self, pane: &str, id: &str, divider: usize, at: f32) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        let Some(n) = host.pane.tree.node(id) else { return };
        let across = n.component == "HSplitView";
        let parts: Vec<_> = n.parts().into_iter().filter_map(|k| host.pane.tree.node(k)).collect();
        let mins = parts.iter().map(|k| super::plugin_controls::split_min(k, across)).collect();
        let controls = self.controls.borrow();
        let drawn = |k: usize| controls.iter().rev().find(|c| c.agent == pane && c.id == format!("{id}#part{k}")).map(|c| f32::from(if across { c.bounds.size.width } else { c.bounds.size.height }));
        let Some(sizes) = (0..parts.len()).map(drawn).collect::<Option<Vec<f32>>>() else { return };
        host.split_press = Some(SplitPress { id: id.to_owned(), divider, at, sizes, mins });
    }

    /// The pointer at `at` along split view `id` while its divider `divider` is dragged.
    pub fn plugin_split_move(&mut self, pane: &str, id: &str, divider: usize, at: f32) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        let Some(p) = host.split_press.as_ref().filter(|p| p.id == id && p.divider == divider) else { return };
        let sizes = super::plugin_controls::split_drag(&p.sizes, divider, at - p.at, &p.mins);
        host.splits.insert(id.to_owned(), sizes);
    }

    /// A press at `at` on the resize handle of Table `id`'s column `key`: the drag that follows moves from the
    /// column's content width as last drawn.
    pub fn plugin_col_press(&mut self, pane: &str, id: &str, key: &str, at: f32) {
        let controls = self.controls.borrow();
        let drawn = controls.iter().rev().find(|c| c.agent == pane && c.id == format!("{id}#col:{key}")).map(|c| f32::from(c.bounds.size.width));
        drop(controls);
        let (Some(host), Some(w)) = (self.plugins.get_mut(pane), drawn) else { return };
        host.col_press = Some(ColPress { id: id.to_owned(), key: key.to_owned(), at, width: w - 2. * super::plugin_controls::CELL_PAD });
    }

    /// The pointer at `at` while Table `id`'s column `key` is resized.
    pub fn plugin_col_move(&mut self, pane: &str, id: &str, key: &str, at: f32) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        let Some(p) = host.col_press.as_ref().filter(|p| p.id == id && p.key == key) else { return };
        let width = (p.width + at - p.at).max(super::plugin_controls::COL_MIN);
        let layout = super::plugin_controls::layout_of(host, id);
        host.cols.insert(id.to_owned(), layout.sized(key, width));
        host.cols_dirty = Some(id.to_owned());
    }

    /// Column `key` of Table `id` dropped on column `onto`, `shown` being the columns as drawn: the order the
    /// Table now draws.
    pub fn plugin_col_drop(&mut self, pane: &str, id: &str, key: &str, onto: &str, shown: &[String], cx: &mut App) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        let layout = super::plugin_controls::layout_of(host, id);
        host.cols.insert(id.to_owned(), layout.moved(shown, key, onto));
        host.cols_dirty = Some(id.to_owned());
        self.plugin_cols_done(pane, cx);
    }

    /// The end of a column drag: the page's `columnsAction` hears the layout when it changed.
    pub fn plugin_cols_done(&mut self, pane: &str, cx: &mut App) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        host.col_press = None;
        let Some(id) = host.cols_dirty.take() else { return };
        let Some(n) = host.pane.tree.node(&id) else { return };
        let action = n.action("columnsAction");
        if action.is_empty() {
            return;
        }
        let context = super::plugin_controls::layout_of(host, &id).json();
        self.plugin_raise(pane, &id, "columnsAction", &context, cx);
    }

    /// A header click on Table `id`'s column `key`: the page sorts when it has a `sortAction`,
    /// else the view does; the same column again flips the order.
    pub fn plugin_table_sort(&mut self, pane: &str, id: &str, key: &str, cx: &mut App) {
        let Some(host) = self.plugins.get_mut(pane) else { return };
        let Some(n) = host.pane.tree.node(id) else { return };
        if n.action("sortAction").is_empty() {
            let asc = !matches!(host.sorts.get(id), Some((k, true)) if k == key);
            host.sorts.insert(id.to_owned(), (key.to_owned(), asc));
            return;
        }
        let now = n.props.get("sort").and_then(Json::as_object);
        let same = now.and_then(|s| s.get("key")).and_then(Json::as_str) == Some(key);
        let asc = !(same && now.and_then(|s| s.get("asc")).and_then(Json::as_bool).unwrap_or(true));
        self.plugin_raise(pane, id, "sortAction", &serde_json::json!({"key": key, "asc": asc}), cx);
    }

    /// A click on row `row` (its own `id`) of Table `id`: the Table takes the keyboard; with a
    /// `selectAction` it selects the row (⌘ adds or removes it) and a double click raises
    /// `rowAction`; without one a click raises `rowAction`.
    #[allow(clippy::too_many_arguments)] // mirrors the click's own fields, called from three sites
    pub fn plugin_table_click(&mut self, pane: &str, id: &str, row: &str, clicks: usize, toggle: bool, range: bool, cx: &mut App) {
        if self.plugins.get(pane).is_some_and(|h| h.pane.tree.node(id).is_some()) {
            self.focus_pane(&super::plugin_embeds::embed_key(pane, id));
        }
        let Some(host) = self.plugins.get(pane) else { return };
        let Some(n) = host.pane.tree.node(id) else { return };
        if n.action("selectAction").is_empty() || clicks >= 2 {
            if !row.is_empty() {
                self.plugin_raise(pane, id, n.action("rowAction"), &serde_json::json!({"id": row}), cx);
            }
            return;
        }
        let anchor = host.anchors.get(id).cloned();
        let mut ids: Vec<String> = n.props.get("selected").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(str::to_owned).collect();
        let order: Vec<String> = super::plugin_controls::table_lines(&host.pane.tree, n, if n.action("sortAction").is_empty() { host.sorts.get(id) } else { None })
            .into_iter().filter_map(|l| match l { super::plugin_controls::Line::Row(r) => host.pane.tree.node(&r).map(|r| r.row_id.clone()), _ => None }).collect();
        if row.is_empty() {
            ids.clear();
        } else if let (true, Some(a), Some(b)) = (range, anchor.as_ref().and_then(|a| order.iter().position(|r| r == a)), order.iter().position(|r| r == row)) {
            ids = order[a.min(b)..=a.max(b)].to_vec();
        } else if toggle {
            match ids.iter().position(|i| i == row) { Some(i) => { ids.remove(i); } None => ids.push(row.to_owned()) }
        } else {
            ids = vec![row.to_owned()];
        }
        if !row.is_empty() && !range && let Some(h) = self.plugins.get_mut(pane) {
            h.anchors.insert(id.to_owned(), row.to_owned());
        }
        let Some(n) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
        ids.sort();
        ids.dedup();
        let now: Vec<&str> = n.props.get("selected").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).collect();
        let mut was: Vec<&str> = now.clone();
        was.sort();
        if was != ids.iter().map(String::as_str).collect::<Vec<_>>() {
            self.plugin_raise(pane, id, "selectAction", &serde_json::json!({"ids": ids}), cx);
        }
    }

    /// Plugin pane `pane`'s keyboard focus, as SwiftUI's `focused($binding)` keeps it, once per draw. A `focused`
    /// view whose `value` the script changed to true takes the keyboard inside the pane, and to false gives it up.
    /// It moves no other pane's keyboard (ADR-0066): while another pane holds it, a change to true is refused and
    /// the view raises `focused = false`, as a FocusState SwiftUI cannot grant goes back to false. Then, when the
    /// view holding the keyboard while the pane has it is not the one the script last heard of, the one that lost
    /// it raises `focused = false` and the one that took it `focused = true`.
    pub(super) fn sync_plugin_focus(&mut self, pane: &str, cx: &mut App) {
        let keyboard = self.focus.current.as_deref() == Some(pane);
        let Some(host) = self.plugins.get_mut(pane) else { return };
        host.keyboard.set(keyboard);
        // By id, so the same views win on every draw: the tree keeps its nodes in no order.
        let mut given: Vec<(String, bool, bool)> = host.pane.tree.all()
            .filter_map(|n| focused_entry(n).and_then(|(_, f)| f.get("value").and_then(Json::as_bool)).map(|v| (n.id.clone(), v, takes_focus(n)))).collect();
        given.sort();
        let mut refused = vec![];
        let mut asked = vec![];
        for (id, v, can) in &given {
            if host.focus_given.get(id) == Some(v) {
                continue;
            }
            if *v && keyboard && *can {
                asked.push(id.clone());
            } else if *v {
                refused.push(id.clone());
            } else if host.focused_embed.as_deref() == Some(id.as_str()) {
                host.focused_embed = None;
            }
        }
        // The holder keeps the keyboard while it shows and its binding, if it has one, stays true. A holder whose
        // ViewThatFits now shows another copy hands it to a shown copy bound true; else a view that asked takes it,
        // a shown one first.
        let fits = host.fits.borrow();
        let shows = |id: &str| fits_shows(&host.pane.tree, &fits, id);
        let holder = host.focused_embed.clone();
        let bound = |h: &str| given.iter().find(|(id, ..)| id == h).map(|(_, v, _)| *v);
        let kept = holder.as_deref().is_some_and(|h| shows(h) && bound(h) != Some(false));
        let hidden_true = holder.as_deref().is_some_and(|h| !shows(h) && bound(h) == Some(true));
        let others: Vec<String> = if asked.is_empty() && hidden_true && keyboard {
            given.iter().filter(|(_, v, can)| *v && *can).map(|(id, ..)| id.clone()).collect()
        } else {
            asked
        };
        let pick = if kept { None } else { others.iter().find(|id| shows(id)).or(others.first()).cloned() };
        drop(fits);
        if let Some(id) = pick {
            host.focused_embed = Some(id);
        }
        host.focus_given = given.into_iter().map(|(id, v, _)| (id, v)).collect();
        let now = host.focused_embed.clone().filter(|id| keyboard && host.pane.tree.node(id).is_some_and(takes_focus));
        let changed = now != host.focus_heard;
        let (was, gained) = if changed { (std::mem::replace(&mut host.focus_heard, now.clone()), now) } else { (None, None) };
        if changed || !refused.is_empty() {
            self.log(format!("plugin focus pane={pane} from={} to={} refused={refused:?}", was.as_deref().unwrap_or("-"), gained.as_deref().unwrap_or("-")));
        }
        let raises = refused.into_iter().map(|id| (id, false)).chain(was.map(|id| (id, false))).chain(gained.map(|id| (id, true)));
        for (id, on) in raises.collect::<Vec<_>>() {
            let Some(i) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(&id)).and_then(focused_entry).filter(|(_, f)| f.contains_key("action")).map(|(i, _)| i) else { continue };
            self.plugin_raise(pane, &id, &format!("modifiers.{i}.focused.action"), &serde_json::json!({"focused": on}), cx);
        }
    }

    /// The TextField of the pane that has the keyboard whose input the pane gives the keyboard to, if one.
    pub fn plugin_field_input(&self) -> Option<gpui::Entity<gpui_component::input::InputState>> {
        let host = self.plugins.get(self.focus.current.as_deref()?)?;
        let id = host.focused_embed.as_deref()?;
        host.pane.tree.node(id).filter(|n| n.component == "TextField")?;
        // Only the copy a ViewThatFits draws takes the window's keyboard.
        if !fits_shows(&host.pane.tree, &host.fits.borrow(), id) {
            return None;
        }
        host.fields.get(id).map(|(_, input, _)| input.clone())
    }

    /// The id of the plugin TextField, in pane `pane`, whose input holds the window's keyboard: for a check.
    pub fn plugin_field_focused(&self, pane: &str, window: &gpui::Window, cx: &gpui::App) -> Option<String> {
        let host = self.plugins.get(pane)?;
        host.fields.iter().find(|(_, (_, input, _))| gpui::Focusable::focus_handle(input.read(cx), cx).is_focused(window)).map(|(id, _)| id.clone())
    }

    /// A key while Table `id` holds the keyboard, as SwiftUI's Table takes it: Escape clears a
    /// selection the page owns, Return opens its first selected row as a double click does.
    /// False leaves the key to the rest.
    pub(super) fn plugin_table_key(&mut self, pane: &str, id: &str, k: &gpui::Keystroke, cx: &mut App) -> bool {
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt || k.modifiers.shift {
            return false;
        }
        let Some(host) = self.plugins.get(pane) else { return false };
        let Some(n) = host.pane.tree.node(id) else { return false };
        if n.action("selectAction").is_empty() {
            return false;
        }
        let selected: Vec<&str> = n.props.get("selected").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).collect();
        match k.key.as_str() {
            "escape" if !selected.is_empty() => {
                self.plugin_raise(pane, id, "selectAction", &serde_json::json!({"ids": []}), cx);
                true
            }
            "enter" => {
                let first = super::plugin_controls::table_lines(&host.pane.tree, n, if n.action("sortAction").is_empty() { host.sorts.get(id) } else { None })
                    .into_iter().find_map(|l| match l { super::plugin_controls::Line::Row(r) => host.pane.tree.node(&r).map(|r| r.row_id.clone()).filter(|r| selected.contains(&r.as_str())), _ => None });
                let Some(row) = first else { return false };
                self.plugin_raise(pane, id, "rowAction", &serde_json::json!({"id": row}), cx);
                true
            }
            _ => false,
        }
    }

    /// Row `ix` of the lazy List `id` in pane `pane`, built as its list lays it out.
    pub(super) fn plugin_list_row(&mut self, pane: &str, id: &str, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(host) = self.plugins.get(pane) else { return gpui::div().into_any_element() };
        let width = host.drawn.get();
        let d = super::plugin_draw::Draw { pane, tree: &host.pane.tree, host, controls: &self.controls, symbols: &self.symbols, width, images: &self.images };
        d.list_row(id, ix, cx)
    }

    /// Lines `range` of Table `id` in pane `pane`, for its list.
    pub(super) fn plugin_table_rows(&mut self, pane: &str, id: &str, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(host) = self.plugins.get(pane) else { return vec![] };
        let Some(n) = host.pane.tree.node(id) else { return vec![] };
        let width = host.drawn.get();
        let d = super::plugin_draw::Draw { pane, tree: &host.pane.tree, host, controls: &self.controls, symbols: &self.symbols, width, images: &self.images };
        d.table_rows(n, range, cx)
    }

    /// Row `row`'s context menu in Table `table`: each `menu` item raises its own `action` on the row.
    pub(super) fn plugin_row_menu(&mut self, pane: &str, _table: &str, row: &str, cx: &mut Context<Self>) {
        let Some(r) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(row)) else { return };
        let items: Vec<Entry> = r.props.get("menu").and_then(Json::as_array).into_iter().flatten().enumerate()
            .map(|(i, m)| Entry::new(m.get("label").map(wheel_luau::tree::text).unwrap_or_default(), false, Pick::Raise(row.to_owned(), format!("menu.{i}.action"), m.get("context").cloned().unwrap_or(Json::Object(Default::default()))))).collect();
        if !items.is_empty() {
            self.plugin_open_menu(pane, items, cx);
        }
    }

    /// Opens an AppKit menu of `items` at the pointer for pane `pane`; a pick runs its [`Pick`].
    pub(super) fn plugin_open_menu(&mut self, pane: &str, items: Vec<Entry>, cx: &mut Context<Self>) {
        if self.plugin_menu.dialogs.is_none() {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            self.plugin_menu.dialogs = Some(crate::appkit::Dialogs::new(self.hidden, tx));
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(answer) = rx.next().await {
                    if let crate::appkit::Answer::Menu(item) = answer && this.update(cx, |c, cx| { c.plugin_menu_chosen(&item, cx); cx.notify(); }).is_err() {
                        break;
                    }
                }
            }).detach();
        }
        let mut picks = vec![];
        flatten(&items, &mut picks);
        let ids: Vec<String> = (0..picks.len()).map(|i| i.to_string()).collect();
        let entries = menu_items(&items, &ids, &mut 0);
        self.plugin_menu.built = self.plugin_menu.dialogs.as_mut().unwrap().context_menu(&entries);
        self.plugin_menu.open = Some((pane.to_owned(), picks));
    }

    /// Item `item` (its index) of the open menu was picked.
    pub fn plugin_menu_chosen(&mut self, item: &str, cx: &mut App) {
        let Some((pane, items)) = self.plugin_menu.open.take() else { return };
        let Some(pick) = item.parse::<usize>().ok().and_then(|i| items.into_iter().nth(i)) else { return };
        match pick {
            Pick::Press(id) => { self.plugin_press(&pane, &id, cx); }
            Pick::Set(id, v) => { self.plugin_set(&pane, &id, v, cx); }
            Pick::Raise(id, key, fields) => { self.plugin_raise(&pane, &id, &key, &fields, cx); }
            Pick::Separator => {}
        }
    }

    /// A click on ColorPicker `id`'s well: the colour panel shows the node's colour (opacity per
    /// `supportsOpacity`, default true) and writes each colour picked to the node, until a later well takes it.
    pub fn plugin_color_open(&mut self, pane: &str, id: &str, cx: &mut Context<Self>) {
        let Some(n) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
        let hex = n.value().and_then(Json::as_str).filter(|v| crate::appkit::panels::hex_rgb(v).is_some()).map(str::to_owned)
            .unwrap_or_else(|| format!("#{:06X}", super::plugin_draw::ACCENT));
        let alpha = n.bool("supportsOpacity").unwrap_or(true);
        if self.plugin_panels.color.is_none() {
            let (tx, mut rx) = futures::channel::mpsc::unbounded();
            self.plugin_panels.color = Some(crate::appkit::panels::ColorPanel::new(self.hidden, tx));
            cx.spawn(async move |this, cx| {
                use futures::StreamExt;
                while let Some(hex) = rx.next().await {
                    if this.update(cx, |c, cx| { c.plugin_color_picked(hex, cx); cx.notify(); }).is_err() {
                        break;
                    }
                }
            }).detach();
        }
        self.plugin_panels.color.as_ref().unwrap().open(&hex, alpha);
        self.plugin_panels.color_for = Some((pane.to_owned(), id.to_owned()));
    }

    /// The colour panel sent `hex`: the ColorPicker it serves takes it as its value.
    fn plugin_color_picked(&mut self, hex: String, cx: &mut App) {
        if let Some((pane, id)) = self.plugin_panels.color_for.clone() {
            self.plugin_set(&pane, &id, Json::String(hex), cx);
        }
    }

    /// A press on ShareLink `id`: the share picker opens under where the link was drawn, with its
    /// `item`. SwiftUI's ShareLink drops `subject` and `message` on the Mac, so they go nowhere here either.
    pub fn plugin_share(&mut self, pane: &str, id: &str) {
        let Some(n) = self.plugins.get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
        let item = n.string("item").unwrap_or("").to_owned();
        let at = self.control_bounds(pane, id).map_or([0.; 4], |(x, y, w, h)| [x, y, w, h].map(f64::from));
        self.plugin_panels.share.open(self.native.ns_view(), at, &item, self.hidden);
        self.plugin_panels.share_for = Some((pane.to_owned(), id.to_owned()));
    }

    /// Draws previewed pane `pane` at `width` instead of the pane's own, for a check; None goes back.
    pub fn plugin_preview_width(&mut self, pane: &str, width: Option<f32>, cx: &mut Context<Self>) -> bool {
        // `get_mut` marks the page and the notify draws it at the new width.
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.width = width;
        cx.notify();
        true
    }

    /// Scrolls previewed pane `pane`'s page so `y` points of it lie above the top.
    pub fn plugin_preview_scroll(&mut self, pane: &str, y: f32, cx: &mut Context<Self>) -> bool {
        // `get_mut` marks the page and the notify draws it: a scroll moves what its cached view shows.
        let Some(host) = self.plugins.get_mut(pane) else { return false };
        host.scroll.set_offset(gpui::point(px(0.), px(-y)));
        cx.notify();
        true
    }

    /// The `plugin` op on plugin pane `pane` (the debug server's `/plugin`, the check): `args.action`
    /// is `state`, `press`, `hover`, `set`, `raise`, `scroll`, `agent_send`, `stream_key` or
    /// `stream_click`, with `component`, `value`, `key`, `context`, `to` and `dy`, or `color_panel`, whose
    /// `value` (`#RRGGBB`) is set on the colour panel serving one of the pane's ColorPickers, as a
    /// person's pick sets it. The reply is `ok`
    /// and the pane's state ([`Client::plugin_state`]), or `ok` false and a `message` when no plugin
    /// pane `pane` runs here.
    pub fn plugin_op(&mut self, pane: &str, args: &Json, cx: &mut Context<Self>) -> Json {
        if !self.plugins.contains_key(pane) {
            return serde_json::json!({"ok": false, "message": "no plugin pane"});
        }
        let text = |k: &str| args.get(k).and_then(Json::as_str).map(str::to_owned);
        let (component, value) = (text("component"), text("value"));
        let ok = match args.get("action").and_then(Json::as_str).unwrap_or("") {
            "press" => component.is_some_and(|c| self.plugin_press(pane, &c, cx)),
            "hover" => self.plugins.get_mut(pane).is_some_and(|h| h.pane.hover(component.as_deref())),
            "set" => match (component, args.get("value")) {
                (Some(c), Some(v)) => self.plugin_set(pane, &c, v.clone(), cx),
                _ => false,
            },
            "raise" => match (component, text("key")) {
                (Some(c), Some(k)) => self.plugin_raise(pane, &c, &k, args.get("context").unwrap_or(&Json::Null), cx),
                _ => false,
            },
            // `get_mut` marks the page: a scroll moves what its cached view shows.
            "scroll" => ScrollTo::from_args(args).is_some_and(|to| self.plugins.get_mut(pane).is_some_and(|h| h.scroll_to(to))),
            "agent_send" => match (component, value) {
                (Some(c), Some(v)) => self.plugin_agent_send(pane, &c, &v),
                _ => false,
            },
            "stream_key" => match (component, value) {
                (Some(c), Some(v)) => self.plugin_stream_touch(pane, &c, &wheel_gpui_core::native::StreamTouch::Type(v)),
                _ => false,
            },
            "stream_click" => component.is_some_and(|c| self.plugin_stream_touch(pane, &c, &wheel_gpui_core::native::StreamTouch::Click)),
            "color_panel" => value.is_some_and(|v| self.plugin_panels.color_for.as_ref().is_some_and(|(p, _)| p == pane) && self.plugin_panels.color.as_ref().is_some_and(|c| c.pick(&v))),
            _ => true,
        };
        cx.notify();
        let mut reply = self.plugin_state(pane);
        reply["ok"] = ok.into();
        reply
    }

    /// Plugin pane `pane` as the `plugin` op answers: the script's state, error, reloads,
    /// restarts, components and feeds, whether it fills the pane, the hover held and the nodes the
    /// last draw lit, the last render's cost, the pane's own scroll (null when it fills the pane or
    /// has not laid out) and its embeds.
    pub fn plugin_state(&self, pane: &str) -> Json {
        self.plugins.get(pane).map_or(Json::Null, |host| host_state(host, self.plugin_embed_states(pane)))
    }
}

/// [`Client::plugin_state`] for `host`, with its `embeds` as the client lists them.
fn host_state(host: &PluginHost, embeds: Vec<Json>) -> Json {
    let p = &host.pane;
    serde_json::json!({
        "state": p.state_json(), "error": p.error(), "reloads": p.reloads(), "restarts": p.restarts(),
        "components": p.component_texts(), "feeds": p.feed_json(), "fills": p.fills_pane(),
        "hover": {"held": p.tree.hover_held, "lit": host.lit.borrow().iter().collect::<Vec<_>>()},
        "perf": {"update_ms": p.perf.update_ms, "view_ms": p.perf.view_ms, "reconcile_ms": p.perf.reconcile_ms, "nodes": p.perf.nodes, "renders": p.perf.renders,
            "frames": host.drew.frames.get(), "built": host.drew.built.get(), "cells": host.drew.cells.get()},
        "scroll": host.scroll_metrics().map(|m| m.json()),
        "embeds": embeds,
    })
}

impl Client {
    /// Plugin pane `pane` for a check: the `<plugin>/<pane>` it runs and the fields the `plugin` op's `state` answers with.
    pub fn plugin_preview_json(&self, pane: &str) -> Json {
        let Some(host) = self.plugins.get(pane) else { return Json::Null };
        let p = &host.pane;
        serde_json::json!({
            "runs": host.runs.0, "state": p.state_json(), "error": p.error(), "running": p.running(), "reloads": p.reloads(), "restarts": p.restarts(),
            "components": p.component_texts(), "feeds": p.feed_json(), "fills": p.fills_pane(), "cwd": p.context.get("cwd"),
            "fields": host.fields.iter().map(|(id, (_, _, text))| (id.clone(), Json::String(text.clone()))).collect::<serde_json::Map<_, _>>(),
            "open": host.open.iter().collect::<Vec<_>>(),
            "focus": {"keyboard": host.keyboard.get(), "held": host.focused_embed, "heard": host.focus_heard},
            "fits": host.fits.borrow().iter().map(|(id, f)| (id.clone(), serde_json::json!({"choice": f.choice, "width": f.width, "height": f.height}))).collect::<serde_json::Map<_, _>>(),
            "sliders": p.tree.all().filter(|n| n.component == "Slider").map(|n| (n.id.clone(), n.value().cloned().unwrap_or(Json::Null))).collect::<serde_json::Map<_, _>>(),
            "dates": p.tree.all().filter(|n| n.component == "DateTimeInput").map(|n| {
                let edit = host.dates.get(&n.id);
                let segs = super::plugin_date::segs(n.bool("enableDate").unwrap_or(true), n.bool("enableTime").unwrap_or(false));
                (n.id.clone(), serde_json::json!({"value": n.value(), "segments": segs.iter().map(|s| s.tag()).collect::<Vec<_>>(),
                    "segment": edit.map(|e| segs[e.segment.min(segs.len() - 1)].tag()), "typed": edit.map(|e| e.typed.clone()),
                    "keyboard": host.focused_embed.as_deref() == Some(n.id.as_str())}))
            }).collect::<serde_json::Map<_, _>>(),
            "sorts": host.sorts.iter().map(|(id, (k, asc))| (id.clone(), serde_json::json!({"key": k, "asc": asc}))).collect::<serde_json::Map<_, _>>(),
            "tables": p.tree.all().filter(|n| n.component == "Table").map(|n| {
                let sort = if n.action("sortAction").is_empty() { host.sorts.get(&n.id) } else { None };
                let lines: Vec<Json> = super::plugin_controls::table_lines(&p.tree, n, sort).into_iter().map(|l| match l {
                    super::plugin_controls::Line::Title(t) => serde_json::json!({"title": t}),
                    super::plugin_controls::Line::Row(r) => serde_json::json!({"row": p.tree.node(&r).map(|r| r.row_id.clone())}),
                }).collect();
                (n.id.clone(), Json::Array(lines))
            }).collect::<serde_json::Map<_, _>>(),
            "pending_feeds": host.feed_reqs.values().map(|(f, p)| format!("{f} {p}")).collect::<Vec<_>>(),
            "canvases": host.canvases.borrow().iter().map(|(id, c)| (id.clone(), c.borrow().json())).collect::<serde_json::Map<_, _>>(),
            "embeds": self.plugin_embeds_json(pane),
            "menu": self.plugin_menu.open.as_ref().filter(|(p, _)| p == pane).map(|_| self.plugin_menu.built.clone()),
            "color_panel": self.plugin_panels.color_for.as_ref().filter(|(at, _)| at == pane).map(|(_, id)| {
                let mut v = self.plugin_panels.color.as_ref().map_or(Json::Null, |c| c.state());
                v["component"] = id.clone().into();
                v["value"] = p.tree.node(id).and_then(|n| n.value()).cloned().unwrap_or(Json::Null);
                v
            }),
            "share": self.plugin_panels.share_for.as_ref().filter(|(at, _)| at == pane).map(|(_, id)| {
                let mut v = self.plugin_panels.share.state();
                v["component"] = id.clone().into();
                v
            }),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_draws_again_only_for_its_own_changes() {
        let mut hosts = PluginHosts::default();
        hosts.insert("p1".into(), PluginHost::default());
        hosts.insert("p2".into(), PluginHost::default());
        let changed = hosts.take_changed();
        assert!(changed("p1") && changed("p2"), "a new page draws");
        assert!(!hosts.take_changed()("p1"), "nothing changed since");
        let _ = hosts.get(&"p1".to_owned());
        hosts.values_mut_unmarked().for_each(|_| ());
        assert!(!hosts.take_changed()("p1"), "a read and the frame's bookkeeping change nothing");
        hosts.get_mut("p2");
        let changed = hosts.take_changed();
        assert!(changed("p2") && !changed("p1"), "a reach into one host marks that page alone");
        hosts.get_mut("p1");
        hosts.drew("p1");
        assert!(!hosts.take_changed()("p1"), "what a page's own draw changed is drawn");
        hosts.mark_all();
        assert!(hosts.take_changed()("p1"), "a change every page reads marks each");
        hosts.get_mut("p2").unwrap().width = Some(10.);
        let _ = hosts.take_changed();
        hosts.mark_where(|h| h.width.is_some());
        let changed = hosts.take_changed();
        assert!(changed("p2") && !changed("p1"), "a change some pages read marks those alone");
    }

    #[test]
    fn a_view_that_fits_shows_only_its_chosen_child() {
        let mut tree = wheel_luau::tree::ViewTree::new();
        tree.reconcile(&wheel_luau::PaneNode::from_json(serde_json::json!({"component": "Column", "children": [
            {"component": "ViewThatFits", "children": [{"component": "Text", "text": "wide"}, {"component": "Text", "text": "narrow"}]}]})).unwrap());
        let fits_id = tree.all().find(|n| n.component == "ViewThatFits").unwrap().id.clone();
        let [wide, narrow] = [0, 1].map(|i| tree.node(&fits_id).unwrap().children[i].id.clone());
        let mut fits = HashMap::new();
        assert!(fits_shows(&tree, &fits, &narrow), "before its first layout every child counts as shown");
        fits.insert(fits_id.clone(), Fit { choice: 0, width: 100., height: 20. });
        assert!(fits_shows(&tree, &fits, &wide) && !fits_shows(&tree, &fits, &narrow), "the chosen child shows, the other does not");
        assert!(fits_shows(&tree, &fits, &fits_id), "the ViewThatFits itself shows");
        assert!(fits_shows(&tree, &fits, &format!("{wide}@child/Text0")) && !fits_shows(&tree, &fits, &format!("{narrow}@child/Text0")), "a component inside a child's property goes with that child");
    }

    #[test]
    fn a_scroll_reads_dy_before_to() {
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": 100.0, "to": "top"})), Some(ScrollTo::By(100.)));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": -3})), Some(ScrollTo::By(-3.)));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "top"})), Some(ScrollTo::Top));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "bottom"})), Some(ScrollTo::Bottom));
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"to": "middle"})), None);
        assert_eq!(ScrollTo::from_args(&serde_json::json!({"dy": "100"})), None);
        assert_eq!(ScrollTo::from_args(&serde_json::json!({})), None);
    }

    #[test]
    fn a_scroll_stays_between_the_top_and_the_bottom() {
        assert_eq!(ScrollTo::Top.target(250., 800.), 0.);
        assert_eq!(ScrollTo::Bottom.target(0., 800.), 800.);
        assert_eq!(ScrollTo::By(100.).target(0., 800.), 100.);
        assert_eq!(ScrollTo::By(100.).target(750., 800.), 800.);
        assert_eq!(ScrollTo::By(-100.).target(40., 800.), 0.);
        // A page shorter than the pane does not scroll at all.
        assert_eq!(ScrollTo::Bottom.target(0., -5.), 0.);
        assert_eq!(ScrollTo::By(30.).target(0., 0.), 0.);
    }

    #[test]
    fn scroll_metrics_come_from_the_laid_out_scroll() {
        assert_eq!(ScrollMetrics::from_layout(-120., 900., 600.), Some(ScrollMetrics { offset: 120., content: 1500., visible: 600. }));
        assert_eq!(ScrollMetrics::from_layout(0., 0., 600.), Some(ScrollMetrics { offset: 0., content: 600., visible: 600. }));
        // Not laid out yet: SwiftUI has reported nothing either.
        assert_eq!(ScrollMetrics::from_layout(0., 0., 0.), None);
        let j = ScrollMetrics { offset: 1., content: 2., visible: 3. }.json();
        assert_eq!((j["offset"].as_f64(), j["content"].as_f64(), j["visible"].as_f64()), (Some(1.), Some(2.), Some(3.)));
    }

    #[test]
    fn the_state_reply_has_every_field() {
        let mut host = PluginHost::default();
        host.pane.load(r#"return { view = function() return ui.Column{ ui.Button{ child = ui.Text("Go"), variant = "borderless" } } end }"#, Default::default(), "t.luau");
        host.lit.borrow_mut().insert("b".into());
        host.lit.borrow_mut().insert("a".into());
        assert!(host.pane.error().is_none(), "{:?}", host.pane.error());
        let reply = host_state(&host, vec![]);
        let keys: std::collections::BTreeSet<&str> = reply.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(keys, ["components", "embeds", "error", "feeds", "fills", "hover", "perf", "reloads", "restarts", "scroll", "state"].into_iter().collect());
        assert_eq!(reply["hover"], serde_json::json!({"held": null, "lit": ["a", "b"]}));
        assert!(reply["scroll"].is_null(), "an unlaid page reports no scroll: {}", reply["scroll"]);
        for k in ["update_ms", "view_ms", "reconcile_ms", "nodes", "renders", "frames", "built", "cells"] {
            assert!(reply["perf"][k].is_number(), "perf.{k}: {}", reply["perf"]);
        }
        assert!(reply["state"].is_string() && reply["components"].is_array() && reply["feeds"].is_object(), "{reply}");
    }
}
