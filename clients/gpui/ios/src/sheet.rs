//! A sheet over the screen, as SwiftUI presents one on the phone (HANDOFF.md §4.9): the screen
//! dims, the sheet rises from the bottom at half or full height with rounded top corners and a
//! grabber, its header a round ✕ (or ‹ inside it) with the title centred and a rule under both.
//! A tap on the dimmed screen closes it.
use crate::app::Phone;
use gpui::{AnyElement, Context, IntoElement as _, prelude::FluentBuilder as _, FontWeight, InteractiveElement as _, MouseButton, ParentElement as _, StatefulInteractiveElement as _, Styled as _, Window, div, px, rgb, rgba};
use wheel_gpui_core::racks;

/// The sheet's top corners, as Racks.Radius.sheet.
const RADIUS: f32 = 34.;
/// The header's height and the space above it.
const HEADER: f32 = 64.;
const HEADER_TOP: f32 = 8.;
/// The round ✕ and ‹, and their inset from the sheet's side.
const CLOSE: f32 = 46.;
const HEADER_SIDE: f32 = 14.;
/// The grabber: its size and its distance from the sheet's top.
const GRABBER_W: f32 = 36.;
const GRABBER_H: f32 = 5.;
const GRABBER_TOP: f32 = 5.;
/// How far below the status bar a full-height sheet's top sits.
const LARGE_GAP: f32 = 10.;

/// Which sheet is open, and over which chat.
#[derive(Clone, Debug, PartialEq)]
pub enum Sheet {
    /// Chat `key`'s background tasks; `detail` is the finished task opened from its row.
    Tasks { key: String, detail: Option<String> },
    /// Chat `key`'s tool call at transcript row `row`.
    Tool { key: String, row: usize },
    /// Chat `key`'s settings; `open` is the option whose choices show.
    Settings { key: String, open: Option<String> },
    /// Chat `key`'s model, folder and context use.
    Usage { key: String },
    /// Home's eye: every agent of every server.
    Agents,
    /// What wheeld says pane `pane` of server `server` is.
    PaneInfo { server: usize, pane: String },
    /// The folder chooser for empty pane `pane`; `path` is the folders browsed into, last on top.
    Folder { server: usize, pane: String, path: Vec<String> },
    /// Home's gear: its list of machines with the pages pushed over it, last on top.
    Gear { stack: Vec<crate::gear::Gear> },
    /// Artifact card page `id` of server `server`: artifact `name` (`scope`) of space `space`.
    Artifact { server: usize, id: String, name: String, scope: String, space: Option<String> },
}

impl Sheet {
    /// How many pages are pushed over the sheet's first one.
    pub fn depth(&self) -> usize {
        match self {
            Sheet::Tasks { detail, .. } => usize::from(detail.is_some()),
            Sheet::Folder { path, .. } => path.len(),
            Sheet::Gear { stack } => stack.len(),
            _ => 0,
        }
    }
}

/// How tall a sheet stands.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Detent {
    Medium,
    Large,
}

/// The sheet's height on a screen `h` tall whose status bar is `top` tall.
pub fn height(detent: Detent, h: f32, top: f32) -> f32 {
    match detent {
        Detent::Medium => (h / 2.).round(),
        Detent::Large => h - top - LARGE_GAP,
    }
}

impl Phone {
    /// What `sheet`'s page holds; None once what it is about is gone.
    fn sheet_page(&mut self, sheet: &Sheet, window: &mut Window, cx: &mut Context<Self>) -> Option<Page> {
        Some(match sheet {
            Sheet::Tasks { key, detail } => self.tasks_sheet(key, detail.as_deref(), cx)?,
            Sheet::Tool { key, row } => self.tool_sheet(key, *row, cx)?,
            Sheet::Settings { key, open } => self.settings_sheet(key, open.as_deref(), cx)?,
            Sheet::Usage { key } => self.usage_sheet(key)?,
            Sheet::Agents => self.agents_sheet(cx),
            Sheet::PaneInfo { server, pane } => self.pane_info_sheet(*server, pane, cx),
            Sheet::Folder { server, pane, path } => self.folder_sheet(*server, pane, path, cx),
            Sheet::Gear { stack } => self.gear_sheet(stack, window, cx)?,
            Sheet::Artifact { server, id, name, .. } => (name.clone(), false, Detent::Large, crate::web::card_page(*server, id).into_any_element()),
        })
    }

    /// The open sheet over the screen, or the one going away, or None.
    pub(crate) fn sheet_layer(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        let sheet = self.sheet.clone().or_else(|| self.motion.leaving_sheet().cloned())?;
        let (title, back, detent, body) = self.sheet_page(&sheet, window, cx)?;
        let viewport = window.viewport_size();
        let (w, tall, top) = (viewport.width.as_f32(), viewport.height.as_f32(), window.safe_area_insets().top.as_f32());
        let mut h = height(detent, tall, top);
        // A page pushed or left moves beside the new one, and the sheet's height goes from one's to the other's.
        let mut x = 0.;
        let mut left = None;
        if let Some((old, forward, p)) = self.motion.step()
            && let Some((_, _, detent, body)) = self.sheet_page(&old, window, cx)
        {
            h += (height(detent, tall, top) - h) * (1. - p);
            let gone = (p * w).round();
            let (new_x, old_x) = if forward { (w - gone, -gone) } else { (gone - w, gone) };
            x = new_x;
            left = Some(sheet_body(&old, old_x, w, body));
        }
        let risen = self.motion.risen();
        let close = cx.listener(|this, _, _, cx| {
            this.close_sheet();
            cx.notify();
        });
        let button = |icon: &str, id: &'static str, label: &'static str, this: &Self| {
            div()
                .id(id)
                .tooltip(wheel_plugin_view::tooltip::tip(label))
                .size(px(CLOSE))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .bg(rgb(racks::SURFACE_CONTROL))
                .border_1()
                .border_color(rgb(racks::SURFACE_RAISED))
                .cursor_pointer()
                .children(wheel_plugin_view::symbols::symbol(&this.symbols, crate::symbols::symbol, icon, 16., racks::TEXT_PRIMARY))
        };
        let lead = if back {
            button("chevron.left", "sheet-back", "Back", self).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.sheet_back();
                    cx.notify();
                }),
            )
        } else {
            button("xmark", "sheet-close", "Close", self).on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.close_sheet();
                    cx.notify();
                }),
            )
        };
        // A page with no title has the grabber alone above it.
        let titled = !title.is_empty();
        let header = titled.then(|| div()
            .relative()
            .flex_none()
            .mt(px(HEADER_TOP))
            .h(px(HEADER))
            .flex()
            .items_center()
            .justify_center()
            .border_b_1()
            .border_color(rgb(racks::LINE_SEPARATOR))
            .child(div().px(px(CLOSE + HEADER_SIDE)).truncate().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().absolute().left(px(HEADER_SIDE)).top(px((HEADER - CLOSE) / 2.)).child(lead)));
        let panel = div()
            .id("sheet")
            .absolute()
            .left_0()
            .right_0()
            .bottom(px(-(1. - risen) * h))
            .h(px(h))
            .flex()
            .flex_col()
            .rounded_tl(px(RADIUS))
            .rounded_tr(px(RADIUS))
            .bg(rgb(racks::SURFACE_SHEET))
            .overflow_hidden()
            // A tap inside the sheet stays in it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().absolute().top(px(GRABBER_TOP)).left_0().right_0().flex().justify_center().child(div().w(px(GRABBER_W)).h(px(GRABBER_H)).rounded_full().bg(rgb(racks::TEXT_TERTIARY))))
            .children(header)
            .when(!titled, |d| d.pt(px(GRABBER_TOP + GRABBER_H + 8.)))
            .child(div().relative().flex_1().min_h_0().overflow_hidden().children(left).child(sheet_body(&sheet, x, w, body)));
        let mut scrim = rgba(racks::SCRIM_RGBA);
        scrim.a *= risen;
        // A sheet going away is no longer the state its rows would act on, so it takes no taps.
        let leaving = self.sheet.is_none();
        Some(div().absolute().inset_0().bg(scrim).when(!leaving, |d| d.on_mouse_down(MouseButton::Left, close)).child(panel)
            .when(leaving, |d| d.child(div().absolute().inset_0().occlude())))
    }

    pub(crate) fn open_sheet(&mut self, sheet: Sheet, cx: &mut Context<Self>) {
        log::info!("wheel-ios: sheet {sheet:?}");
        self.sheet = Some(sheet);
        self.sync_agents();
        self.tick_while_sheet(cx);
    }

    pub(crate) fn close_sheet(&mut self) {
        if let Some(sheet) = self.sheet.take() {
            log::info!("wheel-ios: sheet closed {sheet:?}");
            self.sync_agents();
        }
    }

    /// ‹ in a sheet's inner page: back to the sheet's first page.
    fn sheet_back(&mut self) {
        match &mut self.sheet {
            Some(Sheet::Tasks { detail, .. }) => *detail = None,
            Some(Sheet::Folder { path, .. }) => {
                path.pop();
            }
            Some(Sheet::Gear { .. }) => self.gear_back(),
            _ => {}
        }
    }

    /// Redraws every second while a sheet is open, so its timers count.
    fn tick_while_sheet(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let open = this.update(cx, |this, cx| {
                    cx.notify();
                    this.sheet.is_some()
                });
                if !open.unwrap_or(false) {
                    break;
                }
            }
        })
        .detach();
    }
}

/// One page of `sheet` below its header, `x` points across and `w` wide.
fn sheet_body(sheet: &Sheet, x: f32, w: f32, body: AnyElement) -> gpui::Stateful<gpui::Div> {
    // An artifact's page fills the sheet below its header; it scrolls itself.
    let scrolls = !matches!(sheet, Sheet::Artifact { .. });
    div().id(("sheet-body", sheet.depth())).absolute().top_0().left(px(x)).w(px(w)).h_full().when(scrolls, |d| d.overflow_y_scroll()).child(body)
}

/// A sheet's body content: its title, whether its header leads with ‹, its height, and the body.
pub type Page = (String, bool, Detent, AnyElement);

/// A sheet's section label: the title and the count beside it.
pub fn section(title: &str, count: usize) -> gpui::Div {
    div()
        .flex()
        .gap(px(8.))
        .pt(px(18.))
        .px(px(24.))
        .pb(px(10.))
        .text_size(px(15.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(rgb(racks::TEXT_SECONDARY))
        .child(title.to_owned())
        .child(count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_medium_sheet_is_half_the_screen_and_a_large_one_stops_under_the_status_bar() {
        assert_eq!(height(Detent::Medium, 874., 62.), 437.);
        assert_eq!(height(Detent::Large, 874., 62.), 874. - 62. - LARGE_GAP);
    }
}
