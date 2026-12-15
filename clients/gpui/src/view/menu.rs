//! A context menu the window draws itself (`crate::menu`): its rows in sections, a red row for a
//! destructive item, and a submenu beside a row with `›`, shown on a hover or a press. The pane
//! menu, the space menu and the link menu all draw through `menu_overlay`.
use super::*;
use crate::layout::Rect;
use crate::menu::{self, MenuItem};
use std::rc::Rc;

/// How a menu is sized: its width, its submenus' width and its rows' height.
#[derive(Clone, Copy)]
pub(super) struct Look {
    pub w: f32,
    pub sub_w: f32,
    pub row_h: f32,
}

/// What a press on a row runs, with the row's id.
pub(super) type Choose = Rc<dyn Fn(&mut Client, &str, &mut Context<Client>)>;
/// What a hover over, or a press on, a row asks for: the submenu to show (none closes it).
pub(super) type ShowSub = Rc<dyn Fn(&mut Client, Option<String>)>;

/// The menu at (`x`, `y`) and the submenu `sub` beside it. `owner` names each row's recorded
/// control `<prefix>:<id>` for the checks.
pub(super) struct Drawn<'a> {
    pub items: &'a [MenuItem],
    pub x: f32,
    pub y: f32,
    pub look: Look,
    pub sub: Option<&'a str>,
    pub owner: &'a str,
    pub prefix: &'a str,
}

impl Drawn<'_> {
    pub fn rect(&self) -> Rect {
        Rect { x: self.x, y: self.y, w: self.look.w, h: menu::height(self.items, self.look.row_h) }
    }
    pub fn sub_rect(&self, viewport: (f32, f32)) -> Option<Rect> {
        menu::sub_rect(self.items, self.sub?, self.rect(), self.look.sub_w, self.look.row_h, viewport)
    }
}

/// `items` for `/state`: each row with its submenu's rows under `children`.
pub(super) fn json(items: &[MenuItem]) -> serde_json::Value {
    serde_json::Value::Array(items.iter().map(|i| serde_json::json!({"id": i.id, "title": i.title, "enabled": i.enabled, "section": i.section, "destructive": i.destructive, "children": json(&i.children)})).collect())
}

/// A menu's panel. It occludes what is under it, so a right press on the menu never opens another.
pub(super) fn panel(x: f32, y: f32, w: f32) -> gpui::Div {
    div().occlude().absolute().left(px(x)).top(px(y)).w(px(w)).py(px(4.)).rounded_md().bg(rgb(crate::racks::SURFACE_CONTROL)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).flex().flex_col().text_xs()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn separator() -> gpui::Div {
    div().h(px(1.)).my(px(3.)).bg(rgb(crate::racks::LINE_DIVIDER))
}

impl Client {
    /// One list of rows: a divider between sections, a row that opens a submenu shows it on a hover
    /// or a press, and every other enabled row runs `choose` on a press. In the first level a hover
    /// over an action closes the open submenu.
    fn menu_list(&self, d: &Drawn, items: &[MenuItem], at: Rect, top: bool, (choose, show): &(Choose, ShowSub), cx: &mut Context<Self>) -> gpui::Div {
        let mut list = panel(at.x, at.y, at.w);
        for (i, item) in items.iter().enumerate() {
            if i > 0 && items[i - 1].section != item.section {
                list = list.child(separator());
            }
            let open = top && d.sub == Some(item.id.as_str());
            let colour = if !item.enabled { crate::racks::TEXT_TERTIARY } else if item.destructive { crate::racks::STOPPED } else { crate::racks::TEXT_PRIMARY };
            let mut row = div().id(gpui::SharedString::from(format!("{}-{}", d.prefix, item.id))).relative().h(px(d.look.row_h)).mx(px(4.)).px(px(8.)).rounded_md().flex().items_center().justify_between().whitespace_nowrap().overflow_hidden()
                .text_color(rgb(colour)).child(item.title.clone()).child(recorded(d.owner, &format!("{}:{}", d.prefix, item.id), &self.controls));
            if open {
                row = row.bg(rgb(crate::racks::SURFACE_SELECTED));
            }
            if item.opens() {
                row = row.child(div().text_color(rgb(crate::racks::TEXT_SECONDARY)).child("›"));
            }
            if top {
                let (show, sub) = (show.clone(), item.opens().then(|| item.id.clone()));
                row = row.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if *hovered {
                        show(this, sub.clone());
                        cx.notify();
                    }
                }));
            }
            if item.enabled {
                let (choose, show, id, opens) = (choose.clone(), show.clone(), item.id.clone(), item.opens());
                row = row.cursor_pointer().hover(|s| s.bg(rgb(crate::racks::SURFACE_SELECTED))).on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if opens {
                        show(this, Some(id.clone()));
                    } else {
                        choose(this, &id, cx);
                    }
                    cx.notify();
                }));
            }
            list = list.child(row);
        }
        list
    }
    /// The menu and its open submenu over the whole window.
    pub(super) fn menu_overlay(&self, d: Drawn, choose: Choose, show: ShowSub, cx: &mut Context<Self>) -> gpui::Div {
        let run = (choose, show);
        let mut out = div().absolute().top_0().left_0().size_full().child(self.menu_list(&d, d.items, d.rect(), true, &run, cx));
        if let (Some(r), Some(row)) = (d.sub_rect(self.win.viewport), d.sub.and_then(|id| d.items.iter().find(|i| i.id == id))) {
            out = out.child(self.menu_list(&d, &row.children, r, false, &run, cx));
        }
        out
    }
}
