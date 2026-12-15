//! The panes whose state wheeld holds, drawn with the clients' own drawing (`wheel-views`): a
//! terminal from its screen, an agent's chat from its transcript. This file gathers what each
//! drawing takes and hands it over; how a row, a screen or a page looks is the shared crate's.
use std::collections::HashSet;
use std::rc::Rc;

use gpui::{AppContext as _, Context, Entity, IntoElement as _, ListAlignment, ListState, ParentElement as _, Styled as _, Window, div, list, px};
use gpui_component::input::InputState;
use wheel_gpui_core::{
    markdown::{self, Text},
    perms::Hands,
    racks,
    terminal::{self as vt, Look, TermModel},
    transcript::{Row, Transcript},
};
use wheel_plugin_view::Scoped;
use wheel_proto::CardRef;
use wheel_views::{
    chat::{Drawn, Highlights, Texts, blocks_el},
    chat_lines::{Draw, LineCtx, Lines, relayout},
    composer as boxes, terminal,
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

/// An agent's chat as an attach hands it to a client: the messages a client's transcript takes.
pub struct ChatShot {
    pub agent: String,
    pub messages: Vec<wheel_proto::ServerMsg>,
}

/// A Files pane's folder and its root's listing, as `fs_list` answers a client.
pub struct FilesShot {
    pub root: String,
    pub free: bool,
    pub entries: Vec<wheel_proto::FsEntry>,
    pub error: Option<String>,
}

/// What a render draws in its pane.
pub(super) enum Body {
    Page,
    Term(TermBody),
    Chat(Box<ChatBody>),
    Files(wheel_gpui_core::files::Folder),
}

/// The folder a Files pane shows, its root listed as a client's first `fs_list` lists it.
pub(super) fn files_body(shot: FilesShot) -> Body {
    let mut folder = wheel_gpui_core::files::Folder::new(shot.root, shot.free, None);
    folder.listed("", &shot.entries, shot.error.as_deref());
    Body::Files(folder)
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
    drawn: Rc<Scoped<Drawn>>,
    diagrams: wheel_views::diagrams::Diagrams,
    charts: wheel_views::charts::Charts,
    highlights: Highlights,
    open: HashSet<String>,
    input: Option<Entity<InputState>>,
    hands: Hands,
}

impl ChatBody {
    pub(super) fn new(shot: ChatShot, profile: Profile) -> ChatBody {
        let mut transcript = Transcript::default();
        for message in &shot.messages {
            transcript.on_message(message, &shot.agent);
        }
        let mut lines = Lines::default();
        let (busy, layout) = (transcript.busy(), lines.layout);
        relayout(&mut lines, &transcript, layout, busy, None, true);
        // A running turn draws its line after the last row.
        let count = transcript.rows.len() + usize::from(busy);
        ChatBody {
            agent: shot.agent,
            transcript,
            lines,
            list: ListState::new(count, ListAlignment::Bottom, px(OVERDRAW)),
            count,
            drawn: Rc::default(),
            diagrams: Default::default(),
            charts: Default::default(),
            highlights: Default::default(),
            open: HashSet::new(),
            input: None,
            hands: if touch(profile) { Hands::Touch } else { Hands::Pointer },
        }
    }

    /// The composer's draft, empty, showing what a client's shows for this agent.
    pub(super) fn make_input(&mut self, window: &mut Window, cx: &mut gpui::App) {
        let title = wheel_gpui_core::settings::agent_title(&self.agent);
        let placeholder = wheel_gpui_core::composer::placeholder("", &title, self.transcript.busy(), None);
        self.input = Some(cx.new(|cx| InputState::new(window, cx).multi_line(true).placeholder(placeholder)));
    }
}

impl Pane {
    /// What the pane draws `w` by `h` points, when wheeld holds its state.
    pub(super) fn body_element(&mut self, w: f32, h: f32, window: &mut Window, cx: &mut Context<Pane>) -> Option<gpui::AnyElement> {
        match &mut self.body {
            Body::Page => None,
            Body::Term(term) => Some(term.element(w, h, window)),
            Body::Files(folder) => {
                let tree = wheel_views::files::tree("files tree", folder, |row| wheel_views::files::tree_row(&row, false, &|_, size, _| div().w(px(size)).into_any_element()).into_any_element());
                Some(div().w(px(w)).h(px(h)).bg(gpui::rgb(racks::BG_PANE)).flex().flex_col().overflow_hidden().child(tree).into_any_element())
            }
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
                    config: vec![],
                    hint: None,
                    ring: None,
                    mic: None,
                    round: None,
                    draft_mark: None,
                    box_mark: None,
                });
                let column_h = h - fit.height - rows::COMPOSER_ABOVE;
                let listed = (chat.count > 0).then(|| list(chat.list.clone(), cx.processor(|this: &mut Pane, ix, _, cx| this.chat_row(ix, cx).into_any_element())).size_full().into_any_element());
                Some(rows::page(h, rows::column(column_h, listed), None, None, composer).into_any_element())
            }
        }
    }

    /// Row `ix` of the chat's transcript, or the running line after the last.
    fn chat_row(&mut self, ix: usize, cx: &mut Context<Pane>) -> gpui::Div {
        let Body::Chat(chat) = &self.body else { return div() };
        let t = &chat.transcript;
        if ix >= t.rows.len() {
            return if t.busy() { rows::running_line(t, false, |tint| wheel_views::status::drawn_arc(tint).into_any_element(), div().into_any_element()) } else { div() };
        }
        let plan = chat.lines.draws.get(ix).cloned().unwrap_or_else(|| vec![Draw::Row]);
        if plan.is_empty() {
            return div();
        }
        let lines = LineCtx { agent: &chat.agent, lines: Some(&chat.lines), open: Some(&chat.open), toggle: Rc::new(|_, _, _, _| {}), linked: Box::new(plain) };
        let mut texts = Texts {
            agent: chat.agent.clone(),
            row: ix,
            next: 0,
            selection: None,
            hover: None,
            drawn: &chat.drawn,
            kept: None,
            images: &self.images,
            dir: String::new(),
            diagrams: &chat.diagrams,
            diagram: 0,
            charts: &chat.charts,
            chart: 0,
            open_link: Rc::new(|_, _, _, _, _| {}),
            symbols: &self.symbols,
            raster: no_symbols,
        };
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

    fn reply(&mut self, _: usize, row: &Row, texts: &mut Texts, cx: &mut Context<'c, Pane>) -> gpui::Div {
        let wheel_gpui_core::transcript::Kind::Reply(text) = &row.kind else { return div() };
        blocks_el(&markdown::parse(text), texts, &self.chat.highlights, cx)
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
