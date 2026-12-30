//! The window's content: a header with the sessions and the shown session's spaces (ADR-0014),
//! the shown space's split tree drawn as
//! panes and draggable dividers, and the real Ghostty and WKWebView views on the first
//! terminal, web and browser pane. An agent pane draws its transcript, an empty pane offers
//! what it can become; only a kind this build does not know is drawn as unimplemented.
mod accounts;
mod alone;
pub use alone::{Drawer, draw_alone, drop_alone_feeds, feed_alone, inspect, unshown_size};
mod card_rows;
mod body;
pub(crate) use wheel_plugin_view::{scoped, timing};
pub use card_rows::PAGE_H as CARD_PAGE_H;
mod closing;
mod commands;
mod composer;
use composer::{ComposerKey, ComposerKeys};
mod mention;
#[cfg(test)]
mod composer_tests;
#[cfg(test)]
mod sidebar_tests;
mod charts;
mod chat_lines;
mod conversations;
mod debug;
mod diagrams;
mod earlier;
mod fields;
mod files;
mod holes;
pub mod float;
mod images;
mod focus_ring;
mod links;
mod little;
mod menu;
mod menubar;
mod link_chip;
mod link_menu;
mod open_file;
mod messages;
mod metrics;
pub use menubar::{MenuBar, Popover, focused_client, menu_bar, reopen, start as start_menu_bar};
pub use little::{MIN_SIZE as LITTLE_MIN_SIZE, SIZE as LITTLE_SIZE};
mod pane_feed;
mod pane_image;
mod rem;
mod pane_info;
mod pairing_copy;
mod panes;
pub use panes::focus_target;
pub use pairing_copy::{copied as copied_pairing_code, ensure as ensure_pairing_copy};
pub use sidebar::pane_window_closed;
mod perms;
mod local_store;
mod plugin;
pub use wheel_plugin_view::{COMPONENTS as PLUGIN_COMPONENTS, MODIFIERS as PLUGIN_MODIFIERS};
pub use wheel_plugin_view::HostActions;
use wheel_plugin_view::{DateActions, DrawActions, KeyActions};
mod plugin_embeds;
mod modes;
mod picker;
mod shortcuts;
mod procs;
mod voice;
mod restart;
mod running;
mod status_line;
mod settings;
pub mod server;
mod sidebar;
mod sound;
mod cached;
pub(crate) mod sidebar_view;
mod redraw;
mod switcher;
mod title;
mod toasts;
mod tray;
pub mod terminal;
mod windows;
mod zoom;
pub use windows::{NameEdit, NameTarget};
pub use commands::{Confirmation, Pending};
pub use title::{BOTTOM, MenuRow, Symbols, TitleMenu, symbol};
pub use debug::Answer as DebugAnswer;
pub use settings::{SettingsEdit, SettingsReqs};
use crate::{browser::{self, CHROME, Press}, command_palette::CommandPalette, daemon::{Endpoint, Event}, focus::Focus, footer, header::{self, Hit}, keymap::Keymap, layout::*, markdown::{self, Block, Text}, native::{Answer, BrowserEvent, BrowserState, Frame, Native}, pane_picker, popped::{Card, CardDrag, GRIP, Layer}, status, transcript::{Kind, Transcript}};
use gpui::{rems, Anchor, App, Bounds, ClipboardItem, Context, FocusHandle, FollowMode, FontStyle, FontWeight, HighlightStyle, KeyDownEvent, ListAlignment, ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollHandle, StyledText, UnderlineStyle, Window, anchored, canvas, deferred, div, list, prelude::*, px, rgb, rgba};
use wheel_proto::{PluginInfo, TitleButtonInfo, AgentInfo, ArtifactInfo, ClientMsg, NewPaneKind, PaneStatus, RecentDir, ServerMsg};
use gpui_component::{Root, input::{Input, InputEvent, InputState}};
use std::{cell::RefCell, collections::{BTreeMap, HashMap, HashSet}, ops::Range, rc::Rc};

/// A zone's lines as read: the printed lines, dark or not, the terminal look, and the runs.
type ZoneCached = (Vec<String>, bool, wheel_gpui_core::terminal::Look, Vec<Vec<footer::ZoneRun>>);

/// The footer items that fit, in order, and whether the "…" stands for the rest.
/// A card slot's bounds and the clip it had when its view was placed.
type CardPlace = (Bounds<Pixels>, Bounds<Pixels>);
/// What a pane press holds: its pane, its label, the press point and the offset into the pane.
type PanePress = (String, String, f32, f32, (f32, f32));

thread_local! {
    /// The pinned pages every window of the app holds.
    static PINS: std::cell::RefCell<wheel_gpui_core::pins::Holders> = Default::default();
}

/// A client window: GPUI's `Root` (gpui-component's inputs read it) wrapping a `Client`. It
/// updates the client as a `WindowHandle<Client>` would.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClientWindow(gpui::WindowHandle<Root>);

impl ClientWindow {
    /// Open a window whose root is `Root` over `client`.
    pub fn open(cx: &mut App, options: gpui::WindowOptions, client: impl FnOnce(&mut Window, &mut App) -> gpui::Entity<Client>) -> anyhow::Result<Self> {
        let handle = cx.open_window(options, |window, cx| {
            let client = client(window, cx);
            Client::observe_bodies(&client, cx);
            let shell = cx.new(|cx| {
                cx.on_release(|shell: &mut Shell, cx| shell.closed(cx)).detach();
                Shell { shown: client, others: vec![] }
            });
            cx.new(|cx| Root::new(shell, window, cx))
        })?;
        Ok(Self(handle))
    }
    /// The window `any` is, when it is a client window.
    pub fn from_any(any: gpui::AnyWindowHandle, cx: &App) -> Option<Self> {
        let handle = any.downcast::<Root>()?;
        handle.read(cx).ok()?.view().clone().downcast::<Shell>().ok()?;
        Some(Self(handle))
    }
    fn shell(root: &Root) -> gpui::Entity<Shell> {
        root.view().clone().downcast::<Shell>().unwrap_or_else(|_| unreachable!("a client window's root wraps a Shell"))
    }
    /// The client of the window whose root is `window`'s, if it is a client window.
    pub fn client_of(window: &Window, cx: &App) -> Option<gpui::Entity<Client>> {
        window.root::<Root>().flatten().and_then(|root| root.read(cx).view().clone().downcast::<Shell>().ok()).map(|shell| shell.read(cx).shown.clone())
    }
    pub fn update<C: gpui::AppContext, R>(&self, cx: &mut C, f: impl FnOnce(&mut Client, &mut Window, &mut Context<Client>) -> R) -> anyhow::Result<R> {
        self.0.update(cx, |root, window, cx| {
            let client = Self::shell(root).read(cx).shown.clone();
            client.update(cx, |client, cx| f(client, window, cx))
        })
    }
    /// Run `f` on `client`, one of this window's clients, with the window.
    pub fn with_client<C: gpui::AppContext, R>(&self, cx: &mut C, client: &gpui::Entity<Client>, f: impl FnOnce(&mut Client, &mut Window, &mut Context<Client>) -> R) -> anyhow::Result<R> {
        self.0.update(cx, |_, window, cx| client.update(cx, |client, cx| f(client, window, cx)))
    }
    pub fn window_id(&self) -> gpui::WindowId {
        self.0.window_id()
    }
    pub fn read<'a>(&self, cx: &'a App) -> anyhow::Result<&'a Client> {
        Ok(Self::shell(self.0.read(cx)?).read(cx).shown.read(cx))
    }
    /// The client this window shows.
    pub fn shown(&self, cx: &App) -> anyhow::Result<gpui::Entity<Client>> {
        Ok(Self::shell(self.0.read(cx)?).read(cx).shown.clone())
    }
    /// The clients of the wheelds this window has loaded and does not show.
    pub fn others(&self, cx: &App) -> Vec<gpui::Entity<Client>> {
        self.0.read(cx).map(|root| Self::shell(root).read(cx).others.clone()).unwrap_or_default()
    }
    /// The client this window holds of `server`'s wheeld, shown or not.
    pub fn loaded(&self, cx: &App, server: &str) -> Option<gpui::Entity<Client>> {
        self.shown(cx).ok().into_iter().chain(self.others(cx)).find(|c| c.read(cx).server() == server)
    }
    /// Keep `client`, parked, beside the one shown.
    pub fn hold<C: gpui::AppContext>(&self, cx: &mut C, client: gpui::Entity<Client>) -> anyhow::Result<()> {
        self.0.update(cx, |root, _, cx| Self::shell(root).update(cx, |shell, _| shell.others.push(client)))
    }
    /// Show the held client of `server` in place of the one shown, which is parked as it is.
    pub fn show<C: gpui::AppContext>(&self, cx: &mut C, server: &str) -> anyhow::Result<()> {
        self.0.update(cx, |root, window, cx| {
            let shell = Self::shell(root);
            let Some(at) = shell.read(cx).others.iter().position(|c| c.read(cx).server() == server) else { return };
            let to = shell.read(cx).others[at].clone();
            let from = shell.read(cx).shown.clone();
            let state = from.update(cx, |client, cx| client.park(cx));
            to.update(cx, |client, cx| client.unpark(state, window, cx));
            shell.update(cx, |shell, cx| {
                shell.others[at] = from;
                shell.shown = to;
                cx.notify();
            });
        })
    }
}

/// What a window holds: the client it shows, and one for each other wheeld it has shown, kept
/// whole and fed by its connection so showing it again loads nothing.
pub struct Shell {
    shown: gpui::Entity<Client>,
    others: Vec<gpui::Entity<Client>>,
}

impl Shell {
    /// The window is gone; its clients are released with this and shut themselves down.
    fn closed(&mut self, cx: &mut App) {
        let window = self.shown.read(cx).window_id().to_owned();
        float::release(&window);
        pane_window_closed(&window, cx);
        crate::refresh_windows(cx);
    }
}

impl Render for Shell {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        self.shown.clone()
    }
}

/// What belongs to the window and not to a wheeld: it moves to whichever client the window shows.
pub struct WindowState {
    /// The window's name (Rename Window, `wheel window rename`); none shows the space's name.
    pub window_name: Option<String>,
    /// The spaces sidebar is shown (SpacesSidebar.swift); the spaces row of chips stands in when it is not.
    pub sidebar_open: bool,
    /// The hosts folded in the sidebar, by `Endpoint::server` key.
    pub sidebar_collapsed: std::collections::BTreeSet<String>,
    /// How far the sidebar's list is scrolled up, in points.
    pub sidebar_scroll: f32,
    /// The sidebar's width, set by dragging its right edge.
    pub sidebar_width: f32,
    /// The sidebar's filter, while its field is open.
    pub sidebar_filter: Option<sidebar::SidebarFilter>,
    /// The window is full screen (read each frame).
    pub fullscreen: bool,
    /// What the body draws: one of `header::MODES`' ids (`WindowMode`).
    pub mode: String,
    /// The title row's pin: the window floats over every other.
    pub pinned: bool,
    /// A little window: one space's grid under a strip, owned by the main window holding it or none.
    pub little: bool,
    viewport: (f32, f32),
    /// The title last given the window, for Mission Control and the Window menu.
    title_set: String,
    /// A session menu item to run once the window reaches that session's host: host, session, item.
    after_switch: Option<(String, String, String)>,
}

impl Default for WindowState {
    fn default() -> Self {
        Self { window_name: None, sidebar_open: false, sidebar_collapsed: Default::default(), sidebar_scroll: 0., sidebar_width: crate::sidebar::WIDTH, sidebar_filter: None, fullscreen: false, mode: "spaces".into(), pinned: false, little: false, viewport: (1200., 720.), title_set: String::new(), after_switch: None }
    }
}

impl From<ClientWindow> for gpui::AnyWindowHandle {
    fn from(w: ClientWindow) -> Self {
        w.0.into()
    }
}

/// A pane's title line (D-Main).
pub const TITLE: f32 = crate::racks::desktop::PANE_TITLE_LINE;
/// How a window whose wheeld dropped draws its last state.
pub const DOWN_OPACITY: f32 = 0.5;
/// The corner radii of the sidebar's ••• menu, the folder picker's card and a popped card.
pub(super) const MORE_MENU_RADIUS: f32 = 8.;
pub(super) const PICKER_RADIUS: f32 = 6.;
const CARD_RADIUS: f32 = 6.;

fn radii_of(holes: &[[f64; 4]], rounded: &[(Rect, f64)]) -> Vec<f64> {
    let at = |r: &Rect| [f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)];
    holes.iter().map(|h| rounded.iter().find(|(r, _)| at(r) == *h).map_or(0., |(_, radius)| *radius)).collect()
}

/// Where a native view was last put: its rect, whether it was hidden, and the holes cut in it.
type Placement = ([f64; 4], bool, Vec<[f64; 4]>, f64);
/// The title row's height; the grid starts under it and ends over the bottom row (`BOTTOM`).
pub const HEADER: f32 = header::HEIGHT;

pub struct Client {
    pub win: WindowState,
    /// The window holds this client and shows another: it draws nothing, reports no view and
    /// leaves the keyboard alone.
    parked: bool,
    /// The wheeld a switch is waiting on before the window shows it.
    switching_to: Option<String>,
    /// How many times a new connection reset what this client held, and how many agent attaches
    /// it sent (`/state`'s `loaded_servers`).
    resets: u32,
    attaches: u32,
    native: Rc<Native>,
    /// The test mode the window was opened in; a window this one opens is opened the same way.
    hidden: bool,
    /// The key last pressed in this window with no key-up since: the same key pressed again is
    /// an auto-repeat, which GPUI's keystroke interceptor does not flag (`composer_key`).
    pub(crate) key_down: Option<gpui::Keystroke>,
    /// Names this window to wheeld in `view` reports (ADR-0022).
    window_id: String,
    sessions: Vec<Session>,
    /// The session shown: kept across layouts by id.
    session_id: Option<String>,
    /// The last (session, space, pane) reported to wheeld.
    reported: Option<(Option<String>, Option<String>, Option<String>)>,
    /// The space the keyboard last followed, and the pane each space last had it on: a switch
    /// to another space takes the keyboard off the hidden one's pane (`follow_space_focus`).
    focused_space: Option<String>,
    space_focus: HashMap<String, String>,
    out: crate::daemon::Outbox,
    endpoint: Endpoint,
    /// The task feeding this window its subscription's events (`crate::pump`); a new one drops it.
    pump: Option<gpui::Task<()>>,
    term_pump: Option<gpui::Task<()>>,
    pub spaces: Spaces,
    /// The space shown: kept across layouts by id.
    space_id: Option<String>,
    /// Ratios being dragged, until the daemon confirms them in its next layout.
    overrides: HashMap<String, f64>,
    /// The pane each space shows alone (AppModel.zoomedPanes), the grid's running animation, where
    /// the shown grid's panes were drawn last (where the next animation starts), and whether the
    /// pane host holds the terminals' resizes (`Client::resizes_wanted`).
    zoomed: HashMap<String, String>,
    /// A restored window's zoomed pane, until the first layout (zoom.rs).
    pending_zoom: Option<String>,
    motion: Option<crate::motion::Motion>,
    /// The fraction of its length every grid motion stands at, set by the hidden check to read a
    /// frame mid-way whatever the machine's load; None runs motions on the wall clock.
    pub motion_hold: Option<f32>,
    grid_drawn: HashMap<String, Rect>,
    ring: focus_ring::FocusRing,
    /// Every pane the last frame drew, in any layer, and the size each pane last had when drawn
    /// (what `wheel pane shot` of a pane no window draws now is drawn at).
    drawn_now: HashSet<String>,
    last_sizes: HashMap<String, (f32, f32)>,
    /// The pane this client draws alone in a window nobody sees (`alone.rs`); such a client reports
    /// nothing to wheeld and sizes nothing.
    solo: Option<alone::Solo>,
    pub terms: terminal::Terms,
    /// The system's Reduce Motion, as the pane host reports it: a zoom keeps the other panes in
    /// place and fades them instead of sliding them out (SpaceGrid's `reduceMotion`).
    reduce_motion: bool,
    /// The pane a zoom just put back under Reduce Motion: the others fade in while the grid moves.
    unzoomed: Option<String>,
    /// The running motion is a zoom's or an unzoom's, so its progress is the fade's: a layout
    /// motion that starts meanwhile leaves the covered panes faded out.
    zoom_fade: bool,
    drag: Option<(String, bool, Rect)>,
    /// Where this client left each popped card, and the card being moved or resized.
    popped_frames: Rc<RefCell<crate::popped::Frames>>,
    card_drag: Option<CardDrag>,
    /// Where the tray chip sits (shared by every window), the space whose tray list is open, and a press on the chip.
    tray_store: Rc<RefCell<crate::tray::Store>>,
    /// Each notice's frame as last drawn and its corner radius, cut out of every native view.
    pub(super) toast_frames: Rc<RefCell<Vec<(Rect, f64)>>>,
    popovers: Rc<RefCell<holes::Drawn>>,
    /// The popped cards' frames as the last frame placed the native views.
    card_frames: Vec<Rect>,
    /// Each notice on its way in, out or over, how wide each pill drew, and a hidden window's clock.
    toast_motion: crate::toast_motion::Stack,
    toast_widths: Rc<RefCell<HashMap<String, f32>>>,
    toast_clock: Option<gpui::Task<()>>,
    /// Where every pane's header puts each control, shared by every window.
    header_layout: Rc<RefCell<crate::pane_header::Store>>,
    tray_open: Option<String>,
    tray_drag: Option<crate::tray::Drag>,
    /// The `pane_set_site` a tray row sent: its answer closes the list, a refusal leaves it open.
    tray_move: Option<u64>,
    /// Panes drawn by the native views in the space shown, in layout order.
    pub native_panes: Vec<String>,
    /// Set until a daemon's layout arrives, at the start and after a reconnect: the spaces then name no pane,
    /// and the plugin panes kept across a reconnect are not ended for it.
    awaiting_layout: bool,
    /// Every pane that has a native view, with its kind, and where it was last placed.
    opened: HashMap<String, String>,
    /// The host was asked to start the web content process, in a frame that then made no view.
    web_warmed: bool,
    placed: HashMap<String, Placement>,
    /// Where each plugin page this frame draws lies, as `placed` holds a native
    /// view's: the page's embed slots are placed and hidden with it. A page not drawn has no entry.
    pages: HashMap<String, Placement>,
    /// The conversation of every agent pane seen, by agent name, and the agents attached to on
    /// this connection.
    pub transcripts: HashMap<String, Transcript>,
    /// Each agent's transcript column, a list that lays out only the rows in view.
    columns: HashMap<String, Column>,
    /// The texts of every transcript row drawn since it last changed, by (agent, row), block by
    /// block: a copy reads the selection from here, rows scrolled out of view included.
    row_texts: RefCell<HashMap<String, BTreeMap<usize, Vec<String>>>>,
    /// Frames this client has rendered.
    pub frames: u64,
    /// `follow_focus` is watching this client.
    follows_focus: bool,
    attached: HashSet<String>,
    /// The pane with the keyboard, and what has been typed to each agent and not yet sent.
    pub focus: Focus,
    drafts: HashMap<ComposerKey, String>,
    /// The pane each agent's composer state is filed under.
    keys: ComposerKeys,
    /// Each composer's command list: its highlight and whether Esc shut it.
    pickers: HashMap<ComposerKey, crate::composer::Picker>,
    /// What each `@` chip in a draft stands for, by its tag (`pane_mention`).
    pane_chips: crate::pane_mention::Chips,
    /// The link each link tag in a draft stands for, and its page's title (`link_chips`).
    link_chips: crate::link_chips::LinkChips,
    /// Each link asked for its title and icon; the icon once it arrives.
    link_icons: HashMap<String, Option<std::sync::Arc<gpui::RenderImage>>>,
    /// The files each agent's composer holds for its next message.
    attachments: HashMap<ComposerKey, crate::composer::Tray>,
    /// Files dragged from outside the window and held over an agent's composer: the agent and
    /// the paths, attached when they are released there.
    file_drag: Option<(String, Vec<std::path::PathBuf>)>,
    /// Messages taken back to edit, by (agent, turn): their text goes to the draft on `retract`.
    editing: HashMap<(String, u64), String>,
    /// Queued turns asked to run now and not yet started, by (agent, turn).
    sending_now: HashSet<(String, u64)>,
    /// Requests about agents' messages waiting for wheeld's answer, by request id.
    agent_reqs: HashMap<u64, composer::AgentReq>,
    /// The Conversations popover, the switches waiting and their requests.
    pub conversations: crate::conversations::Conversations,
    conversations_scroll: ScrollHandle,
    /// The Pane info popover, while one is open.
    pub pane_info: Option<pane_info::PaneInfo>,
    /// Copy Pane Image: the renders asked of the pane host, what came back, and when the notice goes.
    pane_images: pane_image::PaneImages,
    pane_feeds: pane_feed::PaneFeeds,
    /// The bookmarks wheeld last listed for each browser or empty pane, and the requests waiting for a list.
    bookmarks: HashMap<String, Vec<wheel_proto::BookmarkInfo>>,
    bookmark_reqs: HashMap<u64, String>,
    /// The folder each empty pane's bookmarks were last asked for, and when.
    bookmarks_asked: HashMap<String, (String, std::time::Instant)>,
    /// wheeld's last refusal of a request about an agent's messages, shown under its composer.
    composer_errors: HashMap<ComposerKey, String>,
    /// Spoken turns wheeld has not answered yet: request, then agent and words.
    spoken_reqs: HashMap<u64, (String, String)>,
    /// Spoken words wheeld did not take, by agent, kept on the voice bar to send again.
    unsent: HashMap<ComposerKey, String>,
    /// Each agent's composer text input, made when its composer is first drawn. `drafts` stays
    /// the model every other piece reads; an edit in the input copies into it.
    inputs: HashMap<ComposerKey, gpui::Entity<InputState>>,
    /// Each open one-line field (`fields`).
    fields: HashMap<fields::FieldId, fields::Field>,
    /// Agents whose draft changed by the client (a picked command, a restored message, a send)
    /// and whose input has not taken the new text yet.
    stale_inputs: HashSet<ComposerKey>,
    /// GPUI delivers keys only to a focused element: the root holds this for good, while the
    /// keyboard itself moves between the window's views by AppKit's first responder.
    handle: FocusHandle,
    /// What the connection to wheeld is doing, shown at the right of the header.
    pub link: Link,
    /// Every transcript text drawn in the last frame, in reading order, with its layout: the
    /// selection maps a pointer position to a text and a byte offset through these.
    drawn: Rc<crate::view::scoped::Scoped<Drawn>>,
    /// The last frame's blocks drawn without text, scoped as `drawn` is.
    pictures: Rc<crate::view::scoped::Scoped<wheel_views::chat::Picture>>,
    /// The transcript text selected with the pointer, if any.
    pub selection: Option<Selection>,
    /// The plugin page whose text was last selected.
    text_pane: Option<String>,
    /// Pointer positions the next frame turns into the selection's ends, with the agent pressed in.
    pending_down: Option<(String, Point<Pixels>)>,
    pending_move: Option<Point<Pixels>>,
    pending_up: bool,
    /// The transcripts' links: settings, file probes, the click waiting for a frame.
    pub links: links::LinkState,
    /// The `chat.*` text settings as resolved for each space (`None`: the machine's).
    pub chat_types: HashMap<Option<String>, ChatType>,
    /// This machine's `interface.font.*`, put on the theme by `apply_interface_type`.
    pub interface_type: Option<InterfaceType>,
    /// The `chat.tools.*`, `chat.work.*`, `chat.thinking` and `chat.edits.*` values as resolved for
    /// each space (`None`: the machine's), by key; `wheel_chat` reads them.
    pub chat_layouts: HashMap<Option<String>, HashMap<String, String>>,
    /// Per agent, which work lines, tool calls, thoughts and edits cards the person opened
    /// (`chat_lines::key_*`).
    pub chat_open: HashMap<String, HashSet<String>>,
    /// Each reply row's blocks with their links, made again only when its text or what its links show changed.
    parsed: Parsed,
    /// Syntax colours by (language, code), kept across frames while a block streams in.
    highlights: Highlights,
    wraps: wheel_views::chat::Wraps,
    /// The replies' inline images: what wheeld answered and what each reply drew.
    images: images::ImageState,
    files: files::FilesState,
    /// The replies' Mermaid diagrams, drawn once per source.
    diagrams: diagrams::Diagrams,
    /// The replies' charts, parsed once per source.
    charts: charts::Charts,
    /// The ranks `status.dots` lists: the statuses that draw a dot. Every rank until the daemon says.
    pub status_dots: HashSet<&'static str>,
    /// The spaces whose settings this client has asked wheeld for.
    settings_asked: HashSet<String>,
    /// `strip.artifact` per space (None: this machine's): the plugin pane that fills the bottom row.
    pub strip_artifacts: HashMap<Option<String>, String>,
    /// `chat.footer.artifact` per space (None: this machine's): the plugin pane that fills the line under an agent's composer.
    pub footer_artifacts: HashMap<Option<String>, String>,
    /// `chat.footer.items` per space (`None`: the machine's), the items the footer draws and their order.
    pub footer_items: HashMap<Option<String>, String>,
    /// The placeholder, hint and snippets around an agent's composer, resolved per space.
    pub composer_looks: HashMap<Option<String>, crate::composer::Look>,
    /// The placeholder each agent's composer input was last given.
    composer_placeholders: HashMap<ComposerKey, String>,
    /// The dictate chord while it is held (`composer::TalkHold`).
    talk_hold: crate::composer::TalkHold,
    /// The agents wheeld lists, for the home each harness keeps its login in.
    pub agents: Vec<AgentInfo>,
    /// The panes whose context meter reads the raw figures rather than the percent.
    raw_context: HashSet<String>,
    /// The menu open in an agent's composer row: (agent, config option id, or `composer::PLUS_MENU` for the +).
    menu: Option<(String, String)>,
    /// The row of the open config menu the arrow keys are on.
    menu_at: usize,
    /// Each agent's zone lines (keyed by agent and whether it is the header) as last read through
    /// the terminal emulator, with the lines, appearance and look they were read for.
    zone_cache: RefCell<HashMap<(String, bool), ZoneCached>>,
    /// Where the footer's controls were drawn in the last frame, so a check can press them.
    controls: Rc<crate::view::scoped::Scoped<Control>>,
    /// The artifact card slots painted in the frame being drawn, the bounds and clip each had when
    /// their views were last placed, each open card view's placement, and the panes cards name
    /// (`card_rows`).
    card_slots: Rc<crate::view::scoped::Scoped<card_rows::CardSlot>>,
    card_last: Rc<RefCell<HashMap<String, CardPlace>>>,
    /// Each agent pane's body, drawn as a cached view of its own.
    bodies: body::Bodies,
    /// The sidebar's cached view, made on its first frame.
    sidebar_view: Option<sidebar_view::Sidebar>,
    /// The view a change that reaches few chats redraws the window through (`redraw`), made on the first frame.
    frame_view: Option<gpui::Entity<redraw::Frame>>,
    /// The timer that moves the clocks of the running tasks on screen.
    task_clock: Option<gpui::Task<()>>,
    /// In a hidden window, the timer that draws the grid motion's next frame.
    motion_clock: Option<gpui::Task<()>>,
    /// The agents list's rows in motion (`agent_motion`), and whether the last frame left any moving.
    agents_motion: RefCell<wheel_gpui_core::agent_motion::AgentsMotion>,
    agents_moving: std::cell::Cell<bool>,
    /// The agents list animates only in place (a shimmer, a fade): it asks for ambient frames.
    agents_ambient: std::cell::Cell<bool>,
    agents_clock: Option<gpui::Task<()>>,
    /// Each agent card's pill words as last drawn and when they last changed, for the fade-in.
    note_fades: RefCell<HashMap<String, (std::time::Instant, String)>>,
    /// What `POST /metrics` records while a check asks.
    metrics: Rc<RefCell<metrics::Metrics>>,
    card_views: HashMap<String, card_rows::CardPlacement>,
    card_panes: HashSet<String>,
    /// The agent pane each artifact card's page was opened in, by page id.
    card_holders: HashMap<String, String>,
    /// The artifact cards whose link was clicked open, by page id: each shows its page under the link.
    card_open: HashSet<String>,
    /// The pane host's overlay is the open footer menu's rect (`sync_sidebar_overlay`).
    footer_overlay: bool,
    /// The last presses the window's listeners took, in order, for a failing check to read.
    pub presses: Vec<String>,
    /// The pane picker of each empty pane, by pane id.
    pane_pickers: HashMap<String, pane_picker::Picker>,
    /// Each space's artifacts as `artifact_ls` last listed them, for its empty panes' pickers.
    artifacts: HashMap<String, Vec<ArtifactInfo>>,
    /// The `artifact_ls` requests out for the pickers, by request id: the space each lists.
    artifact_reqs: HashMap<u64, String>,
    /// wheeld's refusal of the last `artifact_ls` for a space, verbatim, until one succeeds.
    artifact_errors: HashMap<String, String>,
    /// The next request id for a reply this window tells apart (`artifact_ls`, `pane_browser_open`).
    next_req: u64,
    /// Each browser pane's chrome state, as the pane host last emitted it.
    browsers: HashMap<String, BrowserState>,
    /// The plugin panes whose script this client runs and draws (`plugin.rs`),
    /// each made when its space is first shown and kept until its pane goes.
    plugins: plugin::PluginHosts,
    /// The native slots previewed pages' WebView and Map embeds show in, by `<host>#<node>`: what each
    /// shows and where it was last put (`plugin_embeds.rs`).
    embed_slots: HashMap<String, (wheel_gpui_core::native::Embedded, Option<Placement>)>,
    /// Text a previewed pane's Button copied, put on the pasteboard by the next draw or press.
    plugin_copied: Vec<plugin::Copied>,
    /// Urls of files a previewed pane's `reveal` action asked to show in Finder, taken by the next frame.
    plugin_revealed: Vec<String>,
    /// The `wheel.servers` value its readers here were last given.
    servers_served: Option<serde_json::Value>,
    /// The context menus and pop-up menus previewed plugin panes open, and what each item does.
    plugin_menu: plugin::Menus,
    settings_menu: settings::SettingsMenu,
    /// The colour panel and share picker previewed panes' ColorPickers and ShareLinks open.
    plugin_panels: plugin::Panels,
    /// `wheel pane observe|click|type|set|scroll` asks of plugin panes, run by `run_plugin_inspects` where the window has a context: (request id, pane, op, arg).
    plugin_inspects: Vec<(u64, String, String, Option<String>)>,
    /// The texts each agent's built-in footer drew last, and the built-in usage strip as drawn, for `/state`.
    footer_drawn: HashMap<String, Vec<serde_json::Value>>,
    strip_drawn: Option<serde_json::Value>,
    /// The plugin packages each space can use, as `plugin_ls` last listed them, for the empty pane's buttons.
    plugin_packages: HashMap<String, Vec<PluginInfo>>,
    /// `plugin_ls` requests waiting for an answer (request id to the space asked about), and when each space was last asked.
    plugin_reqs: HashMap<u64, String>,
    plugins_asked: HashMap<String, std::time::Instant>,
    /// An ask the throttle held back: how long until the window ends (taken by the host, which sets a timer), and whether that timer is pending.
    plugins_due: Option<std::time::Duration>,
    plugins_timer: bool,
    /// The address field being edited: the pane and the draft.
    address_edit: Option<(String, String)>,
    /// `pane_browser_open` requests waiting for wheeld to read typed text: (pane, the text).
    open_reqs: HashMap<u64, (String, String)>,
    /// The plugin actions an item's press asked for, so a refusal is shown.
    item_actions: HashMap<u64, String>,
    /// Which chord runs which action: the built-in keys with the `keybind` setting applied.
    pub keymap: Keymap,
    keybind: String,
    /// The command palette over the window (⌘K), if open.
    pub command_palette: Option<CommandPalette>,
    palette_scroll: gpui::ScrollHandle,
    recent_dirs: Vec<RecentDir>,
    palette_artifacts: Vec<ArtifactInfo>,
    /// The empty pane whose folder the open folder picker is choosing; the next folder picked is its folder, not a new space's.
    folder_target: Option<String>,
    /// The pane the folder picker draws in this frame and its card's rect (`place_picker_card`).
    picker_card: Option<(String, Rect, Rect)>,
    palette_reqs: commands::PaletteReqs,
    /// The shortcut sheet (⌘/) is over the window.
    pub shortcuts_open: bool,
    /// A destructive step waiting on a yes.
    pub confirmation: Option<Confirmation>,
    /// A close waiting on wheeld's answer about what it would stop.
    pub(super) asking: Option<closing::Asking>,
    /// The chords the pane host hands the GPUI view the keyboard for, as last sent.
    routed: Vec<String>,
    /// The last actions run or refused, in order, for a failing check to read.
    pub actions_log: Vec<String>,
    /// Close Window ran: the next render removes the window.
    close_window_requested: bool,
    /// The Settings window (⌘,) is over the window, and what it shows.
    pub settings_open: bool,
    /// A settings pane is on screen and what it draws has been asked for.
    settings_pane_asked: Option<Option<String>>,
    settings_window: Option<gpui::WindowHandle<Root>>,
    settings_present: bool,
    settings_query: String,
    settings_confirmation: Option<commands::Confirmation>,
    pub settings: crate::settings::Model,
    settings_reqs: SettingsReqs,
    /// Every saved preset, as `preset` last listed them, and the name being typed for a new one.
    presets: Vec<wheel_proto::PresetInfo>,
    preset_name: String,
    preset_refusal: Option<String>,
    /// The Settings window's 5 s `status` loop is running.
    settings_status_poll: bool,
    /// What the keyboard types into while the Settings window is open.
    pub settings_edit: Option<SettingsEdit>,
    /// Each slider a settings page draws: its state, and the value of the file it was made from.
    settings_sliders: HashMap<crate::settings::Field, (gpui::Entity<gpui_component::slider::SliderState>, gpui::Subscription, f32)>,
    /// The Settings page's scroll, which the debug server's `/settings?action=scroll` moves.
    settings_scroll: ScrollHandle,
    settings_pane_scroll: ScrollHandle,
    /// What the bundled `wheel install` printed, from the thread that ran it, until the next render reads it.
    command_line_result: std::sync::Arc<std::sync::Mutex<Option<(i32, String)>>>,
    /// macOS logged a change to the folder access of the server that started at this time (unix
    /// ms), while it reports a folder denied: a running server keeps the access it started with, so
    /// only a restart applies it. A server started since then has the change already.
    grant_since_start: Option<u64>,
    /// When the last look in the system log ended (unix ms), and its answer (the server start it
    /// looked from, whether it found a change) from the thread that ran it until a render reads it.
    grant_looked_at: Option<u64>,
    grant_look: std::sync::Arc<std::sync::Mutex<Option<(u64, bool)>>>,
    /// The QR modules last drawn for a pairing payload.
    qr_cache: Option<(String, Vec<String>)>,
    /// A file the Settings window opens for editing at the next render, which has the app to open it with.
    pending_open: Option<String>,
    /// When the armed redraw timer fires (unix ms): the Settings window's countdown or running command, the pairing window's times.
    redraw_due: Option<u64>,
    /// This window's server's restart as of the last frame.
    restart: crate::restart::Restart,
    /// Each agent's running tasks beyond the footer: open rows, the full view, the output read.
    pub(crate) running: crate::running::Running,
    /// The notices posted to this window (`notify` toasts, agents' notices), oldest first.
    pub posted: Vec<crate::toasts::Toast>,
    /// What the notice stack is built from besides the posted ones.
    pub toast_sources: crate::toasts::Sources,
    /// The `[[title.button]]` entries wheeld merged for each space (ADR-0037), and the spaces asked.
    pub title_buttons: HashMap<String, Vec<TitleButtonInfo>>,
    /// Each space's plugin views by space id (`views_changed`, ADR-0064).
    pub views: HashMap<String, Vec<wheel_proto::ViewInfo>>,
    /// The views pinned to the title row, shared by every window (ADR-0064).
    view_pins: Rc<RefCell<crate::view_pins::Store>>,
    /// The person's shortcut tiles of the empty pane, one for every window.
    shortcuts: Rc<RefCell<wheel_gpui_core::prefs::Store<pane_picker::Shortcuts>>>,
    /// The text of the open shortcut slot's filter (`SettingsEdit::Shortcut`).
    shortcut_query: String,
    /// Each view's badge feed this connection reads, by the view's address: the feed, and its last value.
    pub(super) view_badges: HashMap<String, (String, Option<serde_json::Value>)>,
    /// The address of the view this frame draws over the grid area: its embeds are placed and attached as a drawn plugin pane's are.
    view_drawn: Option<String>,
    title_asked: HashSet<String>,
    /// What each space's `[strip] command` last printed, by space id; a space not here
    /// draws the built-in usage strip.
    pub strips: HashMap<String, wheel_proto::StripText>,
    /// The shown strip line as last read through the terminal emulator, with the line,
    /// appearance and look it was read for.
    strip_cache: RefCell<Option<ZoneCached>>,
    /// The menu open under a title-row button.
    pub title_menu: Option<TitleMenu>,
    /// The session switcher's filter and selection while it is the open menu.
    pub switcher: switcher::State,
    /// The Usage window is over the grid; a Refresh All is on its way.
    pub usage_open: bool,
    usage_refreshing: bool,
    /// A `session_new` this window sent from its session menu, and the session to show once listed.
    session_show_req: Option<u64>,
    session_to_show: Option<String>,
    /// SF Symbols the pane host drew, by name, size and colour; None for a name the system lacks.
    symbols: Symbols,
    /// Program marks the pane tiles drew, by glyph and size.
    tiles: title::Tiles,
    /// The layout ops this window sent and wheeld has not answered; a refusal of one is the layout-error notice.
    layout_reqs: HashSet<u64>,
    /// Toast command buttons waiting for wheeld's answer, by request id.
    toast_runs: HashMap<u64, toasts::ToastRun>,
    /// The permission requests waiting, from `status` and `perm_requested`.
    pub perms: Vec<wheel_proto::PermInfo>,
    /// Each MCP server's logo by its path on wheeld, `None` while fetching or when it has none,
    /// and the width the last MCP card drew at.
    mcp_logos: std::cell::RefCell<std::collections::HashMap<String, Option<std::sync::Arc<gpui::Image>>>>,
    mcp_width: std::cell::Cell<f32>,
    /// The pairing window and the copied code.
    pub pairing: crate::pairing::Pairing,
    /// The spaces and panes the last crash named, held out until opened anyway.
    pub quarantine: crate::crash_guard::Quarantine,
    /// The executable's stamp when this process started, and when it was last compared with the disk.
    launch_stamp: Option<u64>,
    client_checked_at: Option<std::time::Instant>,
    /// What the notices, the pairing window and the client check did, for a check to read.
    pub toast_log: Vec<String>,
    /// What the app log last said about each agent whose empty transcript was drawn, so a draw that changes nothing logs nothing.
    pub blank_logged: HashMap<String, String>,
    /// The person opened the notices past `toasts::LIMIT` from the pill on top of the stack.
    pub toasts_all: bool,
    /// The process card and the lists behind it.
    pub procs: crate::procs::Procs,
    /// Each agent's earlier conversations, drawn dimmed above its transcript (`view/earlier.rs`).
    pub earlier: HashMap<String, crate::earlier::Earlier>,
    /// The agent and conversation each `agent_conversation_history` sent reads.
    pub history_reqs: HashMap<u64, (String, String)>,
    /// What the connected wheeld offers (its ops and levels), from its last `status`; None before
    /// it answered. A feature that sends an op asks `server_has` first (ADR-0050).
    pub server_offer: Option<wheel_proto::Offer>,
    /// The source line last logged, so one connection logs it once.
    server_source_logged: Option<String>,
    /// When the connected wheeld started (unix ms), from its `status` uptime.
    pub server_started: Option<u64>,
    /// Set while the sidebar's edge is held.
    sidebar_resizing: bool,
    /// The narrow sidebar's ••• menu is open.
    pub sidebar_more: bool,
    /// The sidebar's symbols are in the cache.
    sidebar_warm: bool,
    /// A space held by its row, and the press that may become one: (space, x, y).
    pub space_drag: Option<crate::sidebar::SpaceDrag>,
    /// The windows and the popover as this window's space drag measured them when it started.
    space_drag_world: Option<sidebar::DragWorld>,
    /// The drag every window draws changed here: the other windows redraw.
    space_hover_changed: bool,
    space_press: Option<(String, f32, f32)>,
    /// A press on a session's divider, which may become a session drag, and the drag: the host, the session and the slot it would take among that host's.
    session_press: Option<(String, String, f32, f32)>,
    session_drag: Option<(String, String, Option<usize>)>,
    /// A pane held by its header, and the press that may become one: (pane, label, x, y, grab).
    pub pane_drag: Option<crate::sidebar::PaneDrag>,
    pub pane_out: sidebar::PaneOut,
    pane_press: Option<PanePress>,
    /// A space's name being edited in its row.
    pub rename: Option<crate::sidebar::Rename>,
    /// A space's context menu: the space and where it was opened.
    pub space_menu: Option<(String, f32, f32)>,
    /// The open pane menu: its pane, where it opened, and the header level it offers what was dropped at.
    pub pane_menu: Option<(String, f32, f32, u8)>,
    /// The submenu shown beside the open space or pane menu: its row's id.
    pub menu_sub: Option<String>,
    /// The message menu a right-click on a message opened.
    message_menu: Option<messages::MessageMenu>,
    link_menu: Option<link_menu::LinkMenu>,
    /// What the app's speech last said it was doing (`crate::speech`): dictation and voice audio.
    speech: voice::SpeechState,
    /// Voice mode, open over one agent pane of this window (`view/voice.rs`).
    voice: Option<crate::voice::Session>,
    /// A space or pane to show once this window's layout lists it (a focus request that came
    /// before the layout, a split's new pane): (space, pane, since when in unix ms).
    pending_focus: Option<(Option<String>, Option<String>, u64)>,
    /// The header splits sent whose new pane gets the focus once made (AppModel.split's
    /// `showing: .pane`).
    split_reqs: HashSet<u64>,
    /// The splits Duplicate asked for, by request id, with what each new pane is given.
    duplicates: HashMap<u64, panes::Duplicate>,
    /// The row under the pointer and since when (unix ms); the preview shown; when the pointer left a row.
    hover: Option<(String, u64)>,
    pub preview: Option<String>,
    preview_leave: Option<u64>,
    /// The `session_new` sent for Move to New Session, and the space to move into it.
    space_for_new_session: Option<(u64, String)>,
    /// A name field being edited: this window's in the title row, or a session's in its card.
    pub name_edit: Option<NameEdit>,
    /// A space `wheel window space-move` put in this window's session, shown once the layout holds it, and when (unix ms).
    pending_show: Option<(String, u64)>,
    /// A pane a chip named on another wheeld: given the keyboard once that wheeld shows its space.
    pending_pane: Option<String>,
}

pub use wheel_plugin_view::{Control, recorded};

/// Reply blocks by (agent, row id), with the text, link generation, streaming and composer ticks they were made with.
type Parsed = RefCell<HashMap<(String, usize), (String, (u64, u64), bool, Rc<Vec<Block>>, String)>>;
/// Syntax colours by (language, code); none for a language `syntect` does not know.
pub use wheel_views::chat::{Drawn, Highlights, Pos, Selection};

/// What an event from the connection changed.
pub enum Took {
    /// The spaces and their panes.
    Layout,
    /// The programs in front of terminals, which no pane body draws.
    Programs,
    /// This agent's conversation, and nothing else.
    Agent(String),
    Other,
}

/// The state of the connection to wheeld.
#[derive(Clone, Debug, PartialEq)]
pub enum Link {
    Connecting,
    Up,
    Down(String),
    Incompatible { server: u32, client: u32 },
}
impl Link {
    pub fn banner(&self) -> String {
        match self {
            Link::Up => String::new(),
            Link::Connecting => "connecting to wheeld".into(),
            Link::Down(why) if why == crate::daemon::PAIR_AGAIN => why.clone(),
            Link::Down(_) => "wheeld is not reachable, reconnecting".into(),
            Link::Incompatible { server, client } => wheel_proto::Mismatch { server: *server, client: *client }.headline().into(),
        }
    }
}

impl Client {
    #[allow(clippy::too_many_arguments)]
    pub fn new(native: Rc<Native>, hidden: bool, window_id: String, out: crate::daemon::Outbox, endpoint: Endpoint, prefer_session: Option<String>, prefer_space: Option<String>, handle: FocusHandle) -> Self {
        let toast_sources = crate::toasts::Sources { server_restart_available: server::with(|s| s.control.available()).unwrap_or(false), ..Default::default() };
        let popped_frames = crate::popped::Frames::shared((!hidden).then(|| crate::popped::Frames::default_file(&endpoint.ws)));
        Self {
            win: WindowState::default(), parked: false, switching_to: None, resets: 0, attaches: 0, native, hidden, window_id, sessions: vec![], session_id: prefer_session, reported: None, focused_space: None, space_focus: HashMap::new(), out, endpoint, spaces: Spaces::default(), space_id: prefer_space, overrides: HashMap::new(), zoomed: HashMap::new(), pending_zoom: None, motion: None, motion_hold: None, grid_drawn: HashMap::new(), ring: Default::default(), drawn_now: HashSet::new(), last_sizes: HashMap::new(), solo: None, terms: Default::default(), reduce_motion: false, unzoomed: None, zoom_fade: false, drag: None,
            popped_frames, card_drag: None, toast_frames: Rc::default(), popovers: Rc::default(), card_frames: vec![], toast_motion: crate::toast_motion::Stack::new(crate::motion::duration().as_millis() as u64), toast_widths: Rc::default(), toast_clock: None, tray_store: crate::tray::Store::shared((!hidden).then(crate::tray::Store::default_file)), header_layout: crate::pane_header::Store::shared((!hidden).then(crate::pane_header::Store::default_file)), tray_open: None, tray_drag: None, tray_move: None,
            native_panes: vec![], awaiting_layout: true, opened: HashMap::new(), web_warmed: false, placed: HashMap::new(), pages: HashMap::new(), transcripts: HashMap::new(), columns: HashMap::new(), row_texts: RefCell::default(), frames: 0, follows_focus: false, attached: HashSet::new(), focus: Focus::default(), key_down: None, drafts: HashMap::new(), keys: Default::default(), pickers: HashMap::new(), pane_chips: Default::default(), link_chips: Default::default(), link_icons: HashMap::new(), attachments: HashMap::new(), file_drag: None, editing: HashMap::new(), sending_now: HashSet::new(), agent_reqs: HashMap::new(), composer_errors: HashMap::new(), spoken_reqs: HashMap::new(), unsent: HashMap::new(), inputs: HashMap::new(), fields: HashMap::new(), stale_inputs: HashSet::new(), handle, link: Link::Connecting,
            drawn: Rc::default(), pictures: Rc::default(), selection: None, text_pane: None, pending_down: None, pending_move: None, pending_up: false, links: links::LinkState::default(), chat_types: HashMap::default(), interface_type: None, chat_layouts: HashMap::default(), chat_open: HashMap::default(), highlights: RefCell::default(), wraps: Default::default(), images: images::ImageState::default(), files: files::FilesState::default(), diagrams: diagrams::Diagrams::default(), charts: charts::Charts::default(), parsed: RefCell::default(),
            status_dots: status::all_ranks(), settings_asked: HashSet::new(), strip_artifacts: HashMap::new(), footer_artifacts: HashMap::new(), footer_items: HashMap::new(), composer_looks: HashMap::new(), composer_placeholders: HashMap::new(), talk_hold: Default::default(), agents: vec![], raw_context: HashSet::new(), menu: None, menu_at: 0, zone_cache: RefCell::default(), controls: Rc::default(), card_slots: Rc::default(), bodies: body::Bodies::default(), sidebar_view: None, frame_view: None, task_clock: None, motion_clock: None, agents_motion: RefCell::default(), agents_moving: Default::default(), agents_ambient: Default::default(), agents_clock: None, note_fades: RefCell::default(), metrics: Rc::default(), card_last: Rc::default(), card_views: HashMap::new(), card_panes: HashSet::new(), card_holders: HashMap::new(), card_open: HashSet::new(), footer_overlay: false, presses: vec![], pane_pickers: HashMap::new(), artifacts: HashMap::new(), artifact_reqs: HashMap::new(), artifact_errors: HashMap::new(), next_req: 100_000,
            browsers: HashMap::new(), plugins: Default::default(), embed_slots: HashMap::new(), plugin_copied: vec![], plugin_revealed: vec![], servers_served: None, plugin_menu: Default::default(), settings_menu: Default::default(), plugin_panels: Default::default(), plugin_inspects: vec![], footer_drawn: HashMap::new(), strip_drawn: None, plugin_packages: HashMap::new(), plugin_reqs: HashMap::new(), plugins_asked: HashMap::new(), plugins_due: None, plugins_timer: false, address_edit: None, open_reqs: HashMap::new(), item_actions: HashMap::new(),
            keymap: Keymap::default(), keybind: String::new(), command_palette: None, palette_scroll: gpui::ScrollHandle::new(), recent_dirs: vec![], palette_artifacts: vec![], folder_target: None, picker_card: None, palette_reqs: commands::PaletteReqs::default(),
            shortcuts_open: false, confirmation: None, asking: None, routed: vec![], actions_log: vec![], close_window_requested: false,
            settings_open: false, settings_pane_asked: None, settings_window: None, settings_present: false, settings_query: String::new(), settings_confirmation: None, settings: crate::settings::Model::default(), settings_reqs: SettingsReqs::default(), presets: vec![], preset_name: String::new(), preset_refusal: None, settings_status_poll: false, settings_edit: None, settings_sliders: HashMap::new(), settings_scroll: ScrollHandle::new(), settings_pane_scroll: ScrollHandle::new(), command_line_result: std::sync::Arc::default(), grant_since_start: None, grant_looked_at: None, grant_look: std::sync::Arc::default(), qr_cache: None, pending_open: None, redraw_due: None, restart: Default::default(), running: Default::default(),
            posted: vec![], toast_sources, title_buttons: HashMap::new(), views: HashMap::new(), view_pins: crate::view_pins::Store::shared((!hidden).then(crate::view_pins::Store::default_file)), shortcuts: wheel_gpui_core::prefs::Store::shared((!hidden).then(wheel_gpui_core::prefs::Store::<pane_picker::Shortcuts>::default_file)), shortcut_query: String::new(), view_badges: HashMap::new(), view_drawn: None, title_asked: HashSet::new(), strips: HashMap::new(), strip_cache: RefCell::default(), title_menu: None, switcher: switcher::State::default(), usage_open: false, usage_refreshing: false,
            session_show_req: None, session_to_show: None, symbols: RefCell::default(), tiles: RefCell::default(), layout_reqs: HashSet::new(), toast_runs: HashMap::new(), perms: vec![], mcp_logos: Default::default(), mcp_width: Default::default(), pairing: crate::pairing::Pairing::default(),
            quarantine: crate::crash_guard::launch_quarantine(), launch_stamp: Self::executable_stamp(), client_checked_at: None, toast_log: vec![], blank_logged: HashMap::new(), toasts_all: false, procs: crate::procs::Procs::default(), earlier: HashMap::new(), history_reqs: HashMap::new(),
            server_offer: None, server_source_logged: None, server_started: None,
            sidebar_resizing: false, sidebar_more: false, sidebar_warm: false, space_drag: None, space_drag_world: None, space_hover_changed: false, space_press: None, session_press: None, session_drag: None, pane_drag: None, pane_out: Default::default(), pane_press: None, rename: None, space_menu: None, pane_menu: None, menu_sub: None, message_menu: None, link_menu: None, speech: Default::default(), voice: None, conversations: Default::default(), conversations_scroll: ScrollHandle::new(), pane_info: None, pane_images: Default::default(), pane_feeds: Default::default(), bookmarks: HashMap::new(), bookmark_reqs: HashMap::new(), bookmarks_asked: HashMap::new(), pending_focus: None, split_reqs: HashSet::new(), duplicates: HashMap::new(), hover: None, preview: None, preview_leave: None, space_for_new_session: None,
            name_edit: None, pending_show: None, pending_pane: None, pump: None, term_pump: None,
        }
    }
    /// Put the app's own font on gpui-component's theme, which every window's root draws from.
    pub(crate) fn apply_interface_type(&self, cx: &mut gpui::App) {
        // Only this Mac's own wheeld says how the app looks: a connection that has heard nothing leaves it.
        let Some(look) = &self.interface_type else { return };
        let (family, size) = (look.family, px(look.rem()));
        let theme = gpui_component::Theme::global_mut(cx);
        if theme.font_size != size || theme.font_family != family {
            theme.font_size = size;
            theme.font_family = family.into();
            cx.refresh_windows();
        }
    }

    /// Take one thing the connection reported.
    pub fn on_event(&mut self, event: Event) -> Took {
        let took = self.take_event(event);
        self.sync_voice_working();
        took
    }

    fn take_event(&mut self, event: Event) -> Took {
        if let Event::Message(message) = &event && self.on_settings_poll(message.as_ref()) {
            return Took::Other;
        }
        match event {
            Event::Message(message) => match crate::layout::parse_layout(&message) {
                Some(layout) => {
                    if let ServerMsg::Status { agents, perms, uptime_secs, strips, .. } = message.as_ref() {
                        self.strips = strips.iter().map(|s| (s.space.clone(), s.clone())).collect();
                        let offer = message.offer();
                        self.offer_feeds(offer.as_ref().is_some_and(|o| o.has("feed_offer")));
                        let new_offer = self.server_offer != offer;
                        if new_offer && let Some(offer) = &offer {
                            self.log(format!("server protocol {}, level {}; lacks {:?}", offer.protocol, offer.compat, offer.lacks()));
                        }
                        self.server_offer = offer;
                        // A watch lives on one connection, and this is the first status on a new one.
                        if let Some(space) = self.procs.open.clone().filter(|_| new_offer) {
                            self.watch_procs(Some(&space));
                        }
                        self.server_started = Some(settings::now_ms().saturating_sub(uptime_secs * 1000));
                        self.agents = agents.clone();
                        self.perms = perms.clone();
                        self.rebuild_keymap();
                        self.on_settings_status(message.as_ref());
                        self.note_server_source();
                        self.voice_link_up();
                    }
                    // A `status` reply carries every status; a `spaces` broadcast carries none.
                    let fresh = matches!(message.as_ref(), ServerMsg::Status { .. });
                    let programs = self.apply(layout, !fresh);
                    // A page reads the layout only through its pane embeds; a `status` reply also carries
                    // wheeld's offer, which any page reads. Another agent's broadcast redraws no other page.
                    if fresh {
                        self.plugins.mark_all();
                    } else {
                        self.plugins.mark_where(|h| h.pane.tree.all().any(|n| plugin_embeds::is_pane_embed(&n.component)));
                    }
                    self.prune_plugins();
                    // A wheeld that carries the lists in `status` needs no asking; an older one is asked.
                    if let ServerMsg::Status { views, .. } = message.as_ref() {
                        self.take_status_views(views);
                    }
                    let carried = match message.as_ref() {
                        ServerMsg::Status { title_buttons, .. } if !title_buttons.is_empty() => {
                            self.title_buttons = title_buttons.clone().into_iter().collect();
                            self.title_asked = title_buttons.keys().cloned().collect();
                            true
                        }
                        _ => false,
                    };
                    self.ask_title_buttons(fresh && !carried);
                    self.ask_plugins(true);
                    self.show_made_session();
                    self.run_after_switch();
                    if fresh {
                        // The strip needs a reading: ask for one unless the last is recent (askUsage(dueOnly: true)).
                        self.refresh_usage(true);
                    }
                    if programs { Took::Programs } else { Took::Layout }
                }
                None => {
                    if self.on_conversations_message(message.as_ref()) || self.on_earlier_message(message.as_ref()) || self.on_pane_info_message(message.as_ref()) || self.on_sidebar_reply(message.as_ref()) || self.on_pane_reply(message.as_ref()) || self.on_close_reply(message.as_ref()) || self.on_title_message(message.as_ref()) || self.on_settings_reply(message.as_ref()) || self.on_palette_reply(message.as_ref()) || self.on_toast_message(message.as_ref()) || self.on_procs_message(message.as_ref()) || self.on_plugin_message(message.as_ref()) || self.on_running_message(message.as_ref()) || self.on_files_message(message.as_ref()) || self.on_feed_message(message.as_ref()) {
                        return Took::Other;
                    }
                    match message.as_ref() {
                        ServerMsg::StatusChanged { space, pane, status, space_status } => {
                            self.spaces.apply_status(space, pane.as_deref(), status.clone(), space_status.clone());
                            return Took::Other;
                        }
                        // `pane_reload`: a web pane's page opens again, a browser reloads its page, a plugin pane runs its script from the top.
                        ServerMsg::PaneReload { .. } if self.parked => return Took::Other,
                        ServerMsg::PaneReload { pane, .. } => {
                            self.reload_shown(pane);
                            return Took::Other;
                        }
                        ServerMsg::FileChanged { path, cwd, resolved, found } => {
                            self.on_file_changed(cwd.as_deref().unwrap_or_default(), path, resolved, *found);
                            return Took::Other;
                        }
                        ServerMsg::FilePeek { req, path, found, watched, .. } => {
                            self.on_file_probe(*req, path, *found, *watched);
                            return Took::Other;
                        }
                        ServerMsg::Plugins { req, plugins } => {
                            if let Some(space) = self.plugin_reqs.remove(req) {
                                self.plugin_packages.insert(space, plugins.clone());
                            }
                            return Took::Other;
                        }
                        ServerMsg::Artifacts { req, artifacts, .. } => {
                            if let Some(space) = self.artifact_reqs.remove(req) {
                                self.artifact_errors.remove(&space);
                                self.artifacts.insert(space, artifacts.clone());
                            }
                            return Took::Other;
                        }
                        ServerMsg::Error { req: Some(req), message, .. } => {
                            self.on_lease_refused(*req, message);
                            self.on_agent_answer(*req, Some(message));
                            self.running_refused(*req, message);
                            if let Some(action) = self.item_actions.remove(req) {
                                let text = format!("{action} failed: {message}");
                                self.post(crate::toasts::Toast::posted(format!("item:{action}"), crate::toasts::Level::Error, text, None));
                            }
                            // A failed `plugin_ls` leaves the space unasked, so the next layout change asks again.
                            if let Some(space) = self.plugin_reqs.remove(req) {
                                self.plugins_asked.remove(&space);
                            }
                            if let Some(space) = self.artifact_reqs.remove(req) {
                                self.plugins_asked.remove(&space);
                                self.artifact_errors.insert(space, message.clone());
                            }
                            // wheeld read typed text as no page: the field shows why.
                            if let Some((pane, text)) = self.open_reqs.remove(req) {
                                self.native.browser(&pane, "refused", serde_json::json!({"text": text, "message": message}));
                            }
                            return Took::Other;
                        }
                        // wheeld read typed text as a page: the pane goes there, even when it is already on it.
                        ServerMsg::Opened { req, pane, url } => {
                            if self.open_reqs.remove(req).is_some() {
                                self.native.browser(pane, "opened", serde_json::json!({"url": url}));
                            }
                            return Took::Other;
                        }
                        // A parked client shows no pane and draws no frame: wheeld hears so at once.
                        ServerMsg::RenderPane { id, .. } if self.parked => {
                            self.send(&ClientMsg::RenderRefused { id: *id, message: "not shown".into() });
                            return Took::Other;
                        }
                        // `wheel pane shot`: GPUI's own drawing of a pane this window draws now, or a page
                        // view's render. A pane it does not draw is refused, and when no window draws it
                        // the connection hands it to one window to draw alone (`alone.rs`).
                        ServerMsg::RenderPane { id, pane, full } => {
                            self.open_waiting_view(pane);
                            let drawn = self.drawn_now.contains(pane);
                            let opened = self.opened.contains_key(pane);
                            if drawn && self.terms.panes.contains_key(pane) {
                                // GPUI draws a terminal: its rectangle is cut from the window's next frame.
                                self.pane_images.render_for_wheeld(*id, pane);
                            } else if drawn && (self.plugins.contains_key(pane) || self.files.has(pane)) {
                                // A plugin page or a Files pane is cut from the next frame too, its embeds' native views drawn in.
                                self.pane_images.render_plugin(Some(*id), pane);
                            } else if *full || (opened && !drawn) {
                                // A page view draws its page, on screen or hidden behind another space.
                                if !(opened && self.native.render(*id, pane, *full)) {
                                    self.send(&ClientMsg::RenderRefused { id: *id, message: "not shown".into() });
                                }
                            } else if !(drawn && self.render_opened_for_wheeld(*id, pane)) {
                                self.send(&ClientMsg::RenderRefused { id: *id, message: "not shown".into() });
                            }
                            return Took::Other;
                        }
                        ServerMsg::Settings { req, settings, space } => {
                            // A space's terminals draw from its `terminal.*` settings.
                            if let Some(space) = space {
                                self.set_term_look(space, wheel_gpui_core::terminal::Look::from_settings(settings));
                            }
                            // A broadcast changes what every other space falls back to (a machine-wide
                            // write is resolved for none): ask for each again (`refreshAppearances`).
                            if req.is_none() {
                                self.refresh_settings(space.as_deref());
                            }
                            let mut home_changed = false;
                            for s in settings {
                                match s.key.as_str() {
                                    // Machine-wide, whichever space the list was resolved for.
                                    "status.dots" => self.status_dots = status::listed(&s.value),
                                    "uploads.file_limit" => {
                                        if let (Some(host), Ok(mb)) = (self.settings.host.as_mut(), s.value.parse()) {
                                            host.upload_limit_mb = mb;
                                        }
                                    }
                                    "chat.footer.artifact" => {
                                        self.footer_artifacts.insert(space.clone(), s.value.clone());
                                    }
                                    "chat.footer.items" => {
                                        self.footer_items.insert(space.clone(), s.value.clone());
                                    }
                                    "strip.artifact" => {
                                        self.strip_artifacts.insert(space.clone(), s.value.clone());
                                    }
                                    key if key.starts_with("chat.composer.") || key == "chat.snippets" => {
                                        self.composer_looks.entry(space.clone()).or_default().apply(key, &s.value);
                                    }
                                    // Machine-wide: the keys follow Ghostty's one setting.
                                    "keybind" if space.is_none() => self.set_keybind(&s.value),
                                    key if key.starts_with("chat.links.") || key.starts_with("links.") => self.link_setting(space.as_deref(), key, &s.value),
                                    key if chat_lines::is_layout_key(key) => {
                                        self.chat_layouts.entry(space.clone()).or_default().insert(key.to_owned(), s.value.clone());
                                    }
                                    key if key.starts_with("interface.") => {
                                        if self.on_local_server() {
                                            self.interface_type.get_or_insert_default().apply(key, &s.value);
                                        }
                                    }
                                    "chat.font.size" | "chat.font.family" | "chat.line_height" | "chat.paragraph_spacing" | "chat.bold.weight" | "chat.bold.color" | "chat.text.color" | "chat.images.inline" | "chat.images.max_height" | "chat.limit_width" | "code.wrap" => {
                                        self.chat_types.entry(space.clone()).or_default().apply(&s.key, &s.value);
                                    }
                                    key => {
                                        // `agent.<name>.home` changes the home the footer shows; the
                                        // agent list that carries it comes with the next `status`.
                                        if let Some(name) = key.strip_prefix("agent.").and_then(|k| k.strip_suffix(".home")) {
                                            let held = self.agents.iter().find(|a| a.name == name).and_then(|a| a.home.as_deref()).unwrap_or("");
                                            if held != s.value {
                                                home_changed = true;
                                            }
                                        }
                                    }
                                }
                            }
                            if home_changed {
                                self.send(&ClientMsg::Status { req: None });
                            }
                            return Took::Other;
                        }
                        // wheeld is restarting, or stopping for good: a stop this app asked for is
                        // the second; anything else is waited for instead of being called a crash.
                        ServerMsg::Stopping => {
                            // Another machine's wheeld is followed by the directory instead.
                            if self.on_local_server() {
                                server::stopping();
                            }
                            return Took::Other;
                        }
                        ServerMsg::AgentQueued { req, agent, turn } => {
                            // A busy agent's reload is answered this way too.
                            self.layout_reqs.remove(req);
                            self.on_queued(*req, agent, *turn)
                        }
                        ServerMsg::Ok { req } => self.on_agent_answer(*req, None),
                        ServerMsg::LeaseClaimed { req, owner, .. } => self.on_lease_claimed(*req, owner),
                        ServerMsg::Lease { key, owner } => self.on_lease(key, owner.as_deref()),
                        ServerMsg::VoiceSaid { agent, turn, text, done, reply, .. } => self.on_voice_said(agent, *turn, text, *done, *reply),
                        ServerMsg::VoiceGone { agent } => self.on_voice_gone(agent),
                        ServerMsg::Started { req, pane, agent: Some(forked), .. } if self.agent_reqs.contains_key(req) => {
                            self.log(format!("forked into {forked} in pane {pane}"));
                            self.on_agent_answer(*req, None);
                        }
                        ServerMsg::Agent { agent, event } => {
                            if let wheel_proto::AgentEvent::Retract { turn } = event.event {
                                self.on_retract(agent, turn);
                            }
                            self.note_cards([&event.event]);
                        }
                        ServerMsg::AgentAttached { events, .. } => {
                            self.note_cards(events.iter().map(|e| &e.event));
                        }
                        _ => {}
                    }
                    let mut again = vec![];
                    for (agent, t) in &mut self.transcripts {
                        t.on_message(&message, agent);
                        if t.take_reattach() {
                            again.push(agent.clone());
                        }
                    }
                    for agent in again {
                        self.send(&ClientMsg::AgentAttach { req: None, agent });
                    }
                    if let ServerMsg::Agent { agent, event } = &*message
                        && matches!(&event.event, wheel_proto::AgentEvent::TurnEnd { stop_reason, .. } if stop_reason == "end_turn")
                    {
                        self.voice_turn_ended(agent);
                    }
                    match &*message {
                        ServerMsg::Agent { agent, .. } | ServerMsg::AgentStateChanged { agent, .. } | ServerMsg::AgentContext { agent, .. }
                        | ServerMsg::AgentFooter { agent, .. } | ServerMsg::AgentConfig { agent, .. } | ServerMsg::AgentCommands { agent, .. } => Took::Agent(agent.clone()),
                        _ => Took::Other,
                    }
                }
            },
            Event::Up(endpoint) => {
                // The daemon may have restarted: its terminals and its token are new, so every
                // native view is closed and opens again against the new endpoint and layout. A
                // plugin pane keeps its script's state and asks the new endpoint for its script
                // (`plugin_link_up`).
                if self.link != Link::Connecting {
                    self.resets += 1;
                    self.log(format!("server {}: new connection, reset", self.endpoint.server()));
                    for id in self.opened.keys().cloned().collect::<Vec<_>>() {
                        self.native.close(&id);
                    }
                    self.opened.clear();
                    self.awaiting_layout = true;
                    self.placed.clear();
                    self.attached.clear();
                    // A restart keeps the conversations on screen, darkened, until they attach again.
                    if self.server_restart().blocks() {
                        self.transcripts.values_mut().for_each(crate::transcript::Transcript::hold);
                    } else {
                        self.transcripts.clear();
                        // Each column holds lines laid out from its transcript's rows, so it goes with it.
                        self.columns.clear();
                    }
                    // The layout we hold is the old daemon's: its terminal ids mean nothing to the
                    // new one. Nothing opens until the layout that follows this event arrives.
                    self.spaces = Spaces::default();
                    self.sessions.clear();
                    self.reported = None;
                    self.overrides.clear();
                    self.drag = None;
                    // The old daemon's notices and requests: the new one sends its own on attach.
                    self.posted.clear();
                    self.perms.clear();
                    self.layout_reqs.clear();
                    self.toast_runs.clear();
                    self.conversations.link_lost();
                    // Answers to the last connection's listings never come: the pickers' spaces list
                    // again, against the layout the new daemon sends.
                    for space in std::mem::take(&mut self.artifact_reqs).into_values() {
                        self.plugins_asked.remove(&space);
                    }
                }
                // Answers to the last connection's address reads never come.
                for (pane, text) in std::mem::take(&mut self.open_reqs).into_values() {
                    self.native.browser(&pane, "refused", serde_json::json!({"text": text, "message": "The connection to wheeld dropped before it read this address."}));
                }
                self.endpoint = *endpoint;
                self.link = Link::Up;
                self.plugins.mark_all();
                self.images.reconnected();
                self.files.reconnected();
                self.files.opened.resume = true;
                self.links.reconnected();
                server::link(&self.endpoint, true);
                // The notice follows the next `status`; closing it stays closed for the same key
                // (the bundled hash, else the protocol), as the Swift app keeps `serverBannerDismissed`.
                self.toast_sources.server_updated = None;
                self.server_source_logged = None;
                // The last connection's host says nothing about this wheeld until its `status`.
                self.settings.host = None;
                // This window draws its panes as PNGs for `wheel pane shot`: the connection asks
                // it for the ones it draws. The directory offers for the app whatever no window
                // shows (`directory.rs`). A pane drawn alone answers only the shot that opened it.
                if self.solo.is_none() {
                    self.send(&ClientMsg::RenderOffer { kind: wheel_proto::ClientKind::Mac });
                }
                // Each term the panes draw streams again on this connection; its replay redraws it.
                self.reattach_terms();
                self.plugin_link_up();
                self.embeds_link_up();
                // The dots and the footer follow two settings; a later change arrives as a broadcast.
                // wheeld answers a listing only when it carries a req.
                let req = self.settings_req();
                self.send(&ClientMsg::SettingsLs { req: Some(req), space: None });
                self.ask_space_settings();
                self.settings_reconnected();
                Took::Other
            }
            Event::Down(reason) => {
                self.drop_feeds();
                self.plugin_link_down(&reason);
                self.embeds_link_down();
                self.voice_link_down();
                self.link = Link::Down(reason);
                // A host that could not be reached takes the menu item waiting on it with it.
                self.win.after_switch = None;
                server::link(&self.endpoint, false);
                self.drop_earlier();
                Took::Other
            }
            // The sidebar draws it from the directory's record.
            Event::Failed(_) => Took::Other,
            // `crate::deliver_to` takes both before any client hears them (`alone.rs`).
            Event::DrawAlone { .. } | Event::Inspect { .. } => Took::Other,
            Event::Refused { op } => {
                // A feature sent an op without asking `server_has`: the connection held it back and
                // answers its request with an error. The notice makes the missing gate seen.
                self.log(format!("refused `{op}`: wheeld did not list it, and a feature sent it without checking server_has"));
                let text = wheel_proto::Refused { op: op.clone() }.to_string();
                self.post(crate::toasts::Toast::posted(format!("refused:{op}"), crate::toasts::Level::Error, text, None));
                Took::Other
            }
            Event::Incompatible { server, client } => {
                // The link is not up: wheeld's frames are at another compatibility level and are
                // not read, so the window says which side is behind and offers Restart Server
                // until wheeld answers at this level.
                if self.link != (Link::Incompatible { server, client }) {
                    self.log(format!("{}: restart offered", wheel_proto::Mismatch { server, client }));
                }
                self.link = Link::Incompatible { server, client };
                // wheeld answers, at another level: whatever the watch waited for is over.
                server::link(&self.endpoint, true);
                self.server_offer = None;
                self.toast_sources.server_updated = Some(crate::server::banner_key(self.bundled_source().as_deref(), Some(server)));
                // A window that was up on a newer wheeld shows nothing of it: the older one's
                // layout is not read, so the old one's panes would be stale. The next `Up` applies
                // a layout again.
                self.spaces = Spaces::default();
                self.sessions.clear();
                Took::Other
            }
        }
    }
    /// The daemon's layout replaces ours, dragged ratios included.
    pub fn apply(&mut self, mut layout: Layout, keep_statuses: bool) -> bool {
        if keep_statuses {
            layout.keep_statuses(&self.spaces);
        }
        let programs = self.solo.is_none() && !self.awaiting_layout && self.overrides.is_empty() && self.sessions == layout.sessions && crate::layout::only_programs_differ(&self.spaces, &layout.spaces);
        let old_root = self.space().map(|s| s.root.clone());
        // Read the outgoing layout too: it names the agents whose composers are about to move.
        self.keys.learn(&self.spaces);
        self.spaces = layout.spaces.into();
        for key in self.keys.learn(&self.spaces) {
            // wheeld deleted the pane's uploads with the old agent; the chips send again.
            if let Some(tray) = self.attachments.get_mut(&key) {
                tray.restage();
            }
        }
        self.awaiting_layout = false;
        if self.parked {
            self.close_unkept_views();
        }
        self.drop_closed_agents();
        self.sync_card_agents();
        self.sessions = layout.sessions;
        let dragged = std::mem::take(&mut self.overrides);
        if self.solo.is_some() {
            // A pane drawn alone keeps to the space holding it; no session or window places it.
            self.solo_follow();
            self.ask_space_settings();
            return programs;
        }
        self.animate_layout(old_root, &dragged);
        if self.follow_little_space() {
            return programs;
        }
        // The session shown stays unless it is gone; a space shown stays while its session
        // holds it. A session that holds the space asked for (a new window's) is the one shown.
        if !self.sessions.iter().any(|s| Some(&s.id) == self.session_id.as_ref()) {
            let holder = self.space_id.as_deref().and_then(|id| crate::windows::session_holding(&self.sessions, id));
            self.session_id = holder.or(self.sessions.first()).map(|s| s.id.clone());
        }
        self.show_placed();
        self.retry_pending_focus();
        if self.pane_menu.as_ref().is_some_and(|(pane, _, _, level)| self.header_menu(pane, *level).is_empty()) {
            self.close_pane_menu();
        }
        if !self.win.little && !self.session_spaces().iter().any(|s| Some(&s.id) == self.space_id.as_ref()) {
            self.space_id = self.session_spaces().first().map(|s| s.id.clone());
        }
        self.ask_space_settings();
        // Every empty pane has a picker, its field focused from the moment the pane is empty; a
        // pane that stops being empty drops its query.
        let kinds: HashMap<String, String> = self.spaces.shown().map(|l| (l.id.clone(), l.kind.clone())).collect();
        self.pane_pickers.retain(|pane, _| kinds.get(pane).is_some_and(|k| k == "empty"));
        for (pane, _) in kinds.iter().filter(|(_, k)| *k == "empty") {
            self.pane_pickers.entry(pane.clone()).or_default();
        }
        for leaf in self.spaces.shown().filter(|l| l.kind == "browser") {
            if self.opened.get(&leaf.id).map(String::as_str) == Some("browser")
                && let Some(url) = &leaf.url
            {
                self.native.browser(&leaf.id, "home_is", serde_json::json!({"url": url}));
            }
        }
        // A pane that closed leaves the keyboard with no pane GPUI knows of; the next key reads
        // where the window's first responder is.
        if self.focus.current.as_ref().is_some_and(|p| !kinds.contains_key(p)) {
            self.focus.current = None;
        }
        self.retry_pending_zoom();
        self.refresh_command_palette();
        self.sync_view();
        programs
    }
    /// Ask for the shown space's settings once, for its `chat.footer.artifact` and `terminal.*`.
    fn ask_space_settings(&mut self) {
        if let Some(space) = self.space_id.clone()
            && !self.settings_asked.contains(&space)
            && self.link == Link::Up
        {
            self.settings_asked.insert(space);
            self.ask_shown_settings();
        }
    }
    /// Ask for the shown space's settings; wheeld answers a listing only when it carries a req.
    fn ask_shown_settings(&mut self) {
        if let Some(space) = self.space_id.clone() {
            self.ask_settings_of(space);
        }
    }
    /// Ask for the settings of every space but `except`, whose list just came.
    fn refresh_settings(&mut self, except: Option<&str>) {
        for space in self.spaces.iter().map(|s| s.id.clone()).filter(|id| Some(id.as_str()) != except).collect::<Vec<_>>() {
            self.ask_settings_of(space);
        }
    }
    fn ask_settings_of(&mut self, space: String) {
        if self.link == Link::Up {
            let req = self.settings_req();
            self.send(&ClientMsg::SettingsLs { req: Some(req), space: Some(space) });
        }
    }
    /// The composer look for `space`: the space's, else the machine's, else none.
    pub(super) fn composer_look_for(&self, space: Option<&str>) -> crate::composer::Look {
        self.composer_looks.get(&space.map(str::to_owned)).or_else(|| self.composer_looks.get(&None)).cloned().unwrap_or_default()
    }
    /// The spaces of the session shown, in the session's order; every space when wheeld lists
    /// no sessions.
    pub fn session_spaces(&self) -> Vec<&Space> {
        match self.sessions.iter().find(|s| Some(&s.id) == self.session_id.as_ref()) {
            Some(session) => session.spaces.iter().filter_map(|id| self.spaces.iter().find(|s| &s.id == id)).collect(),
            None => self.spaces.iter().collect(),
        }
    }
    /// Whether the body draws something of its own in place of the shown space's grid: a plugin view.
    pub fn grid_off(&self) -> bool {
        self.win.mode != "spaces"
    }
    pub fn window_id(&self) -> &str {
        &self.window_id
    }
    pub fn native(&self) -> Rc<Native> {
        self.native.clone()
    }
    pub fn session_id(&self) -> Option<&str> {
        self.session_id.as_deref()
    }
    pub fn space_id(&self) -> Option<&str> {
        self.space_id.as_deref()
    }
    fn space(&self) -> Option<&Space> {
        self.spaces.iter().find(|s| Some(&s.id) == self.space_id.as_ref())
    }
    /// Show `session`: the space it was last showing is not remembered, so its first space.
    pub fn select_session(&mut self, session: &str) {
        self.select_session_at(session, None);
    }
    fn select_session_at(&mut self, session: &str, space: Option<&str>) {
        self.cancel_switch();
        // A little window shows its one space.
        if self.is_little() || self.session_id.as_deref() == Some(session) || !self.sessions.iter().any(|s| s.id == session) {
            return;
        }
        self.session_id = Some(session.to_owned());
        let spaces = self.session_spaces();
        self.space_id = space.filter(|id| spaces.iter().any(|s| s.id == *id)).map(str::to_owned).or_else(|| spaces.first().map(|s| s.id.clone()));
        self.overrides.clear();
        self.menu = None;
        self.ask_space_settings();
        self.sync_view();
    }
    /// Show `space` of the session shown.
    pub fn select_space(&mut self, space: &str) {
        self.cancel_switch();
        if !self.is_little() && self.space_id.as_deref() != Some(space) && self.session_spaces().iter().any(|s| s.id == space) {
            self.space_id = Some(space.to_owned());
            self.overrides.clear();
            self.menu = None;
            self.ask_space_settings();
            self.sync_view();
        }
    }
    /// Tell wheeld what this window shows (ADR-0022) when it differs from the last report.
    fn sync_view(&mut self) {
        if self.parked || self.solo.is_some() || self.follow_space_focus() {
            return;
        }
        self.publish();
        if self.link != Link::Up {
            return;
        }
        // A pane is reported only while it is one of the space shown.
        let pane = self.focus.current.clone().filter(|p| self.space().is_some_and(|s| s.shown().any(|l| &l.id == p)));
        if let (Some(space), Some(pane)) = (&self.space_id, &pane) {
            self.space_focus.insert(space.clone(), pane.clone());
        }
        let now = (self.session_id.clone(), self.space_id.clone(), pane);
        if now.0.is_none() && now.1.is_none() || self.reported.as_ref() == Some(&now) {
            return;
        }
        self.send(&ClientMsg::View { req: None, window: self.window_id.clone(), session: now.0.clone(), space: now.1.clone(), pane: now.2.clone() });
        self.reported = Some(now);
    }
    /// The window switched from one space to another (not its first space shown): a keyboard left
    /// on a pane no longer drawn goes to the pane the new space last had it on, else its first
    /// drawn pane. True when that ran `sync_view` already.
    fn follow_space_focus(&mut self) -> bool {
        if self.focused_space == self.space_id {
            return false;
        }
        let switched = self.focused_space.is_some();
        self.focused_space = self.space_id.clone();
        let drawn: Vec<String> = self.scene().0.into_iter().map(|p| p.leaf.id).collect();
        if !switched || self.focus.current.as_ref().is_some_and(|p| drawn.contains(p)) {
            return false;
        }
        let remembered = self.space_id.as_ref().and_then(|s| self.space_focus.get(s)).filter(|p| drawn.contains(p));
        match remembered.or(drawn.first()).cloned() {
            // Switching spaces is the person's own move: no ring.
            Some(pane) => self.focus_pane(&pane),
            None => {
                self.focus.current = None;
                self.native.focus("");
                self.sync_view();
            }
        }
        true
    }
    /// Open another window on this window's wheeld, showing what this one shows.
    pub fn new_window(&self, cx: &mut App) {
        let _ = crate::open_window(cx, self.endpoint.clone(), self.session_id.clone(), self.space_id.clone(), self.hidden);
    }
    /// The window is closing: drop its native views, report that it shows nothing (wheeld drops a
    /// window whose view is empty), and leave the connection it shares with the app's other windows.
    pub fn shutdown(&mut self, cx: &mut App) {
        if self.solo.is_none() {
            let _ = self.out.send(crate::daemon::frame(&ClientMsg::View { req: None, window: self.window_id.clone(), session: None, space: None, pane: None }));
        }
        self.out.leave();
        // What its plugin panes read on the app's other servers ends with it.
        crate::directory::relay_release_all(&self.window_id, self.server());
        // The microphone closes with the window that shows it.
        self.close_voice();
        self.drop_dictation();
        // A space or pane drag this window held ends with it, so no other window keeps drawing it.
        self.cancel_space_drag(false);
        self.cancel_pane_drag();
        self.native.detach();
        PINS.with_borrow_mut(|p| p.forget(&self.window_id, self.endpoint.server()));
        // The other windows' speakers for what this one played go with it.
        if crate::sound::forget(&self.window_id, self.server()) {
            crate::refresh_windows(cx);
        }
        crate::forget_window(&self.window_id);
    }
    /// What the grid draws, bottom first: the space's grid, then a card per popped tree, the one
    /// holding the focus on top.
    pub fn layers(&self) -> Vec<Layer> {
        if self.solo.is_some() {
            return self.solo_layers();
        }
        // A space away in a little window draws its panes there, and this grid draws the placeholder.
        let Some(space) = self.space().filter(|_| !self.space_away()) else { return vec![] };
        let area = self.grid_area();
        let (mut leaves, mut dividers) = (vec![], vec![]);
        place(&space.root, area, &self.overrides, &mut leaves, &mut dividers);
        self.move_grid(space, area, &mut leaves, &mut dividers);
        let mut layers = vec![Layer { card: None, leaves, dividers }];
        for index in crate::popped::order(&space.popped, self.focus.current.as_deref()) {
            let tree = &space.popped[index];
            let frame = self.card_frame(tree, index, area);
            let panes: Vec<String> = leaves_of(tree).iter().map(|l| l.id.clone()).collect();
            let (strip, body) = crate::popped::strip_and_body(frame, panes.len());
            let (mut leaves, mut dividers) = (vec![], vec![]);
            place(tree, body, &self.overrides, &mut leaves, &mut dividers);
            let grip = Rect { x: frame.x + frame.w - GRIP, y: frame.y + frame.h - GRIP, w: GRIP, h: GRIP };
            layers.push(Layer { card: Some(Card { panes, frame, grip, strip }), leaves, dividers });
        }
        layers
    }
    /// Where popped tree `index` draws over a grid at `area` (window coordinates), a drag on it included.
    fn card_frame(&self, tree: &Tree, index: usize, area: Rect) -> Rect {
        // wheeld's frame wins; this client's own file is read only for a wheeld without `pane_set_frame`.
        let held = self.space().and_then(|s| leaves_of(tree).iter().find_map(|l| s.frames.get(&l.id).copied()));
        let base = crate::popped::frame(held.or_else(|| self.popped_frames.borrow().remembered(tree)), index, area.w, area.h);
        let drag = self.card_drag.as_ref().filter(|d| tree.holds(&d.pane));
        let (dx, dy) = drag.filter(|d| !d.resize).map_or((0., 0.), |d| d.delta);
        let grow = drag.filter(|d| d.resize).map_or((0., 0.), |d| d.delta);
        let (w, h) = crate::popped::size(base, grow, area.w, area.h);
        Rect { x: area.x + base.x + dx, y: area.y + base.y + dy, w, h }
    }
    /// Every pane drawn and every divider, bottom layer first.
    pub fn scene(&self) -> (Vec<Placed>, Vec<Divider>) {
        let (mut leaves, mut dividers) = (vec![], vec![]);
        for layer in self.layers() {
            leaves.extend(layer.leaves);
            dividers.extend(layer.dividers);
        }
        (leaves, dividers)
    }
    /// A press on the header of `pane` in a card moves the card; one on its corner resizes it.
    pub fn card_press(&mut self, pane: &str, resize: bool, x: f32, y: f32) {
        self.card_drag = Some(CardDrag { pane: pane.to_owned(), resize, start: (x, y), delta: (0., 0.) });
    }
    /// Whether a pane's title handle was drawn over (`x`, `y`) in the last frame.
    pub fn over_pane_handle(&self, x: f32, y: f32) -> bool {
        self.controls.borrow().iter().any(|c| c.id == "pane-handle" && c.bounds.contains(&Point { x: px(x), y: px(y) }))
    }
    /// Whether `pane` is the only pane of a popped card, whose header then moves the card.
    pub fn alone_in_card(&self, pane: &str) -> bool {
        self.spaces.holding(pane).and_then(|s| s.popped.iter().find(|t| t.holds(pane))).is_some_and(|t| leaves_of(t).len() == 1)
    }
    /// The pointer at (`x`, `y`) with a card held. A header press moves the card only once the
    /// pointer has gone `DRAG_DISTANCE`, so a click on the header stays a click.
    fn move_card(&mut self, x: f32, y: f32) {
        let Some(drag) = &mut self.card_drag else { return };
        let delta = (x - drag.start.0, y - drag.start.1);
        if drag.resize || drag.delta != (0., 0.) || delta.0.hypot(delta.1) >= crate::sidebar::DRAG_DISTANCE {
            drag.delta = delta;
        }
    }
    /// The release: a card that moved stays where it was left, and every pane in it remembers it.
    fn end_card_drag(&mut self) {
        let Some(drag) = self.card_drag.clone() else { return };
        // A press that never moved the card leaves it where it is.
        if drag.delta == (0., 0.) {
            self.card_drag = None;
            return;
        }
        let area = self.grid_area();
        let held = self.space().and_then(|s| s.popped.iter().enumerate().find(|(_, t)| t.holds(&drag.pane)).map(|(i, t)| (i, t.clone())));
        // Released on the grid's edge or the tray chip, every pane in the card goes to the tray
        // and the card keeps the frame it had (PoppedWindow's ended).
        if self.card_hot_edge().is_some() || self.card_over_tray_chip() {
            self.card_drag = None;
            let Some((_, tree)) = held else { return };
            let panes: Vec<String> = leaves_of(&tree).iter().map(|l| l.id.clone()).collect();
            self.log(format!("popped card {}: dropped on the edge, backgrounded", panes.join(",")));
            for pane in panes {
                self.set_site(&pane, wheel_proto::PaneSite::Backgrounded);
            }
            return;
        }
        // The frame is measured with the drag still applied, then the drag ends.
        let frame = held.as_ref().map(|(index, tree)| self.card_frame(tree, *index, area));
        self.card_drag = None;
        let (Some((_, tree)), Some(f)) = (held, frame) else { return };
        let left = Rect { x: f.x - area.x, y: f.y - area.y, w: f.w, h: f.h };
        self.popped_frames.borrow_mut().set(&tree, left);
        if self.server_has("pane_set_frame") {
            let frame = wheel_proto::PaneFrame { x: left.x.into(), y: left.y.into(), w: left.w.into(), h: left.h.into() };
            let pane = drag.pane.clone();
            self.send_layout(|req| ClientMsg::PaneSetFrame { req: Some(req), pane, frame });
            // Drawn where it was left at once, not a round trip later; wheeld's next layout replaces it.
            if let Some(space) = &self.space_id {
                self.spaces.set_frame(space, &leaves_of(&tree), left);
            }
        }
        self.log(format!("popped card {}: {} to ({:.0},{:.0}) {:.0}x{:.0}", drag.pane, if drag.resize { "resized" } else { "moved" }, left.x, left.y, left.w, left.h));
    }
    /// Where the pointer is while a card is moved by its header.
    fn card_pointer(&self) -> Option<(f32, f32)> {
        let drag = self.card_drag.as_ref().filter(|d| !d.resize && d.delta != (0., 0.))?;
        Some((drag.start.0 + drag.delta.0, drag.start.1 + drag.delta.1))
    }
    /// The grid edge a card moved by its header is over, which a release there sends to the tray.
    pub fn card_hot_edge(&self) -> Option<wheel_proto::Dir> {
        let (x, y) = self.card_pointer()?;
        crate::popped::hot_edge(x, y, self.grid_area())
    }
    fn card_over_tray_chip(&self) -> bool {
        self.card_pointer().zip(self.tray_chip_rect()).is_some_and(|((x, y), chip)| crate::sidebar::contains(chip, x, y))
    }
    /// The bar lit along the grid's edge while a card is held over it (EdgeBar).
    pub fn edge_bar(&self) -> Option<Rect> {
        self.card_hot_edge().map(|edge| crate::popped::edge_bar(edge, self.grid_area()))
    }
    /// What is drawn over every native view, each with the corner radius it draws: cut out of them
    /// with that radius, so the view shows in a rounded corner and not the window behind it.
    pub(super) fn overlays(&self) -> Vec<(Rect, f64)> {
        let chip = self.tray_chip_rect().map(|r| (r, tray::CHIP_RADIUS));
        let list = self.tray_list_rect().map(|r| (r, tray::LIST_RADIUS));
        let bar = self.edge_bar().map(|r| (r, 0.));
        let more = self.sidebar_more_rect().map(|r| (r, f64::from(MORE_MENU_RADIUS)));
        let picker = self.picker_card.as_ref().map(|c| (c.2, f64::from(PICKER_RADIUS)));
        chip.into_iter().chain(list).chain(bar).chain(self.toast_frames.borrow().iter().copied()).chain(more).chain(picker).chain(self.window_feed_stop_rect()).chain(self.window_feed_frame_rects()).chain(self.popovers.borrow().rects.iter().copied()).collect()
    }
    /// How opaque a native view draws under a dimmed backdrop.
    pub(super) fn scrim_dim(&self) -> f64 {
        if self.popovers.borrow().scrim { 1. - f64::from(crate::racks::SCRIM_RGBA & 0xff) / 255. } else { 1. }
    }
    /// The corner radius of each of `holes` (window rects): the overlay's or popped card's it was
    /// cut for; any other hole is square.
    pub(super) fn hole_radii(&self, holes: &[[f64; 4]]) -> Vec<f64> {
        // A card's border draws one point outside its frame.
        let cards = self.card_frames.iter().map(|r| (*r, f64::from(CARD_RADIUS) - 1.));
        let rounded: Vec<(Rect, f64)> = self.overlays().into_iter().chain(cards).collect();
        radii_of(holes, &rounded)
    }
    pub fn tree_ratio(&self, split: &str) -> Option<f64> {
        fn find(t: &Tree, id: &str) -> Option<f64> {
            match t {
                Tree::Split { id: i, ratio, a, b, .. } => if i == id { Some(*ratio) } else { find(a, id).or_else(|| find(b, id)) },
                _ => None,
            }
        }
        self.space().and_then(|s| find(&s.root, split))
    }
    /// Frames go out only while the link is up; the connection drops any others.
    fn send(&self, message: &ClientMsg) {
        if self.link == Link::Up {
            let _ = self.out.send(crate::daemon::frame(message));
        }
    }
    /// How opaque the grid draws: dimmed while this window's wheeld restarts or is unreachable.
    pub fn link_opacity(&self) -> f32 {
        if matches!(self.link, Link::Down(_)) || self.server_restart().blocks() { DOWN_OPACITY } else { 1. }
    }
    /// Whether the connected wheeld listed `op`: a feature that sends it shows only when it did,
    /// and keeps its place disabled when it did not.
    pub fn server_has(&self, op: &str) -> bool {
        self.server_offer.as_ref().is_some_and(|offer| offer.has(op))
    }
    pub fn request_status(&self, req: u64) {
        self.send(&ClientMsg::Status { req: Some(req) });
    }
    /// The place in `agent`'s transcript under `point`, from the last frame's texts and pictures:
    /// the one whose box holds the point, else the end of the last one above it, else the start of
    /// the first. A point in a picture's lower half takes all of it.
    fn resolve(&self, agent: &str, point: Point<Pixels>) -> Option<Pos> {
        let (drawn, pictures) = (self.drawn.borrow(), self.pictures.borrow());
        // (row, block, length, box, the text's layout).
        let mut boxes: Vec<(usize, usize, usize, Bounds<Pixels>, Option<&gpui::TextLayout>)> = drawn.iter().filter(|d| d.agent == agent).map(|d| (d.row, d.block, d.text.len(), d.layout.bounds(), Some(&d.layout))).collect();
        boxes.extend(pictures.iter().filter(|p| p.agent == agent).map(|p| (p.row, p.block, p.len, p.bounds, None)));
        boxes.sort_by_key(|b| (b.0, b.1));
        let mut above = None;
        for &(row, block, len, b, layout) in &boxes {
            if b.contains(&point) {
                let offset = match layout {
                    Some(layout) => layout.index_for_position(point).unwrap_or_else(|i| i).min(len),
                    None if point.y >= b.center().y => len,
                    None => 0,
                };
                return Some(Pos { row, block, offset });
            }
            if b.bottom() <= point.y || (b.top() <= point.y && point.y <= b.bottom() && b.right() <= point.x) {
                above = Some(Pos { row, block, offset: len });
            } else if b.top() <= point.y && point.y <= b.bottom() && point.x < b.left() {
                return Some(Pos { row, block, offset: 0 });
            }
        }
        above.or_else(|| boxes.first().map(|&(row, block, ..)| Pos { row, block, offset: 0 }))
    }
    /// The selected text, texts joined by newlines; none while nothing is selected.
    pub fn selected_text(&self) -> Option<String> {
        let sel = self.selection.as_ref().filter(|s| !s.is_empty())?;
        let (first, last) = sel.range();
        let kept = self.row_texts.borrow();
        let mut parts = vec![];
        for (&row, texts) in kept.get(&sel.agent).into_iter().flat_map(|rows| rows.range(first.row..=last.row)) {
            for (block, text) in texts.iter().enumerate() {
                if let Some(range) = sel.slice(row, block, text.len()) {
                    let (mut a, mut b) = (range.start, range.end);
                    while !text.is_char_boundary(a) {
                        a -= 1;
                    }
                    while !text.is_char_boundary(b) {
                        b += 1;
                    }
                    parts.push(text[wheel_gpui_core::markdown::whole_formulas(text, a..b)].to_owned());
                }
            }
        }
        (!parts.is_empty()).then(|| self.pane_chips.expand(&self.link_chips.expand(&wheel_gpui_core::markdown::without_room(&parts.join("\n")))))
    }
    /// What the last frame drew for `agent`'s transcript, text by text.
    pub fn drawn_texts(&self, agent: &str) -> Vec<Drawn> {
        self.drawn.borrow().iter().filter(|d| d.agent == agent).cloned().collect()
    }
    /// The window point at the middle of the line holding byte `index` of the text at (`row`, `block`).
    pub fn text_point(&self, agent: &str, row: usize, block: usize, index: usize) -> Option<(f32, f32)> {
        let drawn = self.drawn.borrow();
        let d = drawn.iter().find(|d| d.agent == agent && d.row == row && d.block == block)?;
        let p = d.layout.position_for_index(index)?;
        Some((f32::from(p.x), f32::from(p.y + d.layout.line_height() / 2.)))
    }
    /// The selection machinery's state in words, for a failing check.
    pub fn selection_debug(&self, agent: &str) -> String {
        let drawn = self.drawn.borrow();
        let boxes: Vec<String> = drawn.iter().filter(|d| d.agent == agent).map(|d| {
            let b = d.layout.bounds();
            format!("{}:{}:{} {:?} at ({:.0},{:.0}) {:.0}x{:.0}", d.row, d.block, d.kind, d.text.chars().take(16).collect::<String>(), f32::from(b.origin.x), f32::from(b.origin.y), f32::from(b.size.width), f32::from(b.size.height))
        }).collect();
        format!("pending_down={:?} pending_move={:?} selection={:?} drawn={} [{}] presses={:?}", self.pending_down, self.pending_move, self.selection, drawn.len(), boxes.join("; "), self.presses.iter().rev().take(4).collect::<Vec<_>>())
    }
    /// The status the daemon holds for `pane`, whichever space holds it.
    pub fn pane_status(&self, pane: &str) -> Option<PaneStatus> {
        self.spaces.shown_pane(pane).and_then(|l| l.status.clone())
    }
    /// The marks the shown space's chip draws, by rank, and how many more it counts.
    pub fn space_marks(&self) -> (Vec<&'static str>, usize) {
        let Some(space) = self.space() else { return (vec![], 0) };
        let (marks, more) = status::agent_statuses(space, &self.status_dots, status::AGENT_DOT_LIMIT);
        (marks.iter().map(status::rank).collect(), more)
    }
    /// What `agent`'s `[chat.header]` (`header`) or `[chat.footer]` command printed, as styled
    /// runs per line; none while the zone shows its built-in content.
    pub fn zone_lines(&self, agent: &str, header: bool) -> Option<Vec<Vec<footer::ZoneRun>>> {
        let f = self.transcripts.get(agent)?.footer.as_ref()?;
        let zone = if header { f.header_zone.as_ref() } else { f.footer_zone.as_ref() }?;
        let look = self.space_id.as_deref().and_then(|s| self.terms.looks.get(s)).cloned().unwrap_or_default();
        let dark = self.terms.dark;
        let key = (agent.to_owned(), header);
        if let Some((lines, d, l, runs)) = self.zone_cache.borrow().get(&key)
            && *lines == zone.lines && *d == dark && *l == look {
            return Some(runs.clone());
        }
        let runs = footer::zone_runs(&zone.lines, &look, dark);
        self.zone_cache.borrow_mut().insert(key, (zone.lines.clone(), dark, look, runs.clone()));
        Some(runs)
    }
    /// What the shown space's `[strip] command` printed, as styled runs; none while the row draws
    /// the built-in usage strip.
    pub fn strip_line(&self) -> Option<Vec<footer::ZoneRun>> {
        let space = self.space_id.as_deref()?;
        let lines = vec![self.strips.get(space).filter(|s| s.items.is_none())?.line.clone()];
        let look = self.terms.looks.get(space).cloned().unwrap_or_default();
        let dark = self.terms.dark;
        if let Some((cached, d, l, runs)) = self.strip_cache.borrow().as_ref()
            && *cached == lines && *d == dark && *l == look {
            return runs.first().cloned();
        }
        let runs = footer::zone_runs(&lines, &look, dark);
        let first = runs.first().cloned();
        *self.strip_cache.borrow_mut() = Some((lines, dark, look, runs));
        first
    }
    /// What `agent`'s context ring reads beside it: the percent, or the raw figures after a click.
    pub fn context_text(&self, agent: &str) -> Option<String> {
        let t = self.transcripts.get(agent)?;
        let pane = self.spaces.shown_agent(agent)?.id.clone();
        Some(context_text(Some(t), self.raw_context.contains(&pane)))
    }
    /// The config controls for `agent` as drawn, (option id, text), in order.
    pub fn config_controls(&self, agent: &str) -> Vec<(String, String)> {
        self.transcripts.get(agent).map(|t| t.config.iter().map(|o| (o.id.clone(), footer::control_text(o))).collect()).unwrap_or_default()
    }
    /// The ids of `agent`'s config controls drawn disabled now: the ones it takes only at a turn's start, while a turn runs.
    pub fn config_locked(&self, agent: &str) -> Vec<String> {
        self.transcripts.get(agent).map(|t| t.config.iter().filter(|o| footer::locked(o, t.busy())).map(|o| o.id.clone()).collect()).unwrap_or_default()
    }
    /// Where control `id` of `agent` was drawn in the last frame, as (x, y, w, h).
    pub fn control_bounds(&self, agent: &str, id: &str) -> Option<(f32, f32, f32, f32)> {
        self.controls.borrow().iter().find(|c| c.agent == agent && c.id == id)
            .map(|c| (f32::from(c.bounds.origin.x), f32::from(c.bounds.origin.y), f32::from(c.bounds.size.width), f32::from(c.bounds.size.height)))
    }
    /// Every control of `agent` drawn in the last frame, in drawing order: (id, (x, y, w, h)).
    pub fn controls_drawn(&self, agent: &str) -> Vec<(String, (f32, f32, f32, f32))> {
        self.controls.borrow().iter().filter(|c| c.agent == agent)
            .map(|c| (c.id.clone(), (f32::from(c.bounds.origin.x), f32::from(c.bounds.origin.y), f32::from(c.bounds.size.width), f32::from(c.bounds.size.height)))).collect()
    }
    /// Record a press, keeping the last 32.
    fn press(&mut self, what: String) {
        if self.presses.len() >= 32 {
            self.presses.remove(0);
        }
        self.presses.push(what);
    }
    /// The config control whose menu is open, (agent, option id).
    pub fn open_menu(&self) -> Option<(String, String)> {
        self.menu.clone()
    }
    /// Open `agent`'s menu for config option `option`, or close it when it is the one open; the
    /// arrow keys start on the value in force.
    fn toggle_menu(&mut self, agent: &str, option: &str) {
        let key = (agent.to_owned(), option.to_owned());
        if self.menu.as_ref() == Some(&key) {
            self.menu = None;
            return;
        }
        self.menu = Some(key);
        self.menu_at = self.menu_option().and_then(|o| {
            let current = footer::control_current(o);
            footer::control_choices(o).iter().position(|(v, _)| *v == current)
        }).unwrap_or(0);
    }
    /// The option whose menu is open.
    fn menu_option(&self) -> Option<&wheel_proto::ConfigOption> {
        let (agent, option) = self.menu.as_ref()?;
        self.transcripts.get(agent)?.config.iter().find(|o| &o.id == option)
    }
    /// Pick value `value` of option `option`: the value in force needs no request, so the menu
    /// just closes.
    fn pick_config(&mut self, agent: &str, option: &str, value: &str) {
        self.press(format!("menu {option} {value}"));
        let current = self.transcripts.get(agent).and_then(|t| t.config.iter().find(|o| o.id == option)).map(footer::control_current);
        if current.as_deref() == Some(value) {
            self.menu = None;
        } else {
            self.set_config(agent, option, value);
        }
    }
    /// Pick value `value` of a setting in the open settings popover: the popover stays open, so
    /// the person can change another setting, and the value in force needs no request.
    fn pick_setting(&mut self, agent: &str, option: &str, value: &str) {
        self.press(format!("setting {option} {value}"));
        let current = self.transcripts.get(agent).and_then(|t| t.config.iter().find(|o| o.id == option)).map(footer::control_current);
        if current.as_deref() != Some(value) {
            self.send(&ClientMsg::AgentConfigSet { req: None, agent: agent.to_owned(), config: option.to_owned(), value: value.to_owned() });
        }
    }
    /// A key while a config menu or the + menu is open: Up and Down move along its rows, Return
    /// picks the one they are on. Other keys are not the menu's.
    fn menu_key(&mut self, key: &str, cx: &mut Context<Self>) -> bool {
        let Some((agent, option)) = self.menu.clone() else { return false };
        // The settings popover has no rows to walk: its controls take the pointer only.
        if option == composer::SETTINGS_MENU {
            return false;
        }
        let plus = (option == composer::PLUS_MENU).then(|| self.plus_items(&agent));
        let choices = self.menu_option().map(footer::control_choices);
        let accounts = if self.menu_option().is_some_and(footer::is_model) { self.account_rows(&agent) } else { vec![] };
        let rows = match (&plus, &choices) {
            (Some(items), _) => items.len(),
            (None, Some(choices)) => choices.len() + accounts.len(),
            (None, None) => {
                // The agent's new list dropped the option: nothing is drawn, so nothing is open.
                self.menu = None;
                return false;
            }
        };
        // The agent may have sent a shorter list since the menu opened.
        let last = rows.saturating_sub(1);
        let at = self.menu_at.min(last);
        match key {
            "up" => self.menu_at = at.saturating_sub(1),
            "down" => self.menu_at = (self.menu_at + 1).min(last),
            "enter" => match (plus, choices) {
                (Some(items), _) => {
                    if let Some(action) = items.get(at) {
                        self.run_plus(&agent, *action, cx);
                    }
                }
                (None, Some(choices)) => {
                    if let Some((value, _)) = choices.get(at) {
                        if !self.menu_option().is_some_and(|o| footer::locked(o, self.transcripts.get(&agent).is_some_and(|t| t.busy()))) {
                            self.pick_config(&agent, &option, value);
                        }
                    } else if let Some(row) = accounts.get(at - choices.len()) {
                        self.pick_account(&agent, row);
                    }
                }
                (None, None) => {}
            },
            _ => return false,
        }
        true
    }
    /// The row of the open config menu the arrow keys are on.
    pub fn menu_row(&self) -> usize {
        self.menu_at
    }
    /// Ask the agent to set option `config` to `value`; the new list comes back as `agent_config`.
    pub fn set_config(&mut self, agent: &str, config: &str, value: &str) {
        self.menu = None;
        self.send(&ClientMsg::AgentConfigSet { req: None, agent: agent.to_owned(), config: config.to_owned(), value: value.to_owned() });
    }
    /// A browser pane's chrome state, as the pane host last emitted it.
    pub fn browser_state(&self, pane: &str) -> Option<&BrowserState> {
        self.browsers.get(pane)
    }
    /// The address field being edited: (pane, draft).
    pub fn address_edit(&self) -> Option<(String, String)> {
        self.address_edit.clone()
    }
    /// Whether wheeld runs on another machine, so a file page names a path this Mac does not have.
    fn daemon_is_remote(&self) -> bool {
        // An ssh route reaches another machine's wheeld through a loopback forward.
        self.endpoint.remote.is_some()
    }
    /// A press at (`x`, `y`) that no popover took, on GPUI's drawing or a native pane's view:
    /// it closes the space, title and pane menus and the tray list, and ends a rename outside its
    /// row, as a click away does. True when something closed.
    fn press_away(&mut self, x: f32, y: f32) -> bool {
        let mut closed = self.sidebar_press_outside(x, y);
        // The pane folder picker: a press outside its card, which takes its own, closes it.
        if self.command_palette.as_ref().is_some_and(|p| p.for_pane) {
            self.close_command_palette();
            closed = true;
        }
        if self.space_menu.is_some() {
            self.close_space_menu();
            closed = true;
        }
        if self.title_menu.is_some() {
            self.close_title_menu();
            closed = true;
        }
        if self.pane_menu.is_some() {
            self.close_pane_menu();
            closed = true;
        }
        if self.message_menu.is_some() {
            self.close_message_menu();
            closed = true;
        }
        if self.link_menu.is_some() {
            self.close_link_menu();
            closed = true;
        }
        if self.tray_open.is_some() {
            self.close_tray();
            closed = true;
        }
        if let Some(rn) = self.rename.clone()
            && !match &rn.pane {
                // A pane's name is edited in its header.
                Some(pane) => self.scene().0.iter().find(|p| &p.leaf.id == pane).is_some_and(|p| crate::sidebar::contains(Rect { h: TITLE, ..p.rect }, x, y)),
                None => self.space_hit_rect(&rn.space).is_some_and(|r| crate::sidebar::contains(r, x, y)),
            }
        {
            self.cancel_rename();
            closed = true;
        }
        closed
    }
    /// The system's Reduce Motion (`appkit::motion`), when the window opens and on every change.
    pub fn set_reduce_motion(&mut self, on: bool) {
        if self.reduce_motion != on {
            self.log(format!("reduce motion: {}", if on { "on" } else { "off" }));
        }
        self.reduce_motion = on;
    }
    /// A frame the pane host sent on its own: a browser pane's state is kept for its chrome, its
    /// reports go to wheeld as this connection's requests, and an answer to a relayed daemon
    /// request goes back as the reply wheeld waits for.
    pub fn on_native(&mut self, frame: Frame, cx: &mut Context<Self>) {
        match frame {
            Frame::Event(BrowserEvent::Browser(state)) => {
                self.browsers.insert(state.pane.clone(), state);
            }
            Frame::Event(BrowserEvent::Typed { pane, text }) => {
                if self.link != Link::Up {
                    self.native.browser(&pane, "refused", serde_json::json!({"text": text, "message": "Not connected to wheeld, which says what an address means."}));
                    return;
                }
                let req = self.next_req;
                self.next_req += 1;
                self.open_reqs.insert(req, (pane.clone(), text.clone()));
                self.send(&ClientMsg::PaneBrowserOpen { req: Some(req), pane, text, on: None });
            }
            // The browser a person uses reports its console, as does a page kept for `wheel pane`'s
            // commands, the pane's only one; a page drawn alone for a shot does not.
            Frame::Event(BrowserEvent::Console { pane, reset, entries }) => {
                if self.solo.as_ref().is_none_or(|s| s.kept) {
                    self.send(&ClientMsg::PaneConsole { req: None, pane, reset, entries });
                }
            }
            // A press in a terminal or page view closes the open popovers, as one on GPUI's drawing does.
            Frame::Event(BrowserEvent::Pressed { pane, point: [x, y] }) => {
                // A press in an embed's native view gives the keyboard to that view, inside its plugin pane.
                if self.embed_slots.contains_key(&pane) {
                    self.native_took_keyboard(&pane);
                } else if self.native_panes.contains(&pane) {
                    // A press anywhere in a pane focuses it, though its native view took the press (wheel-44rs).
                    self.focus_pane(&pane);
                }
                if self.press_away(x, y) {
                    self.log(format!("a press in {pane}'s view at {x},{y} closed the open popovers"));
                }
            }
            Frame::Event(BrowserEvent::StreamEnded { pane, socket, why, shown }) => self.stream_ended(&pane, &socket, &why, shown),
            Frame::Event(BrowserEvent::Link { pane, url, keys }) => self.open_page_link(&pane, &url, keys, false, cx),
            Frame::Event(BrowserEvent::EmbedSize { pane, height }) => self.embed_sized(&pane, height, cx),
            Frame::Event(BrowserEvent::Audio { pane, playing }) => self.sound_heard(&pane, playing, cx),
            Frame::Event(BrowserEvent::Playback { pane, time, duration, playing }) => self.video_playback(&pane, time, duration, playing, cx),
            // What waits on a page's load (a pane drawn alone for a shot) reads it from the host's status; the frame wakes it.
            Frame::Event(BrowserEvent::Loaded { .. }) => {}
            Frame::Answer(Answer::Rendered { id, png }) => {
                self.ran(id);
                if !self.pane_images.answered_png(id, Ok(png.clone())) {
                    self.answer_render(id, Ok(png));
                }
            }
            Frame::Answer(Answer::Inspected { id, text }) => {
                self.ran(id);
                if !self.pane_images.answered_text(id, Ok(text.clone())) {
                    self.send(&ClientMsg::Inspected { id, text });
                }
            }
            Frame::Answer(Answer::Recorded { id, movie, frames, millis }) => {
                self.ran(id);
                if self.link == Link::Up {
                    self.out.put_render(id, Some((frames, millis)), movie);
                }
            }
            Frame::Answer(Answer::Refused { id, message }) => {
                self.ran(id);
                if !self.pane_images.answered_text(id, Err(message.clone())) && !self.pane_images.answered_png(id, Err(message.clone())) {
                    self.send(&ClientMsg::RenderRefused { id, message });
                }
            }
        }
    }
    /// Make `url` browser pane `pane`'s home. wheeld saves it with the layout; no browser moves.
    pub fn set_browser_home(&mut self, pane: &str, url: &str) {
        let req = self.next_req;
        self.next_req += 1;
        self.send(&ClientMsg::PaneHome { req: Some(req), pane: pane.to_owned(), url: Some(url.to_owned()) });
    }
    /// A press on a browser pane's chrome.
    pub fn browser_press(&mut self, pane: &str, press: Press) {
        self.press(format!("browser {pane} {press:?}"));
        self.focus_pane(pane);
        match press {
            Press::Back => self.native.browser(pane, "back", serde_json::json!({})),
            Press::Forward => self.native.browser(pane, "forward", serde_json::json!({})),
            Press::Reload | Press::Retry => self.native.browser(pane, "reload", serde_json::json!({})),
            Press::Stop => self.native.browser(pane, "stop", serde_json::json!({})),
            // Home: the pane's home as the layout holds it, which this browser keeps.
            Press::Home => {
                self.native.browser(pane, "clear_failure", serde_json::json!({}));
                self.native.browser(pane, "go_home", serde_json::json!({}));
            }
            // The field takes the keyboard from the web view: the GPUI view holds it while editing.
            Press::Edit => {
                let address = self.browsers.get(pane).map(|s| browser::editable(&s.address)).unwrap_or_default();
                self.address_edit = Some((pane.to_owned(), address));
                self.native.focus("");
            }
        }
    }
    /// A key typed while `pane`'s address field is being edited. Returns false when it is not.
    fn address_key(&mut self, pane: &str, key: &str) -> bool {
        let Some((editing, draft)) = self.address_edit.as_mut().filter(|(p, _)| p == pane) else { return false };
        let editing = editing.clone();
        match key {
            "escape" => {
                self.address_edit = None;
                self.native.focus(&editing);
            }
            "enter" => {
                let typed = std::mem::take(draft);
                self.address_edit = None;
                self.native.focus(&editing);
                self.native.browser(&editing, "open", serde_json::json!({"text": typed}));
            }
            _ => {}
        }
        true
    }
    /// Scroll `agent`'s column so row `row` is in view.
    pub fn reveal(&self, agent: &str, row: usize) {
        if let Some(column) = self.columns.get(agent) {
            // Revealing a row moves the column away from its end, as a scroll up does, and a
            // scroll up is what stops the list following the stream.
            column.state.scroll_by(px(-1.));
            column.state.scroll_to_reveal_item(row + self.earlier_len(agent));
        }
    }
    /// Scroll `agent`'s column to its first item, the oldest earlier conversation when it has one.
    pub fn reveal_top(&self, agent: &str) {
        if let Some(column) = self.columns.get(agent) {
            column.state.scroll_by(px(-1.));
            column.state.scroll_to_reveal_item(0);
        }
    }
    /// Take `agent`'s column back to its end and follow the stream from there, wherever the
    /// reader had scrolled (sending a message, as `chat.pinned = true` in `AppModel.send`).
    pub fn follow_end(&self, agent: &str) {
        if let Some(column) = self.columns.get(agent) {
            column.state.set_follow_mode(FollowMode::Tail);
        }
    }
    /// Scroll `agent`'s column by `dy` points (positive is down), or `to` its top or bottom; false when it has no column yet.
    pub fn scroll_column(&self, agent: &str, dy: Option<f64>, to: Option<&str>) -> bool {
        let Some(column) = self.columns.get(agent) else { return false };
        match (to, dy) {
            (Some("bottom"), _) => self.follow_end(agent),
            (Some("top"), _) => self.reveal_top(agent),
            (_, Some(dy)) => column.state.scroll_by(px(dy as f32)),
            _ => {}
        }
        true
    }
    /// Where `agent`'s column is scrolled: the row at its top (the row count at the end), how far
    /// into that row, and whether it follows the stream.
    pub fn column_scroll(&self, agent: &str) -> Option<(usize, f32, bool)> {
        let column = self.columns.get(agent)?;
        let top = column.state.logical_scroll_top();
        Some((top.item_ix.saturating_sub(self.earlier_len(agent)), f32::from(top.offset_in_item), column.state.is_following_tail()))
    }
    /// How `agent`'s transcript sets its text: its space's `chat.*` settings, else the machine's.
    pub(super) fn chat_type(&self, agent: &str) -> ChatType {
        self.chat_type_in(self.agent_place(agent).map(|p| p.0))
    }
    /// `chat_type` for a caller that already has the space.
    fn chat_type_in(&self, space: Option<String>) -> ChatType {
        self.chat_types.get(&space).or_else(|| self.chat_types.get(&None)).copied().unwrap_or_default()
    }
    /// The width `agent`'s conversation takes in a pane `pane_w` wide, the sides it keeps clear
    /// included: the pane, or the column `chat.limit_width` holds it to.
    fn chat_width(&self, agent: Option<&str>, pane_w: f32) -> f32 {
        let space = agent.and_then(|a| self.agent_place(a)).map(|p| p.0);
        self.chat_type_in(space).max_width.map_or(pane_w, |w| pane_w.min(w + 2. * (PAD + TRANSCRIPT_SIDE)))
    }
    /// Whether `agent`'s replies are too narrow for the parts of a card side by side.
    fn reply_narrow(&self, agent: &str) -> bool {
        self.columns.get(agent).is_some_and(|c| wheel_chat::metrics::narrow(f64::from(c.width)))
    }
    /// Tell each agent's column which of its rows changed since the last frame, so the list lays
    /// out those rows again and keeps the measured heights of the rest. A transcript replaced from
    /// its first row (an attach, a resume) follows the stream again from its end.
    fn sync_columns(&mut self) {
        // A menu open on a control that just locked closes, so it does not come back on its own when the turn ends.
        if let Some((agent, id)) = &self.menu
            && self.transcripts.get(agent).is_some_and(|t| t.config.iter().any(|o| &o.id == id && footer::locked(o, t.busy()) && !(footer::is_model(o) && !self.account_rows(agent).is_empty())))
        {
            self.menu = None;
        }
        let transcripts = &self.transcripts;
        self.columns.retain(|a, _| transcripts.contains_key(a));
        self.row_texts.get_mut().retain(|a, _| transcripts.contains_key(a));
        let agents: Vec<String> = self.transcripts.keys().cloned().collect();
        for agent in agents {
            let queue = self.queue_view(&agent);
            // The earlier conversations' items come first; every row index below is the live
            // transcript's, `e` items further down the list.
            let earlier = self.earlier_shape(&agent);
            let e = earlier.0;
            let (space, dir) = self.agent_place(&agent).map(|p| (p.0, p.2)).unzip();
            let font = self.chat_type_in(space);
            let layout = self.chat_layout(&agent);
            let generation = self.links.generation_in(&dir.unwrap_or_default());
            let Some(t) = self.transcripts.get_mut(&agent) else { continue };
            let busy = t.busy();
            let changed = t.take_changed();
            let replaced = t.take_replaced();
            // Under earlier conversations an empty transcript draws its prompt as one more item.
            let count = t.rows.len() + usize::from(t.busy()) + usize::from(e > 0 && t.rows.is_empty() && !t.busy());
            let column = self.columns.entry(agent.clone()).or_insert_with(|| {
                let state = ListState::new(0, ListAlignment::Bottom, px(OVERDRAW));
                state.set_follow_mode(FollowMode::Tail);
                Column { state, width: 0., count: 0, queue: composer::QueueView::default(), reply_ends: vec![], links: (0, 0), earlier: (0, 0), font, lines: chat_lines::Lines { layout, ..Default::default() } }
            });
            if column.earlier != earlier && !replaced {
                column.state.splice(0..column.earlier.0, e);
                column.earlier = earlier;
            }
            let mut from = changed.unwrap_or(usize::MAX);
            // What the shared library lays the rows out into changes with the rows, the agent
            // being busy (a turn's edits card waits for its end) and the chat.* settings.
            if changed.is_some() || replaced || column.lines.layout != layout || column.lines.busy != busy {
                from = from.min(chat_lines::relayout(&mut column.lines, t, layout, busy, changed, replaced));
            }
            // A link that resolved changes what its row shows and how tall it is: every row is
            // measured again and its texts, which a copy reads, are made again.
            if column.links != generation {
                column.links = generation;
                from = 0;
                self.links.remeasured.set(self.links.remeasured.get() + 1);
            }
            // Another size, face or spacing changes every row's height, the earlier conversations' too.
            if column.font != font {
                column.font = font;
                column.state.remeasure_items(0..e);
                from = 0;
            }
            // A turn that ends gives its last reply the buttons' line, which makes that row taller.
            let reply_ends = t.turn_ends();
            if column.reply_ends != reply_ends {
                let differs = column.reply_ends.iter().zip(&reply_ends).position(|(a, b)| a != b).unwrap_or(column.reply_ends.len().min(reply_ends.len()));
                let first = column.reply_ends.get(differs).into_iter().chain(reply_ends.get(differs)).min().copied();
                from = from.min(first.unwrap_or(usize::MAX));
                column.reply_ends = reply_ends;
            }
            if column.queue != queue {
                // A queue line comes or goes under the row of the turn it is about.
                let turns: HashSet<u64> = column.queue.turns().chain(queue.turns()).collect();
                if let Some(i) = t.rows.iter().position(|r| r.turn.is_some_and(|turn| turns.contains(&turn))) {
                    from = from.min(i);
                }
            }
            let kept = column.count.min(count);
            if column.count != count {
                from = from.min(kept);
            }
            if from == usize::MAX && !replaced {
                continue;
            }
            if replaced {
                column.state.splice(0..column.earlier.0 + column.count, e + count);
                column.state.set_follow_mode(FollowMode::Tail);
                column.earlier = earlier;
                from = 0;
            } else {
                // Rows that are still there are measured again where they stand, so a reader
                // scrolled into one keeps their place; only the tail is added or taken away.
                from = from.min(kept);
                if from < kept {
                    column.state.remeasure_items(e + from..e + kept);
                }
                if column.count != count {
                    column.state.splice(e + kept..e + column.count, count - kept);
                }
            }
            column.count = count;
            column.queue = queue;
            if let Some(rows) = self.row_texts.get_mut().get_mut(&agent) {
                rows.split_off(&from);
            }
        }
    }
    /// Give every row inside the selection its texts, building the ones the list has not drawn
    /// since they changed and drawing them nowhere, so a copy holds the whole range.
    fn fill_selection_texts(&self, cx: &mut Context<Self>) {
        let Some(sel) = self.selection.as_ref().filter(|s| !s.is_empty()) else { return };
        let (a, b) = sel.range();
        let rows = self.transcripts.get(&sel.agent).map_or(0, |t| t.rows.len());
        for row in a.row..(b.row + 1).min(rows) {
            if !self.texts_kept(&sel.agent, row) {
                drop(self.row_el(&sel.agent, row, cx));
            }
        }
    }
    /// Whether row `row` of `agent`'s transcript has its texts in `row_texts`.
    fn texts_kept(&self, agent: &str, row: usize) -> bool {
        self.row_texts.borrow().get(agent).is_some_and(|rows| rows.contains_key(&row))
    }
    /// Copy the selection to the clipboard. Returns whether there was one.
    pub fn copy_selection(&self, cx: &mut App) -> bool {
        match self.selected_text().or_else(|| self.page_text()) {
            Some(text) => {
                cx.write_to_clipboard(ClipboardItem::new_string(text));
                true
            }
            None => false,
        }
    }
    /// The text selected on a plugin page: the pane's only while it has the keyboard, a view's
    /// (which never has it) until a press elsewhere drops it.
    fn page_text(&self) -> Option<String> {
        let pane = self.text_pane.as_deref()?;
        if links::link_pane(pane).is_some_and(|own| self.focus.current.as_deref() != Some(own)) {
            return None;
        }
        self.plugins.get(pane)?.select.selected_text()
    }
    /// Turn the pointer positions of the frame's events into the selection's ends, through the
    /// texts the last frame drew.
    fn settle_selection(&mut self) {
        // Where the button came up, when it did in this frame.
        let up_point = if self.pending_up { self.pending_move } else { None };
        if let Some((agent, point)) = self.pending_down.take() {
            self.selection = self.resolve(&agent, point).map(|pos| Selection { agent, anchor: pos, head: pos, dragging: true });
        }
        if let Some(point) = self.pending_move.take()
            && let Some(sel) = &self.selection
            && sel.dragging
            && let Some(pos) = self.resolve(&sel.agent, point)
        {
            self.selection.as_mut().unwrap().head = pos;
        }
        // A release ends the drag after the frame has taken its last position, so a press and a
        // release inside one frame still make a settled (empty) selection.
        if std::mem::take(&mut self.pending_up)
            && let Some(sel) = &mut self.selection
        {
            sel.dragging = false;
            // A press and release on one place over a link is a click on it, not a selection.
            if sel.is_empty()
                && let Some(point) = up_point
            {
                let agent = sel.agent.clone();
                if let Some(address) = self.link_at(&agent, point) {
                    self.selection = None;
                    self.links.pending = Some((agent, address, self.links.up_keys));
                }
            }
        }
    }
    fn end_drag(&mut self) {
        if let Some((split, _, _)) = self.drag.take()
            && let Some(ratio) = self.overrides.get(&split)
        {
            self.send(&ClientMsg::SplitRatio { req: None, split: split.clone(), ratio: *ratio });
        }
    }
    fn move_drag(&mut self, x: f32, y: f32) {
        if let Some((split, horizontal, parent)) = &self.drag {
            self.overrides.insert(split.clone(), drag_ratio(*horizontal, *parent, x, y));
        }
    }
    /// Attach to every drawn agent once per connection, so its transcript streams in.
    fn sync_agents(&mut self, agents: impl IntoIterator<Item = String>) {
        for agent in agents {
            if self.link == Link::Up && self.attached.insert(agent.clone()) {
                self.transcripts.entry(agent.clone()).or_default();
                self.attaches += 1;
                self.send(&ClientMsg::AgentAttach { req: None, agent });
            }
        }
    }
    /// Forget each agent no pane shows any more, and stop its stream.
    fn drop_closed_agents(&mut self) {
        let gone: Vec<String> = self.transcripts.keys().filter(|a| !self.spaces.holds_agent(a)).cloned().collect();
        for agent in gone {
            self.transcripts.remove(&agent);
            self.earlier.remove(&agent);
            self.chat_open.remove(&agent);
            self.parsed.get_mut().retain(|(a, _), _| *a != agent);
            if self.attached.remove(&agent) && self.server_has("agent_detach") {
                self.send(&ClientMsg::AgentDetach { agent });
            }
        }
    }
    /// The agents of `leaves`' agent panes.
    fn agents_of<'a>(leaves: impl IntoIterator<Item = &'a Placed>) -> Vec<String> {
        leaves.into_iter().filter(|p| p.leaf.kind == "agent").filter_map(|p| p.leaf.agent.clone()).collect()
    }
    /// Give `pane` the keyboard: its native view, or the GPUI view for a pane GPUI draws. An
    /// embed's key (`<host>#<node>`) gives it to the embed, inside its plugin pane.
    pub fn focus_pane(&mut self, pane: &str) {
        self.leave_sidebar_filter();
        // A press on the pane that has the keyboard keeps its focusable view's focus, as a click on
        // empty space leaves an AppKit window's first responder.
        let kept = self.focus.current.as_deref() == Some(pane);
        for (id, host) in self.plugins.iter_mut() {
            let keep = kept && id == pane && host.focused_embed.as_ref().is_some_and(|n| host.pane.tree.node(n).is_some_and(plugin::takes_focus));
            if !keep {
                host.focused_embed = None;
            }
        }
        let pane = match pane.split_once('#') {
            Some((host, node)) if self.plugins.contains_key(host) => {
                self.plugins.get_mut(host).unwrap().focused_embed = Some(node.to_owned());
                host
            }
            _ => pane,
        };
        // An address edit ends when the keyboard goes to another pane.
        if self.address_edit.as_ref().is_some_and(|(p, _)| p != pane) {
            self.address_edit = None;
        }
        if self.files.path_edit.as_ref().is_some_and(|(p, _)| p != pane) {
            self.files.path_edit = None;
        }
        self.focus.current = Some(pane.to_owned());
        self.native.focus(if self.native_panes.iter().any(|p| p == pane) { pane } else { "" });
        self.sync_view();
    }
    /// Native view `held` (a pane's, or an embed slot's `<host>#<node>`) took the keyboard by a
    /// press GPUI never saw: its pane, or the embed's plugin pane with none of its embeds, holds
    /// it. The native view keeps the keyboard, so nothing is handed to AppKit.
    fn native_took_keyboard(&mut self, held: &str) {
        for host in self.plugins.values_mut() {
            host.focused_embed = None;
        }
        let pane = match held.split_once('#') {
            Some((host, _)) if self.embed_slots.contains_key(held) => host,
            _ => held,
        };
        self.focus.current = Some(pane.to_owned());
        self.sync_view();
    }
    /// An Edit menu action (`main_menu`), run as the ⌘ key it stands for. When `key` does not take
    /// that key and a composer input holds the keyboard, the input's own edit action runs;
    /// otherwise the action goes on along the window as the key would.
    fn edit_command(&mut self, action: &dyn gpui::Action, window: &mut Window, cx: &mut Context<Self>) {
        let Some((key, shift)) = crate::main_menu::key(action) else { return };
        let keystroke = gpui::Keystroke { modifiers: gpui::Modifiers { platform: true, shift, ..Default::default() }, key: key.to_owned(), key_char: None };
        if self.key(&KeyDownEvent { keystroke, is_held: false, prefer_character_input: false }, cx) {
            cx.notify();
        } else if self.focused_input(window, cx).is_some() {
            use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
            let input_action: Box<dyn gpui::Action> = match (key, shift) {
                ("z", false) => Box::new(Undo),
                ("z", true) => Box::new(Redo),
                ("x", _) => Box::new(Cut),
                ("c", _) => Box::new(Copy),
                ("a", _) => Box::new(SelectAll),
                _ => Box::new(Paste),
            };
            window.dispatch_action(input_action, cx);
        } else {
            cx.propagate();
        }
    }

    /// A key typed before an open field's input took the keyboard (the field opened this frame,
    /// with no input or the composer's focused). The input is made and focused now, so each key
    /// lands in order: typed text goes straight into it, Return and Escape go to the field's
    /// handler after the client has the text, and the other editing keys (Backspace, ⌘V) are sent
    /// to the input once it holds the keyboard. True when the caller must stop the key, or
    /// AppKit's insertText delivers a second copy.
    pub fn key_for_opening_field(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.sync_fields(window, cx);
        self.sync_focus(window, cx);
        let k = &e.keystroke;
        let text = k.key_char.clone().filter(|t| !t.is_empty() && !t.chars().any(char::is_control) && !k.modifiers.platform && !k.modifiers.control);
        if let Some(input) = self.keyboard_field() {
            if let Some(text) = text {
                input.update(cx, |state, cx| state.insert(text, window, cx));
                self.catch_up_field(&input, cx);
                return true;
            }
            if fields::edits_text(k) {
                let k = k.clone();
                // Sent once this update ends: the input's key path updates the client again.
                window.defer(cx, move |window, cx| { window.dispatch_keystroke(k, cx); });
                return true;
            }
            self.catch_up_field(&input, cx);
        }
        self.key(e, cx)
    }

    pub fn key(&mut self, e: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let k = &e.keystroke;
        // An open field's input takes the keys that edit its text; Backspace in the command
        // palette's empty search leaves its stage instead.
        let palette_back = k.key == "backspace" && self.command_palette.as_ref().is_some_and(|p| p.query.is_empty());
        // An empty pane's search is open whenever the pane is focused, so ⌘C still goes first to
        // what is selected elsewhere in the window, and a chord bound to a command (⌥⌘←) runs it.
        let search_passes = k.modifiers.platform
            && matches!(self.open_fields().first(), Some((fields::FieldId::PickerSearch(_), ..)))
            && (k.key == "c" || crate::keymap::KeyChord::from_keystroke(k).is_some_and(|chord| self.keymap.action(&chord).is_some()));
        if self.typing_in_field() && fields::edits_text(k) && !palette_back && !search_passes {
            return false;
        }
        if self.command_palette.is_none() && let Some(handled) = self.settings_pane_key(k) {
            if handled || fields::edits_text(k) {
                return handled;
            }
        }
        // A name field takes every key while it is up.
        if self.name_key(&k.key, k.modifiers.platform || k.modifiers.control) {
            return true;
        }
        // Esc closes the shortcut sheet wherever the keyboard is; the overlays take their keys.
        if self.command_palette.is_some() {
            if k.modifiers.platform && let Some(chord) = crate::keymap::KeyChord::from_keystroke(k) && self.keymap.action(&chord) == Some("command-palette") {
                self.close_command_palette();
                return true;
            }
            if k.modifiers.platform && k.key == "enter" && self.command_palette.as_ref().is_some_and(CommandPalette::is_browsing) {
                self.open_browsed_folder();
                return true;
            }
            return self.command_palette_key(&k.key, cx);
        }
        // The sheet's own chord closes it, as the Swift app's toggle does.
        if self.shortcuts_open && let Some(chord) = crate::keymap::KeyChord::from_keystroke(k) && self.keymap.action(&chord) == Some("shortcuts") {
            self.close_shortcuts();
            return true;
        }
        if self.pairing.open && k.key == "escape" {
            self.close_pairing_window();
            return true;
        }
        if self.usage_open && k.key == "escape" && self.confirmation.is_none() {
            self.close_usage();
            return true;
        }
        if self.switcher_open() && self.switcher_key(&k.key) {
            return true;
        }
        if self.title_menu.is_some() && k.key == "escape" {
            self.close_title_menu();
            return true;
        }
        // The process card takes every key while it is open and nothing is over it: its filter, and Esc to close.
        if self.procs.open.is_some() && self.confirmation.is_none() {
            self.procs_key(&k.key);
            return true;
        }
        if self.pane_info.is_some() && self.confirmation.is_none() && k.key == "escape" {
            self.close_pane_info();
            return true;
        }
        // The Conversations popover takes the keys its search does not: Esc closes it. Chords
        // (⌘W, ⌘K, ⌘Q) go on to their actions.
        if self.conversations.open.is_some() && self.confirmation.is_none() && !(k.modifiers.platform || k.modifiers.control) {
            self.conversations_key(&k.key);
            return true;
        }
        // The close-pane key on the "close this pane?" warning answers it yes; a held key's repeat does not.
        if !e.is_held
            && matches!(self.confirmation.as_ref().map(|c| &c.run), Some(commands::Pending::ClosePane(_)))
            && crate::keymap::KeyChord::from_keystroke(k).is_some_and(|chord| self.keymap.action(&chord) == Some("close-pane"))
        {
            self.answer_confirmation(true);
            return true;
        }
        if self.overlay_key(&k.key) {
            return true;
        }
        if self.sidebar_key(&k.key, k.modifiers.platform || k.modifiers.control) {
            return true;
        }
        // A terminal with the keyboard copies its own selection, whatever a transcript still holds.
        if k.modifiers.platform && k.key == "c" && (!self.keyboard_target().is_some_and(|t| self.terms.panes.contains_key(&t)) || self.text_pane.as_deref().is_some_and(|p| links::link_pane(p).is_none() && self.page_text().is_some())) && self.copy_selection(cx) {
            return true;
        }
        if k.key == "escape" && self.menu.take().is_some() {
            return true;
        }
        // Escape closes the full view of a task over the focused agent's transcript.
        if k.key == "escape" && let Some((agent, _)) = self.focused_agent() && self.full_task(&agent).is_some() {
            self.close_full_task(&agent);
            return true;
        }
        if self.menu.is_some() && self.menu_key(&k.key, cx) {
            return true;
        }
        if k.key == "escape" && self.pane_menu.is_some() {
            self.close_pane_menu();
            return true;
        }
        if k.key == "escape" && self.message_menu.is_some() {
            self.close_message_menu();
            return true;
        }
        if k.key == "escape" && self.link_menu.is_some() {
            self.close_link_menu();
            return true;
        }
        if k.key == "escape" && (self.tray_is_open() || self.tray_drag.is_some()) {
            self.tray_drag = None;
            self.close_tray();
            return true;
        }
        if k.key == "escape" && (self.session_drag.is_some() || self.space_drag.is_some() || self.pane_drag.is_some() || self.space_menu.is_some()) {
            self.cancel_space_drag(true);
            self.cancel_pane_drag();
            self.close_space_menu();
            return true;
        }
        if self.rename_key(&k.key, k.modifiers.platform || k.modifiers.control) {
            return true;
        }
        // Darkened panes take no input; the keymap's chords still run.
        if self.paused() {
            if k.modifiers.platform || k.modifiers.control {
                self.run_key(k, cx);
            }
            return true;
        }
        // A native view may have taken the keyboard by a click GPUI never saw: an action on
        // "the" pane means that one, and an embed's native view means its plugin pane.
        if k.modifiers.platform || k.modifiers.control {
            let status = self.native.status();
            let focused = |p: &&String| status["panes"][p.as_str()]["focused"] == true;
            let held = self.native_panes.iter().find(focused).or_else(|| self.embed_slots.keys().find(focused)).cloned()
                .or_else(|| status["held_before_key"].as_str().filter(|h| !h.is_empty()).map(str::to_owned));
            if let Some(held) = held {
                self.native_took_keyboard(&held);
            }
        }
        // A picture open over the focused chat covers its composer and cards: Esc closes it, and no
        // plain key reaches what is behind it.
        if let Some(pane) = self.keyboard_target().filter(|p| self.diagrams.lightbox.is_open(p)) {
            if k.key == "escape" {
                self.diagrams.lightbox.close(&pane);
                return true;
            }
            if !k.modifiers.platform && !k.modifiers.control {
                return true;
            }
        }
        if self.picker_key(e) {
            return true;
        }
        if self.perm_key(e) {
            return true;
        }
        // Esc in the voiced pane, whose composer the pill replaces, closes voice mode, as X does.
        if e.keystroke.key == "escape" && self.voice.as_ref().is_some_and(|s| self.keyboard_target().as_deref() == Some(s.pane.as_str())) {
            self.close_voice();
            return true;
        }
        if self.queue_key(e) {
            return true;
        }
        // ⌘1…⌘N in an empty pane press its picker's quick buttons, ahead of the keymap.
        if k.modifiers.platform && !k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift
            && let Ok(n) = k.key.parse::<usize>()
            && let Some(pane) = self.focus.current.clone().filter(|p| self.pane_pickers.contains_key(p))
            && self.picker_button(&pane, n)
        {
            return true;
        }
        if self.run_key(k, cx) {
            return true;
        }
        let focused = self.scene().0.into_iter().find(|p| Some(&p.leaf.id) == self.focus.current.as_ref()).map(|p| p.leaf);
        if let Some(leaf) = &focused
            && !k.modifiers.platform
            && !k.modifiers.control
            && (self.address_key(&leaf.id, &k.key) || self.files_path_key(&leaf.id, &k.key) || (leaf.kind == "empty" && self.picker_field_key(&leaf.id, &k.key)))
        {
            return true;
        }
        if let Some(leaf) = &focused
            && leaf.kind == "terminal"
            && leaf.term.is_some()
        {
            let pane = leaf.id.clone();
            return self.term_key(&pane, e, cx);
        }
        // A DateTimeInput holding the keyboard takes its arrows, Tab and digits; a Table its
        // Escape and Return.
        if let Some((host, node)) = self.focus.current.clone().and_then(|p| self.plugins.get(&p).and_then(|h| h.focused_embed.clone()).map(|n| (p, n))) {
            match self.plugins[&host].pane.tree.node(&node).map(|n| n.component.clone()).as_deref() {
                Some("DateTimeInput") => return self.plugin_date_key(&host, &node, k, cx),
                Some("Table") if self.plugin_table_key(&host, &node, k, cx) => return true,
                _ => {}
            }
        }
        // A Terminal embed holding the keyboard types into its term.
        if let Some(embed) = self.keyboard_target().filter(|t| t.contains('#') && self.terms.panes.contains_key(t)) {
            return self.term_key(&embed, e, cx);
        }
        // Then a plugin page's onKeyPress, onExitCommand and keyboardShortcut, and its presented Modal's Escape.
        let phase = if e.is_held { wheel_plugin_view::keys::KeyPhase::Repeat } else { wheel_plugin_view::keys::KeyPhase::Down };
        if let Some(pane) = self.focus.current.clone().filter(|p| self.plugins.contains_key(p)) && self.plugin_key(&pane, k, phase, cx) {
            return true;
        }
        let Some((agent, _)) = self.typing_agent() else { return false };
        // Files or an image on the pasteboard attach as chips; text pastes in the input.
        if k.modifiers.platform && !k.modifiers.control && !k.modifiers.alt && !k.modifiers.shift && k.key == "v" {
            return self.attach_pasted(&agent, cx);
        }
        // Return sends (a message of attachments alone may go); ⇧Return starts a new line in the
        // input; ⌘Return and ⌃Return, which `queue_key` took while a turn runs, do nothing.
        if k.key == "enter" && !k.modifiers.shift {
            if !k.modifiers.platform && !k.modifiers.control {
                self.send_draft(&agent, false);
            }
            return true;
        }
        false
    }
    /// The folder empty pane `pane` lists plugin panes and artifacts for: the one it holds, else home.
    /// The lists below are keyed by it.
    fn picker_dir(&self, pane: &str) -> String {
        self.spaces.iter().find_map(|s| s.pane_dir(pane)).map_or_else(|| "~".to_owned(), str::to_owned)
    }
    /// Ask wheeld for the plugins and artifacts of each folder an empty pane of the shown space is in, and each such pane's bookmarks (its picker lists
    /// them), at most every 2 s on a layout change, so a plugin added to the project shows up, and once when the pane first
    /// shows.
    fn ask_plugins(&mut self, refresh: bool) {
        let Some(space) = self.space() else { return };
        let mut dirs: Vec<String> = Vec::new();
        for leaf in space.shown().filter(|l| l.kind == "empty") {
            let dir = space.pane_dir(&leaf.id).unwrap_or("~").to_owned();
            if !dirs.contains(&dir) {
                dirs.push(dir);
            }
        }
        const WINDOW: std::time::Duration = std::time::Duration::from_secs(2);
        if self.link != Link::Up {
            return;
        }
        let empty: Vec<(String, String)> = space.shown().filter(|l| l.kind == "empty").map(|l| (l.id.clone(), space.pane_dir(&l.id).unwrap_or("~").to_owned())).collect();
        for (pane, dir) in empty {
            if self.bookmarks_asked.get(&pane).is_none_or(|(asked, at)| *asked != dir || (refresh && at.elapsed() >= WINDOW)) {
                self.bookmarks_asked.insert(pane.clone(), (dir, std::time::Instant::now()));
                self.ask_bookmarks(&pane);
            }
        }
        for dir in dirs {
            if let Some(at) = self.plugins_asked.get(&dir) {
                // Asked already: only a layout change asks again, and one inside the window waits for its end.
                if refresh && at.elapsed() < WINDOW && !self.plugins_timer {
                    self.plugins_due = Some(WINDOW - at.elapsed());
                }
                if !refresh || at.elapsed() < WINDOW {
                    continue;
                }
            }
            self.list_folder(dir);
        }
    }
    /// Ask wheeld for the plugins and artifacts of folder `dir`.
    fn list_folder(&mut self, dir: String) {
        self.plugins_asked.insert(dir.clone(), std::time::Instant::now());
        let req = self.req();
        self.plugin_reqs.insert(req, dir.clone());
        self.send(&ClientMsg::PluginLs { req: Some(req), space: None, pane: None, dir: Some(dir.clone()) });
        let req = self.next_req;
        self.next_req += 1;
        self.artifact_reqs.insert(req, dir.clone());
        self.send(&ClientMsg::ArtifactLs { req: Some(req), space: None, pane: None, dir: Some(dir) });
    }
    /// The wait for the ask the throttle held back, once: the host sets a timer for it and calls `plugins_timer_fired`.
    pub fn take_plugins_due(&mut self) -> Option<std::time::Duration> {
        let due = self.plugins_due.take();
        self.plugins_timer |= due.is_some();
        due
    }
    /// The throttle window ended: ask for the plugins the held-back layout change wanted.
    pub fn plugins_timer_fired(&mut self) {
        self.plugins_timer = false;
        self.ask_plugins(true);
    }
    /// A plugin's pane picked in an empty pane: wheeld turns the pane into it.
    fn show_plugin(&mut self, pane: &str, plugin: &str, plugin_pane: &str) {
        let (pane, plugin, plugin_pane) = (pane.to_owned(), plugin.to_owned(), plugin_pane.to_owned());
        self.send_layout(|req| ClientMsg::PaneSetKind { files: None, home: None, req: Some(req), pane, kind: NewPaneKind::Plugin, artifact: None, scope: None, url: None, plugin: Some(wheel_proto::PluginPaneRef { plugin, pane: plugin_pane }) });
    }
    /// Turn an empty pane into `kind` (`terminal` or `browser`).
    fn set_kind(&mut self, pane: &str, kind: NewPaneKind) {
        let pane = pane.to_owned();
        self.send_layout(|req| ClientMsg::PaneSetKind { files: None, home: None, req: Some(req), pane, kind, artifact: None, scope: None, url: None, plugin: None });
    }
    /// The pane picker of empty pane `pane`, if any.
    pub fn pane_picker(&self, pane: &str) -> Option<&pane_picker::Picker> {
        self.pane_pickers.get(pane)
    }
    /// The picker's shortcut tiles for `pane`, in order, each with whether it can open there. Tile k answers ⌘k.
    pub fn picker_buttons(&self, pane: &str) -> Vec<(pane_picker::Item, bool)> {
        let builtins = pane_picker::builtins(&self.agents);
        pane_picker::shortcuts(&self.shortcuts.borrow(), &builtins, &self.picker_items(pane))
    }
    /// What `pane`'s folder adds to the list: its project's plugins with their panes, then its artifacts by name.
    pub fn picker_list(&self, pane: &str) -> (Vec<pane_picker::Group>, Vec<pane_picker::Item>) {
        let space = self.picker_dir(pane);
        pane_picker::listed(self.plugin_packages.get(&space).map_or(&[][..], Vec::as_slice), self.artifacts.get(&space).map_or(&[][..], Vec::as_slice))
    }
    /// Wheel's own rows of the list: every built-in type that can open, then Settings.
    pub fn picker_wheel(&self) -> Vec<pane_picker::Item> {
        pane_picker::builtins(&self.agents).into_iter().filter(|(_, found)| *found).map(|(i, _)| i).chain([pane_picker::settings_item()]).collect()
    }
    /// What Return opens at rest: the first tile, else Terminal.
    pub fn picker_at_rest(&self, pane: &str) -> pane_picker::Item {
        self.picker_buttons(pane).into_iter().next().filter(|(_, found)| *found).map_or_else(|| pane_picker::Item::new("terminal", pane_picker::Kind::Terminal, "Terminal", "Terminal"), |(i, _)| i)
    }
    /// The bookmarks the picker of empty pane `pane` lists.
    pub fn picker_bookmarks(&self, pane: &str) -> Vec<pane_picker::Item> {
        self.bookmarks.get(pane).map_or_else(Vec::new, |b| pane_picker::bookmarks(b))
    }
    /// wheeld's refusal of the artifacts of the folder `pane` is in, if the last listing failed.
    pub fn picker_artifact_error(&self, pane: &str) -> Option<String> {
        self.artifact_errors.get(&self.picker_dir(pane)).cloned()
    }
    /// List the plugins and artifacts of the folder `pane` is in again now (the failure's Try Again).
    pub fn picker_relist(&mut self, pane: &str) {
        let dir = self.picker_dir(pane);
        self.plugins_asked.remove(&dir);
        self.bookmarks_asked.remove(pane);
        self.ask_plugins(false);
    }
    /// Everything `pane`'s picker searches.
    fn picker_items(&self, pane: &str) -> Vec<pane_picker::Item> {
        let (groups, artifacts) = self.picker_list(pane);
        let others: Vec<_> = self.picker_bookmarks(pane).into_iter().chain(artifacts).collect();
        pane_picker::every(&pane_picker::builtins(&self.agents), &groups, &others)
    }
    /// The rows `pane`'s picker shows while typing, best first.
    pub fn picker_hits(&self, pane: &str) -> Vec<pane_picker::Hit> {
        let query = self.pane_pickers.get(pane).map(|p| p.query.clone()).unwrap_or_default();
        pane_picker::rank(&self.picker_items(pane), &query)
    }
    /// The picker's state as a check reads it: the query, the rows shown, the selected row, the
    /// count text, whether the field has the keys, and the rects of the button row and the field.
    pub fn picker_json(&self, pane: &str) -> Option<serde_json::Value> {
        let picker = self.pane_pickers.get(pane)?;
        let total = self.picker_items(pane).len();
        let (groups, artifacts) = self.picker_list(pane);
        let (rows, shown) = if picker.query.is_empty() {
            (self.picker_wheel().into_iter().chain(self.picker_bookmarks(pane)).chain(groups.iter().flat_map(|g| g.items.clone())).chain(artifacts).collect::<Vec<_>>(), total)
        } else {
            let hits: Vec<_> = self.picker_hits(pane).into_iter().map(|h| h.item).collect();
            let n = hits.len();
            (hits, n)
        };
        let frame = |id: &str| self.controls.borrow().iter().rev().find(|c| c.agent == pane && c.id == id).map(|c| [f32::from(c.bounds.origin.x), f32::from(c.bounds.origin.y), f32::from(c.bounds.size.width), f32::from(c.bounds.size.height)]);
        Some(serde_json::json!({
            "query": picker.query, "dir": self.picker_dir(pane), "selected": picker.selected, "field_focused": picker.field_focused,
            "count": pane_picker::count(&picker.query, shown, total, &self.picker_at_rest(pane).name), "placeholder": pane_picker::PLACEHOLDER, "total": total,
            "groups": groups.iter().map(|g| serde_json::json!({"plugin": g.plugin, "title": g.title, "icon": g.icon, "panes": g.items.iter().map(|i| i.name.clone()).collect::<Vec<_>>()})).collect::<Vec<_>>(),
            "rows": rows.iter().map(|i| serde_json::json!({"id": i.id, "kind": i.kind.word(), "name": i.name, "tile": i.tile().name()})).collect::<Vec<_>>(),
            "buttons": self.picker_buttons(pane).iter().map(|(i, found)| serde_json::json!({"id": i.id, "enabled": found, "tile": i.tile().name()})).collect::<Vec<_>>(),
            "body": frame("picker-body"), "column": frame("picker-column"), "dir_rect": frame("picker-dir"), "button_row": frame("picker-buttons"), "field": frame("picker-field"), "artifact_error": self.picker_artifact_error(pane),
        }))
    }
    /// Open `item` in empty pane `pane`: Terminal and Browser set the kind, an agent starts, a
    /// plugin pane or an artifact shows.
    fn picker_open(&mut self, pane: &str, item: &pane_picker::Item) {
        match item.kind {
            pane_picker::Kind::Settings => self.set_kind(pane, NewPaneKind::Settings),
            pane_picker::Kind::Terminal => self.set_kind(pane, NewPaneKind::Terminal),
            pane_picker::Kind::Browser => self.set_kind(pane, NewPaneKind::Browser),
            pane_picker::Kind::Files => self.set_kind(pane, NewPaneKind::Files),
            pane_picker::Kind::Bookmark => {
                let (pane, url) = (pane.to_owned(), item.url().map(str::to_owned));
                self.send_layout(|req| ClientMsg::PaneSetKind { files: None, req: Some(req), pane, kind: NewPaneKind::Browser, artifact: None, scope: None, url, home: None, plugin: None });
            }
            pane_picker::Kind::Agent => self.ask_start_agent(pane, item.agent().unwrap_or_default()),
            pane_picker::Kind::Plugin => {
                if let Some((plugin, plugin_pane)) = item.id.trim_start_matches("plugin:").split_once('/') {
                    self.show_plugin(pane, plugin, plugin_pane);
                }
            }
            pane_picker::Kind::Artifact => {
                if let Some(info) = self.picker_artifact(pane, &item.id) {
                    self.show_artifact(pane, &info);
                }
            }
        }
    }
    fn picker_artifact(&self, pane: &str, id: &str) -> Option<ArtifactInfo> {
        self.artifacts.get(&self.picker_dir(pane))?.iter().find(|a| pane_picker::artifact_id(a) == id).cloned()
    }
    /// Quick button `n` (⌘n, from 1) of `pane`'s picker, when it is there and its agent was found.
    fn picker_button(&mut self, pane: &str, n: usize) -> bool {
        let Some((item, found)) = self.picker_buttons(pane).into_iter().nth(n.wrapping_sub(1)) else { return false };
        if found {
            self.picker_open(pane, &item);
        }
        true
    }
    /// Give the keys back to `pane`'s picker field (a press on the field).
    pub fn picker_focus_field(&mut self, pane: &str) {
        if let Some(picker) = self.pane_pickers.get_mut(pane) {
            picker.field_focused = true;
        }
        self.focus_pane(pane);
    }
    /// A key typed while empty pane `pane` has focus. Returns false when it has no picker or its
    /// field does not have the keys.
    fn picker_field_key(&mut self, pane: &str, key: &str) -> bool {
        let count = self.picker_hits(pane).len();
        let at_rest = self.picker_at_rest(pane);
        let Some(picker) = self.pane_pickers.get_mut(pane).filter(|p| p.field_focused) else { return false };
        match key {
            "escape" => picker.escape(),
            "up" => picker.move_by(-1, count),
            "down" => picker.move_by(1, count),
            // Return: the first tile at rest, the selected row while typing.
            "enter" => {
                let item = if picker.query.is_empty() {
                    Some(at_rest)
                } else {
                    let selected = picker.selected;
                    self.picker_hits(pane).into_iter().nth(selected).map(|h| h.item)
                };
                if let Some(item) = item {
                    self.picker_open(pane, &item);
                }
            }
            // The field's input edits the query; no other key reaches the pane under it.
            _ => {}
        }
        true
    }
    /// A row, chosen by Return or a click: the artifact's scope and name go to wheeld, never a path.
    fn show_artifact(&mut self, pane: &str, info: &ArtifactInfo) {
        if self.link != Link::Up {
            return;
        }
        self.send(&ClientMsg::PaneSetKind { files: None, home: None, req: None, pane: pane.to_owned(), kind: NewPaneKind::Web, artifact: Some(info.name.clone()), scope: Some(info.scope), url: None, plugin: None });
    }
    /// The kind of native view `leaf` is bound to: a browser, or a page wheeld serves, with its scope, name, path and the pane's directory (its store and scheme handler); none for any other pane.
    fn native_view_kind(&self, leaf: &Leaf) -> Option<String> {
        if leaf.kind == "browser" {
            return Some("browser".to_owned());
        }
        let page = leaf.served_page()?;
        Some(format!("web:{}:{}:{}:{}", page.scope, page.name, page.path, self.spaces.holding(&leaf.id).and_then(|s| s.pane_dir(&leaf.id)).unwrap_or_default()))
    }
    /// Whether `leaf` has no native view yet, or one of another kind.
    fn native_view_waits(&self, leaf: &Leaf) -> bool {
        self.native_view_kind(leaf).is_some_and(|kind| self.opened.get(&leaf.id) != Some(&kind))
    }
    /// Whether this window may make the native view of `pane` now: not in a parked client, for a
    /// quarantined pane or space, off the spaces grid, while the server is stopped from the menu or
    /// on an incompatible link.
    fn may_make_view(&self, pane: &str) -> bool {
        ViewGate {
            parked: self.parked,
            pane_isolated: self.quarantine.isolates_pane(pane),
            space_isolated: self.spaces.holding(pane).is_some_and(|s| self.quarantine.isolates_space(&s.id)),
            grid_off: self.grid_off(),
            server_stopped: !self.is_little() && self.server_stopped_notice(),
            incompatible: matches!(self.link, Link::Incompatible { .. }),
        }
        .allows()
    }
    /// Make `leaf`'s native view now, when the window may: the one place a view is made, with the crash guard told which pane first.
    fn open_native_view(&mut self, leaf: &Leaf) {
        let Some(kind) = self.native_view_kind(leaf) else { return };
        if !self.may_make_view(&leaf.id) {
            return;
        }
        crate::crash_guard::mark_pane(&leaf.id);
        let opening = std::time::Instant::now();
        match leaf.kind.as_str() {
            "browser" => self.native.open_browser(&leaf.id, leaf.url.as_deref().unwrap_or("about:blank"), self.endpoint.remote.as_ref().map(|r| r.id.as_str())),
            _ => {
                let Some(page) = leaf.served_page() else { return };
                let space = self.spaces.holding(&leaf.id);
                let cwd = space.and_then(|s| s.pane_dir(&leaf.id)).unwrap_or_default();
                self.native.open_artifact(&leaf.id, &page, space.map(|s| s.id.as_str()), cwd, &self.endpoint.daemon());
            }
        }
        wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &format!("pane {}: native {} view opened in {:.0} ms", leaf.id, leaf.kind, opening.elapsed().as_secs_f64() * 1000.));
        self.opened.insert(leaf.id.clone(), kind);
        // A view opened in place of another starts unplaced, so it is placed with the next frame.
        self.placed.remove(&leaf.id);
    }
    /// Make the view of `pane`, when the space on screen holds it and it waits for its frame (a frame makes one view), so a request that names it finds it made.
    fn open_waiting_view(&mut self, pane: &str) {
        let waiting = self.space().and_then(|s| s.shown().find(|l| l.id == pane)).filter(|l| self.native_view_waits(l)).cloned();
        if let Some(leaf) = waiting {
            self.open_native_view(&leaf);
        }
    }
    /// Load what this window draws for `pane` again: its page, its plugin script, its file tree and file (unsaved
    /// edits kept), or the settings.
    pub(super) fn reload_shown(&mut self, pane: &str) {
        self.log(format!("pane {pane}: reloading what this window shows"));
        self.open_waiting_view(pane);
        self.reload_embedded_page(pane);
        if self.opened.contains_key(pane) {
            self.native.reload(pane);
        }
        self.reload_plugin(pane);
        self.files_reload(pane);
        if self.spaces.shown_pane(pane).is_some_and(|l| l.kind == "settings") {
            self.ask_settings();
        }
    }
    /// Close the view of a pane that left, switched to a kind with no page view, or was
    /// backgrounded and is not pinned. A parked client draws no frame, so its layouts call this too.
    fn close_unkept_views(&mut self) {
        let pages: HashSet<String> = self.spaces.iter().flat_map(|s| s.all().filter(|l| l.pinned).chain(s.shown())).chain(self.solo_leaf()).filter(|l| self.native_view_kind(l).is_some()).map(|l| l.id.clone()).collect();
        for id in self.opened.keys().cloned().collect::<Vec<_>>() {
            if !self.awaiting_layout && !pages.contains(&id) {
                self.native.close(&id);
                self.opened.remove(&id);
                self.placed.remove(&id);
                self.browsers.remove(&id);
            }
        }
    }
    /// Give every web pane and every terminal pane (with a daemon terminal) its own native view,
    /// put each on its pane's body, hide the views of panes in other spaces, and close the views
    /// of panes no space has any more.
    /// A view in a layer has every card above it cut out of it, and its own card's resize corner.
    /// The plugin panes shown get their scripts here, as the pane host opened
    /// the views it was shown; each keeps running while its space is hidden.
    fn sync_native(&mut self, layers: &[Layer], warmed: bool, cx: &mut Context<Self>) {
        self.native_panes.clear();
        self.pages.clear();
        self.files.places.clear();
        // The first time a space with an empty pane is shown, its plugins are listed (a layout change lists them again).
        self.ask_plugins(false);
        let at = |r: Rect| [f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)];
        self.card_frames = layers.iter().filter_map(|l| l.card.as_ref().map(|c| c.frame)).collect();
        let over_all: Vec<Rect> = self.overlays().into_iter().map(|(r, _)| r).collect();
        let covered = self.picker_card.as_ref().map(|c| c.0.clone());
        self.native.cover(covered.as_slice());
        let area = self.grid_area();
        // A WKWebView costs the main thread 25 to 110 ms to make, so a frame makes one and the next frame the next.
        let mut views = metrics::ViewBudget::after(warmed);
        for (n, layer) in layers.iter().enumerate() {
            let over: Vec<[f64; 4]> = layers[n + 1..].iter().filter_map(|l| l.card.as_ref().map(|c| c.frame)).chain(layer.card.as_ref().map(|c| c.grip)).chain(over_all.iter().copied()).map(at).collect();
            for p in &layer.leaves {
                // A grid view sliding past the grid's edge, or under the zoomed pane, has those parts cut out too.
                let (cuts, gone) = if n == 0 { (self.grid_cuts(&p.leaf.id, area, &layer.leaves), crate::motion::apart(p.rect, area)) } else { (vec![], false) };
                let ring = self.ring_cuts().into_iter().chain(self.frame_cuts(&p.leaf.id, p.rect));
                let holes: Vec<[f64; 4]> = over.iter().copied().chain(cuts.into_iter().chain(ring).map(at)).collect();
                if self.quarantine.isolates_pane(&p.leaf.id) {
                    continue;
                }
                crate::crash_guard::mark_pane(&p.leaf.id);
                // A browser pane's view sits under the chrome GPUI draws, and gives way to the failure
                // card while a load has failed.
                let (top, failed) = match p.leaf.kind.as_str() {
                    "browser" => (TITLE + CHROME, self.browsers.get(&p.leaf.id).is_some_and(|s| s.failure.is_some())),
                    _ => (TITLE, false),
                };
                // Under Reduce Motion a grid view fades as its pane does, and a faded-out one hides.
                // The pane the folder picker is over dims under it.
                let dim = if covered.as_deref() == Some(p.leaf.id.as_str()) { 0.35 } else { 1. };
                let alpha = (if n == 0 { f64::from(self.grid_opacity(&p.leaf.id)) } else { 1. }) * f64::from(self.link_opacity()) * dim * self.scrim_dim();
                let failed = failed || gone || alpha <= 0.;
                let rect = [f64::from(p.rect.x), f64::from(p.rect.y + top), f64::from(p.rect.w), f64::from((p.rect.h - top).max(1.))];
                if self.host_plugin(&p.leaf.id) {
                    self.pages.insert(p.leaf.id.clone(), (rect, failed, holes, alpha));
                    continue;
                }
                // A Files pane's Quick Look view goes on its viewer, inside this rect (`sync_files_native`).
                if p.leaf.kind == "files" {
                    self.files.places.insert(p.leaf.id.clone(), (rect, failed, holes, alpha));
                    continue;
                }
                if self.native_view_kind(&p.leaf).is_none() {
                    continue;
                }
                if self.native_view_waits(&p.leaf) {
                    if !views.take(self.may_make_view(&p.leaf.id)) {
                        continue;
                    }
                    self.open_native_view(&p.leaf);
                    if !self.opened.contains_key(&p.leaf.id) {
                        continue;
                    }
                }
                if self.placed.get(&p.leaf.id).is_none_or(|(r, f, h, a)| (*r, *f, *a) != (rect, failed, alpha) || *h != holes) {
                    // Before `place`, which cuts with them.
                    self.native.hole_radii(&p.leaf.id, &self.hole_radii(&holes));
                    self.native.place(&p.leaf.id, rect, failed, &holes, alpha);
                    self.placed.insert(p.leaf.id.clone(), (rect, failed, holes.clone(), alpha));
                }
                self.native_panes.push(p.leaf.id.clone());
            }
        }
        // A pinned pane's page loads with no window showing it, hidden, and stays (`pane_pin`).
        let pinned: Vec<Leaf> = self.spaces.all().filter(|l| l.pinned && self.native_view_kind(l).is_some()).cloned().collect();
        let server = self.endpoint.server().to_owned();
        if self.solo.is_none() && !self.is_little() {
            for leaf in &pinned {
                if !self.native_view_waits(leaf) || !PINS.with_borrow(|p| p.may_load(&self.window_id, &server, &leaf.id)) || !views.take(self.may_make_view(&leaf.id)) {
                    continue;
                }
                self.open_native_view(leaf);
                if self.opened.contains_key(&leaf.id) {
                    self.native.place(&leaf.id, at(area), true, &[], 1.);
                    self.placed.insert(leaf.id.clone(), (at(area), true, vec![], 1.));
                    self.log(format!("pane {}: pinned, loaded unseen", leaf.id));
                }
            }
        }
        PINS.with_borrow_mut(|p| p.hold(&self.window_id, &server, pinned.iter().map(|l| l.id.as_str()).filter(|id| self.opened.contains_key(*id))));
        if views.waiting {
            self.redraw_in(0, cx);
        }
        // The view drawn over the grid area is its embeds' page, under what draws over every layer.
        if let Some(address) = self.view_drawn.clone() {
            self.pages.insert(address, (at(area), false, over_all.iter().copied().map(at).collect(), self.scrim_dim()));
        }
        let shown: HashSet<&String> = self.native_panes.iter().collect();
        let to_hide: Vec<(String, [f64; 4])> = self.placed.iter().filter(|(id, (_, hidden, _, _))| !shown.contains(id) && !hidden).map(|(id, (rect, _, _, _))| (id.clone(), *rect)).collect();
        for (id, rect) in to_hide {
            self.native.place(&id, rect, true, &[], 1.);
            self.placed.insert(id, (rect, true, vec![], 1.));
        }
        self.close_unkept_views();
        if self.address_edit.as_ref().is_some_and(|(pane, _)| self.spaces.shown_pane(pane).is_none()) {
            self.address_edit = None;
        }
        // A pane gone or of another kind ends its script.
        if !self.awaiting_layout {
            self.prune_plugins();
        }
    }
    /// The pointer moved anywhere in the window: what the root hears, and the capture layer while
    /// a drag holds the pointer.
    fn window_mouse_move(&mut self, e: &MouseMoveEvent, cx: &mut Context<Self>) {
        // The pointer becomes a hand over a transcript link, which lights and shows its card.
        // A move that does not move the pointer (one a redraw sends) leaves the hover as it is.
        let moved = self.links.pointer.replace(e.position) != Some(e.position);
        let hover = if !moved { self.links.hover.clone() } else if e.pressed_button.is_none() { self.hover_at(e.position) } else { None };
        if hover != self.links.hover {
            self.links.hover = hover;
            // The lit link is inside a cached pane body.
            self.invalidate_bodies(cx);
            cx.notify();
        }
        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
        let had = self.session_press.is_some() || self.session_drag.is_some() || self.space_press.is_some() || self.pane_press.is_some() || self.space_drag.is_some() || self.pane_drag.is_some() || self.hover.is_some();
        self.pointer_moved(x, y, e.pressed_button.is_some());
        // A drag that just started measures the windows it may land on, then aims again.
        if self.space_drag.as_ref().is_some_and(|d| d.by_pointer) && self.space_drag_world.is_none() {
            self.measure_space_drag(cx);
            self.move_space_drag(x, y);
        }
        if self.pane_drag.as_ref().is_some_and(|d| d.by_pointer) && self.pane_out.world.is_none() {
            self.measure_pane_drag(cx);
            self.move_pane_drag(x, y);
        }
        self.arm_pane_hold(cx);
        self.refresh_for_space_hover(cx);
        if had || self.hover.is_some() {
            cx.notify();
        }
        if self.drag.is_some() {
            self.move_drag(x, y);
            cx.notify();
        }
        if self.sidebar_resizing {
            // A release GPUI never saw ends the drag where it is.
            if e.pressed_button.is_none() {
                self.end_sidebar_edge();
            } else {
                self.move_sidebar_edge(x);
            }
            cx.notify();
        }
        if self.files.tree_drag.is_some() {
            // A release GPUI never saw ends the drag where it is.
            if e.pressed_button.is_none() {
                self.end_files_divider();
            } else {
                self.move_files_divider(x);
            }
            cx.notify();
        }
        if self.tray_drag.is_some() {
            if e.pressed_button.is_none() {
                self.tray_release(x, y);
            } else {
                self.tray_move(x, y);
            }
            cx.notify();
        }
        if self.card_drag.is_some() {
            // A release GPUI never saw ends the drag where it is.
            if e.pressed_button.is_none() {
                self.end_card_drag();
            } else {
                self.move_card(x, y);
            }
            cx.notify();
        }
        if self.pending_down.is_some() || self.selection.as_ref().is_some_and(|s| s.dragging) {
            self.pending_move = Some(e.position);
            cx.notify();
        }
    }
    /// The button came up anywhere in the window.
    pub(super) fn window_mouse_up(&mut self, e: &MouseUpEvent, cx: &mut Context<Self>) {
        self.end_drag();
        self.end_sidebar_edge();
        self.end_files_divider();
        self.end_card_drag();
        self.tray_release(f32::from(e.position.x), f32::from(e.position.y));
        self.pointer_up(cx);
        self.refresh_for_space_hover(cx);
        if self.pending_down.is_some() || self.selection.as_ref().is_some_and(|s| s.dragging) {
            self.pending_move = Some(e.position);
            self.pending_up = true;
            self.links.up_keys = links::held(&e.modifiers);
        }
        cx.notify();
    }
    /// One pane as the grid or a card draws it: its header, its body and its palette.
    /// An agent pane's body for `p`: the transcript, request card, composer and status line, and
    /// the composer's height.
    fn agent_body(&mut self, p: &Placed, window: &mut Window, cx: &mut Context<Self>) -> (gpui::Div, f32) {
        let r = p.rect;
        let chat_w = self.chat_width(p.leaf.agent.as_deref(), r.w);
        // The composer is as wide as the replies, and takes a pane narrower than their column whole.
        let box_w = if chat_w < r.w { chat_w - 2. * TRANSCRIPT_SIDE } else { chat_w };
        // A pane whose agent has not started yet shares no draft or scroll state with another.
        let agent = p.leaf.agent.as_deref();
        let harness = p.leaf.harness.as_deref().unwrap_or("");
        // An empty transcript shows the prompt and the Recent shortcut in place of the
        // column; rows arriving drop the shortcut's list, so the next empty one asks again.
        let empty = match agent {
            Some(a) if self.transcripts.get(a).is_some_and(|t| t.rows.is_empty()) && self.earlier_len(a) == 0 => Some(self.empty_conversation(&p.leaf.id, a, cx)),
            // Under earlier conversations the column draws the prompt and keeps the list.
            Some(a) if self.transcripts.get(a).is_some_and(|t| t.rows.is_empty()) => None,
            Some(a) => {
                self.conversations.recent.remove(a);
                None
            }
            None => None,
        };
        let raw = self.raw_context.contains(&p.leaf.id);
        // The config controls and the context ring sit in the button row under the draft (design §8.1).
        let extras = composer_extras_for(window, agent.and_then(|a| self.transcripts.get(a)), raw, box_w);
        let slot = agent.map_or(crate::voice::Slot::Composer, |a| self.voice_slot(a));
        let mut fit = self.composer_fit_for(window, agent, box_w);
        match slot {
            crate::voice::Slot::Composer => {}
            crate::voice::Slot::Pill => fit.height = voice::PILL,
            crate::voice::Slot::Hidden => fit.height = 0.,
        }
        let composer_h = fit.height;
        let look = self.composer_look_for(self.space_id.as_deref());
        let busy = agent.and_then(|a| self.transcripts.get(a)).is_some_and(Transcript::busy);
        let placeholder = crate::composer::placeholder(&look.placeholder, &self.pane_label(&p.leaf), busy, Some(self.keymap.symbol("dictate").as_str()).filter(|k| !k.is_empty()));
        let input = agent.map(|a| self.composer_input(a, &placeholder, window, cx));
        // The footer: a command's lines when `[chat.footer] command` is set, else items, a plugin's
        // or Wheel's own.
        let zone = agent.and_then(|a| self.zone_lines(a, false));
        let footer_h = footer_height(agent.and_then(|a| self.transcripts.get(a)));
        let footer_w = box_w - 2. * PAD - 2.;
        // Only the item row records what it drew, again each time it draws.
        if let Some(agent) = agent {
            self.footer_drawn.remove(agent);
        }
        let footer_row_of_items = match agent {
            Some(agent) if zone.is_none() => Some(self.footer_items_row(&p.leaf.id, agent, harness, footer_w, footer_h, window, cx).into_any_element()),
            _ => None,
        };
        let reply_w = chat_w - 2. * (PAD + TRANSCRIPT_SIDE);
        if let Some(column) = agent.and_then(|a| self.columns.get_mut(a)) {
            column.width = reply_w;
        }
        let t = agent.and_then(|a| self.transcripts.get(a));
        let column = agent.and_then(|a| self.columns.get(a).map(|c| (a.to_owned(), c.state.clone(), c.font))).map(|(a, state, font)| {
            let pane = p.leaf.id.clone();
            rem::RemScope::new(px(crate::transcript::chat_rem(font.size))).size_full().font_family(font.family).line_height(gpui::relative(font.line_height as f32))
                .child(list(state, cx.processor(move |this, ix, _, cx| {
                    // The list lays its rows out after the body returned; they record into its pane.
                    this.enter_scope(&pane);
                    let item = this.column_item(&a, ix, cx);
                    this.enter_scope(scoped::SHELL);
                    div().w_full().flex().justify_center().child(div().w_full().max_w(px(reply_w)).child(item)).into_any_element()
                })).size_full())
        });
        let focused = self.keyboard_target().as_ref() == Some(&p.leaf.id);
        let menu = self.menu.clone().filter(|(a, _)| Some(a.as_str()) == agent).map(|(_, o)| o);
        // Directly above the composer, where a person answering has their hands: this agent's oldest waiting request.
        let body = r.h - TITLE - 2. * PAD;
        let card_w = box_w - 2. * PAD;
        let card_h = self.card_height(agent, body, fit.height, card_w);
        let card = agent.and_then(|a| self.composer_perm(a).map(|(position, perm)| (a, position, perm))).map(|(a, position, perm)| {
            let foreign = (perm.agent != a).then(|| self.spaces.showing(perm.agent.as_str()).next().map_or(perm.agent.clone(), |l| self.pane_label(l)));
            self.mcp_width.set(card_w);
            let mcp = self.perm_mcp(perm, card_w);
            let logo = self.mcp_logo(perm, cx);
            perms::perm_card(perm, self.perm_tool(perm).as_ref(), position, self.perms.len(), focused, foreign.as_deref(), card_h, mcp.as_ref(), logo, &self.controls, cx)
        });
        let asking = card.is_some();
        let (rows, at, prefix) = agent.map(|a| self.command_matches(a, harness)).unwrap_or_default();
        let typing = slot == crate::voice::Slot::Composer;
        let rows = if typing { rows } else { vec![] };
        // What the pane holds over the docked pill, the footer and one line of transcript.
        let voice_room = body - LABEL - voice::PILL - COMPOSER_ABOVE - footer_height(agent.and_then(|a| self.transcripts.get(a))) - STACK_GAPS - STATUS_LINE;
        let voice_prompt_h = self.voice_prompt_height(slot, voice_room);
        let prompt_h = if typing { composer::dictation_prompt_height(&self.speech.dictation, agent) } else { voice_prompt_h };
        let mention = agent.filter(|_| typing && rows.is_empty()).and_then(|a| self.mention_matches(a).map(|(listed, at)| (a, listed, at)));
        let list_h = composer::command_list_height(rows.len()) + mention::list_height(mention.as_ref().map(|(_, listed, _)| listed.len())) + prompt_h;
        let list = agent.zip(prefix).filter(|_| !rows.is_empty()).map(|(a, prefix)| composer::command_list(a, harness, &rows, at, prefix, &self.controls, cx))
            .or_else(|| mention.map(|(a, listed, at)| {
                let query = self.drafts.get(&self.keys.of(a)).and_then(|d| crate::pane_mention::query(d)).unwrap_or_default().to_owned();
                self.mention_list(a, &listed, at, &query, cx)
            }));
        let prompt = agent.filter(|_| prompt_h > 0.).map(|a| if typing { composer::dictation_prompt(a, &self.speech.dictation, &self.speech.manage.chosen, &self.controls, cx) } else { self.voice_prompt(a, cx) });
        let list = match (list, prompt) {
            (Some(list), Some(prompt)) => Some(div().flex_none().flex().flex_col().child(list).child(prompt)),
            (list, prompt) => list.or(prompt),
        };
        // wheeld's refusal, else dictation's note, drawn grey.
        let refusal = agent.and_then(|a| self.composer_errors.get(&self.keys.of(a))).cloned();
        let note = agent.filter(|_| refusal.is_none()).and_then(|a| self.dictation_note(a));
        let muted = note.is_some();
        let error = refusal.or(note);
        let error = error.as_deref();
        let tasks = self.task_parts(&p.leaf.id, agent, crate::running::corner_fits(r.w - 2. * PAD, reply_w), cx);
        let footer = FooterRow { items: footer_row_of_items, zone, height: footer_h, loading: agent.filter(|a| t.is_none_or(|t| t.footer.is_none()) && self.footer_texts(a).is_empty()).map(|_| self.footer_skeleton(self.space_id.as_deref())) };
        let chips_h = if typing { self.above_composer_height(agent, box_w - 2. * PAD) } else { 0. };
        let hint = agent.filter(|_| typing).and_then(|_| composer::hint_line(&look.hint));
        let snippets = agent.and_then(|a| composer::snippet_row(a, &p.leaf.id, &look.snippets, &self.controls, cx));
        let chips = agent.zip(agent.and_then(|a| self.attachments.get(&self.keys.of(a)))).filter(|(_, tray)| !tray.is_empty()).map(|(a, tray)| composer::attachment_chips(a, tray, box_w - 2. * PAD, || title::symbol(&self.symbols, "doc", 14., crate::racks::TEXT_SECONDARY), &self.controls, cx));
        let plus = agent.map(|a| {
            let items = self.plus_items(a);
            let button = composer::plus_button(a, menu.as_deref() == Some(composer::PLUS_MENU), self.menu_at, &items, title::symbol(&self.symbols, "plus", 14., crate::racks::TEXT_PRIMARY), &self.controls, cx);
            self.guarded(&format!("plus-{a}"), button)
        });
        // Hidden while a request waits (HANDOFF.md §4.6): the card's buttons answer, and ⌘. still stops.
        let stop = agent.filter(|_| !asking).map(|a| {
            let state = crate::composer::right_button(busy, self.holds_message(a), self.voice_offered());
            let (symbol, color) = composer::right_symbol(state);
            let button = composer::right_button(a, &p.leaf.id, state, title::symbol(&self.symbols, symbol, 11., color), &self.controls, cx);
            self.guarded(&format!("round-{a}"), button)
        });
        let mic = agent.map(|a| {
            let (symbol, color) = composer::mic_symbol(&self.speech.dictation, a);
            let button = composer::mic_button(a, &self.speech.dictation, title::symbol(&self.symbols, symbol, 15., color), &self.controls, cx);
            self.guarded(&format!("mic-{a}"), button)
        });
        // As tall as the row's buttons.
        let config: Vec<gpui::AnyElement> = agent.map(|a| {
            let mut config = Vec::new();
            if row_model(t).is_none() && t.is_none_or(|t| t.config.is_empty()) {
                // The session has not reported its config yet: a shimmer where the chip will be.
                config.push(skeleton("config-skeleton", 0, 96., composer::ROW_BUTTON).into_any_element());
            }
            if let Some(model) = row_model(t) {
                let tile = Some(self.pane_tile(header::kind_tile("agent", Some(harness)), 14., 3., 0., cx));
                let chip = config_control(&p.leaf.id, a, model, tile, t.is_some_and(|t| t.busy()), menu.as_deref(), self.menu_at, &self.account_rows(a), &self.controls, cx).h(px(composer::ROW_BUTTON));
                config.push(self.guarded(&format!("config-{a}-{}", model.id), chip).into_any_element());
            }
            let icon = title::symbol(&self.symbols, "sliders-horizontal", 15., crate::racks::TEXT_PRIMARY);
            let symbols = self.symbols.clone();
            let lock = move || title::symbol(&symbols, "lock", 12., crate::racks::TEXT_TERTIARY);
            let button = composer::settings_button(a, menu.as_deref() == Some(composer::SETTINGS_MENU), &row_settings(t), t.is_some_and(|t| t.busy()), icon, &lock, &self.controls, cx);
            config.push(self.guarded(&format!("settings-{a}"), button).into_any_element());
            config
        }).unwrap_or_default();
        // The pill in the voiced pane carries the agent's config controls (its model chip).
        let (voice, config) = match (slot, agent) {
            (crate::voice::Slot::Pill, Some(a)) => (Some(self.voice_pill(a, None, config, voice_prompt_h > 0., cx)), vec![]),
            _ => (None, config),
        };
        let ring = agent.map(|a| context_ring(&p.leaf.id, a, t, raw, extras.figure, &self.controls, cx));
        let over = cx.has_active_drag() && agent.is_some_and(|a| self.file_drag.as_ref().is_some_and(|(held, _)| held == a));
        let lightbox = agent.and_then(|_| {
            let close = title::symbol(&self.symbols, "xmark", 12., crate::racks::TEXT_PRIMARY).map_or_else(|| div().child("\u{2715}").into_any_element(), IntoElement::into_any_element);
            let (client, pane) = (cx.entity().downgrade(), p.leaf.id.clone());
            let pressed = move |_: &mut Window, cx: &mut App| {
                let _ = client.update(cx, |this, cx| {
                    this.focus_pane(&pane);
                    cx.notify();
                });
            };
            // A divider or sidebar drag is followed by the window's own handlers, which the overlay would hide.
            self.diagrams.lightbox.overlay(&p.leaf.id, (r.w - 2. - 2. * PAD, body), self.drag.is_none(), pressed, close)
        });
        (agent_pane(&p.leaf.id, agent, column, empty, body, card, card_h + list_h + chips_h + tasks.height, list, tasks, Attach { hint, snippets, chips, plus, over }, Composer { width: box_w - 2. * PAD, fit, input, error, muted, config, ring, mic, stop, voice, hidden: slot == crate::voice::Slot::Hidden }, footer, &self.controls, cx).children(lightbox), composer_h)
    }
    /// Draw pane `pane`'s body, for its cached view: what it records while drawing replaces what it
    /// recorded last time it drew.
    pub(super) fn draw_body(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        timing::span(&pane.into(), None, || self.draw_body_here(pane, window, cx))
    }
    fn draw_body_here(&mut self, pane: &str, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let page = self.bodies.pages.get(pane).copied();
        let placed = self.bodies.placed.get(pane).cloned();
        if page.is_none() && placed.is_none() {
            return div();
        }
        self.controls.clear(pane);
        self.drawn.clear(pane);
        self.pictures.clear(pane);
        self.wraps.buttons.clear(pane);
        self.diagrams.lightbox.unhost(pane);
        self.card_slots.clear(pane);
        self.enter_scope(pane);
        let body = match (page, placed) {
            (Some((w, h)), _) => self.draw_page(pane, w, h, window, cx),
            (None, Some(p)) => {
                // The bodies it makes (its status line's page) are its own, kept while it replays; else the next replay drops them.
                self.bodies.drawing(pane);
                let (body, composer_h) = self.agent_body(&p, window, cx);
                self.bodies.drew();
                self.bodies.composer_h.insert(pane.to_owned(), composer_h);
                body
            }
            (None, None) => unreachable!(),
        };
        self.enter_scope(scoped::SHELL);
        *self.bodies.draws.entry(pane.to_owned()).or_default() += 1;
        body
    }
    /// What draws from now on records into `scope`: a pane's body, or the window's own frame.
    fn enter_scope(&self, scope: &str) {
        self.controls.enter(scope);
        self.drawn.enter(scope);
        self.pictures.enter(scope);
        self.wraps.buttons.enter(scope);
        self.card_slots.enter(scope);
    }
    /// Anything that notifies a client may change what an agent body shows, so every agent body
    /// draws again, and a plugin page whose own state changed; a notify that reaches only a body
    /// (its working arc, its scroll) redraws that body alone.
    pub fn observe_bodies(client: &gpui::Entity<Client>, cx: &mut App) {
        client.update(cx, |_, cx| cx.observe_self(|client: &mut Client, cx| client.invalidate_changed_bodies(cx)).detach());
        client.update(cx, |_, cx| Self::log_frame_summaries(cx));
        client.update(cx, |_, cx| Self::tick_usage_strip(cx));
    }
    /// Once a minute, what the window drew in it goes to the app log.
    fn log_frame_summaries(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(60)).await;
            let Ok(line) = this.update(cx, |this, _| this.metrics.borrow_mut().summary()) else { return };
            if let Some(line) = line {
                wheel_gpui_core::applog::info(wheel_gpui_core::applog::area::UI, &line);
            }
        })
        .detach();
    }
    /// Every pane body draws again on the next frame.
    pub fn invalidate_bodies(&mut self, cx: &mut App) {
        self.bodies.mark(|_| true, |_| true, cx);
    }
    /// The window was notified: every agent body draws again, and each plugin page whose own
    /// state changed since the last notify.
    pub fn invalidate_changed_bodies(&mut self, cx: &mut App) {
        let changed = self.plugins.take_changed();
        // A notify may be an embedded terminal's selection, scroll or cursor.
        let embedding = self.term_embed_hosts(None);
        self.bodies.mark(|_| true, |pane| changed(pane) || embedding.contains(pane), cx);
    }
    fn pane_element(&mut self, p: &Placed, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        let r = p.rect;
        let native = self.native_panes.contains(&p.leaf.id);
        crate::crash_guard::mark_pane(&p.leaf.id);
        let key: Rc<str> = p.leaf.id.as_str().into();
        timing::label(&key, self.plugins.get(&p.leaf.id).map_or(p.leaf.kind.as_str(), |h| h.runs.0.as_str()));
        let body = timing::span(&key, None, || if self.quarantine.isolates_pane(&p.leaf.id) { self.quarantine_card(&p.leaf.id, &p.leaf.kind, cx) } else { match p.leaf.kind.as_str() {
            "browser" if native => {
                let state = self.browsers.get(&p.leaf.id).cloned().unwrap_or_default();
                let editing = self.address_edit.as_ref().filter(|(pane, _)| pane == &p.leaf.id).map(|(pane, d)| self.field_element(&fields::FieldId::Address(pane.clone()), d));
                let mut body = div().flex().flex_col().w(px(r.w)).h(px(r.h - TITLE)).overflow_hidden().child(browser::chrome(&p.leaf.id, &state, r.w, editing, &self.controls, cx));
                if let Some(failure) = &state.failure {
                    body = body.child(div().flex_1().min_h(px(0.)).w(px(r.w)).overflow_hidden().child(browser::failure_card(&p.leaf.id, failure, &self.controls, cx)));
                }
                body
            }
            "terminal" if p.leaf.term.is_some() => self.term_element(&p.leaf.id, terminal::body_of(r)[3], window, cx),
            "files" => {
                let [_, _, w, h] = terminal::body_of(r);
                self.files_body(&p.leaf.id, (w, h), cx)
            }
            "settings" => {
                let [_, _, w, h] = terminal::body_of(r);
                div().w(px(w)).h(px(h)).child(self.settings_pane(w, window, cx))
            }
            "plugin" if self.plugins.contains_key(&p.leaf.id) => {
                let [_, _, w, h] = terminal::body_of(r);
                div().child(self.page_view(&p.leaf.id, (w, h), cx))
            }
            _ if native => div(),
            // The body draws as a cached view of its own (`body.rs`); the frame and header draw here.
            "agent" => div().child(self.bodies.view(p, (r.w - 2. - 2. * PAD, r.h - TITLE - 2. * PAD), cx)),
            // The picker draws over the body (`picker_element`).
            "empty" => div(),
            other => div().child(format!("unimplemented: {other} pane\n{}", p.leaf.label)),
        } });
        let body = timing::timed(key, None, body.into_any_element());
        let focused = self.focus.current.as_ref() == Some(&p.leaf.id);
        div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).bg(rgb(crate::racks::PANE_BG)).rounded(px(crate::racks::desktop::PANE_RADIUS)).overflow_hidden()
            .border_1().border_color(rgb(if self.fed(&p.leaf.id) { crate::racks::STOPPED } else if focused { self.focus_colour() } else { crate::racks::PANE_BORDER }))
            .on_mouse_down(MouseButton::Left, cx.listener({
                let id = p.leaf.id.clone();
                // A press in an agent pane's transcript band starts a pointer selection.
                let agent = p.leaf.agent.clone().filter(|_| p.leaf.kind == "agent");
                let harness = p.leaf.harness.clone().unwrap_or_default();
                move |this, e: &MouseDownEvent, _, cx| {
                    // Read at the press from what the body drew last, which a cached body did not redo.
                    let composer_h = this.bodies.composer_h.get(&id).copied().unwrap_or(COMPOSER);
                    let listed = agent.as_deref().map_or(0, |a| this.command_matches(a, &harness).0.len());
                    let chat_w = this.chat_width(agent.as_deref(), r.w);
                    let card_w = if chat_w < r.w { chat_w - 2. * TRANSCRIPT_SIDE } else { chat_w } - 2. * PAD;
                    let card_h = this.card_height(agent.as_deref(), r.h - TITLE - 2. * PAD, composer_h, card_w) + composer::command_list_height(listed) + agent.as_deref().map_or(0., |a| mention::list_height(this.mention_open(a, &harness)))
                        + composer::dictation_prompt_height(&this.speech.dictation, agent.as_deref())
                        + this.above_composer_height(agent.as_deref(), r.w - 2. * PAD);
                    let footer_h = footer_height(agent.as_deref().and_then(|a| this.transcripts.get(a)));
                    let band = (r.y + TITLE + PAD + LABEL)..(r.y + r.h - PAD - composer_h - footer_h - STACK_GAPS - card_h);
                    this.press(format!("pane {id} at {:?}", e.position));
                    this.focus_pane(&id);
                    this.menu = None;
                    // A press outside the address field ends its edit; the field stops this event.
                    if this.address_edit.take().is_some() {
                        this.native.focus(&id);
                    }
                    this.files.path_edit = None;
                    // A press in the band starts a selection; one anywhere else drops the old one.
                    if let Some(agent) = &agent
                        && band.contains(&f32::from(e.position.y))
                        // A drag over an open picture pans it.
                        && !this.diagrams.lightbox.is_open(&id)
                    {
                        this.pending_down = Some((agent.clone(), e.position));
                    } else {
                        this.selection = None;
                    }
                    cx.notify();
                }
            }))
            .child(div().h(px(TITLE)).w(px(r.w)).pl(px(panes::HEADER_LEAD - panes::HANDLE_PAD)).pr(px(6.)).gap(px(7.)).text_size(rems(12.5 / 16.)).font_weight(FontWeight::MEDIUM).text_color(rgb(crate::racks::TEXT_PRIMARY)).flex().items_center().justify_between().overflow_hidden()
                .on_mouse_down(MouseButton::Left, cx.listener({
                    let id = p.leaf.id.clone();
                    move |this, e: &MouseDownEvent, _, cx| {
                        let (x, y) = (f32::from(e.position.x), f32::from(e.position.y));
                        // A control-click asks for the pane menu, as a right press does.
                        if e.modifiers.control {
                            cx.stop_propagation();
                            this.focus_pane(&id);
                            this.open_pane_menu(&id, x, y);
                            cx.notify();
                            return;
                        }
                        // A one-pane card's header moves the card; any other pane moves only by its handle.
                        if this.alone_in_card(&id) {
                            this.card_press(&id, false, x, y);
                        }
                    }
                }))
                .on_mouse_down(MouseButton::Right, cx.listener({
                    let id = p.leaf.id.clone();
                    move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.focus_pane(&id);
                        this.open_pane_menu(&id, f32::from(e.position.x), f32::from(e.position.y));
                        cx.notify();
                    }
                }))
                .child({
                    // With an error beside it the title keeps its own width and the error gives way first.
                    let failed = self.plugin_error(&p.leaf).is_some();
                    let title = div().relative().min_w(px(0.)).overflow_hidden().whitespace_nowrap().flex_initial();
                    let title = {
                    let named = p.leaf.name.clone().or_else(|| p.leaf.title.as_deref().map(|t| self.link_chips.named(t)));
                    if let Some(rn) = self.rename.as_ref().filter(|rn| rn.pane.as_deref() == Some(p.leaf.id.as_str())) {
                        // The input has no width of its own.
                        let field = div().w(px(220.)).max_w_full().h(px(TITLE - 6.)).px(px(4.)).rounded_sm().bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::ACCENT)).overflow_hidden().whitespace_nowrap().flex().items_center()
                            .child(self.field_element(&fields::FieldId::SpaceName, &rn.draft));
                        let field = if rn.error.is_some() { field.border_color(rgb(crate::racks::STOPPED)) } else { field };
                        title.child(field).child(recorded(&p.leaf.id, "pane-title", &self.controls)).into_any_element()
                    } else {
                    let pane = p.leaf.id.clone();
                    let title = title.id(gpui::ElementId::Name(format!("pane-title-{pane}").into())).on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        // A double click names the pane; a single press goes on to the handle's drag.
                        if e.click_count == 2 && this.server_has("pane_rename") {
                            cx.stop_propagation();
                            this.begin_pane_rename(&pane);
                            cx.notify();
                        }
                    }));
                    title.child(match (p.leaf.kind.as_str(), self.browsers.get(&p.leaf.id)) {
                        _ if p.leaf.mirror.is_some() => p.leaf.mirror.as_ref().map(|m| m.title.clone()).unwrap_or_default(),
                        _ if named.is_some() => format!("{} · {}", named.unwrap_or_default(), p.leaf.id),
                        ("browser", Some(state)) => format!("{} · {}", browser::title(state), p.leaf.id),
                        ("plugin", _) => format!("{} · {}", p.leaf.label, p.leaf.id),
                        ("empty", _) => format!("{} · {}", crate::tray::NEW_PANE, p.leaf.id),
                        _ => format!("{} · {}", p.leaf.kind, p.leaf.id),
                    }).child(recorded(&p.leaf.id, "pane-title", &self.controls)).into_any_element()
                    }
                    };
                    let tile = self.pane_tile(header::tile(&p.leaf), crate::racks::desktop::PANE_TILE, 4., 6., cx);
                    let mark = p.leaf.status.as_ref().and_then(|s| self.tile_mark(s, format!("pane-dot-{}", p.leaf.id)));
                    let handle = self.pane_handle(&p.leaf.id, &self.pane_label(&p.leaf), tile, mark, title, (r.x, r.y), cx);
                    if failed { handle.flex_none().max_w(px(r.w * 0.6)) } else { handle.flex_initial() }
                })
                // The `[chat.header]` command's line, right of the title, giving way before the title does.
                .children(p.leaf.agent.as_deref().filter(|_| p.leaf.kind == "agent").and_then(|a| self.zone_lines(a, true).map(|lines| (a, lines))).map(|(a, lines)| {
                    div().relative().ml_2().min_w(px(0.)).flex_shrink(1.).overflow_hidden().whitespace_nowrap().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY))
                        .children(lines.first().map(|runs| zone_line(runs)))
                        .child(recorded(a, "header:zone", &self.controls))
                }))
                .when(self.plugin_error(&p.leaf).is_none(), |d| d.child(div().flex_1()))
                .children(p.leaf.mirror.as_ref().map(|m| {
                    // A mirror's header shows its source in one click.
                    let (pane, source) = (p.leaf.id.clone(), m.source.clone());
                    let icon = self.symbol("arrow.up.forward.square", 11., crate::racks::TEXT_CODE).unwrap_or_else(|| div().text_xs().child("↗").into_any_element());
                    div().id(gpui::ElementId::Name(format!("hdr-mirror-source-{pane}").into())).relative().ml_1().w(px(18.)).h(px(18.)).flex_none().rounded_sm().flex().items_center().justify_center().cursor_pointer()
                        .hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED))).tooltip(crate::tooltip::tip("Show the source pane")).child(icon)
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                            cx.stop_propagation();
                            this.log(format!("mirror {pane}: show source {source}"));
                            this.show_pane(&source);
                            cx.notify();
                        }))
                        .child(recorded(&p.leaf.id, "mirror-source", &self.controls))
                }))
                .children(self.plugin_error(&p.leaf).map(|error| {
                    div().id(gpui::ElementId::Name(format!("plugin-error-{}", p.leaf.id).into())).relative().ml_2().flex_1().min_w(px(0.)).overflow_hidden().whitespace_nowrap().text_ellipsis()
                        .text_color(rgb(crate::racks::STOPPED)).tooltip(crate::tooltip::tip(&error)).child(error).child(recorded(&p.leaf.id, "plugin-error", &self.controls))
                }))
                .child(self.header_buttons(&p.leaf.id, self.header_level_for(&p.leaf, r.w), cx)))
            .child(if (p.leaf.kind == "browser" && native) || (p.leaf.kind == "terminal" && p.leaf.term.is_some()) || (p.leaf.kind == "plugin" && self.plugins.contains_key(&p.leaf.id)) || p.leaf.kind == "files" { div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(body) } else { div().p_2().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(body) })
            .children((p.leaf.kind == "empty" && !self.quarantine.isolates_pane(&p.leaf.id)).then(|| self.picker_element(&p.leaf.id, r.w, r.h - TITLE, cx)))
            .children(self.view_float(&p.leaf, r.w, cx))
            // A watched pane is framed in red, a second line inside the card's makes it 2 pt.
            .children(self.fed(&p.leaf.id).then(|| div().absolute().left_0().top_0().w(px(r.w - 2.)).h(px(r.h - 2.)).rounded(px(crate::racks::desktop::PANE_RADIUS - 1.)).border(px(focus_ring::WATCHED - 1.)).border_color(rgb(crate::racks::STOPPED))))
    }
    /// The strip along the top of a card of two or more panes, which moves the card.
    fn card_strip(&self, card: &Card, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let (s, pane) = (card.strip?, card.panes.first().cloned().unwrap_or_default());
        Some(div().absolute().left(px(s.x)).top(px(s.y)).w(px(s.w)).h(px(s.h)).occlude().cursor_grab().flex().items_center().justify_center()
            .child(div().w(px(28.)).h(px(4.)).rounded_full().bg(rgb(crate::racks::TEXT_TERTIARY)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.focus_pane(&pane);
                this.card_press(&pane, false, f32::from(e.position.x), f32::from(e.position.y));
                cx.notify();
            })))
    }
    /// A card's resize corner, over its panes and their views.
    fn card_grip(&self, card: &Card, cx: &mut Context<Self>) -> gpui::Div {
        let (g, pane) = (card.grip, card.panes.first().cloned().unwrap_or_default());
        div().absolute().left(px(g.x)).top(px(g.y)).w(px(g.w)).h(px(g.h)).occlude().cursor_crosshair()
            .child(div().absolute().right(px(3.)).bottom(px(3.)).w(px(7.)).h(px(7.)).border_r_2().border_b_2().border_color(rgb(crate::racks::TEXT_TERTIARY)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.card_press(&pane, true, f32::from(e.position.x), f32::from(e.position.y));
                cx.notify();
            }))
    }
}

/// The shade and shadow under a card's panes; it takes every press, so none reaches the grid under it.
fn card_backdrop(card: &Card) -> gpui::Div {
    let f = card.frame;
    div().absolute().left(px(f.x - 1.)).top(px(f.y - 1.)).w(px(f.w + 2.)).h(px(f.h + 2.)).rounded(px(CARD_RADIUS)).bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::MENU_BORDER)).shadow_lg().occlude()
}
/// The gap between two panes, which a press drags. It paints nothing, so the gap shows the window's ground, as Rex's does.
fn divider_element(d: &Divider, cx: &mut Context<Client>) -> gpui::Div {
    let (split, horizontal, parent, r) = (d.split.clone(), d.horizontal, d.parent, d.rect);
    let bar = div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h))
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            this.drag = Some((split.clone(), horizontal, parent));
            cx.notify();
        }));
    if horizontal { bar.cursor_col_resize() } else { bar.cursor_row_resize() }
}

impl Render for Client {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.follow_focus(window, cx);
        let frame_began = std::time::Instant::now();
        timing::begin_frame();
        holes::begin();
        let mut stages = metrics::Stages::begin(frame_began);
        let v = window.viewport_size();
        self.win.viewport = (f32::from(v.width), f32::from(v.height));
        self.win.fullscreen = window.is_fullscreen();
        self.sync_tasks();
        // A file drag that left the window (GPUI's `FileDropEvent::Exited` sends no mouse event)
        // leaves no files held over a composer.
        if !cx.has_active_drag() && self.file_drag.is_some() {
            self.set_file_drag(None, cx);
        }
        // Voice mode ends once its pane is gone; off screen it floats (`voice_float`) and goes on.
        if self.voice.as_ref().is_some_and(|s| self.spaces.holding(&s.pane).is_none()) {
            self.close_voice();
        }
        // Before the layers: a motion ending between the two would let `sync_terms` send the
        // grid of a frame drawn mid-motion, then the end's grid on the next frame.
        let moving = self.tick_motion(window, cx);
        // Before anything that draws or places a pane: the whole frame reads one restart state.
        self.tick_restart(cx);
        let layers = self.layers();
        if std::mem::take(&mut self.close_window_requested) {
            window.remove_window();
        }
        self.refresh_for_space_hover(cx);
        if window.is_window_active() && !self.is_little() {
            let id = self.window_id.clone();
            crate::windows::with(|r| r.focused = Some(id));
        }
        self.publish();
        let title = self.window_title();
        if title != self.win.title_set {
            self.win.title_set = title;
            // After this frame paints: AppKit retitling the window re-tiles its titlebar, 4 ms a space switch would wait on.
            cx.spawn_in(window, async move |this, cx| {
                this.update_in(cx, |this, window, _| window.set_window_title(&this.win.title_set)).ok();
            })
            .detach();
        }
        self.sync_routed();
        // An address edit ends when the keyboard left the GPUI view: a click on the page or on a
        // terminal goes to AppKit's first responder, which GPUI never sees.
        if self.address_edit.is_some() && self.native.status()["root_focused"] != true {
            self.address_edit = None;
        }
        crate::crash_guard::mark_space(self.space_id.as_deref().unwrap_or(""));
        self.sync_mode();
        self.sync_view_badges();
        let view = self.sync_view_host();
        stages.mark("shell");
        let space_held = self.space_id.as_deref().is_some_and(|s| self.quarantine.isolates_space(s));
        // A quarantined space opens none of its views and draws its card in place of its panes.
        let grid_off = self.grid_off();
        // While the server is stopped from the menu, the window says so in place of the grid.
        let server_stopped = !self.is_little() && self.server_stopped_notice();
        let layers = if space_held || grid_off || server_stopped { vec![] } else { layers };
        self.view_drawn = view.filter(|_| !self.is_little() && !space_held && !server_stopped && !matches!(self.link, Link::Incompatible { .. }));
        let leaves: Vec<Placed> = layers.iter().flat_map(|l| l.leaves.iter().cloned()).collect();
        self.grid_drawn = layers.first().map(|l| l.leaves.iter().map(|p| (p.leaf.id.clone(), p.rect)).collect()).unwrap_or_default();
        self.tick_ring(&layers, window, cx);
        self.drawn_now = leaves.iter().map(|p| p.leaf.id.clone()).collect();
        if self.solo.is_none() {
            self.last_sizes.extend(leaves.iter().map(|p| (p.leaf.id.clone(), (p.rect.w, p.rect.h))));
            self.last_sizes.retain(|pane, _| self.spaces.holding(pane).is_some());
        }
        let mut warmed = false;
        if self.spaces.all().any(|l| l.kind == "browser" || l.served_page().is_some()) {
            // Started after this frame, which then makes no view: the two never share a frame.
            warmed = !std::mem::replace(&mut self.web_warmed, true);
            if warmed {
                cx.spawn(async move |this, cx| {
                    let _ = this.update(cx, |client, _| client.native.warm_web());
                })
                .detach();
            } else {
                self.native.warm_web();
            }
        }
        self.place_picker_card(&layers);
        self.sync_native(&layers, warmed, cx);
        self.sync_sound(cx);
        stages.mark("sync_native");
        self.count_drawn_embeds();
        stages.mark("count_embeds");
        self.recount_embeds_after_paint(window, cx);
        stages.mark("recount_embeds");
        self.sync_terms(&layers, window);
        stages.mark("sync_terms");
        self.sync_card_views();
        self.sync_agents(Self::agents_of(&leaves));
        let hosts = self.embed_hosts(&leaves);
        let embedded = self.embed_agents(&hosts);
        let drawn: Vec<String> = Self::agents_of(&leaves).into_iter().chain(embedded.iter().cloned()).collect();
        self.sync_agents(embedded);
        self.tell_reconnected(&drawn);
        self.sync_embed_slots(&hosts);
        self.restage_near_embeds(cx);
        stages.mark("embeds");
        self.frames += 1;
        self.settle_selection();
        if let Some((agent, address, keys)) = self.links.pending.take() {
            self.open_link(&agent, &address, keys, cx);
        }
        self.ask_probes();
        self.ask_images(cx);
        self.sync_columns();
        stages.mark("sync_columns");
        self.fill_selection_texts(cx);
        // Taken before this frame clears what the last one drew: the card goes where its link was.
        let link_card = self.link_card(cx);
        self.drawn.clear(scoped::SHELL);
        self.pictures.clear(scoped::SHELL);
        self.wraps.buttons.clear(scoped::SHELL);
        self.check_client_update();
        self.tick_pairing(cx);
        self.tick_procs(cx);
        self.tick_preview(cx);
        self.sync_fields(window, cx);
        self.tick_files(cx);
        self.sync_files(window, cx);
        self.sync_files_native();
        stages.mark("files");
        let mut root = div().relative().track_focus(&self.handle).when(self.links.hover.is_some(), |d| d.cursor_pointer())
            .on_modifiers_changed(cx.listener(|this, e: &gpui::ModifiersChangedEvent, _, _| this.talk_modifiers(&e.modifiers)))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                // A key with the composer's or a field's input focused went through `composer_key`
                // before the input's own bindings.
                if this.focused_input(window, cx).is_none() {
                    if this.files_input().is_some_and(|e| gpui::Focusable::focus_handle(e.read(cx), cx).is_focused(window)) {
                        if this.files_key(e, cx) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    } else if this.typing_in_field() {
                        if this.key_for_opening_field(e, window, cx) {
                            cx.stop_propagation();
                            cx.notify();
                        }
                    } else if this.key(e, cx) {
                        // A key the window took goes no further: not to a focused input's text as well.
                        cx.stop_propagation();
                        cx.notify();
                    }
                }
            }))
            .on_key_up(cx.listener(|this, e: &gpui::KeyUpEvent, window, cx| {
                this.key_down = None;
                this.talk_key_up(&e.keystroke);
                if this.focused_input(window, cx).is_none() && !this.typing_in_field() && this.plugin_key_up(&e.keystroke, cx) {
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|this, a: &crate::main_menu::Cut, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|this, a: &crate::main_menu::Copy, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|this, a: &crate::main_menu::Paste, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|this, a: &crate::main_menu::SelectAll, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|this, a: &crate::main_menu::Undo, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|this, a: &crate::main_menu::Redo, window, cx| this.edit_command(a, window, cx)))
            .on_action(cx.listener(|_, _: &crate::main_menu::Minimize, window, _| window.minimize_window()))
            .on_action(cx.listener(|_, _: &crate::main_menu::Zoom, window, _| window.zoom_window()))
            .on_action(cx.listener(|_, _: &crate::main_menu::FullScreen, window, _| window.toggle_fullscreen()))
            .size_full().bg(rgb(crate::racks::WINDOW_BG)).text_color(rgb(crate::racks::TEXT_PRIMARY)).text_sm()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if this.press_away(f32::from(e.position.x), f32::from(e.position.y)) {
                    cx.notify();
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.window_mouse_move(e, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.window_mouse_up(e, cx)))
            // A press on something that takes no keyboard leaves it in the input, not on the window.
            .on_any_mouse_down(cx.listener(|this, _: &MouseDownEvent, window, _| {
                if this.wanted_input().is_some() {
                    window.prevent_default();
                }
            }))
            // Before any child takes the press: one outside the filter or the ••• menu leaves it.
            .capture_any_mouse_down(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                if this.sidebar_press_outside(f32::from(e.position.x), f32::from(e.position.y)) {
                    cx.notify();
                }
            }));
        // The menu bar's File, View and Window items: a window handles only those that can run
        // now, so the menu greys out the rest, and its keys label them.
        for id in crate::main_menu::CATALOG.iter().copied().filter(|id| self.action_enabled(id)) {
            let Some(action) = crate::main_menu::action(id) else { continue };
            root = root.on_boxed_action(&*action, cx.listener(move |this, _: &dyn gpui::Action, _, cx| {
                this.run_action(id, cx);
                cx.notify();
            }));
        }
        if crate::main_menu::stale(&self.keymap) {
            let keymap = self.keymap.clone();
            cx.defer(move |cx| crate::main_menu::sync(&keymap, cx));
        }
        self.controls.clear(scoped::SHELL);
        self.bodies.begin_frame();
        let little = self.is_little();
        root = root.child(self.frame_view.get_or_insert_with(|| cx.new(|_| redraw::Frame)).clone());
        if little {
            root = root.child(self.little_strip(cx));
        } else {
            root = root.child(self.title_strip(cx)).child(self.title_element(cx));
            // The row along the bottom edge: the usage strip, the reading's age, refresh and the
            // connection mark (ADR-0064).
            root = root.child(self.bottom_row(window, cx));
        }
        root = root.children(self.little_placeholder(cx));
        if server_stopped {
            root = root.child(self.server_stopped_element());
        } else if !little && grid_off && !space_held && !matches!(self.link, Link::Incompatible { .. }) {
            if let Some(address) = self.view_drawn.clone() {
                let a = self.grid_area();
                root = root.child(div().absolute().left(px(a.x)).top(px(a.y)).child(self.page_view(&address, (a.w, a.h), cx)));
            }
        }
        // While the grid moves or a pane is zoomed, panes slide past the grid's edge: they draw
        // clipped to it, in window coordinates inside a layer the grid's size.
        let clipped = moving || self.zoomed_here().is_some();
stages.mark("chrome");
                let mut grid = div().absolute().left_0().top_0().size_full();
        let hot = self.card_hot_edge().and(self.card_drag.as_ref()).map(|d| d.pane.clone());
        for layer in &layers {
            // The card held over the grid's edge draws faded (PoppedWindow's opacity).
            let fade = layer.card.as_ref().is_some_and(|c| hot.as_ref().is_some_and(|p| c.panes.contains(p)));
            let mut el = div().absolute().left_0().top_0().size_full();
            if let Some(card) = &layer.card {
                el = el.child(card_backdrop(card));
            }
            for p in &layer.leaves {
                let pane = self.pane_element(p, window, cx);
                // Under Reduce Motion the panes a zoom covers fade (SpaceGrid's opacity).
                // A pane faded out draws nothing and takes no press meant for the zoomed one.
                let faded = if layer.card.is_none() { self.grid_opacity(&p.leaf.id) } else { 1. };
                if faded <= 0. {
                    continue;
                }
                el = el.child(if faded < 1. { pane.opacity(faded) } else { pane });
                // A restarting server's pane takes no press.
                if self.paused() {
                    el = el.child(div().absolute().left(px(p.rect.x)).top(px(p.rect.y)).w(px(p.rect.w)).h(px(p.rect.h)).occlude());
                }
            }
            for d in &layer.dividers {
                el = el.child(divider_element(d, cx));
            }
            if let Some(card) = &layer.card {
                el = el.children(self.card_strip(card, cx)).child(self.card_grip(card, cx));
            }
            grid = grid.child(if fade { el.opacity(0.7) } else { el });
        }
        let grid = grid.children(self.ring_element());
        // A window whose wheeld dropped keeps its last state, dimmed; input already waits on `Link::Up`.
        let grid = if self.link_opacity() < 1. { grid.opacity(self.link_opacity()) } else { grid };
        stages.mark("panes");
        root = if clipped {
            let a = self.grid_area();
            let (w, h) = self.win.viewport;
            root.child(div().absolute().left(px(a.x)).top(px(a.y)).w(px(a.w)).h(px(a.h)).overflow_hidden()
                .child(grid.left(px(-a.x)).top(px(-a.y)).w(px(w)).h(px(h))))
        } else {
            root.child(grid)
        };
        // The part of the target a dragged pane would take: all of it to swap, a half to dock.
        if let Some(h) = self.grid_drop_highlight() {
            root = root.child(div().absolute().left(px(h.x)).top(px(h.y)).w(px(h.w)).h(px(h.h)).rounded_md().bg(rgba(crate::racks::DROP_TARGET_RGBA)).border_2().border_color(rgb(crate::racks::ACCENT)));
        }
        if let Some(b) = self.edge_bar() {
            root = root.child(div().absolute().left(px(b.x)).top(px(b.y)).w(px(b.w)).h(px(b.h)).bg(rgba(crate::racks::DROP_BAR_RGBA)));
        }
        // The tray chip over the grid and its cards, and its list while open.
        if self.tray_open.is_some() && !self.tray_is_open() {
            self.close_tray();
        }
        // A press on a chip that went away (the tray emptied, the space changed) ends with it.
        if self.tray_drag.is_some() && self.tray_panes().is_empty() {
            self.tray_drag = None;
        }
        if !space_held && !grid_off {
            root = root.children(self.tray_elements(window, cx));
        }
        // With no session, or a wheeld that cannot serve this window, the sidebar is the way out.
        if !little && self.sidebar_shown() {
            let sidebar = self.sidebar_cached(cx).into_any_element();
            root = root.child(timing::timed("sidebar".into(), None, sidebar)).child(self.sidebar_resize_strip(cx));
        }
        root = root.children(self.preview_card(cx)).children(self.pane_menu_overlay(cx)).children(self.message_menu_overlay(cx)).children(self.link_menu_overlay(cx)).children(self.title_overlays(cx)).children(self.space_menu_overlay(cx)).children(self.sidebar_more_menu(cx)).children(self.space_drop_outline()).children(self.drag_chip()).children(self.space_drag_capture(cx));
        self.request_agents_frame(window, cx);
        // While a card, a divider or a pane is dragged, a layer over the whole window takes the
        // pointer: a card's backdrop occludes the root, whose listeners hear only a pointer over nothing else.
        if self.card_drag.is_some() || self.drag.is_some() || self.sidebar_resizing || self.files.tree_drag.is_some() || self.pane_drag.is_some() || self.tray_drag.is_some() {
            let resize = self.card_drag.as_ref().is_some_and(|d| d.resize);
            let layer = div().absolute().left_0().top_0().size_full().occlude()
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| this.window_mouse_move(e, cx)))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.window_mouse_up(e, cx)));
            root = root.child(if resize { layer.cursor_crosshair() } else if self.sidebar_resizing || self.files.tree_drag.is_some() { layer.cursor_col_resize() } else { layer });
        }
        let (w, h) = self.win.viewport;
        if space_held && let Some(space) = self.space_id.clone() {
            root = root.child(div().absolute().left_0().top(px(TITLE)).w(px(w)).h(px(h - TITLE)).child(self.quarantine_space_card(&space, cx)));
        }
        if self.procs.open.is_some() {
            root = root.child(self.processes_overlay(w, h, cx));
        }
        // The popover closes when its pane is gone or holds another agent.
        if let Some(p) = &self.conversations.open && self.agent_in(&p.pane).as_ref() != Some(&p.agent) {
            self.close_conversations();
        }
        if self.conversations.open.is_some() {
            root = root.child(self.conversations_overlay(w, h, cx));
        }
        // The popover closes when its pane is gone.
        if let Some(i) = &self.pane_info && !self.spaces.iter().any(|s| s.site_of(&i.pane).is_some()) {
            self.close_pane_info();
        }
        if self.pane_info.is_some() {
            root = root.child(self.pane_info_overlay(w, h, cx));
        }
        if let Some(palette) = &self.command_palette {
            let host = if !palette.is_browsing() {
                String::new()
            } else if self.server() == crate::daemon::LOCAL {
                "This Mac".into()
            } else {
                crate::directory::groups().into_iter().find(|group| group.key == self.server())
                    .map_or_else(|| self.server().to_owned(), |group| group.name)
            };
            let card = self.picker_card.as_ref().map(|c| (c.1, c.2));
            root = root.child(commands::command_palette_overlay(palette, card, self.field_element(&fields::FieldId::CommandSearch, &palette.query), &self.palette_scroll, &host, w, h, cx));
        }
        if self.shortcuts_open {
            let groups = self.shortcut_sheet();
            root = root.child(commands::shortcut_sheet_overlay(&groups, w, h, cx));
        }
        if let Some(path) = self.pending_open.take() {
            cx.open_url(&format!("file://{}", file_url_path(&path)));
        }
        self.tick_server(cx);
        if std::mem::take(&mut self.files.opened.resume) {
            self.copies_reconnected(cx);
        }
        for url in std::mem::take(&mut self.plugin_revealed) {
            self.reveal_plugin_file(&url, cx);
        }
        self.tick_pane_image(window, cx);
        if matches!(self.link, Link::Incompatible { .. }) {
            let a = self.grid_area();
            root = root.child(div().absolute().left(px(a.x)).top(px(a.y)).w(px(a.w)).h(px(a.h)).flex().justify_center().items_center()
                .child(div().w(px(420.)).child(self.server_box(cx))));
        }
        if self.usage_open {
            root = root.child(self.usage_overlay(w, h, cx));
        }
        self.sync_settings_window(cx);
        self.sync_settings_pane();
        if let Some(c) = &self.confirmation {
            let marks = c.rows.iter().map(|(pane, _)| self.spaces.shown_pane(pane).map(|l| self.pane_tile(crate::header::tile(&l), 14., 4., 8., cx))).collect();
            root = root.child(commands::confirmation_overlay(c, marks, w, h, Client::answer_confirmation, cx));
        }
        if let Some(card) = self.session_name_overlay(w, h, cx) {
            root = root.child(card);
        }
        if let Some(card) = self.add_server_overlay(w, h, cx) {
            root = root.child(card);
        }
        if self.pairing.open {
            root = root.child(self.pairing_overlay(w, h, cx));
        }
        if let Some(pill) = self.voice_float(w, h, cx) {
            root = root.child(pill);
        }
        if self.fed(pane_feed::APP) {
            root = root.child(div().absolute().left_0().top_0().size_full().border(px(pane_feed::FRAME)).border_color(rgb(crate::racks::STOPPED)));
        }
        if let Some(stop) = self.window_feed_stop(cx) {
            root = root.child(stop);
        }
        root = root.child(self.toast_stack(w, h, window, cx));
        if let Some(card) = link_card {
            root = root.child(card);
        }
        crate::crash_guard::clear();
        // After this draw: an input hears that it got the focus, and starts its caret, only once
        // the effects of the update that made it have run, and a focus set here would beat them.
        cx.defer_in(window, |this, window, cx| {
            this.sync_focus(window, cx);
            this.note_files_focus(window, cx);
        });
        // A pane no longer drawn takes its body and what that body recorded with it.
        let bodies = self.bodies.end_frame();
        self.tick_tasks(cx);
        let live = |scope: &str| scope == scoped::SHELL || bodies.contains(scope);
        self.controls.retain_scopes(live);
        self.drawn.retain_scopes(live);
        self.pictures.retain_scopes(live);
        self.wraps.buttons.retain_scopes(live);
        self.card_slots.retain_scopes(live);
        let agents: HashSet<String> = bodies.iter().filter_map(|p| self.bodies.placed.get(p).and_then(|p| p.leaf.agent.clone())).collect();
        self.zone_cache.borrow_mut().retain(|(agent, _), _| agents.contains(agent));
        self.footer_drawn.retain(|agent, _| agents.contains(agent));
        // An image first drawn this frame was queued after this frame asked wheeld: ask now.
        if self.images.unasked() {
            self.ask_images(cx);
        }
        // Painted last, so a frame's time runs to the end of its paint.
        stages.mark("overlays");
        self.metrics.borrow_mut().asked(window.take_draw_causes());
        self.metrics.borrow_mut().holds(window.image_memory());
        let built_ms = frame_began.elapsed().as_secs_f64() * 1000.;
        let worst = if built_ms > metrics::SLOW_FRAME_MS { stages.worst() } else { String::new() };
        let (metrics, space) = (self.metrics.clone(), self.space_id.clone());
        let (popovers, client) = (self.popovers.clone(), cx.entity().downgrade());
        // The last child, deferred past every popover's own deferred draw: its prepaint ends the
        // frame's layout and its paint ends the frame.
        root = root.child(deferred(gpui::canvas(move |_, _, _| frame_began.elapsed().as_secs_f64() * 1000., move |_, prepainted_ms, _, cx| {
            // Known only once painted, a tooltip after this: a change draws the window again, so
            // the next frame cuts it.
            let (popovers, client) = (popovers.clone(), client.clone());
            cx.defer(move |cx| {
                let mut drawn = holes::take();
                // A popover's tooltip reaches past its card.
                if let Some(b) = crate::tooltip::take_box().filter(|_| !drawn.rects.is_empty()) {
                    drawn.rects.push((Rect { x: b.origin.x.as_f32(), y: b.origin.y.as_f32(), w: b.size.width.as_f32(), h: b.size.height.as_f32() }, 4.));
                }
                if *popovers.borrow() != drawn {
                    *popovers.borrow_mut() = drawn;
                    let _ = client.update(cx, |_, cx| cx.notify());
                }
            });
            let lines = metrics.borrow_mut().painted(frame_began, built_ms, prepainted_ms, &worst, space.as_deref(), &timing::end_frame());
            for line in lines {
                wheel_gpui_core::applog::warn(wheel_gpui_core::applog::area::UI, &line);
            }
        }).absolute().size_0()).with_priority(usize::MAX));
        root
    }
}

/// A file path as the path of a `file://` URL: every byte outside the unreserved set and `/` is
/// percent-encoded, so a folder with a space or a `#` opens.
fn file_url_path(path: &str) -> String {
    let mut out = String::new();
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The composer's height while its draft fits on one line; a longer draft grows it
/// (`wheel_views::composer::composer_fit`).
const COMPOSER: f32 = wheel_views::composer::COMPOSER_MIN;
/// The status line under the composer: the footer's items at the left, the config controls at
/// the right.
const FOOTER: f32 = 22.;
/// Each line a `[chat.footer]` command's zone keeps past its first (`text_xs`'s line).
const ZONE_LINE: f32 = 16.;

/// The footer's height for transcript `t`: one line, or as many as `[chat.footer] lines` keeps
/// for its command, whatever the command printed, so the composer above it never moves.
pub(crate) fn footer_height(t: Option<&Transcript>) -> f32 {
    let reserve = t.and_then(|t| t.footer.as_ref()).and_then(|f| f.footer_zone.as_ref()).map_or(1, |z| z.reserve.max(1));
    FOOTER + (reserve - 1) as f32 * ZONE_LINE
}
/// An agent's transcript column: the list's state, and what the list was last told about the
/// rows (how many, and which queue lines they carry), so a change lays out only the rows it touched.
struct Column {
    state: ListState,
    count: usize,
    queue: composer::QueueView,
    /// The replies drawn with their buttons on a line under them (`Transcript::turn_ends`).
    reply_ends: Vec<usize>,
    /// The links generation the rows were measured at (`LinkState::generation_in`).
    links: (u64, u64),
    /// The earlier conversations' items as last laid out (`Client::earlier_shape`).
    earlier: (usize, u64),
    /// The text settings the rows were measured with (`Client::chat_type`).
    font: ChatType,
    /// What the shared chat library laid the transcript's rows out into.
    lines: chat_lines::Lines,
    /// The column's width in points as last drawn.
    width: f32,
}
/// How far past the visible rows the column lays out, in points, so a scroll finds them ready.
const OVERDRAW: f32 = 600.;

/// The pane body's padding (`p_2`, above and below) and the label line above the transcript
/// column.
const PAD: f32 = 8.;
/// The gap over the composer and the gap over the footer; the transcript gives up both.
const COMPOSER_ABOVE: f32 = 8.;
const FOOTER_ABOVE: f32 = 4.;
const STACK_GAPS: f32 = COMPOSER_ABOVE + FOOTER_ABOVE;
/// The room above the transcript: the pane's title line names the session, so it holds no line.
const LABEL: f32 = 10.;
/// The transcript's sides inside the pane's padding: D-Main's 22 pt from the pane's edge.
const TRANSCRIPT_SIDE: f32 = 14.;

/// What the composer draws above its box (the hint line, the snippet buttons and the chips) and
/// the + in it.
struct Attach {
    hint: Option<gpui::Div>,
    snippets: Option<gpui::Div>,
    chips: Option<gpui::Stateful<gpui::Div>>,
    plus: Option<gpui::AnyElement>,
    /// Files from outside are held over the composer.
    over: bool,
}

/// The composer's text box: how it is laid out for the draft, the text's scroll once the draft is
/// taller than the box grows, and wheeld's last refusal beside the text.
struct Composer<'a> {
    /// The reply column the composer lines up with.
    width: f32,
    fit: composer::ComposerFit,
    input: Option<gpui::Entity<InputState>>,
    error: Option<&'a str>,
    /// The agent's config controls, the model chip first then the settings button (`row_model`, `row_settings`, `config_control`), and its
    /// context ring, after the draft (`context_ring`).
    config: Vec<gpui::AnyElement>,
    ring: Option<gpui::Stateful<gpui::Div>>,
    /// `error` is dictation's note, not a refusal: drawn grey, not red.
    muted: bool,
    /// The microphone before the round button (`composer::mic_button`).
    mic: Option<gpui::AnyElement>,
    /// The round button at the row's end: Stop, Send or voice mode (`composer::right_button`).
    stop: Option<gpui::AnyElement>,
    /// Voice mode's pill, drawn in the composer's place in the voiced pane (`view/voice.rs`).
    voice: Option<gpui::AnyElement>,
    /// Voice mode talks to another agent: this pane draws no composer.
    hidden: bool,
}

/// An agent pane's body: its label and state, the transcript column (`column`, the list of its
/// rows, or `empty` while it has none), and the composer with the draft. Files dropped on the composer or its chips attach.
#[allow(clippy::too_many_arguments)]
fn agent_pane(pane: &str, agent: Option<&str>, column: Option<rem::RemScope>, empty: Option<gpui::Div>, height: f32, card: Option<gpui::Div>, card_h: f32, list: Option<gpui::Div>, tasks: running::TaskParts, attach: Attach, composer: Composer,
    footer: FooterRow, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Div {
    let col = div().id(gpui::ElementId::Name(format!("transcript-{pane}").into()))
        .flex_none().overflow_hidden().px(px(TRANSCRIPT_SIDE)).h(px((height - LABEL - composer.fit.height - footer.height - STACK_GAPS - card_h).max(1.)));
    let col = match (tasks.full, empty) {
        (Some(full), _) => col.child(full),
        (None, Some(empty)) => col.child(empty),
        (None, None) => col.children(column),
    };
    let composer_is_pill = composer.voice.is_some();
    // Only the transcript gives up room; the label, a request card, the composer and the footer
    // keep their heights, and whatever still does not fit is clipped at the pane's edge, as
    // Swift's AgentBody stack is.
    // As wide as the pane, so a long line (a task's output path, the footer's) truncates
    // instead of widening the body past the pane's edge.
    let body = div().relative().flex().flex_col().w_full().h(px(height.max(1.))).overflow_hidden()
        .child(div().flex_none().h(px(LABEL)))
        .child(col)
        .child(div().flex_none().w_full().flex().justify_center().child(div().w_full().max_w(px(composer.width)).flex().flex_col()
        .children(tasks.strip)
        .children(card)
        .children(list)
        .when_some(composer.voice, |d, pill| d.child(div().flex_none().mt(px(COMPOSER_ABOVE)).child(pill)))
        .when(!composer.hidden && !composer_is_pill, |d| d.child(composer::drop_target(agent, attach.over, |c, a, p, _, cx| c.attach_paths(a, p, cx), link_chip::copying_links(agent, div(), cx).flex_none().flex().flex_col()
            .children(attach.hint)
            .children(attach.snippets)
            .children(attach.chips)
            .child(wheel_views::composer::composer_box(wheel_views::composer::ComposerBox {
                id: pane.to_owned(),
                fit: composer.fit,
                hands: crate::racks::Hands::Pointer,
                input: composer.input,
                error: composer.error.map(str::to_owned),
                muted: composer.muted,
                plus: attach.plus.map(IntoElement::into_any_element),
                config: composer.config.into_iter().map(IntoElement::into_any_element).collect(),
                ring: composer.ring.map(IntoElement::into_any_element),
                mic: composer.mic.map(IntoElement::into_any_element),
                round: composer.stop.map(IntoElement::into_any_element),
                draft_mark: agent.map(|a| recorded(a, "draft", controls).into_any_element()),
                box_mark: agent.map(|a| recorded(a, "composer", controls).into_any_element()),
            }).mt(px(COMPOSER_ABOVE))), cx)))
        .child(footer_row(agent.unwrap_or(""), footer, controls))));
    let body = body.children(tasks.corner);
    // `interface.font.*` stops at a chat: its composer and cards are measured in these points.
    div().child(rem::RemScope::new(px(CHAT_PANE_REM)).w_full().font_family(".SystemUIFont").child(body))
}

/// The rem a chat pane draws in outside its transcript, whatever the interface's size.
const CHAT_PANE_REM: f32 = 16.;

use wheel_views::status::STATUS_LINE;

impl Client {
    /// Row `ix` of `agent`'s transcript, or the running line after the last row while a turn is
    /// in progress. Its texts are recorded in `drawn` with their layouts when they are painted, so
    /// a pointer selection can find them, and kept in `row_texts` until the row changes, so a copy
    /// can read them.
    fn row_el(&self, agent: &str, ix: usize, cx: &mut Context<Self>) -> gpui::Div {
        let Some(t) = self.transcripts.get(agent) else { return div() };
        self.row_of(agent, None, t, ix, cx)
    }
    /// Row `ix` of transcript `t`: `agent`'s live one, or, with `past`, the earlier conversation
    /// of that id, drawn with no buttons, queue lines, selection or message menu.
    fn row_of(&self, agent: &str, past: Option<&str>, t: &Transcript, ix: usize, cx: &mut Context<Self>) -> gpui::Div {
        let live = past.is_none();
        let Some(row) = t.rows.get(ix) else {
            if !(live && t.busy()) {
                return div();
            }
            // HANDOFF.md §4.7: what the turn waits on.
            let waiting = crate::perms::waiting(&self.perms, agent).is_some();
            let (phase, words, since) = crate::running::live_line(t, waiting);
            return wheel_views::status::live_status(phase, &words, since, crate::running::turn_started(t), crate::status::arc(phase.tint()).into_any_element(), recorded(agent, "status", &self.controls).into_any_element(), Some(crate::status::shimmer_letter));
        };
        // An earlier conversation's rows key their texts and caches apart from the live ones.
        let key = past.map_or_else(|| agent.to_owned(), |id| format!("{agent}~{id}"));
        let queue = self.columns.get(agent).map(|c| &c.queue).filter(|_| live);
        let selection = self.selection.as_ref().filter(|s| live && s.agent == agent);
        let kept = (live && !self.texts_kept(agent, ix)).then(Vec::new);
        // Looked up by the agent, not `key`: an earlier conversation's rows read the same space.
        let (space, dir) = self.agent_place(agent).map(|p| (p.0, p.2)).unzip();
        let (dir, look) = (dir.unwrap_or_default(), self.chat_type_in(space));
        let hover = self.links.hover.as_ref().filter(|h| h.agent == key && h.row == ix).map(|h| (h.block, h.range.clone()));
        let mut texts = Texts { agent: key.clone(), row: ix, next: 0, selection, hover, drawn: &self.drawn, pictures: &self.pictures, kept, images: &self.images, diagrams: &self.diagrams, diagram: 0, charts: &self.charts, chart: 0, overlays: vec![], last_layout: None, narrow: self.reply_narrow(agent), wraps: &self.wraps, dir, open_link: Self::link_opener(cx), body: look.reply_colour(), look, symbols: &self.symbols, raster: crate::appkit::images::symbol };
        // What the shared chat library laid this row out into: on its own, the first row of a
        // work line, and/or the last of a turn that ends with an edits card. A row folded into an
        // earlier line draws nothing.
        let plan = if live { self.columns.get(agent).and_then(|c| c.lines.draws.get(ix)).cloned().unwrap_or_else(|| vec![chat_lines::Draw::Row]) } else { vec![chat_lines::Draw::Row] };
        if plan.is_empty() {
            if let Some(kept) = texts.kept {
                self.row_texts.borrow_mut().entry(agent.to_owned()).or_default().insert(ix, kept);
            }
            return div();
        }
        let own = plan.iter().find(|d| !matches!(d, chat_lines::Draw::Edits(_))).copied();
        let item = match own { Some(chat_lines::Draw::Item(k)) => Some(k), _ => None };
        let el = if own.is_none() { div() } else if let Some(k) = item { self.line_ctx(agent, cx).work_el(t, ix, k, &mut texts) } else { match &row.kind {
            Kind::User { text, queued } => div().flex().flex_col().items_end().pb_1().group(format!("sent-{key}-{ix}"))
                .when(*queued, |d| d.child(div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("queued")))
                .child(user_bubble(self.user_content(agent, text, &mut texts, cx)))
                .children(row.started.filter(|_| !*queued).map(|at| sent_line(at, format!("sent-{key}-{ix}"))))
                .children(row.turn.zip(queue).and_then(|(turn, queue)| composer::queue_line(agent, turn, *queued, false, queue, &self.controls, cx))),
            // Drawn as a queued message is, with the same line under it less Edit.
            Kind::Reload { text } => div().flex().flex_col().items_end().pb_1()
                .child(div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child("queued"))
                .child(user_bubble(self.user_content(agent, text, &mut texts, cx)))
                .children(row.turn.zip(queue).and_then(|(turn, queue)| composer::queue_line(agent, turn, true, true, queue, &self.controls, cx))),
            Kind::Reply(x) => {
                let blocks = {
                    let mut cache = self.parsed.borrow_mut();
                    let generation = self.links.generation_in(&texts.dir);
                    // The last row of a busy agent is still streaming.
                    let streaming = live && t.busy() && ix + 1 == t.rows.len();
                    let entry = cache.entry((texts.agent.clone(), row.id)).or_insert_with(|| (String::new(), (u64::MAX, u64::MAX), false, Rc::new(vec![]), String::new()));
                    // Its boxes show what the composer holds ticked.
                    let ticks = wheel_chat::marks::ticked_lines(self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default());
                    if entry.0 != *x || entry.1 != generation || entry.2 != streaming || entry.4 != ticks {
                        let drawn = wheel_chat::marks::reply_markdown(x.clone(), ticks.clone());
                        let blocks = Rc::new(self.linked_blocks(agent, &markdown::parse(&drawn), streaming));
                        *entry = (x.clone(), generation, streaming, blocks, ticks);
                    }
                    entry.3.clone()
                };
                let col = blocks_el(&blocks, &mut texts, &self.highlights, cx);
                if !live {
                    return col.w_full().pb_1();
                }
                // Only the last reply of a finished turn has buttons (copy, and fork when the turn can): on a
                // line of their own under it that keeps its height, drawn while the pointer is on the reply.
                // A reply in the middle of a turn has none; its right-click menu still copies it.
                let line = self.columns.get(agent).is_some_and(|c| c.reply_ends.binary_search(&ix).is_ok());
                if !line {
                    return col.w_full().pb_1();
                }
                let group: gpui::SharedString = format!("reply-{agent}-{ix}").into();
                let mut actions = div().flex().items_center().gap(px(6.)).child(self.copy_button(agent, ix, cx));
                if t.fork_turns(ix, self.can_fork(agent)).is_some() {
                    actions = actions.child(self.fork_button(agent, ix, cx));
                }
                if t.rewind_turns(ix, self.can_fork(agent) && self.server_has("agent_rewind")).is_some() {
                    actions = actions.child(self.rewind_button(agent, ix, cx));
                }
                let actions = actions.children(row.started.map(|at| div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(crate::conversations::sent(at, crate::transcript::now_secs()))));
                col.group(group.clone()).child(actions.invisible().group_hover(group, |s| s.visible()))
            }
            Kind::Thought(_) => self.line_ctx(agent, cx).thought_el(t, ix, &mut texts),
            Kind::Tool { .. } => self.line_ctx(agent, cx).tool_line(t, ix, &mut texts),
            Kind::Mode(m) => div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("Mode: {m}")),
            Kind::Card(card) => self.card_row(&key, ix, card, cx),
            Kind::Notice(x) => div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(texts.inline("notice", &self.linked_text(agent, x), crate::racks::TEXT_SECONDARY)),
            Kind::Error(x) => div().text_color(rgb(crate::racks::STOPPED)).child(texts.inline("error", &self.linked_text(agent, x), crate::racks::STOPPED)),
       } };
        if let Some(kept) = texts.kept {
            self.row_texts.borrow_mut().entry(agent.to_owned()).or_default().insert(ix, kept);
        }
        // The card of the files the turn edited, under its last line.
        let card = plan.iter().find_map(|d| match d { chat_lines::Draw::Edits(k) => Some(*k), _ => None });
        // A message's right-click opens the message menu; its bounds are recorded for the check.
        let el = if let (true, Some(_)) = (live, item) {
            // A work line or run of calls; the check presses it open by this name.
            el.relative().child(recorded(agent, &format!("line:{ix}"), &self.controls))
        } else if own != Some(chat_lines::Draw::Row) {
            el
        } else if live && matches!(row.kind, Kind::User { .. } | Kind::Reply(_)) {
            messages::message_presses(el.relative(), agent, ix, cx).child(recorded(agent, &format!("message:{ix}"), &self.controls))
        } else {
            el
        };
        // The gap between rows. The list lays each row out as a root with the column's width
        // available; a flex root takes its content's width unless told, so the row is as wide as
        // the column and its texts wrap there.
        let el = match card {
            Some(k) => div().flex().flex_col().child(el).child(self.line_ctx(agent, cx).edits_el(ix, k)),
            None => el,
        };
        el.w_full().pb_1()
    }
}

/// When a message was sent, under it and shown while the pointer is on the row `group`; it keeps its
/// height hidden so the rows below do not move.
fn sent_line(at: f64, group: String) -> gpui::Div {
    div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).pt_0p5().invisible()
        .group_hover(gpui::SharedString::from(group), |s| s.visible())
        .child(crate::conversations::sent(at, crate::transcript::now_secs()))
}

/// What an agent's status line draws: the `[chat.footer]` command's lines, or `items`: the built-in
/// ones or those of the plugin pane the footer setting names.
struct FooterRow {
    items: Option<gpui::AnyElement>,
    /// The `[chat.footer]` command's lines, drawn in place of `items`.
    zone: Option<Vec<Vec<footer::ZoneRun>>>,
    height: f32,
    /// The session has not sent its footer yet and the page has nothing drawn from an earlier one: shimmer lines stand in for it.
    loading: Option<Vec<f32>>,
}

/// The size of the footer's text (`text_xs`) and the room around its pieces.
const FOOTER_TEXT: f32 = 12.;
/// The gap between the context ring and its figure.
const METER_GAP: f32 = 6.;
/// A control's padding, both sides together.
const CONTROL_PAD: f32 = 24.;
/// The model and mode chips' text size (D-Main's model pill).
const CONTROL_TEXT: f32 = 13.;

/// The status line under the composer (the Swift client's `ConfigRow`): the footer's items in the
/// order `chat.footer.items` says, as many as fit with "…" for the rest, each naming itself in a
/// tooltip in the Swift client's words. It shows status only: the context and the config
/// controls are the composer row's (design §8.1).
fn footer_row(agent: &str, footer: FooterRow, controls: &Rc<crate::view::scoped::Scoped<Control>>) -> gpui::Div {
    let FooterRow { items, zone, height, loading } = footer;
    if let Some(lines) = zone {
        let left = div().flex_1().min_w_0().flex().flex_col().overflow_hidden().whitespace_nowrap().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY))
            .children(lines.iter().map(|runs| zone_line(runs)));
        // Recorded on the reserved box, the room the composer's place depends on.
        return div().relative().flex_none().h(px(height)).mt(px(FOOTER_ABOVE)).flex().items_start().pt(px(3.)).child(left).child(recorded(agent, "footer:zone", controls));
    }
    div().relative().flex_none().h(px(height)).mt(px(FOOTER_ABOVE)).overflow_hidden().children(items).child(recorded(agent, "footer:page", controls))
        .when_some(loading, |d, widths| d.child(div().absolute().top_0().left_0().h(px(FOOTER)).flex().items_center().gap(px(10.))
            .children(widths.into_iter().enumerate().map(|(i, w)| skeleton("footer-skeleton", i, w, 10.)))))
}

impl Client {
    /// One pill width per footer item `chat.footer.items` lists for `space` that draws before the session reports in: not the context
    /// ring (the composer row's) and not background tasks (none yet).
    fn footer_skeleton(&self, space: Option<&str>) -> Vec<f32> {
        let items = self.footer_items.get(&space.map(str::to_owned)).or_else(|| self.footer_items.get(&None)).map_or("", String::as_str);
        items.split(',').map(str::trim).filter_map(|id| match id {
            "directory" => Some(110.),
            "branch" => Some(72.),
            "changes" => Some(44.),
            "profile" => Some(64.),
            "billing" => Some(48.),
            _ => None,
        }).collect()
    }
}

/// A pill that pulses, standing where a control or line will be once its data arrives.
fn skeleton(id: &'static str, ix: usize, w: f32, h: f32) -> gpui::AnyElement {
    use gpui::{Animation, AnimationExt};
    div().flex_none().w(px(w)).h(px(h)).rounded_full().bg(rgb(crate::racks::SURFACE_RAISED))
        .with_animation((id, ix), Animation::new(std::time::Duration::from_millis(1400)).repeat(), |d, t| d.opacity(0.35 + 0.65 * ((t * std::f32::consts::TAU).sin() + 1.) / 2.))
        .into_any_element()
}

/// One line a zone command printed, in its ANSI colours over the zone's own grey.
pub(crate) fn zone_line(runs: &[footer::ZoneRun]) -> gpui::Div {
    div().flex_none().h(px(ZONE_LINE)).overflow_hidden().child(styled_line(runs))
}

/// A command's printed line as text in its ANSI colours, at the size and colour around it.
pub(crate) fn styled_line(runs: &[footer::ZoneRun]) -> StyledText {
    let text: String = runs.iter().map(|r| r.text.as_str()).collect();
    let mut at = 0;
    let highlights = runs.iter().map(|r| {
        let range = at..at + r.text.len();
        at = range.end;
        let colour = |c: wheel_gpui_core::terminal::RgbColor| gpui::Hsla::from(rgb(u32::from(c.r) << 16 | u32::from(c.g) << 8 | u32::from(c.b)));
        let style = HighlightStyle {
            color: r.fg.map(colour),
            background_color: r.bg.map(colour),
            font_weight: r.bold.then_some(FontWeight::BOLD),
            font_style: r.italic.then_some(FontStyle::Italic),
            underline: r.underline.then(|| gpui::UnderlineStyle { thickness: px(1.), ..Default::default() }),
            ..HighlightStyle::default()
        };
        (range, style)
    }).collect::<Vec<_>>();
    StyledText::new(text).with_highlights(highlights)
}

/// The option the composer row keeps in view, the agent's model.
fn row_model(t: Option<&Transcript>) -> Option<&wheel_proto::ConfigOption> {
    t?.config.iter().find(|o| footer::is_model(o))
}

/// The options behind the settings button: everything the agent offers besides its model, in the agent's order.
fn row_settings(t: Option<&Transcript>) -> Vec<&wheel_proto::ConfigOption> {
    t.map(|t| t.config.iter().filter(|o| !footer::is_model(o)).collect()).unwrap_or_default()
}

/// One config control: its current choice in a chip that opens the menu of its choices when
/// `menu` names it, the row `menu_at` lit for the arrow keys and Return.
fn config_control(pane: &str, agent: &str, option: &wheel_proto::ConfigOption, tile: Option<gpui::Div>, busy: bool, menu: Option<&str>, menu_at: usize, accounts: &[wheel_chat::AccountChoice], controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let choices = footer::control_choices(option);
    // The agent takes this option only when a turn starts and one is running: the chip stays where it is, disabled, until
    // the turn ends, and the server refuses a set meanwhile.
    let locked = footer::locked(option, busy);
    let settable = !choices.is_empty() && !locked;
    // A login can be changed whatever the model is doing: that switch waits in the queue.
    let opens = settable || !accounts.is_empty();
    let help = if locked { footer::locked_help(option) } else { footer::control_help(option) };
    let (agent_id, option_id) = (agent.to_owned(), option.id.clone());
    let mut control = div().id(gpui::ElementId::Name(format!("control-{pane}-{}", option.id).into())).tooltip(crate::tooltip::tip(&help)).relative().flex().flex_none().items_center().px(px(CONTROL_PAD / 2.)).gap_1p5().rounded_full().bg(rgb(crate::racks::SURFACE_RAISED)).text_size(rems(CONTROL_TEXT / 16.)).text_color(rgb(if settable { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_TERTIARY }))
        .children(tile)
        .child(footer::control_text(option))
        .child(recorded(agent, &option.id, controls));
    if opens {
        control = control.cursor_pointer().on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            // The pane under the control closes any menu on a press; this press is the control's.
            cx.stop_propagation();
            this.press(format!("control {option_id}"));
            this.toggle_menu(&agent_id, &option_id);
            cx.notify();
        }));
    }
    if opens && menu == Some(option.id.as_str()) {
        // Its bounds go to the pane host's overlay, so a card's page view in the transcript never covers it.
        let mut list = div().relative().flex().flex_col().min_w(px(120.)).rounded(px(10.)).bg(rgba(crate::racks::MENU_BG_RGBA)).border_1().border_color(rgb(crate::racks::MENU_BORDER)).py_1().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY))
            .child(recorded(agent, &format!("menu:{}", option.id), controls))
            .child(div().px_2().py_1().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(option.name.clone()));
        let current = footer::control_current(option);
        let default = footer::default_choice(option);
        for (row, (value, name)) in choices.into_iter().enumerate() {
            let (agent_id, option_id, value_id) = (agent.to_owned(), option.id.clone(), value.clone());
            let unchanged = value == current;
            let mut entry = div().relative().px_2().py_1().flex().gap_2()
                .when(!locked, |d| d.cursor_pointer())
                .when(locked, |d| d.text_color(rgb(crate::racks::TEXT_TERTIARY)));
            if row == menu_at {
                entry = entry.bg(rgb(crate::racks::MENU_SELECTED));
            }
            list = list.child(entry
                .child(div().w(px(12.)).child(if unchanged { "✓" } else { "" }))
                .child(div().flex_1().whitespace_nowrap().child(name))
                .when(default == Some(value.as_str()), |d| d.child(div().pl_3().text_color(rgb(if row == menu_at { crate::racks::TEXT_PRIMARY } else { crate::racks::TEXT_SECONDARY })).child("Default")))
                .child(recorded(agent, &format!("{}:{value}", option.id), controls))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !locked {
                        this.pick_config(&agent_id, &option_id, &value_id);
                    }
                    cx.notify();
                })));
        }
        if !accounts.is_empty() {
            let first = footer::control_choices(option).len();
            list = list.child(div().mx_2().my_1().h(px(1.)).bg(rgb(crate::racks::MENU_BORDER)))
                .child(div().px_2().py_1().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("Account"));
            for (ix, account) in accounts.iter().enumerate() {
                let (agent_id, picked) = (agent.to_owned(), account.clone());
                let lit = first + ix == menu_at;
                let figure = if lit { crate::racks::TEXT_PRIMARY } else if account.warn { crate::racks::NEEDS_YOU } else { crate::racks::TEXT_SECONDARY };
                list = list.child(div().relative().px_2().py_1().cursor_pointer().flex().gap_2()
                    .when(lit, |d| d.bg(rgb(crate::racks::MENU_SELECTED)))
                    .child(div().w(px(12.)).child(if account.current { "✓" } else { "" }))
                    .child(div().flex_1().whitespace_nowrap().child(account.name.clone()))
                    .child(div().pl_3().whitespace_nowrap().text_color(rgb(figure)).child(account.weekly.clone()))
                    .child(recorded(agent, &format!("account:{}", account.name), controls))
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.pick_account(&agent_id, &picked);
                        cx.notify();
                    })));
            }
        }
        // Out of the chip's flex layout, so the menu's bottom-left corner sits at the chip's top-left.
        control = control.child(div().absolute().top_0().left_0().child(deferred(anchored().anchor(Anchor::BottomLeft).snap_to_window().child(list))));
    }
    control
}

/// The context ring's diameter and stroke, and the gap between composer-row pieces (`gap_2`).
const RING: f32 = 14.;
const RING_STROKE: f32 = 2.;
const ROW_GAP: f32 = composer::ROW_GAP;

/// What the context ring reads beside it: "37%", or "74K / 200K" while `raw`; "0%" before the agent reports.
fn context_text(t: Option<&Transcript>, raw: bool) -> String {
    t.and_then(|t| t.context.as_ref()).map(|c| if raw { footer::raw_text(c) } else { footer::short_text(c) }).unwrap_or_else(|| "0%".into())
}

/// Which of the composer row's extras show and the room they take, each with its gap.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Extras {
    figure: bool,
    w: f32,
}

/// The extras for a button row with `room` left beside its buttons: the ring always, its figure
/// (`figure_w` wide) while it fits, so the stop button stays in the box. The model chip and the
/// settings button are never dropped: the chip's width is taken off `room` and the settings
/// button is counted in `composer::BUTTON_ROW_CHROME`.
fn composer_extras(room: f32, figure_w: f32) -> Extras {
    let ring = RING + ROW_GAP;
    let with_figure = ring + METER_GAP + figure_w;
    if room >= with_figure { Extras { figure: true, w: with_figure } } else { Extras { figure: false, w: ring } }
}

/// `composer_extras` for transcript `t` in a pane `pane_w` wide.
fn composer_extras_for(window: &Window, t: Option<&Transcript>, raw: bool, pane_w: f32) -> Extras {
    let measure = |text: &str| title::text_width(window, text, FOOTER_TEXT).ceil();
    composer_extras(pane_w - composer::BUTTON_ROW_CHROME - model_chip_w(window, t), measure(&context_text(t, raw)))
}

/// The model chip's width: its name, the harness tile and the chip's padding.
fn model_chip_w(window: &Window, t: Option<&Transcript>) -> f32 {
    row_model(t).map_or(0., |o| title::text_width(window, &footer::control_text(o), CONTROL_TEXT).ceil() + CONTROL_PAD + 14. + 6. + ROW_GAP)
}

/// The context ring in the composer row: the share of the window in use as an arc from the top,
/// tinted as `footer::tint` says, with the percent beside it while `figure`; a click reads the raw figures instead.
#[allow(clippy::too_many_arguments)] // one call site; each argument is a distinct input of the ring
fn context_ring(pane: &str, agent: &str, t: Option<&Transcript>, raw: bool, figure: bool, controls: &Rc<crate::view::scoped::Scoped<Control>>, cx: &mut Context<Client>) -> gpui::Stateful<gpui::Div> {
    let context = t.and_then(|t| t.context);
    let fraction = context.as_ref().map(footer::fraction).unwrap_or(0.);
    let tint = context.as_ref().map(footer::tint).unwrap_or(crate::racks::ACCENT);
    let text = context_text(t, raw);
    let help = Some(footer::context_help(context.as_ref()));
    let pane_id = pane.to_owned();
    div().id(gpui::ElementId::Name(format!("context-{pane}").into())).when_some(help, |d, h| d.tooltip(crate::tooltip::tip(&h)))
        .relative().flex().flex_none().items_center().gap(px(METER_GAP)).h(px(composer::ROW_BUTTON)).cursor_pointer().text_xs()
        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
            cx.stop_propagation();
            this.press("context".into());
            if !this.raw_context.remove(&pane_id) {
                this.raw_context.insert(pane_id.clone());
            }
            cx.notify();
        }))
        .child(canvas(|_, _, _| (), move |bounds, _, window, _| wheel_views::composer::paint_ring(bounds, fraction, RING_STROKE, rgba(crate::racks::FILL_RGBA), rgb(tint), window)).flex_none().w(px(RING)).h(px(RING)))
        .when(figure, |d| d.child(div().text_color(rgb(if context.is_some() { crate::racks::TEXT_SECONDARY } else { crate::racks::TEXT_TERTIARY })).child(text)))
        .child(recorded(agent, "context", controls))
}


use wheel_gpui_core::transcript::{ChatType, InterfaceType};
use wheel_views::chat::{Texts, blocks_el, user_bubble};

/// What stops a window from making a native view.
struct ViewGate {
    parked: bool,
    pane_isolated: bool,
    space_isolated: bool,
    grid_off: bool,
    server_stopped: bool,
    incompatible: bool,
}

impl ViewGate {
    fn allows(&self) -> bool {
        !(self.parked || self.pane_isolated || self.space_isolated || self.grid_off || self.server_stopped || self.incompatible)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn any_one_reason_stops_a_native_view() {
        let open = || ViewGate { parked: false, pane_isolated: false, space_isolated: false, grid_off: false, server_stopped: false, incompatible: false };
        assert!(open().allows());
        assert!(!ViewGate { parked: true, ..open() }.allows());
        assert!(!ViewGate { pane_isolated: true, ..open() }.allows());
        assert!(!ViewGate { space_isolated: true, ..open() }.allows());
        assert!(!ViewGate { grid_off: true, ..open() }.allows());
        assert!(!ViewGate { server_stopped: true, ..open() }.allows());
        assert!(!ViewGate { incompatible: true, ..open() }.allows());
    }

    #[test]
    fn the_button_row_drops_the_ring_figure_before_the_stop_button_and_never_the_controls() {
        let all = composer_extras(400., 30.);
        assert!(all.figure);
        assert_eq!(all.w, RING + ROW_GAP + METER_GAP + 30.);
        let tight = composer_extras(all.w - 1., 30.);
        assert_eq!((tight.figure, tight.w), (false, RING + ROW_GAP));
    }
}

/// Whether the person asked for this Mac's wheeld to stop and stay down.
pub fn stop_asked() -> bool {
    server::stop_asked()
}

#[cfg(test)]
mod hole_tests {
    use super::*;

    #[test]
    fn a_hole_takes_the_radius_of_the_overlay_it_was_cut_for() {
        let toast = Rect { x: 10., y: 20., w: 200., h: 36. };
        let radii = radii_of(&[[10., 20., 200., 36.], [0., 0., 5., 5.]], &[(toast, 18.)]);
        assert_eq!(radii, vec![18., 0.]);
    }
}
