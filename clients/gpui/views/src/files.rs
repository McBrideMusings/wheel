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

/// R-Files' viewer: its bar's height and press size, and the size of the bar's icons.
pub const BAR: f32 = 44.;
pub const HIT: f32 = 44.;
pub const BAR_ICON: f32 = 18.;
/// The viewer's text and code: the face and size its editor draws in.
pub const CODE_SIZE: f32 = 13.;

/// One of the bar's icon buttons; a press is the caller's, which adds it when `on`.
pub fn bar_button(id: impl Into<SharedString>, symbol: AnyElement, on: bool) -> gpui::Stateful<gpui::Div> {
    use gpui::InteractiveElement as _;
    div().id(id.into()).w(px(HIT)).h(px(BAR)).flex().items_center().justify_center().child(symbol).when(!on, |d| d.opacity(0.3))
}

/// The viewer's bar: back (a file of a folder), the file's name with a dot while it holds unsaved
/// edits, then the caller's buttons.
pub fn viewer_bar(back: Option<AnyElement>, name: &str, dirty: bool, trailing: Vec<AnyElement>) -> gpui::Div {
    div()
        .h(px(BAR))
        .px(px(4.))
        .flex()
        .flex_row()
        .items_center()
        .gap(px(4.))
        .children(back)
        .child(div().flex_1().min_w_0().pl(px(8.)).truncate().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).child(format!("{name}{}", if dirty { " •" } else { "" })))
        .children(trailing)
}

/// The bar's word where a cut-short file has no save.
pub fn read_only_tag() -> gpui::Div {
    div().pr(px(12.)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child("Read-only: first 10 MB")
}

/// The viewer: its bar, the conflict strip and note when there are any, and the body filling the rest.
pub fn viewer(bar: gpui::Div, conflict: Option<AnyElement>, note: Option<String>, body: AnyElement) -> gpui::Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(bar)
        .children(conflict)
        .children(note.map(|note| div().px(px(16.)).py(px(4.)).text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_SECONDARY)).child(note)))
        .child(div().flex_1().min_h_0().w_full().overflow_hidden().child(body))
}

/// The file's text in its editor, or a diff in its read-only view.
pub fn code(state: &gpui::Entity<gpui_component::input::InputState>, read_only: bool) -> gpui_component::input::Input {
    gpui_component::input::Input::new(state).appearance(false).disabled(read_only).h_full().font_family(crate::chat::MONO).text_size(px(CODE_SIZE))
}

/// The editor of a text file: code with line numbers, no wrap, highlighted as `language`.
pub fn code_state(language: String, window: &mut gpui::Window, cx: &mut gpui::Context<gpui_component::input::InputState>) -> gpui_component::input::InputState {
    gpui_component::input::InputState::new(window, cx).code_editor(language).line_number(true).soft_wrap(false)
}

/// Why the file could not be read, in the body's place.
pub fn failed(error: &str) -> gpui::Div {
    div().p(px(16.)).text_color(rgb(racks::TEXT_SECONDARY)).child(error.to_owned())
}

/// A Markdown file drawn: its blocks, scrolling, inside the page's margins.
pub fn markdown_page(blocks: gpui::Div) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
    div().id("files markdown").size_full().overflow_y_scroll().px(px(20.)).py(px(12.)).child(blocks)
}

/// A picture file: its one image block, scrolling both ways.
pub fn image_page(blocks: gpui::Div) -> gpui::Stateful<gpui::Div> {
    use gpui::{InteractiveElement as _, StatefulInteractiveElement as _};
    div().id("files image").size_full().overflow_scroll().p(px(8.)).child(blocks)
}

/// The image block a picture file draws as.
pub fn image_block(folder: &Folder, path: &str) -> wheel_gpui_core::markdown::Block {
    use wheel_gpui_core::files;
    wheel_gpui_core::markdown::Block::Image { src: files::join(&folder.root, path), alt: files::name_of(path).to_owned() }
}

/// The folder a Markdown file's relative links and pictures start from.
pub fn doc_dir(folder: &Folder, path: &str) -> String {
    use wheel_gpui_core::files;
    files::join(&folder.root, files::parent(path))
}

/// A file that is not text and not a picture: its name, size, kind and, with `date`, when it
/// last changed.
pub fn file_card(doc: &wheel_gpui_core::files::Doc, folder: &Folder, symbol: Symbol, date: &dyn Fn(u64) -> String) -> gpui::Div {
    use wheel_gpui_core::files;
    let name = files::name_of(&doc.path).to_owned();
    let extension = files::extension(&doc.path);
    let kind = if extension.is_empty() { "File".to_owned() } else { format!("{} file", extension.to_uppercase()) };
    let at = folder.listings.get(files::parent(&doc.path)).and_then(|l| l.iter().find(|e| e.name == name)).and_then(|e| e.modified);
    let row = |label: &str, value: String| div().flex().flex_row().gap(px(12.)).child(div().w(px(80.)).text_color(rgb(racks::TEXT_TERTIARY)).child(label.to_owned())).child(div().flex_1().min_w_0().child(value));
    div()
        .p(px(20.))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(12.))
        .text_size(px(15.))
        .child(symbol("doc", 48., racks::TEXT_SECONDARY))
        .child(div().text_size(px(17.)).font_weight(gpui::FontWeight::SEMIBOLD).text_center().child(name))
        .child(div().w_full().flex().flex_col().gap(px(6.)).child(row("Size", files::size_text(doc.size))).child(row("Kind", kind)).children(at.map(|ms| row("Modified", date(ms)))))
}
