//! What a plugin pane's page keeps beside its script: the hosts by pane, the view state SwiftUI
//! keeps in `@State`, and the actions a control's handler takes on them.
use crate::{Native, PluginClient};
use gpui::{App, Context, prelude::*, px};
use gpui_component::input::InputState;
use serde_json::{Value as Json, json};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;
use wheel_luau::pane::PluginPane;

/// The plugin panes this window runs, by pane, and which changed since their bodies were last
/// asked to draw: every mutable reach into a host marks its pane, so a cached page body
/// (`body.rs`) draws again for its own pane's changes and not for every notify of the window.
pub struct PluginHosts<N> {
    hosts: HashMap<String, PluginHost<N>>,
    changed: HashSet<String>,
    /// Something every page reads changed (the layout, an image's bytes).
    all: bool,
}

impl<N> Default for PluginHosts<N> {
    fn default() -> Self {
        Self { hosts: HashMap::new(), changed: HashSet::new(), all: false }
    }
}

impl<N> std::ops::Deref for PluginHosts<N> {
    type Target = HashMap<String, PluginHost<N>>;
    fn deref(&self) -> &Self::Target {
        &self.hosts
    }
}


impl<N> PluginHost<N> {
    /// The script has its source and ran, and every feed it reads has a value, relayed ones too:
    /// what it draws now is what it shows, until its data changes.
    pub fn settled(&self) -> bool {
        self.source_req.is_none() && self.feed_reqs.is_empty() && !self.pane.awaiting() && (self.pane.running() || self.pane.error().is_some())
    }
}

impl<N> PluginHosts<N> {
    pub fn get_mut(&mut self, pane: &str) -> Option<&mut PluginHost<N>> {
        let host = self.hosts.get_mut(pane)?;
        self.changed.insert(pane.to_owned());
        Some(host)
    }
    pub fn insert(&mut self, pane: String, host: PluginHost<N>) -> Option<PluginHost<N>> {
        self.changed.insert(pane.clone());
        self.hosts.insert(pane, host)
    }
    pub fn remove(&mut self, pane: &str) -> Option<PluginHost<N>> {
        self.changed.remove(pane);
        self.hosts.remove(pane)
    }
    /// Each host, marking each one it yields.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (&String, &mut PluginHost<N>)> {
        let changed = &mut self.changed;
        self.hosts.iter_mut().inspect(move |(pane, _)| {
            changed.insert((*pane).clone());
        })
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut PluginHost<N>> {
        self.iter_mut().map(|(_, host)| host)
    }
    /// Each host, unmarked: for the bookkeeping a frame does that changes nothing a page draws.
    pub fn values_mut_unmarked(&mut self) -> impl Iterator<Item = &mut PluginHost<N>> {
        self.hosts.values_mut()
    }
    /// `pane`'s page draws again on the next notify: something it shows changed outside its host.
    pub fn mark(&mut self, pane: &str) {
        self.changed.insert(pane.to_owned());
    }
    /// Each page whose host `reads` draws again on the next notify.
    pub fn mark_where(&mut self, reads: impl Fn(&PluginHost<N>) -> bool) {
        let marked: Vec<String> = self.hosts.iter().filter(|(_, h)| reads(h)).map(|(p, _)| p.clone()).collect();
        self.changed.extend(marked);
    }
    /// Every page draws again on the next notify.
    pub fn mark_all(&mut self) {
        self.all = true;
    }
    /// Whether `pane`'s page changed since the last `take_changed`, which forgets every mark.
    pub fn take_changed(&mut self) -> impl Fn(&str) -> bool + use<N> {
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
pub struct PluginHost<N> {
    pub pane: PluginPane,
    /// The text the person has selected on the page.
    pub select: crate::select::Selecting,
    /// The `<plugin>/<pane>` it runs and the directory of its pane's space: a pane that comes to name
    /// another, or to sit in another space, runs afresh.
    pub runs: (String, String),
    /// The `plugin_source` request in flight.
    pub source_req: Option<u64>,
    /// Each `feed_subscribe` in flight, as (feed, params).
    pub feed_reqs: HashMap<u64, (String, Json)>,
    /// Each `plugin_action` in flight, by its action's name.
    pub action_reqs: HashMap<u64, String>,
    /// Each TextField's input, by node id and the node's serial: a new node at the same id gets a
    /// new input, as Swift's draft goes with its node.
    pub fields: HashMap<String, (u64, gpui::Entity<InputState>, String)>,
    /// When a Button's copy action last ran, by node id: its label shows a checkmark for 1.5 s.
    pub copied: HashMap<String, std::time::Instant>,
    /// The List each `scrollTo` last scrolled, by node id, with the target it scrolled to.
    pub scrolled: RefCell<HashMap<String, (gpui::ScrollHandle, Option<String>)>>,
    /// The pane's own scroll when the tree does not fill it.
    pub scroll: gpui::ScrollHandle,
    /// What SwiftUI keeps in a view's own `@State`: the Modal sheets and Popovers open, each Tabs'
    /// tab, each Table's own sort (column key, ascending) and each ViewThatFits' last choice.
    pub open: HashSet<String>,
    pub tabs: HashMap<String, usize>,
    pub sorts: HashMap<String, (String, bool)>,
    /// Each DateTimeInput's selected segment and the digits typed into it.
    pub dates: HashMap<String, crate::date::DateEdit>,
    /// Each split view's part sizes along it after a divider drag, by node id, which the parts
    /// keep in proportion; and the divider press a drag moves from.
    pub splits: HashMap<String, Vec<f32>>,
    pub split_press: Option<SplitPress>,
    /// Each Table's column layout after a header drag (widths and order), by node id; the column
    /// resize in progress; and the Table whose layout changed since its `columnsAction` last ran.
    pub cols: HashMap<String, crate::controls::ColLayout>,
    pub col_press: Option<ColPress>,
    pub cols_dirty: Option<String>,
    /// Each drag or long-press gesture's press, by `<node id>#<modifier index>`.
    pub presses: RefCell<HashMap<String, crate::draw::Press>>,
    /// Each MagnifyGesture's pinch in progress, by `<node id>#<modifier index>`: the scale so far and where it began.
    pub pinches: RefCell<HashMap<String, (f32, (f32, f32))>>,
    /// Each `opacity`, `offset` or `frame` an `animation` follows, by `<node id>#<modifier index>`: the tween it draws.
    pub tweens: RefCell<HashMap<String, crate::draw::Tween>>,
    /// The row each Table's last plain or ⌘ click selected, where a shift-click's range starts.
    pub anchors: HashMap<String, String>,
    pub fits: Rc<RefCell<HashMap<String, Fit>>>,
    /// The size each `aspectRatio` view's content last measured with nothing proposed, by node id and modifier.
    pub naturals: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// The size each `onGeometryChange` view last raised, by node id and modifier, and each List's drawn size, by
    /// node id: the container a `containerRelativeFrame` inside it measures.
    pub geometries: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// Whether a control took the click now going up the page, so a tap gesture around it raises nothing.
    pub taken: std::cell::Cell<bool>,
    /// Whether a `gesture` DragGesture has taken the press now going down, so an outer one leaves it alone.
    pub claimed: std::cell::Cell<bool>,
    pub containers: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// Each Table's list scroll, by node id.
    pub tables: RefCell<HashMap<String, gpui::UniformListScrollHandle>>,
    /// Each vertical List's laid-out rows, by node id: only the rows near its viewport lay out.
    pub lists: RefCell<HashMap<String, crate::draw::LazyList>>,
    /// The width a check draws the page at instead of the pane's.
    pub width: Option<f32>,
    /// The width the page was last drawn at.
    pub drawn: std::cell::Cell<f32>,
    /// The pane's height, which a scene Canvas with `minHeight` and `reserve` sizes itself from.
    pub viewport: std::cell::Cell<f32>,
    /// Each Canvas's camera, pointer, replayed commands and reported size, by node id.
    /// Each Slider a press is dragging, by node id, with the value its thumb last took.
    pub sliding: RefCell<HashMap<String, f64>>,
    /// Each node whose `fileImporter` is open (its `presented` was true when last drawn), so a page that stays presented opens the picker once.
    pub importing: RefCell<HashSet<String>>,
    /// Each node whose `dropDestination` a dragged payload is over, by node id.
    pub targeted: RefCell<HashSet<String>>,
    /// The place in its view each `dropDestination` payload drag last reported, by node id, so a move raises `isTargeted` only when it changes.
    pub over: RefCell<HashMap<String, (f32, f32)>>,
    pub canvases: RefCell<HashMap<String, Rc<RefCell<crate::canvas::CanvasView>>>>,
    /// Each Terminal, AgentChat, WebView and Map embed's state, by node id (the platform's own), and the embed or
    /// DateTimeInput holding the keyboard while the pane has it.
    pub native: N,
    pub focused_embed: Option<String>,
    /// Whether this pane holds the window's keyboard, as of its last draw.
    pub keyboard: std::cell::Cell<bool>,
    /// The `focused` view the script last heard holds the keyboard, and each `focused` view's `value` as the
    /// script last gave it (`Client::sync_plugin_focus`).
    pub focus_heard: Option<String>,
    pub focus_given: HashMap<String, bool>,
    /// The views whose `keyboardShortcut` the last build drew: a shortcut in content not shown (a closed sheet, an
    /// unchosen tab) takes no key, as SwiftUI never sees it.
    pub shortcuts: RefCell<std::collections::BTreeSet<String>>,
    /// The keys whose press went to the page, so their release goes there too and no other.
    pub keys_down: std::collections::HashSet<String>,
    /// Where each ZStack layer over the first last drew, by node id: cut out of the native embeds under it.
    pub overlays: HashMap<String, crate::embeds::Overlay>,
    /// The nodes the last draw lit with the script's held hover, as WheelUI's `PaneHoverProbe.lit`.
    pub lit: RefCell<std::collections::BTreeSet<String>>,
    pub drew: Drew,
}

/// What GPUI has drawn of a pane since it opened here, for the `plugin` op's `perf`. GPUI
/// builds the whole page on each frame it draws the pane, so an event's cost is the frames it
/// causes and the nodes and Table cells those frames build.
#[derive(Default)]
pub struct Drew {
    pub frames: std::cell::Cell<u64>,
    pub built: std::cell::Cell<u64>,
    pub cells: std::cell::Cell<u64>,
}

/// A press on a split view's divider: the split's node id, the divider, the pointer along the
/// split, and the parts' drawn sizes and minimums then.
pub struct SplitPress {
    id: String,
    divider: usize,
    at: f32,
    sizes: Vec<f32>,
    mins: Vec<f32>,
}

/// A press on a Table column's resize handle: the table's node id, the column's key, the pointer's x and the
/// column's drawn content width then.
pub struct ColPress {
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
    /// Does the action table at this key path of this node: a `contextMenu` item.
    Activate(String, String),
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

/// A `contextMenu` modifier's items on node `id`, found at `base` of its props: each is
/// `{label, action, checked?}`, `{label, menu = {...}}` for a submenu, or `{divider = true}`.
/// An item with neither an action nor a submenu is left out.
pub fn context_entries(id: &str, list: &Json, base: &str) -> Vec<Entry> {
    let items = list.as_array().into_iter().flatten().enumerate();
    items.filter_map(|(i, m)| {
        if m.get("divider").and_then(Json::as_bool) == Some(true) {
            return Some(Entry::new(String::new(), false, Pick::Separator));
        }
        let title = m.get("label").map(wheel_luau::tree::text).filter(|t| !t.is_empty())?;
        if let Some(menu) = m.get("menu") {
            let submenu = context_entries(id, menu, &format!("{base}.{i}.menu"));
            return (!submenu.is_empty()).then(|| Entry { title, on: false, pick: Pick::Separator, submenu });
        }
        m.get("action").filter(|a| a.is_object())?;
        let on = m.get("checked").and_then(Json::as_bool) == Some(true);
        Some(Entry::new(title, on, Pick::Activate(id.to_owned(), format!("{base}.{i}.action"))))
    }).collect()
}

/// `entries`' picks depth-first, each answering item's id its place in that order.
pub fn flatten(entries: &[Entry], out: &mut Vec<Pick>) {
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

impl<N: Native> PluginHost<N> {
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
    pub fn prune_view_state(&mut self) {
        let tree = &self.pane.tree;
        self.open.retain(|id| tree.node(id).is_some());
        self.tabs.retain(|id, _| tree.node(id).is_some());
        self.sorts.retain(|id, _| tree.node(id).is_some());
        self.splits.retain(|id, _| tree.node(id).is_some());
        self.cols.retain(|id, _| tree.node(id).is_some());
        self.dates.retain(|id, _| tree.node(id).is_some_and(|n| n.component == "DateTimeInput"));
        self.anchors.retain(|id, _| tree.node(id).is_some());
        self.fits.borrow_mut().retain(|id, _| tree.node(id).is_some());
        self.naturals.borrow_mut().retain(|key, _| key.rsplit_once('#').is_some_and(|(id, _)| tree.node(id).is_some()));
        self.geometries.borrow_mut().retain(|key, _| key.rsplit_once('#').is_some_and(|(id, _)| tree.node(id).is_some()));
        // A closed sheet or popover forgets its size, so it is measured afresh when it opens.
        self.containers.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| !matches!(n.component.as_str(), "Modal" | "Popover") || self.open.contains(id) || n.bool("presented") == Some(true)));
        self.tables.borrow_mut().retain(|id, _| tree.node(id).is_some());
        self.lists.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| n.component == "List"));
        self.canvases.borrow_mut().retain(|id, _| tree.node(id).is_some_and(|n| n.component == "Canvas"));
        self.native.prune(tree);
        self.overlays = crate::embeds::overlay_layers(tree).into_iter().map(|id| {
            let o = self.overlays.remove(&id).unwrap_or_default();
            (id, o)
        }).collect();
        if self.focused_embed.as_ref().is_some_and(|id| !self.native.holds(id) && !tree.node(id).is_some_and(|n| matches!(n.component.as_str(), "DateTimeInput" | "Table") || takes_focus(n))) {
            self.focused_embed = None;
        }
    }

    pub fn table_scroll(&self, id: &str) -> gpui::UniformListScrollHandle {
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
pub fn fits_shows(tree: &wheel_luau::tree::ViewTree, fits: &HashMap<String, Fit>, id: &str) -> bool {
    fits.iter().filter(|(f, _)| inside(id, f) && id != f.as_str()).all(|(f, fit)| {
        tree.node(f).and_then(|n| n.children.get(fit.choice)).is_none_or(|chosen| inside(id, &chosen.id))
    })
}

/// Whether node `id` is node `of` or lies inside it: a child's id adds `/<name>`, a component inside a property's `@<path>`.
/// Closes every open Popover of `h`; its Modal sheets stay as they are.
pub fn close_popovers<N>(h: &mut PluginHost<N>) -> bool {
    let tree = &h.pane.tree;
    let before = h.open.len();
    h.open.retain(|id| tree.node(id).is_none_or(|n| n.component != "Popover"));
    h.open.len() != before
}

pub fn inside(id: &str, of: &str) -> bool {
    id == of || id.strip_prefix(of).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('@'))
}

/// Whether node `n` can hold the keyboard inside its pane: a TextField, which SwiftUI always lets focus, or any
/// view with `focusable = true`. A `focused` binding alone makes nothing focusable, as in SwiftUI.
pub fn takes_focus(n: &wheel_luau::tree::ViewNode) -> bool {
    n.component == "TextField" || n.modifiers().any(|m| m.get("focusable").and_then(Json::as_bool) == Some(true))
}


/// The actions a page's controls take on their host, the same on every platform.
pub trait HostActions: PluginClient {
    /// A control of plugin pane `pane` took the click going up the page: a tap gesture around it raises nothing for it.
    fn plugin_taken(&self, pane: &str) {
        if let Some(h) = self.plugins().get(pane) {
            h.taken.set(true);
        }
    }

    /// A press begins in plugin pane `pane`: no control has taken it yet.
    fn plugin_untaken(&self, pane: &str) {
        if let Some(h) = self.plugins().get(pane) {
            h.taken.set(false);
        }
    }

    /// Whether a control took the click that just went up the page of plugin pane `pane`.
    fn plugin_taken_by_control(&self, pane: &str) -> bool {
        self.plugins().get(pane).is_some_and(|h| h.taken.get())
    }

    /// A press lands on Slider `id` of pane `pane` and its thumb takes `value`: the script hears `onEditingChanged` with `editing = true`.
    fn plugin_slide_begin(&mut self, pane: &str, id: &str, value: f64, cx: &mut App) {
        let Some(host) = self.plugins().get(pane) else { return };
        if host.sliding.borrow_mut().insert(id.to_owned(), value).is_none() {
            self.plugin_raise(pane, id, "onEditingChanged", &json!({"editing": true, "value": value}), cx);
        }
    }

    /// The thumb of Slider `id` moves to `value` under a press.
    fn plugin_slide_move(&self, pane: &str, id: &str, value: f64) {
        if let Some(h) = self.plugins().get(pane) {
            if let Some(v) = h.sliding.borrow_mut().get_mut(id) {
                *v = value;
            }
        }
    }

    /// The press on Slider `id` ends: `onEditingChanged` with `editing = false` and the value the thumb stopped at, once per press.
    fn plugin_slide_end(&mut self, pane: &str, id: &str, cx: &mut App) {
        let Some(host) = self.plugins().get(pane) else { return };
        let ended = host.sliding.borrow_mut().remove(id);
        if let Some(value) = ended {
            self.plugin_raise(pane, id, "onEditingChanged", &json!({"editing": false, "value": value}), cx);
        }
    }

    /// Presses node `id` of previewed pane `pane` as its button would.
    fn plugin_press(&mut self, pane: &str, id: &str, cx: &mut App) -> bool {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return false };
        let copies = host.pane.tree.node(id).is_some_and(|n| n.props.get("action").and_then(|a| a.get("copy")).is_some_and(|c| ["text", "image"].iter().any(|k| c.get(*k).is_some_and(Json::is_string))));
        let ok = host.pane.press(id);
        if ok && copies {
            host.copied.insert(id.to_owned(), std::time::Instant::now());
        }
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Writes control `id`'s value as the control would.
    fn plugin_set(&mut self, pane: &str, id: &str, value: Json, cx: &mut App) -> bool {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return false };
        let ok = host.pane.set(id, value);
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Raises the action at `key` of node `id` with the event's fields in `context`.
    fn plugin_raise(&mut self, pane: &str, id: &str, key: &str, context: &Json, cx: &mut App) -> bool {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return false };
        let ok = host.pane.raise(id, key, context);
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Hands the size command Canvas `key` measured to the script, which draws again when it changed.
    fn plugin_canvas_size(&mut self, pane: &str, key: &str, width: f64, height: f64) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        host.pane.canvas_size(key, width, height);
        self.drain_plugin(pane);
    }

    /// Opens or closes Modal sheet or Popover `id`, which SwiftUI keeps in the view's own state.
    /// Opening a Popover closes the pane's other Popovers, as an AppKit transient popover does.
    fn plugin_toggle_open(&mut self, pane: &str, id: &str) {
        if let Some(h) = self.plugins_mut().get_mut(pane) && !h.open.remove(id) {
            if h.pane.tree.node(id).is_some_and(|n| n.component == "Popover") {
                close_popovers(h);
            }
            h.open.insert(id.to_owned());
        }
    }

    /// Closes Popover `id` if it is open: a press outside it, as an AppKit transient popover closes.
    fn plugin_close_popover(&mut self, pane: &str, id: &str) {
        if let Some(h) = self.plugins_mut().get_mut(pane) {
            h.open.remove(id);
        }
    }

    /// A press at `at` along split view `id` on its divider `divider`: the drag that follows
    /// moves from the parts' sizes as last drawn.
    fn plugin_split_press(&mut self, pane: &str, id: &str, divider: usize, at: f32) {
        let Some(host) = self.plugins().get(pane) else { return };
        let Some(n) = host.pane.tree.node(id) else { return };
        let across = n.component == "HSplitView";
        let parts: Vec<_> = n.parts().into_iter().filter_map(|k| host.pane.tree.node(k)).collect();
        let mins = parts.iter().map(|k| crate::controls::split_min(k, across)).collect();
        let controls = self.controls().borrow();
        let drawn = |k: usize| controls.iter().rev().find(|c| c.agent == pane && c.id == format!("{id}#part{k}")).map(|c| f32::from(if across { c.bounds.size.width } else { c.bounds.size.height }));
        let Some(sizes) = (0..parts.len()).map(drawn).collect::<Option<Vec<f32>>>() else { return };
        drop(controls);
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        host.split_press = Some(SplitPress { id: id.to_owned(), divider, at, sizes, mins });
    }

    /// The pointer at `at` along split view `id` while its divider `divider` is dragged.
    fn plugin_split_move(&mut self, pane: &str, id: &str, divider: usize, at: f32) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        let Some(p) = host.split_press.as_ref().filter(|p| p.id == id && p.divider == divider) else { return };
        let sizes = crate::controls::split_drag(&p.sizes, divider, at - p.at, &p.mins);
        host.splits.insert(id.to_owned(), sizes);
    }

    /// A press at `at` on the resize handle of Table `id`'s column `key`: the drag that follows moves from the
    /// column's content width as last drawn.
    fn plugin_col_press(&mut self, pane: &str, id: &str, key: &str, at: f32) {
        let controls = self.controls().borrow();
        let drawn = controls.iter().rev().find(|c| c.agent == pane && c.id == format!("{id}#col:{key}")).map(|c| f32::from(c.bounds.size.width));
        drop(controls);
        let (Some(host), Some(w)) = (self.plugins_mut().get_mut(pane), drawn) else { return };
        host.col_press = Some(ColPress { id: id.to_owned(), key: key.to_owned(), at, width: w - 2. * crate::controls::CELL_PAD });
    }

    /// The pointer at `at` while Table `id`'s column `key` is resized.
    fn plugin_col_move(&mut self, pane: &str, id: &str, key: &str, at: f32) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        let Some(p) = host.col_press.as_ref().filter(|p| p.id == id && p.key == key) else { return };
        let width = (p.width + at - p.at).max(crate::controls::COL_MIN);
        let layout = crate::controls::layout_of(host, id);
        host.cols.insert(id.to_owned(), layout.sized(key, width));
        host.cols_dirty = Some(id.to_owned());
    }

    /// Column `key` of Table `id` dropped on column `onto`, `shown` being the columns as drawn: the order the
    /// Table now draws.
    fn plugin_col_drop(&mut self, pane: &str, id: &str, key: &str, onto: &str, shown: &[String], cx: &mut App) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        let layout = crate::controls::layout_of(host, id);
        host.cols.insert(id.to_owned(), layout.moved(shown, key, onto));
        host.cols_dirty = Some(id.to_owned());
        self.plugin_cols_done(pane, cx);
    }

    /// The end of a column drag: the page's `columnsAction` hears the layout when it changed.
    fn plugin_cols_done(&mut self, pane: &str, cx: &mut App) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
        host.col_press = None;
        let Some(id) = host.cols_dirty.take() else { return };
        let Some(n) = host.pane.tree.node(&id) else { return };
        let action = n.action("columnsAction");
        if action.is_empty() {
            return;
        }
        let context = crate::controls::layout_of(host, &id).json();
        self.plugin_raise(pane, &id, "columnsAction", &context, cx);
    }

    /// A header click on Table `id`'s column `key`: the page sorts when it has a `sortAction`,
    /// else the view does; the same column again flips the order.
    fn plugin_table_sort(&mut self, pane: &str, id: &str, key: &str, cx: &mut App) {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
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
    fn plugin_table_click(&mut self, pane: &str, id: &str, row: &str, clicks: usize, toggle: bool, range: bool, cx: &mut App) {
        if self.plugins().get(pane).is_some_and(|h| h.pane.tree.node(id).is_some()) {
            self.focus_pane(&crate::embeds::embed_key(pane, id));
        }
        let Some(host) = self.plugins().get(pane) else { return };
        let Some(n) = host.pane.tree.node(id) else { return };
        if n.action("selectAction").is_empty() || clicks >= 2 {
            if !row.is_empty() {
                self.plugin_raise(pane, id, n.action("rowAction"), &serde_json::json!({"id": row}), cx);
            }
            return;
        }
        let anchor = host.anchors.get(id).cloned();
        let mut ids: Vec<String> = n.props.get("selected").and_then(Json::as_array).into_iter().flatten().filter_map(Json::as_str).map(str::to_owned).collect();
        let order: Vec<String> = crate::controls::table_lines(&host.pane.tree, n, if n.action("sortAction").is_empty() { host.sorts.get(id) } else { None })
            .into_iter().filter_map(|l| match l { crate::controls::Line::Row(r) => host.pane.tree.node(&r).map(|r| r.row_id.clone()), _ => None }).collect();
        if row.is_empty() {
            ids.clear();
        } else if let (true, Some(a), Some(b)) = (range, anchor.as_ref().and_then(|a| order.iter().position(|r| r == a)), order.iter().position(|r| r == row)) {
            ids = order[a.min(b)..=a.max(b)].to_vec();
        } else if toggle {
            match ids.iter().position(|i| i == row) { Some(i) => { ids.remove(i); } None => ids.push(row.to_owned()) }
        } else {
            ids = vec![row.to_owned()];
        }
        if !row.is_empty() && !range && let Some(h) = self.plugins_mut().get_mut(pane) {
            h.anchors.insert(id.to_owned(), row.to_owned());
        }
        let Some(n) = self.plugins().get(pane).and_then(|h| h.pane.tree.node(id)) else { return };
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
    fn sync_plugin_focus(&mut self, pane: &str, cx: &mut App) {
        let keyboard = self.keyboard_pane() == Some(pane);
        let Some(host) = self.plugins_mut().get_mut(pane) else { return };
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
            let Some(i) = self.plugins().get(pane).and_then(|h| h.pane.tree.node(&id)).and_then(focused_entry).filter(|(_, f)| f.contains_key("action")).map(|(i, _)| i) else { continue };
            self.plugin_raise(pane, &id, &format!("modifiers.{i}.focused.action"), &serde_json::json!({"focused": on}), cx);
        }
    }

    /// False leaves the key to the rest.
    fn plugin_table_key(&mut self, pane: &str, id: &str, k: &gpui::Keystroke, cx: &mut App) -> bool {
        if k.modifiers.platform || k.modifiers.control || k.modifiers.alt || k.modifiers.shift {
            return false;
        }
        let Some(host) = self.plugins().get(pane) else { return false };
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
                let first = crate::controls::table_lines(&host.pane.tree, n, if n.action("sortAction").is_empty() { host.sorts.get(id) } else { None })
                    .into_iter().find_map(|l| match l { crate::controls::Line::Row(r) => host.pane.tree.node(&r).map(|r| r.row_id.clone()).filter(|r| selected.contains(&r.as_str())), _ => None });
                let Some(row) = first else { return false };
                self.plugin_raise(pane, id, "rowAction", &serde_json::json!({"id": row}), cx);
                true
            }
            _ => false,
        }
    }

    /// Row `ix` of the lazy List `id` in pane `pane`, built as its list lays it out.
    fn plugin_list_row(&mut self, pane: &str, id: &str, ix: usize, cx: &mut Context<Self>) -> gpui::AnyElement {
        let Some(host) = self.plugins().get(pane) else { return gpui::div().into_any_element() };
        let width = host.drawn.get();
        let d = crate::draw::Draw::new(self, pane, host, width);
        d.list_row(id, ix, cx)
    }

    /// Lines `range` of Table `id` in pane `pane`, for its list.
    fn plugin_table_rows(&mut self, pane: &str, id: &str, range: Range<usize>, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(host) = self.plugins().get(pane) else { return vec![] };
        let Some(n) = host.pane.tree.node(id) else { return vec![] };
        let width = host.drawn.get();
        let d = crate::draw::Draw::new(self, pane, host, width);
        d.table_rows(n, range, cx)
    }

    /// Opens node `id`'s menu from its `contextMenu` modifier, the `i`th; false when it offers nothing.
    fn plugin_context_menu(&mut self, pane: &str, id: &str, i: usize, cx: &mut Context<Self>) -> bool {
        let Some(n) = self.plugins().get(pane).and_then(|h| h.pane.tree.node(id)) else { return false };
        let Some(list) = n.modifiers().nth(i).and_then(|m| m.get("contextMenu")) else { return false };
        let items = context_entries(id, list, &format!("modifiers.{i}.contextMenu"));
        if items.is_empty() {
            return false;
        }
        self.plugin_open_menu(pane, items, cx);
        true
    }

    /// Does the action at `key` of node `id`, as picking that menu item does.
    fn plugin_activate(&mut self, pane: &str, id: &str, key: &str, cx: &mut App) -> bool {
        let Some(host) = self.plugins_mut().get_mut(pane) else { return false };
        let ok = host.pane.press_at(id, key);
        self.drain_plugin(pane);
        self.flush_plugin_copies(cx);
        ok
    }

    /// Row `row`'s context menu in Table `table`: each `menu` item raises its own `action` on the row.
    fn plugin_row_menu(&mut self, pane: &str, _table: &str, row: &str, cx: &mut Context<Self>) -> bool {
        let Some(r) = self.plugins().get(pane).and_then(|h| h.pane.tree.node(row)) else { return false };
        let items: Vec<Entry> = r.props.get("menu").and_then(Json::as_array).into_iter().flatten().enumerate()
            .map(|(i, m)| Entry::new(m.get("label").map(wheel_luau::tree::text).unwrap_or_default(), false, Pick::Raise(row.to_owned(), format!("menu.{i}.action"), m.get("context").cloned().unwrap_or(Json::Object(Default::default()))))).collect();
        if items.is_empty() {
            return false;
        }
        self.plugin_open_menu(pane, items, cx);
        true
    }

    /// Runs `pick`, an item picked from pane `pane`'s menu.
    fn plugin_pick(&mut self, pane: &str, pick: Pick, cx: &mut App) {
        match pick {
            Pick::Press(id) => { self.plugin_press(pane, &id, cx); }
            Pick::Set(id, v) => { self.plugin_set(pane, &id, v, cx); }
            Pick::Raise(id, key, fields) => { self.plugin_raise(pane, &id, &key, &fields, cx); }
            Pick::Activate(id, key) => { self.plugin_activate(pane, &id, &key, cx); }
            Pick::Separator => {}
        }
    }
}

impl<C: PluginClient> HostActions for C {}
