//! A Files pane's tree (ADR-0068) as the iPhone page draws it (R-Files): a row per entry of core's
//! `files::Folder`, indented by depth, with its chevron, its icon and its name. A press on a row
//! is the caller's, which adds it to the row this draws.
use gpui::{AnyElement, ParentElement as _, SharedString, Styled as _, div, prelude::FluentBuilder as _, px, rgb};
use wheel_gpui_core::files::{Folder, Row, RowKind};
use wheel_gpui_core::racks;

/// R-Files: the tree's margins, its 40 pt rows and their insides.
pub const SIDE: f32 = 8.;
pub const TOP: f32 = 4.;
pub const ROW_GAP: f32 = 2.;
pub const ROW_SIDE: f32 = 12.;
pub const ROW_RADIUS: f32 = 12.;
pub const INDENT: f32 = 18.;
pub const CHEVRON: f32 = 12.;
pub const ICON: f32 = 16.;
pub const ROW: f32 = 40.;

/// The app's SF Symbol `name` at `size` points in `color`, or nothing where it has none.
pub type Symbol<'a> = &'a dyn Fn(&str, f32, u32) -> AnyElement;

/// A line of grey text where rows would be: loading, an empty folder, an error.
pub fn note_line(text: &str) -> gpui::Div {
    div().h(px(ROW)).px(px(ROW_SIDE)).flex().items_center().text_size(px(15.)).text_color(rgb(racks::TEXT_TERTIARY)).child(text.to_owned())
}

/// The tree of `folder`, scrolling, each row drawn by `row`; with a note when the root has no
/// rows to show yet.
pub fn tree(id: impl Into<SharedString>, folder: &Folder, mut row: impl FnMut(Row) -> AnyElement) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
    let mut list = div().id(id.into()).flex_1().min_h_0().overflow_y_scroll().px(px(SIDE)).pt(px(TOP)).flex().flex_col().gap(px(ROW_GAP));
    match (folder.listings.get(""), folder.errors.get("")) {
        (None, Some(error)) => list = list.child(note_line(error)),
        (None, None) => list = list.child(note_line("Loading…")),
        (Some(entries), _) if entries.is_empty() => list = list.child(note_line("Empty folder")),
        _ => {}
    }
    for r in folder.rows() {
        list = list.child(row(r));
    }
    list
}

/// One row of the tree: indented by its depth, a folder's chevron, the entry's icon and its name;
/// `selected` is the file open in the viewer.
pub fn tree_row(row: &Row, selected: bool, symbol: Symbol) -> gpui::Div {
    let left = ROW_SIDE + row.depth as f32 * INDENT;
    let line = div().h(px(ROW)).pl(px(left)).pr(px(ROW_SIDE)).flex().flex_row().items_center().gap(px(8.)).rounded(px(ROW_RADIUS)).when(selected, |d| d.bg(rgb(racks::SELECT_NAVY)));
    let name = |color: u32| div().flex_1().min_w_0().truncate().text_size(px(15.)).text_color(rgb(color)).child(row.name.clone());
    let icon = |name: &str, color: u32| div().w(px(ICON)).flex().justify_center().child(symbol(name, ICON * 0.85, color));
    match row.kind {
        RowKind::Note => line.child(div().w(px(CHEVRON))).child(name(racks::TEXT_TERTIARY)),
        RowKind::Folder { open } => line
            .child(div().w(px(CHEVRON)).flex().justify_center().child(symbol(if open { "chevron.down" } else { "chevron.right" }, CHEVRON * 0.85, racks::TEXT_TERTIARY)))
            .child(icon("folder", racks::TEXT_SECONDARY))
            .child(name(racks::TEXT_PRIMARY)),
        RowKind::File { .. } => line.child(div().w(px(CHEVRON))).child(icon("doc", racks::TEXT_TERTIARY)).child(name(racks::TEXT_PRIMARY)),
        RowKind::Other => line.child(div().w(px(CHEVRON))).child(icon("doc", racks::TEXT_TERTIARY)).child(name(racks::TEXT_TERTIARY)),
    }
}
