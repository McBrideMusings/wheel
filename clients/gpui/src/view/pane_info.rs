//! The Pane info popover: the header's ⓘ button, or Pane Info in the ⋯ menu, opens it under that
//! pane's header. It shows the pane's program tile and name, the machine it runs on, a few rows
//! by pane kind and one copy button that puts wheeld's pane reference on the clipboard; a chevron
//! opens every field. The fields and the reference come from `pane_info` (AppModel.requestPaneInfo).
use super::*;
use super::settings::{DIM, LINE, PANEL, TEXT};
use crate::racks::{DONE, SURFACE_RAISED, TEXT_SECONDARY};
use crate::tooltip::tip;
use wheel_proto::pane_ref::PaneRef;
use wheel_proto::InfoField;
use serde_json::Value;
use std::time::Duration;

const WIDTH: f32 = 320.;
const PAD: f32 = 14.;
/// The icon column of a row, and the gap after it; every value chip fills the rest, so all chips
/// are one width.
const ICON_W: f32 = 18.;
const GAP: f32 = 10.;
const CHIP_W: f32 = WIDTH - 2. * PAD - ICON_W - GAP;
const COPIED_FOR: Duration = Duration::from_millis(1500);

/// The popover open over one pane: its request, and what wheeld answered (none while it waits).
#[derive(Clone, Debug, Default)]
pub struct PaneInfo {
    pub pane: String,
    req: u64,
    pub kind: String,
    pub fields: Option<Vec<InfoField>>,
    /// The block the copy button puts on the clipboard.
    pub reference: String,
    /// wheeld's refusal, shown where the spinner was.
    pub failure: Option<String>,
    /// The copy button shows its check until [`COPIED_FOR`] after the last copy.
    pub copied: bool,
    copies: u32,
    /// Every field shows, not only the key rows.
    pub expanded: bool,
}

/// The key rows of a pane kind, by field label: each label with the SF Symbol that stands for it.
fn key_rows(kind: &str) -> &'static [(&'static str, &'static str)] {
    match kind {
        "agent" => &[("Pane", "number"), ("Agent", "sparkle"), ("Directory", "folder")],
        "terminal" => &[("Pane", "number"), ("Directory", "folder")],
        "browser" => &[("Pane", "number"), ("Home", "globe")],
        "web" => &[("Pane", "number"), ("Artifact", "doc.richtext")],
        "files" => &[("Pane", "number"), ("Folder", "folder")],
        _ => &[("Pane", "number")],
    }
}

impl Client {
    /// Open the popover over `pane`, or close it when it is open there already (the button toggles),
    /// and ask wheeld what the pane is; the last answer is dropped first so no earlier values show.
    pub fn toggle_pane_info(&mut self, pane: &str) {
        if self.pane_info.as_ref().is_some_and(|i| i.pane == pane) {
            return self.close_pane_info();
        }
        self.close_pane_menu();
        let req = self.req();
        self.log(format!("pane info opened for {pane}"));
        self.pane_info = Some(PaneInfo { pane: pane.to_owned(), req, ..Default::default() });
        self.send(&ClientMsg::PaneInfo { req: Some(req), pane: pane.to_owned() });
        self.sync_overlay();
    }
    pub fn close_pane_info(&mut self) {
        if self.pane_info.take().is_some() {
            self.sync_overlay();
        }
    }
    /// Put the pane reference on the clipboard, and show the copy button's check for [`COPIED_FOR`].
    pub fn copy_info_reference(&mut self, cx: &mut Context<Self>) {
        let Some(info) = self.pane_info.as_mut() else { return };
        if info.reference.is_empty() {
            return;
        }
        info.copied = true;
        info.copies += 1;
        let copies = info.copies;
        let reference = info.reference.clone();
        let pane = info.pane.clone();
        self.log(format!("pane info: copied the reference of {pane}, {} line(s)", reference.lines().count()));
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(reference));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            let _ = this.update(cx, |c, cx| {
                if let Some(info) = c.pane_info.as_mut().filter(|i| i.copies == copies) {
                    info.copied = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }
    /// wheeld's answer to the popover's `pane_info`, or its refusal.
    pub(super) fn on_pane_info_message(&mut self, message: &ServerMsg) -> bool {
        let Some(info) = self.pane_info.as_mut() else { return false };
        match message {
            ServerMsg::PaneInfo { req, kind, fields, reference, .. } if *req == info.req => {
                info.kind = kind.clone();
                info.fields = Some(fields.clone());
                info.reference = reference.clone();
                true
            }
            ServerMsg::Error { req: Some(req), message, .. } if *req == info.req => {
                info.failure = Some(message.clone());
                true
            }
            _ => false,
        }
    }
    /// The popover for `/state`.
    pub fn pane_info_json(&self) -> Value {
        let Some(i) = &self.pane_info else { return Value::Null };
        serde_json::json!({
            "pane": i.pane, "kind": i.kind, "failure": i.failure, "copied": i.copied, "expanded": i.expanded,
            "reference": i.reference,
            "rows": key_rows(&i.kind).iter().map(|(label, _)| *label).collect::<Vec<_>>(),
            "fields": i.fields.as_ref().map(|f| f.iter().map(|f| serde_json::json!({"label": f.label, "value": f.value, "hint": f.hint})).collect::<Vec<_>>()),
        })
    }
    /// A row: its icon (the label in a tooltip) and its value in a code chip of the width every chip has.
    fn info_row(&self, ix: usize, icon: Option<&str>, label: &str, value: &str) -> gpui::Stateful<gpui::Div> {
        let mark = icon.and_then(|name| self.symbol(name, 13., TEXT_SECONDARY)).unwrap_or_else(|| div().text_xs().text_color(rgb(TEXT_SECONDARY)).child(label.chars().next().unwrap_or('·').to_string()).into_any_element());
        div().id(gpui::ElementId::Name(format!("pane-info-row-{ix}").into())).flex().items_center().gap(px(GAP))
            .child(div().id(gpui::ElementId::Name(format!("pane-info-icon-{ix}").into())).w(px(ICON_W)).flex_none().flex().justify_center().tooltip(tip(label)).child(mark))
            .child(div().w(px(CHIP_W)).flex_none().px(px(8.)).py(px(3.)).rounded(px(6.)).bg(rgb(SURFACE_RAISED)).border_1().border_color(rgb(LINE))
                .overflow_hidden().whitespace_nowrap().text_ellipsis().text_xs().font_family("Menlo").child(value.to_owned()))
    }
    pub(super) fn pane_info_overlay(&mut self, width: f32, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let info = self.pane_info.clone().expect("drawn only while open");
        let (leaves, _) = self.scene();
        let leaf = leaves.iter().find(|l| l.leaf.id == info.pane);
        let mut card = div().w(px(WIDTH)).flex().flex_col().gap(px(10.)).p(px(PAD)).rounded_md().bg(rgb(PANEL)).border_1().border_color(rgb(LINE)).text_color(rgb(TEXT)).text_sm()
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.stop_propagation()));
        match (&info.fields, &info.failure) {
            (Some(fields), _) => {
                let name = leaf.map(|l| l.leaf.name.clone().or_else(|| l.leaf.title.clone()).unwrap_or_else(|| l.leaf.label.clone())).unwrap_or_else(|| info.pane.clone());
                let tile = leaf.map(|l| self.pane_tile(header::tile(&l.leaf), 28., 7., 12., cx));
                let (check, icon) = if info.copied { ("checkmark", DONE) } else { ("doc.on.doc", TEXT_SECONDARY) };
                let copy_mark = self.symbol(check, 13., icon).unwrap_or_else(|| div().text_xs().child(if info.copied { "ok" } else { "copy" }).into_any_element());
                let copy = div().id("pane-info-copy").w(px(28.)).h(px(28.)).flex_none().flex().items_center().justify_center().rounded_full().bg(rgb(SURFACE_RAISED)).cursor_pointer()
                    .tooltip(tip("Copy pane reference"))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        this.copy_info_reference(cx);
                        cx.notify();
                    }))
                    .child(copy_mark);
                card = card.child(div().flex().items_center().gap(px(GAP)).children(tile)
                    .child(div().flex_1().min_w_0().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(name))
                    .child(copy));
                // The machine the pane runs on: its mark and its name, from the reference's tag.
                let machine = info.reference.lines().next().and_then(PaneRef::parse_tag).map(|r| r.server_name).filter(|n| !n.is_empty());
                let group = crate::directory::groups().into_iter().find(|g| g.key == self.server());
                if let Some(machine) = machine {
                    let mark = self.symbol(group.as_ref().map_or("laptopcomputer", |g| g.icon()), 13., TEXT_SECONDARY);
                    card = card.child(div().flex().items_center().gap(px(GAP))
                        .child(div().w(px(ICON_W)).flex_none().flex().justify_center().children(mark))
                        .child(div().text_xs().text_color(rgb(TEXT_SECONDARY)).child(machine)));
                }
                let shown: Vec<(usize, Option<&str>, &InfoField)> = if info.expanded {
                    fields.iter().enumerate().map(|(ix, f)| (ix, key_rows(&info.kind).iter().find(|(l, _)| *l == f.label).map(|(_, s)| *s), f)).collect()
                } else {
                    key_rows(&info.kind).iter().filter_map(|(label, symbol)| fields.iter().enumerate().find(|(_, f)| f.label == *label).map(|(ix, f)| (ix, Some(*symbol), f))).collect()
                };
                for (ix, symbol, field) in shown {
                    card = card.child(self.info_row(ix, symbol, &field.label, &field.value));
                }
                let chevron = self.symbol(if info.expanded { "chevron.up" } else { "chevron.down" }, 11., TEXT_SECONDARY);
                card = card.child(div().id("pane-info-more").flex().justify_center().cursor_pointer().tooltip(tip(if info.expanded { "Fewer fields" } else { "All fields" }))
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        cx.stop_propagation();
                        if let Some(info) = this.pane_info.as_mut() {
                            info.expanded = !info.expanded;
                        }
                        cx.notify();
                    }))
                    .children(chevron));
            }
            (None, Some(failure)) => card = card.child(div().text_xs().text_color(rgb(DIM)).child(failure.clone())),
            (None, None) => card = card.child(div().text_xs().text_color(rgb(DIM)).child("Loading…")),
        }
        // Under the pane's header, at its right edge, as the Swift popover hangs from the header.
        let grid_top = self.grid_area().y;
        let r = leaf.map(|l| l.rect).unwrap_or(Rect { x: width - WIDTH - 8., y: grid_top, w: WIDTH, h: 0. });
        let left = (r.x + r.w - WIDTH - 8.).clamp(4., (width - WIDTH - 4.).max(4.));
        let top = (r.y + TITLE + 4.).min((height - 200.).max(grid_top));
        div().absolute().left_0().top_0().w(px(width)).h(px(height))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_pane_info();
                cx.notify();
            }))
            .child(div().absolute().left(px(left)).top(px(top)).child(card.child(super::holes::hole(6.))))
    }
}
