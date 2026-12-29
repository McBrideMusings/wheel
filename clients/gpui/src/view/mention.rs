//! `@` in an agent's composer: the list of panes across every server, the chip a pick leaves in
//! the draft and the paste that collapses to one. The model is `crate::pane_mention`; the input
//! paints each chip over its tag (`gpui_component::input::ChipView`).
use super::*;
use wheel_views::chat::Texts;
use wheel_gpui_core::markdown::Text;
use crate::view::link_chip;
use crate::link_chips;
use crate::pane_mention::{self, Candidate};
use crate::view::title::{TileArt, tile_div};
use crate::composer::Picker;
use gpui::{Hsla, ImageSource, KeyDownEvent, img};
use gpui_component::input::ChipView;
use wheel_proto::pane_ref::PaneRef;

/// One row of the list, and how many show at most before the rest wait for the arrows.
const ROW: f32 = 24.;
/// What a row's dim line adds to its height.
const DIM: f32 = 12.;
const ROWS: usize = 7;
/// The most panes ranked into the list.
const MOST: usize = 50;
const TILE: f32 = 14.;

/// The room the list takes for `count` rows (the "No match" row for none), zero while shut.
pub(super) fn list_height(open: Option<usize>) -> f32 {
    open.map_or(0., |n| n.clamp(1, ROWS) as f32 * ROW + 4.)
}

type MachineIcon = (std::sync::Arc<gpui::Image>, f32, f32);

/// What a chip draws: the pane's tile and name, and the machine it is on when that is not the agent's.
#[derive(Clone)]
struct Face {
    art: TileArt,
    name: String,
    machine: Option<(Option<MachineIcon>, String)>,
}

fn chip_element(face: &Face) -> gpui::AnyElement {
    let tint = Hsla::from(rgb(crate::racks::ACCENT)).opacity(0.2);
    let machine = face.machine.as_ref().map(|(icon, name)| {
        div().flex_none().flex().items_center().gap(px(3.))
            .children(icon.as_ref().map(|(image, w, h)| img(ImageSource::Image(image.clone())).w(px(*w)).h(px(*h)).flex_none()))
            .child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(name.clone()))
    });
    // The spacing and type of `link_element`, which `pane_mention`'s tag leaves this much room for.
    div().size_full().bg(rgb(crate::racks::SURFACE_CARD)).child(
        div().size_full().rounded(px(5.)).bg(tint).flex().items_center().gap(px(3.)).px(px(2.)).overflow_hidden().whitespace_nowrap()
            .child(tile_div(&face.art, TILE, 4., 8.))
            .child(div().min_w_0().flex_shrink(1.).overflow_hidden().text_ellipsis().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(face.name.clone()))
            .children(machine),
    ).into_any_element()
}

impl Client {
    /// The list `agent`'s draft opens: the panes its `@` words match, best first (empty for "No
    /// match"), and the highlighted one; None while there is no `@` word or Esc shut the list.
    pub(super) fn mention_matches(&self, agent: &str) -> Option<(Vec<Candidate>, usize)> {
        let draft = self.drafts.get(&self.keys.of(agent))?;
        let query = pane_mention::query(draft)?;
        let none = Picker::default();
        let picker = self.pickers.get(&self.keys.of(agent)).unwrap_or(&none);
        if picker.is_shut(draft) {
            return None;
        }
        let all = crate::directory::panes();
        let here = (self.endpoint.server(), self.space_id.as_deref().unwrap_or(""));
        let rows: Vec<Candidate> = pane_mention::rank(query, &all, here).into_iter().take(MOST).map(|i| all[i].clone()).collect();
        let at = picker.highlighted(rows.len());
        Some((rows, at))
    }

    /// The rows `agent`'s `@` list shows, for the room it takes; None while the command list holds the place or the list is shut.
    pub(super) fn mention_open(&self, agent: &str, harness: &str) -> Option<usize> {
        if !self.command_matches(agent, harness).0.is_empty() {
            return None;
        }
        self.mention_matches(agent).map(|(rows, _)| rows.len())
    }

    /// A key while the `@` list is open, the commands' keys: Up and Down move, Tab and Return take the
    /// highlighted pane (Return never sends while the list shows panes), Esc shuts the list. False leaves
    /// the key to the rest, so `@README` typed out and sent goes as typed.
    pub(super) fn mention_key(&mut self, agent: &str, e: &KeyDownEvent) -> bool {
        let k = &e.keystroke;
        let Some((rows, at)) = self.mention_matches(agent).filter(|(rows, _)| !rows.is_empty()) else { return false };
        let draft = self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default();
        let picker = self.pickers.entry(self.keys.of(agent)).or_default();
        match k.key.as_str() {
            "down" | "up" => picker.step(rows.len(), k.key == "down"),
            "escape" => picker.dismiss(&draft),
            "tab" | "enter" if k.key == "tab" || !k.modifiers.shift => self.accept_mention(agent, &rows[at]),
            _ => return false,
        }
        true
    }

    /// `pane` replaces the `@` words in `agent`'s draft as a chip.
    fn accept_mention(&mut self, agent: &str, pane: &Candidate) {
        let r = pane.reference();
        let tag = self.pane_chips.add(&r, r.block(&pane.kind), &r.name, pane_mention::machine(&r, &self.here_id()));
        let draft = self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default();
        self.log(format!("mention in {agent}: {}", tag.replace(pane_mention::NBSP, " ")));
        self.set_draft(agent, pane_mention::accepted(&draft, &tag));
    }

    /// A click on row `index` of `agent`'s `@` list.
    fn pick_mention(&mut self, agent: &str, index: usize) {
        if let Some((rows, _)) = self.mention_matches(agent)
            && let Some(pane) = rows.get(index)
        {
            self.press(format!("mention {agent} {}", pane.pane));
            self.accept_mention(agent, pane);
        }
    }

    /// The list over the composer: up to `ROWS` rows around the highlight, each the pane's tile and
    /// name, then where it is (`space - session` (its machine's mark first when there is more than one server).
    pub(super) fn mention_list(&self, agent: &str, rows: &[Candidate], at: usize, query: &str, cx: &mut Context<Self>) -> gpui::Div {
        let mut list = div().flex_none().flex().flex_col().mt_1().p(px(2.)).rounded_sm().bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
            .child(recorded(agent, "mention-list", &self.controls));
        if rows.is_empty() {
            return list.child(div().h(px(ROW)).flex().items_center().px_2().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("No match"));
        }
        let groups = crate::directory::groups();
        let many = groups.len() > 1;
        let start = (at + 1).saturating_sub(ROWS);
        for (i, c) in rows.iter().enumerate().skip(start).take(ROWS) {
            let a = agent.to_owned();
            let group = groups.iter().find(|g| g.key == c.server_key);
            let machine = many.then(|| group.and_then(|g| self.symbol(g.icon(), 12., crate::racks::TEXT_SECONDARY))).flatten();
            let dim = pane_mention::dim_line(c, query);
            let mut name = div().flex().items_center().text_color(rgb(crate::racks::TEXT_PRIMARY));
            for (text, hit) in pane_mention::marked(&c.name, query) {
                name = name.child(div().when(hit, |d| d.text_color(rgb(crate::racks::ACCENT)).font_weight(FontWeight::SEMIBOLD)).child(text));
            }
            let mut place = div().flex().items_center();
            for (n, part) in [c.space_name.as_str(), c.session_name.as_str()].into_iter().filter(|p| !p.is_empty()).enumerate() {
                place = place.when(n > 0, |d| d.child(" - "));
                for (text, hit) in pane_mention::marked(part, query) {
                    place = place.child(div().when(hit, |d| d.text_color(rgb(crate::racks::ACCENT)).font_weight(FontWeight::SEMIBOLD)).child(text));
                }
            }
            list = list.child(div().relative().h(px(if dim.is_some() { ROW + DIM } else { ROW })).flex().items_center().gap_2().px_2().rounded_sm().cursor_pointer().overflow_hidden().whitespace_nowrap()
                .when(i == at, |d| d.bg(rgb(crate::racks::SURFACE_RAISED)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    this.pick_mention(&a, i);
                    cx.stop_propagation();
                    cx.notify();
                }))
                .child(self.pane_tile(c.tile, TILE, 4., 8., cx))
                .child(div().flex().flex_col().min_w_0().child(name).children(dim.map(|d| div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).overflow_hidden().text_ellipsis().child(d))))
                .children(machine)
                .child(div().flex_1().min_w_0().overflow_hidden().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(place))
                .child(recorded(agent, &format!("mention:{}/{}", c.server_id, c.pane), &self.controls)));
        }
        list
    }

    /// This window's server's `host.id`.
    fn here_id(&self) -> String {
        crate::directory::groups().into_iter().find(|g| g.key == self.endpoint.server()).map(|g| g.id).unwrap_or_default()
    }

    /// What the chip for `r` draws: its pane's tile and name, and its machine when that is not this window's.
    fn chip_face(&self, r: &PaneRef, cx: &App) -> Face {
        let all = crate::directory::panes();
        let groups = crate::directory::groups();
        let here = self.here_id();
        let found = all.iter().find(|c| c.server_id == r.server_id && c.pane == r.pane);
        let tile = found.map_or(header::Tile::Letters("•"), |c| c.tile);
        let machine = pane_mention::machine(r, &here).map(|name| {
            let icon = groups.iter().find(|g| g.id == r.server_id).map_or("laptopcomputer", |g| g.icon());
            (title::symbol_image(&self.symbols, icon, 11., crate::racks::TEXT_SECONDARY), name.to_owned())
        });
        Face { art: self.tile_art(tile, TILE, cx), name: found.map_or_else(|| r.name.clone(), |c| c.name.clone()), machine }
    }

    /// A click on a chip: show the pane it names, on this wheeld or another, or say it is closed.
    pub(super) fn open_pane_ref(&mut self, r: &PaneRef, cx: &mut Context<Self>) {
        let here = self.here_id();
        let opened = if r.server_id.is_empty() || r.server_id == here {
            self.reveal_pane(&r.pane)
        } else if crate::directory::panes().iter().any(|c| c.server_id == r.server_id && c.pane == r.pane) {
            crate::directory::ask(crate::directory::Ask::ShowPane { window: self.window_id.clone(), server_id: r.server_id.clone(), pane: r.pane.clone() });
            true
        } else {
            false
        };
        self.log(format!("pane chip {}/{}: {}", r.server_id, r.pane, if opened { "shown" } else { "closed" }));
        if !opened {
            self.post(crate::toasts::Toast::posted(format!("pane-chip:{}", r.pane), crate::toasts::Level::Warning, format!("{} is closed.", if r.name.is_empty() { &r.pane } else { &r.name }), None));
        }
        cx.notify();
    }

    /// A sent message's bubble content: its text with each pane reference and link drawn as the
    /// composer draws them, a chip over its tag; None when the message holds no reference block and no link.
    pub(super) fn history_pieces(&self, agent: &str, text: &str, texts: &mut Texts, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let pieces = pane_mention::history(text)?;
        let mut column = div().flex().flex_col();
        for pieces in pane_mention::rows(pieces) {
            let mut row = div().flex().flex_wrap().items_center().gap_x(px(4.)).gap_y(px(2.));
            if pieces.is_empty() {
                // A blank line keeps its height.
                row = row.child(texts.inline("user", &self.linked_text(agent, "\u{a0}"), crate::racks::TEXT_PRIMARY));
            }
            // Words and chips are one wrapping text, so a chip sits in its sentence.
            let mut words = Text::default();
            let mut chips = vec![];
            for piece in pieces {
                match piece {
                    pane_mention::Piece::Text(t) => {
                        let linked = self.linked_text(agent, &t);
                        let at = words.text.len();
                        words.text.push_str(&linked.text);
                        words.runs.extend(linked.runs.into_iter().map(|mut r| {
                            r.range = r.range.start + at..r.range.end + at;
                            r
                        }));
                    }
                    pane_mention::Piece::Link(url) => {
                        words.text.push_str(&self.link_chips.tag(&url));
                        chips.push(self.sent_link(agent, url, cx).into_any_element());
                    }
                    pane_mention::Piece::Pane(r) => {
                        let (tag, chip) = self.sent_pane(r, cx);
                        words.text.push_str(&tag);
                        chips.push(chip);
                    }
                }
            }
            column = column.child(flush(row, &mut words, &mut chips, texts));
        }
        Some(column)
    }

    /// A sent message's chip for `r` and the tag it is painted over; a press shows the pane.
    fn sent_pane(&self, r: PaneRef, cx: &mut Context<Self>) -> (String, gpui::AnyElement) {
        let face = self.chip_face(&r, cx);
        // Copied, it pastes back as this chip.
        let kind = crate::directory::panes().iter().find(|c| c.server_id == r.server_id && c.pane == r.pane).map(|c| c.kind.clone());
        // Under the name it is drawn with, which the composer's chip for that tag then reads.
        let named = PaneRef { name: face.name.clone(), ..r.clone() };
        let block = named.block(&kind.unwrap_or_else(|| if r.agent.is_some() { "agent" } else { "terminal" }.to_owned()));
        let tag = self.pane_chips.add(&named, block, &face.name, face.machine.as_ref().map(|(_, name)| name.as_str()));
        let chip = div().id(gpui::ElementId::Name(format!("pane-chip-{}-{}", r.server_id, r.pane).into())).size_full().cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                this.press(format!("pane chip {}/{}", r.server_id, r.pane));
                this.open_pane_ref(&r, cx);
                cx.stop_propagation();
                cx.notify();
            }))
            .child(chip_element(&face));
        (tag, chip.into_any_element())
    }

    /// The view the input paints over each chip in `agent`'s draft: the tile and name of the pane
    /// it names, and its machine when that is not this agent's. A tag nobody made a chip of
    /// (typed by hand) gets none.
    pub(super) fn chip_view(&self, agent: &str, cx: &mut Context<Self>) -> Option<ChipView> {
        let draft = self.drafts.get(&self.keys.of(agent))?;
        let ranges = link_chips::ranges(draft);
        if ranges.is_empty() {
            return None;
        }
        let mut faces: HashMap<String, Face> = HashMap::new();
        let mut links = HashMap::new();
        for range in ranges {
            let tag = &draft[range];
            if let Some(r) = self.pane_chips.get(tag) {
                // The name the tag was made with, so the chip is as wide as its text.
                let mut face = self.chip_face(&r, cx);
                face.name = if r.name.is_empty() { r.pane.clone() } else { r.name.clone() };
                faces.insert(tag.to_owned(), face);
            } else if let Some(face) = self.link_face(tag) {
                links.insert(tag.to_owned(), face);
            }
        }
        let client = cx.entity().downgrade();
        let symbols = self.symbols.clone();
        Some(ChipView {
            find: Rc::new(link_chips::ranges),
            render: Rc::new(move |tag| match links.get(tag) {
                Some((icon, label)) => Some(link_chip::link_element(icon.clone(), title::symbol(&symbols, "globe", 14., crate::racks::TEXT_SECONDARY), label)),
                None => faces.get(tag).map(chip_element),
            }),
            click: Rc::new(move |tag, _, cx| {
                let tag = tag.to_owned();
                client.update(cx, |client, cx| {
                    if let Some(r) = client.pane_chips.get(&tag) {
                        client.open_pane_ref(&r, cx);
                    }
                }).ok();
            }),
        })
    }

    /// `agent`'s draft was edited from `old` to `value` in `input`: a chip the edit cut into goes
    /// whole, and a pasted reference block becomes its chip. Returns the draft after.
    pub(super) fn reshape_chips(&mut self, input: &gpui::Entity<InputState>, old: &str, value: String, window: &mut Window, cx: &mut Context<Self>) -> String {
        if let Some(range) = pane_mention::leftover(old, &value) {
            input.update(cx, |state, cx| state.replace_range(range, "", window, cx));
            return input.read(cx).value().to_string();
        }
        let cursor = input.read(cx).cursor();
        if let Some(collapsed) = self.pane_chips.collapse(&value, &self.here_id()) {
            // What follows the caret stays after the chip.
            let caret = collapsed.len().saturating_sub(value.len().saturating_sub(cursor));
            input.update(cx, |state, cx| {
                let len = state.text().len();
                state.replace_range(0..len, &collapsed, window, cx);
                state.set_cursor_offset(caret.min(collapsed.len()), cx);
            });
            return collapsed;
        }
        // A paste of a link becomes its chip; a link being typed stays text.
        let added = crate::link_chips::inserted(old, &value);
        if added.len() >= PASTED && value[added.clone()].contains("http")
            && let Some(collapsed) = self.link_chips.collapse(&value, added)
        {
            let after = value.len().saturating_sub(cursor);
            input.update(cx, |state, cx| {
                let len = state.text().len();
                state.replace_range(0..len, &collapsed, window, cx);
                let mut at = collapsed.len().saturating_sub(after);
                while !collapsed.is_char_boundary(at) {
                    at -= 1;
                }
                state.set_cursor_offset(at, cx);
            });
            return collapsed;
        }
        value
    }
}

/// The least an edit adds to be a paste of a link: `http://a.io`.
const PASTED: usize = 11;

/// Put the words gathered so far into `row`, their link chips drawn over them.
fn flush(row: gpui::Div, words: &mut Text, chips: &mut Vec<gpui::AnyElement>, texts: &mut Texts) -> gpui::Div {
    if words.text.is_empty() {
        return row;
    }
    let words = std::mem::take(words);
    texts.overlays = std::mem::take(chips);
    row.child(div().min_w_0().child(texts.inline("user", &words, crate::racks::TEXT_PRIMARY)))
}
