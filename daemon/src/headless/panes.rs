//! The panes whose state wheeld holds, drawn with the clients' own drawing (`wheel-views`): a
//! terminal from its screen, an agent's chat from its transcript. This file gathers what each
//! drawing takes and hands it over; how a row, a screen or a page looks is the shared crate's.
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{AppContext as _, Context, Entity, IntoElement as _, ListAlignment, ListState, ParentElement as _, Styled as _, Window, div, list, px};
use gpui_component::input::InputState;
use wheel_gpui_core::{
    files::{Doc, Folder, Shows},
    markdown::{self, Text},
    perms::Hands,
    racks,
    terminal::{self as vt, Look, TermModel},
    transcript::{Row, Transcript},
};
use wheel_plugin_view::{DrawActions as _, Scoped};
use wheel_proto::CardRef;
use wheel_views::{
    chat::{Drawn, Highlights, Texts, blocks_el},
    chat_lines::{Draw, LineCtx, Lines, relayout},
    composer as boxes,
    files as viewer, terminal,
    transcript::{self as rows, RowParts},
};

use super::{Pane, Profile};

/// How far past the visible rows the list lays out, as the iPhone's transcript does.
const OVERDRAW: f32 = 600.;

/// A terminal as wheeld holds it: its screen written out as VT output, at the size the term has,
/// and how its space says terminals draw.
pub struct TermShot {
    pub replay: Vec<u8>,
    pub cols: u16,
    pub rows: u16,
    pub look: Look,
}

/// An agent's chat as an attach hands it to a client: the messages a client's transcript takes,
/// the pane as the spaces broadcast lists it, its space's settings, key and value, and the agent
/// table and usage board `status` lists, which the Mac's footer reads.
pub struct ChatShot {
    pub agent: String,
    pub messages: Vec<wheel_proto::ServerMsg>,
    pub leaf: Option<wheel_gpui_core::layout::Leaf>,
    pub settings: Vec<(String, String)>,
    pub agents: Vec<wheel_proto::AgentInfo>,
    pub board: wheel_proto::UsageBoard,
}

/// A Files pane's folder and its root's listing, as `fs_list` answers a client, and the file a
/// one-file pane shows, read as `GET /file` serves it.
pub struct FilesShot {
    pub root: String,
    pub free: bool,
    pub entries: Vec<wheel_proto::FsEntry>,
    pub error: Option<String>,
    pub file: Option<FileShot>,
}

/// A one-file pane's file: its path in the pane's folder and the first read of it.
pub struct FileShot {
    pub path: String,
    pub read: Result<wheel_proto::fetch::Reply, String>,
}

/// Home for this wheeld: its name, and its spaces and sessions as its `spaces` broadcast lists them.
pub struct HomeShot {
    pub name: String,
    pub spaces: wheel_proto::ServerMsg,
}

/// What a render draws in its pane.
pub(super) enum Body {
    Home(Box<HomeBody>),
    /// A plugin page, by its key in the pane's plugin hosts.
    Page(String),
    /// Why a pane of a space is not drawn, in its place.
    Note(String),
    /// A space's grid: each pane in its place, in points from the grid's corner.
    Space(Vec<(wheel_gpui_core::layout::Rect, Body)>),
    Term(TermBody),
    Chat(Box<ChatBody>),
    Files(Box<FilesBody>),
}

/// What a reply's or a file's Markdown draws with: its laid-out text, diagrams, charts and code.
#[derive(Default)]
struct Blocks {
    drawn: Rc<Scoped<Drawn>>,
    diagrams: wheel_views::diagrams::Diagrams,
    charts: wheel_views::charts::Charts,
    highlights: Highlights,
}

impl Blocks {
    /// The text state block `row` of `owner` draws with; `dir` is where its relative pictures start.
    fn texts<'a>(&'a self, owner: String, row: usize, dir: String, pane: &'a Pane) -> Texts<'a> {
        Texts {
            agent: owner,
            row,
            next: 0,
            selection: None,
            hover: None,
            drawn: &self.drawn,
            kept: None,
            images: &pane.images,
            dir,
            diagrams: &self.diagrams,
            diagram: 0,
            charts: &self.charts,
            chart: 0,
            open_link: Rc::new(|_, _, _, _, _| {}),
            symbols: &pane.symbols,
            raster: no_symbols,
        }
    }
}

/// A Files pane: its folder's tree, or the file a one-file pane shows in the shared viewer.
pub(super) struct FilesBody {
    folder: Folder,
    doc: Option<Doc>,
    editor: Option<Entity<InputState>>,
    markdown: Vec<markdown::Block>,
    blocks: Blocks,
}

/// A space's grid: the spaces broadcast its tree is read from, and what each of its panes draws,
/// or why it is not drawn.
pub struct SpaceShot {
    pub space: String,
    pub spaces: wheel_proto::ServerMsg,
    pub panes: Vec<(String, Result<super::Subject, String>)>,
}

/// The space's panes placed in a grid `w` by `h` points as the Mac's grid places them, each made
/// into its body by `body`.
pub(super) fn space_body(shot: SpaceShot, w: f32, h: f32, mut body: impl FnMut(super::Subject) -> Result<Body, String>) -> Result<Body, String> {
    use wheel_gpui_core::layout::{Rect, place, parse_layout};
    let layout = parse_layout(&shot.spaces).ok_or("a space render needs the spaces broadcast")?;
    let space = layout.spaces.iter().find(|s| s.id == shot.space).ok_or_else(|| format!("no space {}", shot.space))?;
    let (mut placed, mut dividers) = (Vec::new(), Vec::new());
    place(&space.root, Rect { x: 0., y: 0., w, h }, &Default::default(), &mut placed, &mut dividers);
    let mut subjects = shot.panes;
    let panes = placed
        .into_iter()
        .map(|p| {
            let subject = subjects.iter().position(|(id, _)| *id == p.leaf.id).map(|i| subjects.swap_remove(i).1);
            let drawn = match subject {
                Some(Ok(subject)) => body(subject).unwrap_or_else(Body::Note),
                Some(Err(why)) => Body::Note(why),
                None => Body::Note(format!("{} was not gathered", p.leaf.id)),
            };
            (p.rect, drawn)
        })
        .collect();
    Ok(Body::Space(panes))
}

/// Home's server name and the layout a client reads from the same broadcast.
pub(super) struct HomeBody {
    name: String,
    layout: wheel_gpui_core::layout::Layout,
    tiles: wheel_views::tile::Tiles,
}

pub(super) fn home_body(shot: HomeShot) -> Result<Body, String> {
    let layout = wheel_gpui_core::layout::parse_layout(&shot.spaces).ok_or("home needs the spaces broadcast")?;
    Ok(Body::Home(Box::new(HomeBody { name: shot.name, layout, tiles: Default::default() })))
}

/// Every chat's composer draft in `body`, made in the window that draws it.
pub(super) fn make_inputs(body: &mut Body, window: &mut Window, cx: &mut gpui::App) {
    match body {
        Body::Chat(chat) => chat.make_input(window, cx),
        Body::Files(files) => files.make_editor(window, cx),
        Body::Space(panes) => panes.iter_mut().for_each(|(_, pane)| make_inputs(pane, window, cx)),
        _ => {}
    }
}

/// The folder a Files pane shows, its root listed as a client's first `fs_list` lists it, and a
/// one-file pane's file read into the clients' own `Doc`.
pub(super) fn files_body(shot: FilesShot) -> Body {
    let mut folder = Folder::new(shot.root, shot.free, shot.file.as_ref().map(|f| f.path.clone()));
    folder.listed("", &shot.entries, shot.error.as_deref());
    let doc = shot.file.map(|file| {
        let mut doc = Doc::new(&file.path, 0);
        doc.read(file.read);
        // wheeld has no Quick Look: a file that is not text or a picture shows its card.
        if matches!(doc.shows, Shows::Binary | Shows::QuickLook) {
            doc.shows = Shows::Card;
        }
        doc
    });
    let markdown = match &doc {
        Some(doc) if doc.shows == Shows::Markdown => markdown::parse(&doc.saved),
        _ => Vec::new(),
    };
    Body::Files(Box::new(FilesBody { folder, doc, editor: None, markdown, blocks: Blocks::default() }))
}

impl FilesBody {
    /// A text file's editor, holding the text read.
    fn make_editor(&mut self, window: &mut Window, cx: &mut gpui::App) {
        let Some(doc) = self.doc.as_mut().filter(|d| d.shows == Shows::Text) else { return };
        let (language, text) = (doc.language.clone(), doc.pending.take().unwrap_or_default());
        self.editor = Some(cx.new(|cx| {
            let mut state = viewer::code_state(language, window, cx);
            state.set_value(text, window, cx);
            state
        }));
    }
}

/// When a file last changed, in this machine's time zone, as the iPhone's card writes it.
fn date(ms: u64) -> String {
    let Ok(at) = jiff::Timestamp::from_millisecond(ms as i64) else { return String::new() };
    at.to_zoned(jiff::tz::TimeZone::system()).strftime("%b %-d, %Y at %-I:%M %p").to_string()
}

/// The term redrawn on a model of the clients' own, at the grid the picture's size holds.
pub(super) struct TermBody {
    model: TermModel,
    look: Look,
    grid: (u16, u16),
}

/// A device that runs the iPhone app: it draws a look's font larger, and is touched.
fn touch(profile: Profile) -> bool {
    matches!(profile, Profile::Phone | Profile::Tablet)
}

impl TermBody {
    pub(super) fn new(shot: TermShot, profile: Profile) -> Result<TermBody, String> {
        let mut look = shot.look;
        if touch(profile) {
            look.font_size *= terminal::PHONE_FONT_SCALE;
        }
        let mut model = TermModel::new("render", shot.cols.max(1), shot.rows.max(1), &look, true).map_err(|e| format!("making the terminal's model: {e:?}"))?;
        model.feed(&shot.replay);
        Ok(TermBody { model, look, grid: (0, 0) })
    }

    /// The screen `w` by `h` points, the term reflowed to the grid that fills it as a client
    /// attaching at that size reflows it.
    fn element(&mut self, w: f32, h: f32, window: &mut Window) -> gpui::AnyElement {
        let family = terminal::family(&self.look);
        let cell = terminal::cell_for(window, &family, self.look.font_size, self.look.line_height);
        let grid = vt::grid_for(f64::from(w), f64::from(h), cell);
        if grid != self.grid {
            let _ = self.model.resize(grid.0, grid.1, cell);
            self.grid = grid;
        }
        let palette = self.look.palette(true);
        let drawn = match self.model.frame() {
            Ok(frame) => Some((frame, terminal::Paint { family, points: self.look.font_size as f32, cell, selection: palette.selection, focused: false, blink_on: true, marked: None, corner: 0. })),
            Err(e) => {
                tracing::warn!(error = ?e, "render: the terminal's frame");
                None
            }
        };
        terminal::screen(drawn, 0., terminal::rgb_hsla(palette.background), w, h, None).into_any_element()
    }
}

/// An agent's transcript, laid out by the shared chat library, and what its rows draw with.
pub(super) struct ChatBody {
    agent: String,
    transcript: Transcript,
    lines: Lines,
    list: ListState,
    count: usize,
    blocks: Blocks,
    open: HashSet<String>,
    input: Option<Entity<InputState>>,
    hands: Hands,
    /// The replies that end a finished turn, which draw Copy and Fork under them, and whether
    /// the pane's harness forks (wheeld has `agent_fork`).
    reply_ends: Vec<usize>,
    can_fork: bool,
    /// On a desktop, what the Mac's pane body reads beyond the transcript; None draws the iPhone's page.
    desk: Option<Desk>,
}

/// What an agent pane's body on the Mac reads from its space's settings and its pane.
struct Desk {
    /// `chat.font.size`, which the transcript's rems scale to.
    font: f32,
    /// `chat.footer.items`, in order.
    footer: Vec<String>,
    look: wheel_gpui_core::composer::Look,
    leaf: Option<wheel_gpui_core::layout::Leaf>,
    agents: Vec<wheel_proto::AgentInfo>,
    board: wheel_proto::UsageBoard,
}

impl Desk {
    fn new(shot: &mut ChatShot) -> Desk {
        use wheel_gpui_core::{footer, transcript};
        let mut desk = Desk {
            font: transcript::CHAT_FONT_SIZE,
            footer: footer::DEFAULT_ITEMS.iter().map(|s| s.to_string()).collect(),
            look: Default::default(),
            leaf: shot.leaf.take(),
            agents: std::mem::take(&mut shot.agents),
            board: std::mem::take(&mut shot.board),
        };
        for (key, value) in &shot.settings {
            match key.as_str() {
                "chat.font.size" => desk.font = transcript::chat_font_size(value).unwrap_or(desk.font),
                "chat.footer.items" => desk.footer = footer::items(value),
                key => {
                    desk.look.apply(key, value);
                }
            }
        }
        desk
    }
}

impl ChatBody {
    pub(super) fn new(mut shot: ChatShot, profile: Profile) -> ChatBody {
        let can_fork = wheel_gpui_core::conversations::can_fork(shot.leaf.as_ref().and_then(|l| l.harness.as_deref()));
        let desk = (!touch(profile)).then(|| Desk::new(&mut shot));
        let mut transcript = Transcript::default();
        for message in &shot.messages {
            transcript.on_message(message, &shot.agent);
        }
        let mut lines = Lines::default();
        let (busy, layout) = (transcript.busy(), lines.layout);
        relayout(&mut lines, &transcript, layout, busy, None, true);
        // A running turn draws its line after the last row.
        let count = transcript.rows.len() + usize::from(busy);
        let reply_ends = transcript.turn_ends();
        ChatBody {
            agent: shot.agent,
            transcript,
            lines,
            list: ListState::new(count, ListAlignment::Bottom, px(OVERDRAW)),
            count,
            blocks: Blocks::default(),
            open: HashSet::new(),
            input: None,
            hands: if touch(profile) { Hands::Touch } else { Hands::Pointer },
            reply_ends,
            can_fork,
            desk,
        }
    }

    /// The composer's draft, empty, showing what a client's shows for this agent.
    fn make_input(&mut self, window: &mut Window, cx: &mut gpui::App) {
        let placeholder = match &self.desk {
            // The Mac names the pane and the key that holds to talk.
            Some(desk) => {
                let label = desk.leaf.as_ref().map_or_else(|| self.agent.clone(), |l| l.label());
                wheel_gpui_core::composer::placeholder(&desk.look.placeholder, &label, self.transcript.busy(), Some("⌥"))
            }
            None => wheel_gpui_core::composer::placeholder("", &wheel_gpui_core::settings::agent_title(&self.agent), self.transcript.busy(), None),
        };
        self.input = Some(cx.new(|cx| InputState::new(window, cx).multi_line(true).placeholder(placeholder)));
    }
}

impl Pane {
    /// What the render draws `w` by `h` points.
    pub(super) fn body_element(&mut self, w: f32, h: f32, window: &mut Window, cx: &mut Context<Pane>) -> gpui::AnyElement {
        // Out of `self` while it draws, so a plugin page inside can borrow the pane.
        let mut body = std::mem::replace(&mut self.body, Body::Note(String::new()));
        let el = self.element(&mut body, 0, w, h, window, cx);
        self.body = body;
        el
    }

    /// `body` drawn `w` by `h` points; `slot` finds a chat's body again when its list asks for a
    /// row (0 the render's own body, `i + 1` a space's `i`th pane).
    fn element(&mut self, body: &mut Body, slot: usize, w: f32, h: f32, window: &mut Window, cx: &mut Context<Pane>) -> gpui::AnyElement {
        match body {
            Body::Page(key) => div().w(px(w)).h(px(h)).children(self.plugin_element(key, w, h, window, cx)).into_any_element(),
            Body::Note(why) => div().w(px(w)).h(px(h)).p(px(16.)).flex().items_center().justify_center().text_size(px(racks::size::CAPTION)).text_color(gpui::rgb(racks::TEXT_TERTIARY)).child(why.clone()).into_any_element(),
            Body::Space(panes) => {
                let mut grid = div().relative().w(px(w)).h(px(h)).bg(gpui::rgb(racks::WINDOW_BG));
                for (i, (rect, pane)) in panes.iter_mut().enumerate() {
                    let el = self.element(pane, i + 1, rect.w, rect.h, window, cx);
                    grid = grid.child(div().absolute().left(px(rect.x)).top(px(rect.y)).w(px(rect.w)).h(px(rect.h)).overflow_hidden().rounded(px(8.)).bg(gpui::rgb(racks::BG_PANE)).child(el));
                }
                grid.into_any_element()
            }
            Body::Term(term) => term.element(w, h, window),
            Body::Home(home) => {
                use wheel_views::home as rows_of;
                let symbol = |_: &str, size: f32, _: u32| div().w(px(size)).into_any_element();
                let tiles = wheel_views::tile::TileSource { symbols: &self.symbols, tiles: &home.tiles, raster: no_symbols, backing: self.spec.scale };
                let mut list = div().flex().flex_col().w(px(w)).h(px(h)).overflow_hidden().px(px(rows_of::LIST_SIDE))
                    .child(rows_of::host_head(symbol("server.rack", 22., 0), &home.name, None, div().into_any_element()));
                for session in &home.layout.sessions {
                    list = list.child(rows_of::session_head(&session.name, vec![]));
                    let spaces = session.spaces.iter().filter_map(|id| home.layout.spaces.iter().find(|s| &s.id == id));
                    let cards = spaces.map(|space| {
                        let pages: Vec<_> = space.shown().cloned().collect();
                        rows_of::space_row(div(), space, &pages, &tiles, &symbol, cx).into_any_element()
                    });
                    list = list.child(rows_of::space_card(cards.collect()));
                }
                if home.layout.sessions.is_empty() {
                    list = list.child(div().py(px(10.)).text_size(px(racks::size::CAPTION)).text_color(gpui::rgb(racks::TEXT_TERTIARY)).child("No sessions"));
                }
                list.into_any_element()
            }
            Body::Files(files) => {
                let blank = |_: &str, size: f32, _: u32| div().w(px(size)).h(px(size)).into_any_element();
                let inside = match &files.doc {
                    None => viewer::tree("files tree", &files.folder, |row| viewer::tree_row(&row, false, &blank).into_any_element()).into_any_element(),
                    Some(doc) => self.file_viewer(files, doc, &blank, cx).into_any_element(),
                };
                div().w(px(w)).h(px(h)).bg(gpui::rgb(racks::BG_PANE)).flex().flex_col().overflow_hidden().child(inside).into_any_element()
            }
            Body::Chat(chat) if chat.desk.is_some() => self.desk_chat(chat, slot, w, h, window, cx).into_any_element(),
            Body::Chat(chat) => {
                let width = w - 2. * rows::CHAT_SIDE;
                let fit = boxes::composer_fit(window, "", None, width, chat.hands);
                let composer = boxes::composer_box(boxes::ComposerBox {
                    id: "render".into(),
                    fit,
                    hands: chat.hands,
                    input: chat.input.clone(),
                    error: None,
                    muted: false,
                    plus: None,
                    // The iPhone's row: the model pill, the usage ring and the round button.
                    config: vec![boxes::model_pill(&chat.transcript.config, chat.hands.composer_button()).into_any_element()],
                    hint: None,
                    ring: Some(boxes::usage_ring(chat.transcript.context.as_ref(), 40.).into_any_element()),
                    mic: None,
                    round: Some(boxes::round_button("render", wheel_gpui_core::composer::right_button(chat.transcript.busy(), false, false), None, chat.hands, Rc::new(|_, _| {})).into_any_element()),
                    draft_mark: None,
                    box_mark: None,
                });
                let column_h = h - fit.height - rows::COMPOSER_ABOVE;
                let listed = (chat.count > 0).then(|| list(chat.list.clone(), cx.processor(move |this: &mut Pane, ix, _, cx| this.chat_row(slot, ix, cx).into_any_element())).size_full().into_any_element());
                rows::page(h, rows::column(column_h, listed), None, None, composer).into_any_element()
            }
        }
    }

    /// A one-file pane's file in the shared viewer, as a client shows it right after reading it.
    fn file_viewer(&self, files: &FilesBody, doc: &Doc, symbol: viewer::Symbol, cx: &mut Context<Pane>) -> gpui::Div {
        let name = wheel_gpui_core::files::name_of(&doc.path);
        let button = |id: &str, icon: &str, on: bool| viewer::bar_button(format!("files {id}"), symbol(icon, viewer::BAR_ICON, racks::TEXT_PRIMARY), on).into_any_element();
        let mut trailing = vec![];
        if doc.shows == Shows::Markdown {
            trailing.push(button("source", "doc.plaintext", true));
        }
        if matches!(doc.shows, Shows::Text | Shows::Markdown) {
            trailing.push(if doc.read_only { viewer::read_only_tag().into_any_element() } else { button("save", "square.and.arrow.down", false) });
        }
        let bar = viewer::viewer_bar(None, name, false, trailing);
        let owner = format!("files:{}", doc.path);
        let body = match &doc.shows {
            Shows::Loading => viewer::note_line("Loading…").into_any_element(),
            Shows::Failed(error) => viewer::failed(error).into_any_element(),
            Shows::Markdown => {
                let mut texts = files.blocks.texts(owner, 0, viewer::doc_dir(&files.folder, &doc.path), self);
                viewer::markdown_page(blocks_el(&files.markdown, &mut texts, &files.blocks.highlights, cx)).into_any_element()
            }
            Shows::Text => match &files.editor {
                Some(editor) => viewer::code(editor, doc.read_only).into_any_element(),
                None => viewer::note_line("Loading…").into_any_element(),
            },
            Shows::Image => {
                let mut texts = files.blocks.texts(owner, 0, String::new(), self);
                let block = viewer::image_block(&files.folder, &doc.path);
                viewer::image_page(blocks_el(&[block], &mut texts, &files.blocks.highlights, cx)).into_any_element()
            }
            Shows::Binary | Shows::QuickLook | Shows::Card => viewer::file_card(doc, &files.folder, symbol, &date).into_any_element(),
        };
        viewer::viewer(bar, None, doc.note.clone(), body)
    }

    /// An agent pane's body as the Mac draws it, `w` by `h` points inside the pane's frame.
    fn desk_chat(&self, chat: &ChatBody, slot: usize, w: f32, h: f32, window: &mut Window, cx: &mut Context<Pane>) -> gpui::Div {
        use wheel_views::agent_body as body;
        let desk = chat.desk.as_ref().expect("a desktop chat");
        let t = &chat.transcript;
        let pane = desk.leaf.as_ref().map_or("render", |l| l.id.as_str());
        let busy = t.busy();
        let fit = boxes::composer_fit(window, "", None, w - body::PANE_CHROME, Hands::Pointer);
        let extras = body::composer_extras_for(window, Some(t), false, w);
        let config = if extras.config { body::row_config(Some(t)).into_iter().map(|o| body::config_chip(pane, o, busy).into_any_element()).collect() } else { vec![] };
        // wheeld offers voice mode's ops, so an idle empty draft shows voice mode's button.
        let state = wheel_gpui_core::composer::right_button(busy, false, true);
        let above = body::hint_line(&desk.look.hint).into_iter().map(|d| d.into_any_element()).collect();
        let composer = body::composer(above, boxes::ComposerBox {
            id: pane.to_owned(),
            fit,
            hands: Hands::Pointer,
            input: chat.input.clone(),
            error: None,
            muted: false,
            plus: Some(body::row_button(format!("plus-{pane}"), None, "+").into_any_element()),
            config,
            hint: Some(body::KEYS_HINT),
            ring: Some(body::context_ring(pane, Some(t), false, extras.figure).into_any_element()),
            mic: Some(body::row_button(format!("dictate-{pane}"), None, "mic").into_any_element()),
            round: Some(boxes::round_button(pane, state, None, Hands::Pointer, Rc::new(|_, _| {})).into_any_element()),
            draft_mark: None,
            box_mark: None,
        });
        let items = body::footer_items(&desk.footer, t, desk.leaf.as_ref(), &desk.agents, &desk.board);
        let (items, more) = body::fit_footer(window, items, w - 2. * body::PAD - 2.);
        let mut shown: Vec<gpui::AnyElement> = items.iter().map(|(item, text)| body::footer_item(pane, item, text).into_any_element()).collect();
        if more {
            shown.push(body::footer_more(pane).into_any_element());
        }
        let column = (chat.count > 0).then(|| {
            let rows = list(chat.list.clone(), cx.processor(move |this: &mut Pane, ix, _, cx| this.chat_row(slot, ix, cx).into_any_element())).size_full();
            wheel_views::rem::RemScope::new(px(wheel_gpui_core::transcript::chat_rem(desk.font))).size_full().child(rows).into_any_element()
        });
        let inner = body::body(body::Body {
            pane: pane.to_owned(),
            height: h - 2. * body::PAD,
            column,
            composer_h: fit.height,
            footer_h: body::footer_height(Some(t)),
            under_h: 0.,
            strip: None,
            card: None,
            list: None,
            voice: None,
            composer: Some(composer.into_any_element()),
            footer: body::footer_line(shown).into_any_element(),
        });
        // The Mac's window sets the text every pane inherits (`text_sm`, the primary colour).
        div().w(px(w)).h(px(h)).p(px(body::PAD)).bg(gpui::rgb(racks::BG_PANE)).text_color(gpui::rgb(racks::TEXT_PRIMARY)).text_sm().child(inner)
    }

    /// The body `slot` names (see [`Pane::element`]).
    fn body_at(&self, slot: usize) -> Option<&Body> {
        match (&self.body, slot) {
            (body, 0) => Some(body),
            (Body::Space(panes), i) => panes.get(i - 1).map(|(_, body)| body),
            _ => None,
        }
    }

    /// Row `ix` of the transcript of the chat in `slot`, or the running line after the last.
    fn chat_row(&mut self, slot: usize, ix: usize, cx: &mut Context<Pane>) -> gpui::Div {
        let Some(Body::Chat(chat)) = self.body_at(slot) else { return div() };
        let t = &chat.transcript;
        if ix >= t.rows.len() {
            return if t.busy() { rows::running_line(t, false, |tint| wheel_views::status::drawn_arc(tint).into_any_element(), div().into_any_element()) } else { div() };
        }
        let plan = chat.lines.draws.get(ix).cloned().unwrap_or_else(|| vec![Draw::Row]);
        if plan.is_empty() {
            return div();
        }
        let lines = LineCtx { agent: &chat.agent, lines: Some(&chat.lines), open: Some(&chat.open), toggle: Rc::new(|_, _, _, _| {}), linked: Box::new(plain) };
        let mut texts = chat.blocks.texts(chat.agent.clone(), ix, String::new(), self);
        let mut parts = ShotRow { chat };
        let el = rows::row_body(t, ix, rows::own_draw(&plan), &lines, &mut texts, &mut parts, cx);
        rows::finish_row(el, ix, &plan, &lines)
    }
}

/// wheeld draws no SF Symbols: the platform that rasters them is Apple's.
fn no_symbols(_: &str, _: f64, _: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
    None
}

fn plain(text: &str) -> Text {
    Text { text: text.to_owned(), runs: vec![] }
}

/// What a render's row adds to the shared one: nothing a press would reach.
struct ShotRow<'a> {
    chat: &'a ChatBody,
}

impl<'c> RowParts<Context<'c, Pane>> for ShotRow<'_> {
    fn user(&mut self, _: &Row, text: &str, queued: bool, _: bool, texts: &mut Texts, _: &mut Context<'c, Pane>) -> gpui::Div {
        rows::user_row(div().child(texts.inline("user", &plain(text), racks::TEXT_PRIMARY)), queued)
    }

    fn reply(&mut self, ix: usize, row: &Row, texts: &mut Texts, cx: &mut Context<'c, Pane>) -> gpui::Div {
        let wheel_gpui_core::transcript::Kind::Reply(text) = &row.kind else { return div() };
        let col = blocks_el(&markdown::parse(text), texts, &self.chat.blocks.highlights, cx);
        if self.chat.reply_ends.binary_search(&ix).is_err() {
            return col;
        }
        let icon = || div().size(px(11.)).into_any_element();
        let fork = self.chat.transcript.fork_turns(ix, self.chat.can_fork).map(|_| icon());
        col.child(rows::reply_actions(icon(), fork))
    }

    fn card(&mut self, ix: usize, card: &CardRef, _: &mut Context<'c, Pane>) -> gpui::Div {
        match card {
            CardRef::Pane { pane } => wheel_views::cards::pane_card(div().into_any_element(), pane.clone(), wheel_views::cards::open_button(format!("card open {ix} {pane}"), self.chat.hands).into_any_element(), ""),
            CardRef::Artifact { id, name, scope, .. } => div().child(wheel_views::cards::artifact_link(format!("card link {id}"), div().into_any_element(), name, scope.name())),
            CardRef::Unknown => wheel_views::cards::unknown_card(),
        }
    }

    fn linked(&self, text: &str) -> Text {
        plain(text)
    }
}
