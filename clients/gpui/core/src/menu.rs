//! A context menu the Mac draws itself (a pane's, a space's, a link's): its rows, in sections a
//! divider separates, each row an action or a submenu shown beside it, and where each part is
//! drawn. One submenu level at most.
use crate::layout::Rect;

/// One row of a menu.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MenuItem {
    pub id: String,
    pub title: String,
    pub enabled: bool,
    /// The block of the menu it is drawn in; a divider separates two blocks.
    pub section: u8,
    pub destructive: bool,
    /// The submenu the row opens; empty for an action.
    pub children: Vec<MenuItem>,
}

impl MenuItem {
    pub fn new(id: impl Into<String>, title: impl Into<String>, section: u8) -> MenuItem {
        MenuItem { id: id.into(), title: title.into(), enabled: true, section, ..Default::default() }
    }
    pub fn enabled(mut self, on: bool) -> MenuItem {
        self.enabled = on;
        self
    }
    pub fn destructive(mut self) -> MenuItem {
        self.destructive = true;
        self
    }
    pub fn submenu(mut self, children: Vec<MenuItem>) -> MenuItem {
        self.children = children;
        self
    }
    pub fn opens(&self) -> bool {
        !self.children.is_empty()
    }
}

/// The row `id` among `items` or their submenus.
pub fn find<'a>(items: &'a [MenuItem], id: &str) -> Option<&'a MenuItem> {
    items.iter().find_map(|i| if i.id == id { Some(i) } else { find(&i.children, id) })
}

/// The height a divider takes between two sections.
pub const SEPARATOR_H: f32 = 7.0;
/// The padding above the first row and below the last, with the border.
pub const PAD: f32 = 5.0;

/// The number of dividers `items` draws: one wherever the section changes.
fn dividers(items: &[MenuItem]) -> usize {
    items.windows(2).filter(|w| w[0].section != w[1].section).count()
}

/// The height of a menu of `items` with rows `row_h` tall.
pub fn height(items: &[MenuItem], row_h: f32) -> f32 {
    items.len() as f32 * row_h + dividers(items) as f32 * SEPARATOR_H + 2. * PAD
}

/// Where the row `id` starts below the menu's top.
fn row_top(items: &[MenuItem], id: &str, row_h: f32) -> Option<f32> {
    let index = items.iter().position(|i| i.id == id)?;
    Some(PAD + index as f32 * row_h + dividers(&items[..=index]) as f32 * SEPARATOR_H)
}

/// Where the submenu of row `id` is drawn for a menu at `menu`: beside its row on the right, or on
/// the left when the right has no room, and inside `viewport`.
pub fn sub_rect(items: &[MenuItem], id: &str, menu: Rect, sub_w: f32, row_h: f32, viewport: (f32, f32)) -> Option<Rect> {
    let row = items.iter().find(|i| i.id == id && i.opens())?;
    let top = menu.y + row_top(items, id, row_h)? - PAD;
    let h = height(&row.children, row_h);
    let right = menu.x + menu.w - 4.;
    let x = if right + sub_w > viewport.0 - 4. { (menu.x - sub_w + 4.).max(0.) } else { right };
    Some(Rect { x, y: top.min(viewport.1 - h - 4.).max(0.), w: sub_w, h })
}

/// The menu at `menu` with its open submenu, as one rect.
pub fn bounds(items: &[MenuItem], sub: Option<&str>, menu: Rect, sub_w: f32, row_h: f32, viewport: (f32, f32)) -> Rect {
    let Some(s) = sub.and_then(|id| sub_rect(items, id, menu, sub_w, row_h, viewport)) else { return menu };
    let (x, y) = (menu.x.min(s.x), menu.y.min(s.y));
    Rect { x, y, w: (menu.x + menu.w).max(s.x + s.w) - x, h: (menu.y + menu.h).max(s.y + s.h) - y }
}

/// The menu as one line per row, `-` for a divider and ` ▸` after a row that opens a submenu, as the
/// log and `/state` show it.
pub fn lines(items: &[MenuItem]) -> Vec<String> {
    let mut out = vec![];
    for (i, item) in items.iter().enumerate() {
        if i > 0 && items[i - 1].section != item.section {
            out.push("-".to_owned());
        }
        out.push(if item.opens() { format!("{} ▸", item.title) } else { item.title.clone() });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_submenu_sits_beside_its_row_and_flips_left_at_the_window_edge() {
        let items = vec![
            MenuItem::new("a", "A", 0),
            MenuItem::new("b", "B", 1).submenu(vec![MenuItem::new("b1", "B1", 0), MenuItem::new("b2", "B2", 0)]),
        ];
        assert_eq!(height(&items, 22.), 2. * 22. + SEPARATOR_H + 2. * PAD);
        assert_eq!(lines(&items), ["A", "-", "B ▸"]);
        assert_eq!(find(&items, "b2").map(|i| i.title.as_str()), Some("B2"));
        let menu = Rect { x: 100., y: 50., w: 200., h: height(&items, 22.) };
        let sub = sub_rect(&items, "b", menu, 150., 22., (1000., 800.)).unwrap();
        // The submenu's first row lines up with B: B is one row and a divider below the first.
        assert_eq!((sub.x, sub.y, sub.h), (296., 50. + 22. + SEPARATOR_H, height(&items[1].children, 22.)));
        // No room on the right of a menu near the window's edge: the submenu sits on its left.
        let near = Rect { x: 300., ..menu };
        assert_eq!(sub_rect(&items, "b", near, 150., 22., (600., 800.)).unwrap().x, 300. - 150. + 4.);
        assert!(sub_rect(&items, "a", menu, 150., 22., (1000., 800.)).is_none(), "an action opens nothing");
    }
}
