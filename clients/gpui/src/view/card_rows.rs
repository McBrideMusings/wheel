//! Cards in an agent's transcript (`wheel agent card`, wheel-0but.6): a row that names a pane or an
//! artifact where the agent put it. A pane card is one line (the pane's status, kind and name, its
//! space, an Open button that shows it) over the last line of an agent pane's latest reply; the
//! request that agent waits on is drawn above the composer (`composer_perm`). An artifact card is a
//! link: a click opens the artifact's page under it, in a native web view the pane host opens under
//! the card's page id, which wheeld serves as it serves a web pane, and a second click closes it.
use super::*;
use crate::tooltip::tip;
use wheel_proto::{AgentEvent, ArtifactScope, CardRef};

/// The height of an artifact card's page in the column, in points.
pub const PAGE_H: f32 = 240.;

/// Where an artifact card's page slot was painted, and the clip the list painted it inside.
#[derive(Clone, Debug, PartialEq)]
pub struct CardSlot {
    pub id: String,
    /// The agent whose transcript holds the card.
    pub agent: String,
    pub name: String,
    pub scope: ArtifactScope,
    pub space: Option<String>,
    pub bounds: Bounds<Pixels>,
    pub clip: Bounds<Pixels>,
}

/// Each open card view's last placement: its rect, whether it is hidden, and its holes.
pub type CardPlacement = ([f64; 4], bool, Vec<[f64; 4]>);

impl Client {
    /// Note the panes `events` put cards for, so their agents are attached and a card shows their
    /// latest reply. Read once per event as it arrives, never per frame.
    pub(super) fn note_cards<'a>(&mut self, events: impl IntoIterator<Item = &'a AgentEvent>) {
        let before = self.card_panes.len();
        for event in events {
            if let AgentEvent::Card { card: CardRef::Pane { pane } } = event {
                self.card_panes.insert(pane.clone());
            }
        }
        if self.card_panes.len() != before {
            self.sync_card_agents();
        }
    }

    /// Attach the agent of every agent pane a card names, as `sync_agents` does for a shown pane,
    /// and forget the panes that closed. Run when a card arrives and when the layout changes.
    pub(super) fn sync_card_agents(&mut self) {
        let spaces = &self.spaces;
        self.card_panes.retain(|pane| spaces.iter().flat_map(|s| s.all()).any(|l| &l.id == pane));
        if self.link != Link::Up {
            return;
        }
        let agents: Vec<String> = self.card_panes.iter()
            .filter_map(|pane| self.spaces.iter().flat_map(|s| s.all()).find(|l| &l.id == pane && l.kind == "agent").and_then(|l| l.agent.clone()))
            .collect();
        for agent in agents {
            if self.attached.insert(agent.clone()) {
                self.transcripts.entry(agent.clone()).or_default();
                self.send(&ClientMsg::AgentAttach { req: None, agent });
            }
        }
    }

    /// The row for `card` in `agent`'s transcript, row `ix`.
    pub(super) fn card_row(&self, agent: &str, ix: usize, card: &CardRef, cx: &mut Context<Self>) -> gpui::Div {
        match card {
            CardRef::Pane { pane } => {
                let found = self.spaces.iter().find_map(|s| s.all().find(|l| &l.id == pane).map(|l| (s, l)));
                let Some((space, leaf)) = found else {
                    return wheel_views::cards::closed_card(pane);
                };
                let target = pane.clone();
                let open = wheel_views::cards::open_button(format!("card-open-{agent}-{ix}"), crate::racks::Hands::Pointer)
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.press(format!("card open {target}"));
                        this.show_pane(&target);
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .tooltip(tip("Show this pane"))
                    .child(recorded(agent, &format!("card-open:{ix}"), &self.controls));
                let pane_agent = leaf.agent.as_deref().filter(|_| leaf.kind == "agent");
                let perm = pane_agent.and_then(|a| self.perms.iter().find(|p| p.agent == a)).map(|p| p.title.as_str());
                let body = wheel_gpui_core::transcript::card_body(perm, pane_agent.and_then(|a| self.transcripts.get(a)), leaf.status.as_ref(), wheel_views::cards::REPLY_LINES);
                let tile = self.pane_tile(header::tile(leaf), 16., 4., 7., cx).into_any_element();
                wheel_views::cards::pane_card(tile, format!("{} · {}", self.pane_label(leaf), space.name), open.into_any_element(), &body)
            }
            CardRef::Artifact { id, name, scope, space } => {
                let open = self.card_open.contains(id);
                let target = id.clone();
                let icon = self.symbol(if open { "doc.richtext.fill" } else { "doc.richtext" }, 13., crate::racks::ACCENT).unwrap_or_else(|| div().into_any_element());
                let link = wheel_views::cards::artifact_link(format!("card-link-{agent}-{ix}"), icon, name, scope.name())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                        this.press(format!("card link {target}"));
                        if !this.card_open.remove(&target) {
                            this.card_open.insert(target.clone());
                        }
                        cx.stop_propagation();
                        cx.notify();
                    }))
                    .tooltip(tip(if open { "Close the page" } else { "Open the page here" }))
                    .child(recorded(agent, &format!("card-link:{ix}"), &self.controls));
                if !open {
                    return div().child(link);
                }
                let slot = CardSlot { id: id.clone(), agent: agent.to_owned(), name: name.clone(), scope: *scope, space: space.clone(), bounds: Bounds::default(), clip: Bounds::default() };
                let (slots, last, drew_in) = (self.card_slots.clone(), self.card_last.clone(), self.card_slots.scope());
                let page = canvas(
                    move |bounds, window, _| {
                        let clip = window.content_mask().bounds;
                        let slot = CardSlot { bounds, clip, ..slot };
                        // A slot that moved since the views were placed (a scroll) draws once more, so the
                        // view follows it.
                        if last.borrow().get(&slot.id) != Some(&(bounds, clip)) {
                            window.refresh();
                        }
                        slots.push(&drew_in, slot);
                    },
                    |_, _, _, _| (),
                ).w_full().h(px(PAGE_H));
                div().flex().flex_col().gap_1().child(link).child(page)
            }
            CardRef::Unknown => wheel_views::cards::unknown_card(),
        }
    }

    /// Open, place and close the artifact cards' views from the slots the last frame painted: a
    /// slot partly outside the column has that part cut out, one wholly outside is hidden, and a
    /// card no longer painted (scrolled away, or its pane gone) has its view closed.
    pub(super) fn sync_card_views(&mut self) {
        // A footer menu is laid out where it fits only once drawn, so the overlay that keeps card
        // views off it follows it each frame while it is open, and is cleared once after it closes.
        let menu = self.footer_menu_rect().is_some();
        if menu || self.footer_overlay {
            self.sync_sidebar_overlay();
            self.footer_overlay = menu;
        }
        // A replayed pane body keeps the slots it drew last; a body that drew again replaced its own.
        let slots: Vec<CardSlot> = self.card_slots.borrow().clone();
        self.card_slots.clear(super::scoped::SHELL);
        let over: Vec<Rect> = self.tray_holes().into_iter().chain(self.edge_bar()).chain(self.toast_frames.borrow().iter().copied()).chain(self.picker_card.as_ref().map(|c| c.2)).collect();
        let at = |r: Rect| [f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)];
        let mut seen = HashSet::new();
        for slot in &slots {
            if !seen.insert(slot.id.clone()) {
                continue;
            }
            if !self.card_views.contains_key(&slot.id) {
                let space = slot.space.clone().or_else(|| self.space_id.clone());
                let cwd = space.as_deref().and_then(|id| self.spaces.iter().find(|s| s.id == id)).map(|s| s.dir().to_owned()).unwrap_or_default();
                if let Some(pane) = self.agent_pane_id(&slot.agent) {
                    self.card_holders.insert(slot.id.clone(), pane);
                }
                let page = crate::layout::ServedPage { name: slot.name.clone(), scope: slot.scope.name().to_string(), path: String::new() };
                self.native.open_artifact(&slot.id, &page, space.as_deref(), &cwd, &self.endpoint.daemon());
                self.log_local(format!("card view opened: {} for artifact {} ({})", slot.id, slot.name, slot.scope.name()));
            }
            let b = rect_of(slot.bounds);
            let c = rect_of(slot.clip);
            let hidden = b.y >= c.y + c.h || b.y + b.h <= c.y || b.w <= 0. || b.h <= 0.;
            let mut holes: Vec<[f64; 4]> = over.iter().copied().chain(self.ring_cuts("", b)).map(at).collect();
            if b.y < c.y {
                holes.push(at(Rect { x: b.x, y: b.y, w: b.w, h: c.y - b.y }));
            }
            if b.y + b.h > c.y + c.h {
                holes.push(at(Rect { x: b.x, y: c.y + c.h, w: b.w, h: b.y + b.h - (c.y + c.h) }));
            }
            // A page in the pane the folder picker is over dims and takes no clicks, as the pane does.
            let covered = self.picker_card.as_ref().is_some_and(|(_, pane, _)| b.x >= pane.x && b.x < pane.x + pane.w && b.y < pane.y + pane.h && b.y + b.h > pane.y);
            if covered {
                self.native.cover_also(&slot.id);
            }
            let placement = (at(b), hidden, holes);
            if self.card_views.get(&slot.id) != Some(&placement) {
                self.native.hole_radii(&slot.id, &self.tray_hole_radii(&placement.2));
                self.native.place(&slot.id, placement.0, placement.1, &placement.2, if covered { 0.35 } else { 1. });
                self.card_views.insert(slot.id.clone(), placement);
            }
        }
        let gone: Vec<String> = self.card_views.keys().filter(|id| !seen.contains(*id)).cloned().collect();
        for id in gone {
            self.native.close(&id);
            self.card_views.remove(&id);
        }
        *self.card_last.borrow_mut() = slots.into_iter().map(|s| (s.id, (s.bounds, s.clip))).collect();
    }

    /// The card views for `/state`: each open view's page id, rect, whether hidden, and its holes.
    pub(super) fn card_views_json(&self) -> serde_json::Value {
        let mut views: Vec<_> = self.card_views.iter().map(|(id, (rect, hidden, holes))| serde_json::json!({"id": id, "rect": rect, "hidden": hidden, "holes": holes})).collect();
        views.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        serde_json::json!(views)
    }
}

fn rect_of(b: Bounds<Pixels>) -> Rect {
    Rect { x: f32::from(b.origin.x), y: f32::from(b.origin.y), w: f32::from(b.size.width), h: f32::from(b.size.height) }
}
