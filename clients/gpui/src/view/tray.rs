//! The tray chip over the shown space's grid and the list it opens (TrayChip.swift): one row per
//! backgrounded pane, which puts the pane back in the grid; its pop-out button pops it out.
use super::*;
use crate::tooltip::tip;
use gpui::{Animation, AnimationExt};
use crate::tray::{self, Drag, Place};
use serde_json::{Value, json};
use wheel_proto::PaneSite;

/// The corners the chip and the list draw (`rounded(9)`, `rounded_md`).
const CHIP_RADIUS: f64 = 9.;
const LIST_RADIUS: f64 = 6.;

impl Client {
    /// The panes in the shown space's tray, in the order wheeld lists them; none while the grid
    /// draws nothing of its own (a little window shows the space, the body draws its own: `grid_off`).
    pub fn tray_panes(&self) -> Vec<Leaf> {
        // A pane drawn alone for a shot is the whole picture: no chip draws over it.
        if self.space_away() || self.grid_off() || self.solo.is_some() {
            return vec![];
        }
        self.space().map(|s| s.backgrounded.iter().flat_map(leaves_of).cloned().collect()).unwrap_or_default()
    }
    /// Where the chip draws (window coordinates): at its place on the grid's edge, or under the
    /// pointer while it is dragged; None while the space has nothing in its tray.
    pub fn tray_chip_rect(&self) -> Option<Rect> {
        if self.tray_panes().is_empty() {
            return None;
        }
        let area = self.grid_area();
        let (x, y) = match self.tray_drag.as_ref().filter(|d| d.moved) {
            Some(d) => (d.at.0 - tray::SIZE / 2., d.at.1 - tray::SIZE / 2.),
            None => self.tray_store.borrow().origin(area, self.win.viewport),
        };
        Some(Rect { x, y, w: tray::SIZE, h: tray::SIZE })
    }
    /// The list while it is open: beside the chip, away from its edge.
    pub fn tray_list_rect(&self) -> Option<Rect> {
        if !self.tray_is_open() || self.tray_drag.is_some() {
            return None;
        }
        let chip = self.tray_chip_rect()?;
        Some(tray::list_rect(chip, self.tray_store.borrow().edge, self.tray_panes().len(), self.grid_area()))
    }
    /// What the chip and its list cover, cut out of every native view so they draw over terminals and pages.
    pub(super) fn tray_holes(&self) -> Vec<Rect> {
        self.tray_chip_rect().into_iter().chain(self.tray_list_rect()).collect()
    }
    /// The corner radius of each of `holes` (window rects): the chip's and the list's own, so the
    /// view under a rounded corner shows there and not the window behind it; the rest are square.
    pub(super) fn tray_hole_radii(&self, holes: &[[f64; 4]]) -> Vec<f64> {
        let at = |r: Option<Rect>| r.map(|r| [f64::from(r.x), f64::from(r.y), f64::from(r.w), f64::from(r.h)]);
        let (chip, list) = (at(self.tray_chip_rect()), at(self.tray_list_rect()));
        holes.iter().map(|h| if Some(*h) == chip { CHIP_RADIUS } else if Some(*h) == list { LIST_RADIUS } else { 0. }).collect()
    }
    /// A pane in the tray needs the person: the chip carries the orange badge, and the pane stays in the tray.
    pub fn tray_needs_you(&self) -> bool {
        self.tray_panes().iter().any(|l| matches!(l.status, Some(PaneStatus::NeedsYou { .. })))
    }
    /// The list closes, as a click away from a popover closes it.
    pub fn close_tray(&mut self) {
        self.tray_move = None;
        if let Some(space) = self.tray_open.take() {
            self.log(format!("tray list {space}: closed"));
        }
    }
    /// The list is open for the space shown, which still has a pane in its tray (AppModel.trayOpen).
    pub fn tray_is_open(&self) -> bool {
        self.tray_open.is_some() && self.tray_open == self.space_id && !self.tray_panes().is_empty()
    }
    pub(super) fn toggle_tray(&mut self) {
        if self.tray_is_open() {
            self.close_tray();
        } else if let Some(space) = self.space_id.clone().filter(|_| !self.tray_panes().is_empty()) {
            self.log(format!("tray list {space}: opened"));
            self.tray_open = Some(space);
        }
    }
    /// A press on the chip: a click opens or closes the list, a drag moves the chip.
    pub fn tray_press(&mut self, x: f32, y: f32) {
        self.tray_drag = Some(Drag { start: (x, y), at: (x, y), moved: false });
    }
    pub(super) fn tray_move(&mut self, x: f32, y: f32) {
        let Some(drag) = &mut self.tray_drag else { return };
        drag.at = (x, y);
        if !drag.moved && (x - drag.start.0).hypot(y - drag.start.1) >= tray::DRAG_DISTANCE {
            drag.moved = true;
            self.tray_open = None;
        }
    }
    /// The release at (`x`, `y`): a drag pins the chip to the edge nearest where it was let go, for
    /// every space; a click toggles the list.
    pub(super) fn tray_release(&mut self, x: f32, y: f32) {
        let Some(drag) = self.tray_drag.take() else { return };
        if !drag.moved {
            self.toggle_tray();
            return;
        }
        if self.tray_panes().is_empty() {
            return;
        }
        let place = Place::nearest(x, y, self.grid_area(), self.win.viewport);
        self.tray_store.borrow_mut().update(|p| *p = place);
        self.log(format!("tray chip: {}", place.text()));
    }
    /// A tray row: the pane goes to `site`. The list closes once wheeld has moved it, and stays
    /// open when the pane is there already or wheeld refuses (its refusal shows as a toast).
    pub fn tray_choose(&mut self, pane: &str, site: PaneSite) {
        self.tray_move = self.set_site(pane, site);
        if self.tray_move.is_none() {
            self.log(format!("tray row {pane}: already {}, the list stays open", site.name()));
        }
    }
    /// wheeld's answer to a layout request: the tray row's move closes the list, its refusal keeps it.
    pub(super) fn tray_answered(&mut self, req: u64, refused: bool) {
        if self.tray_move != Some(req) {
            return;
        }
        if refused {
            self.tray_move = None;
            self.log("tray row: the move was refused, the list stays open".to_owned());
        } else {
            self.close_tray();
        }
    }
    /// The chip and, while open, the list, over the grid and its cards.
    pub(super) fn tray_elements(&self, window: &Window, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let Some(chip) = self.tray_chip_rect() else { return vec![] };
        let panes = self.tray_panes();
        let needs_you = self.tray_needs_you();
        let icon = self.symbol("square.stack", 15., crate::racks::TEXT_PRIMARY).unwrap_or_else(|| div().child("▤").into_any_element());
        let mut out = vec![];
        let mut el = div().id("tray-chip").absolute().left(px(chip.x)).top(px(chip.y)).w(px(chip.w)).h(px(chip.h)).occlude()
            .rounded(px(9.)).bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).shadow_md()
            .flex().items_center().justify_center().cursor_pointer().child(icon)
            .tooltip(tip(if needs_you { "Backgrounded panes, one needs you" } else { "Backgrounded panes" }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.tray_press(f32::from(e.position.x), f32::from(e.position.y));
                cx.notify();
            }))
            // A release before the next frame draws the capture layer lands on the chip itself.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &MouseUpEvent, _, cx| this.window_mouse_up(e, cx)));
        if needs_you {
            el = el.child(div().absolute().top(px(-3.)).right(px(-3.)).w(px(10.)).h(px(10.)).rounded_full().bg(rgb(crate::racks::NEEDS_YOU)));
        }
        // In the chip's corner while a pane of the closed list sounds.
        let sounds = crate::sound::any(self.server(), panes.iter().map(|l| l.id.as_str()));
        el = el.children(self.speaker(sounds, 10.).map(|s| s.absolute().bottom(px(2.)).right(px(2.))));
        out.push(el.into_any_element());
        let Some(list) = self.tray_list_rect() else { return out };
        let mut card = div().id("tray-list").absolute().left(px(list.x)).top(px(list.y)).w(px(list.w)).h(px(list.h)).occlude()
            .py(px(tray::PAD)).flex().flex_col().rounded_md().bg(rgb(crate::racks::SURFACE_SHEET)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).shadow_lg()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        for leaf in &panes {
            let (row_pane, pop_pane) = (leaf.id.clone(), leaf.id.clone());
            let tile = self.pane_tile(header::tile(leaf), tray::TILE, 5., 8., cx);
            let pop = self.symbol("rectangle.on.rectangle", 11., crate::racks::TEXT_SECONDARY).unwrap_or_else(|| div().text_xs().child("⧉").into_any_element());
            let title = tray::title(leaf);
            // A name wider than its room scrolls to its end and back.
            let overflow = title::text_width(window, &title, f32::from(window.text_style().font_size.to_pixels(window.rem_size()))) - tray::NAME_W;
            let name = div().absolute().left_0().top_0().h_full().flex().items_center().whitespace_nowrap().child(title);
            let name = if overflow > 0. {
                name.with_animation(gpui::ElementId::Name(format!("tray-name-{}", leaf.id).into()), Animation::new(std::time::Duration::from_millis(tray::marquee_cycle_ms(overflow))).repeat(),
                    move |d, t| d.left(px(-tray::marquee_offset(t, overflow)))).into_any_element()
            } else {
                name.into_any_element()
            };
            // The pop-out button's name shows over the row's, inside the list, where a tooltip would be cut off by the native view under it.
            let group = format!("tray-pop-group-{}", leaf.id);
            let hint = div().absolute().left_0().top_0().size_full().flex().items_center().bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(crate::racks::TEXT_SECONDARY)).opacity(0.)
                .group_hover(group.clone(), |s| s.opacity(1.)).child("Pop out");
            card = card.child(div().id(gpui::ElementId::Name(format!("tray-row-{}", leaf.id).into())).h(px(tray::ROW)).flex_none().pl(px(12.)).pr(px(tray::POP_INSET)).flex().items_center().gap_2()
                .hover(|s| s.bg(rgb(crate::racks::SURFACE_RAISED))).cursor_pointer()
                // A row and its button act on release, as a button does.
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tray_choose(&row_pane, PaneSite::Grid);
                    cx.notify();
                }))
                .child(tile)
                .children(self.speaker(crate::sound::any(self.server(), [leaf.id.as_str()]), 13.))
                .child(div().relative().flex_1().min_w_0().h_full().overflow_hidden().child(name).child(hint))
                .child(div().id(gpui::ElementId::Name(format!("tray-pop-{}", leaf.id).into())).group(group).w(px(tray::POP)).h(px(tray::POP)).flex_none().rounded_sm().flex().items_center().justify_center()
                    .hover(|s| s.bg(rgb(crate::racks::SURFACE_SELECTED))).child(pop)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.tray_choose(&pop_pane, PaneSite::Popped);
                        cx.notify();
                    }))));
        }
        out.push(card.into_any_element());
        out
    }
    /// The tray as `/state` reports it: the chip, its badge, its place, the list and each row's rect.
    pub(super) fn tray_json(&self) -> Value {
        let at = |r: Rect| json!([r.x, r.y, r.w, r.h]);
        let place = **self.tray_store.borrow();
        let list = self.tray_list_rect();
        let rows: Vec<Value> = self.tray_panes().iter().enumerate().map(|(i, l)| {
            let row = list.map(|r| Rect { x: r.x, y: r.y + tray::PAD + i as f32 * tray::ROW, w: r.w, h: tray::ROW });
            let pop = row.map(|r| Rect { x: r.x + r.w - tray::POP_INSET - tray::POP, y: r.y + (tray::ROW - tray::POP) / 2., w: tray::POP, h: tray::POP });
            json!({"pane": l.id, "sound": crate::sound::any(self.server(), [l.id.as_str()]), "title": tray::title(l), "icon": tray::icon(&l.kind), "tile": header::tile(l).name(), "frame": row.map(at), "pop": pop.map(at)})
        }).collect();
        json!({"chip": self.tray_chip_rect().map(at), "open": list.is_some(), "badge": self.tray_needs_you(), "sound": crate::sound::any(self.server(), self.tray_panes().iter().map(|l| l.id.as_str())), "place": tray::edge_name(place.edge), "anchor": tray::anchor_name(place.anchor), "offset": place.offset,
            "list": list.map(at), "rows": rows, "dragging": self.tray_drag.as_ref().map(|d| d.moved), "moving": self.tray_move})
    }
}
