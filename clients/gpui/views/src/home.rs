//! Home as the iPhone draws it (`apple/iOS/Sources/HomeView.swift`): a server's name over its
//! sessions, each session's spaces in a rounded card, a row per space with its front pane's tile,
//! an orange dot while a pane needs the person and `•••` while an agent works. What a press, a
//! long press or a menu does is the caller's, added to the pieces drawn here.
use crate::{files::Symbol, tile::TileSource};
use gpui::{AnyElement, App, FontWeight, ParentElement as _, Styled as _, div, px, rgb};
use wheel_gpui_core::{header, layout::Space, racks};
use wheel_proto::PaneStatus;

/// Racks.Space, HANDOFF.md §3.
pub const LIST_SIDE: f32 = 16.;
pub const GAP_LARGE: f32 = 12.;
pub const HOME_ROW: f32 = 52.;
pub const TILE: f32 = 34.;
pub const HIT: f32 = 44.;
pub const ROW_CARD_RADIUS: f32 = 26.;

/// A server's line: its icon, its name, why it is down when it is, then `trailing` (its menu).
pub fn host_head(icon: AnyElement, name: &str, down: Option<&str>, trailing: AnyElement) -> gpui::Div {
    let mut head = div().flex().flex_row().items_center().gap(px(GAP_LARGE)).min_h(px(HIT)).pt(px(20.))
        .child(div().w(px(34.)).flex().justify_center().child(icon))
        .child(div().text_size(px(racks::size::HOST_NAME)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(name.to_owned()));
    if let Some(words) = down {
        head = head.child(div().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).truncate().child(words.to_owned()));
    }
    head.child(div().flex_1()).child(trailing)
}

/// A session's line: its name, then `trailing` (new space, fold).
pub fn session_head(name: &str, trailing: Vec<AnyElement>) -> gpui::Div {
    div().flex().flex_row().items_center().pl(px(LIST_SIDE)).pt(px(GAP_LARGE))
        .child(div().flex_1().text_size(px(racks::size::SECTION_HEADER)).font_weight(FontWeight::SEMIBOLD).text_color(rgb(racks::TEXT_SECONDARY)).truncate().child(name.to_owned()))
        .children(trailing)
}

/// A session's spaces, `rows`, in a rounded card with a rule between each; "No spaces" when none.
pub fn space_card(rows: Vec<AnyElement>) -> gpui::Div {
    let mut card = div().flex().flex_col().py(px(4.)).bg(rgb(racks::SURFACE_CARD)).rounded(px(ROW_CARD_RADIUS));
    if rows.is_empty() {
        card = card.child(div().min_h(px(HOME_ROW)).flex().items_center().justify_center().text_size(px(racks::size::CAPTION)).text_color(rgb(racks::TEXT_TERTIARY)).child("No spaces"));
    }
    for (i, row) in rows.into_iter().enumerate() {
        if i > 0 {
            card = card.child(div().h(px(1.)).ml(px(LIST_SIDE + TILE + GAP_LARGE)).mr(px(LIST_SIDE)).bg(rgb(racks::LINE_DIVIDER)));
        }
        card = card.child(row);
    }
    card
}

/// What a space's row draws, laid out in `row`: the tile of `pages`' first pane, stacked when the
/// space has more, with the needs-you dot; the space's name; `•••` while an agent works; and the
/// chevron.
pub fn space_row(row: gpui::Div, space: &Space, pages: &[wheel_gpui_core::layout::Leaf], tiles: &TileSource, symbol: Symbol, cx: &App) -> gpui::Div {
    let statuses: Vec<&PaneStatus> = space.all().filter_map(|l| l.status.as_ref()).collect();
    let needs_you = statuses.iter().any(|s| matches!(s, PaneStatus::NeedsYou { .. }));
    let working = statuses.iter().any(|s| matches!(s, PaneStatus::Working { .. }));
    let front = pages.first().map(header::tile).unwrap_or_else(|| header::kind_tile("empty", None));
    let mut tile = div().relative().w(px(TILE)).h(px(TILE)).flex_none();
    if pages.len() > 1 {
        tile = tile.child(div().absolute().left(px(0.)).top(px(-5.)).w(px(TILE - 6.)).h(px(TILE)).rounded(px(9.)).bg(gpui::rgba((racks::TEXT_TERTIARY << 8) | 0x8C)));
    }
    // The pane's mark, 12 pt in from each edge of a raised square, as PaneTile.image(size: tile - 12).
    tile = tile.child(div().absolute().left_0().top_0().w(px(TILE)).h(px(TILE)).rounded(px(9.)).bg(rgb(racks::SURFACE_RAISED)).flex().items_center().justify_center()
        .child(tiles.div(front, TILE - 12., 5., 11., cx)));
    if needs_you {
        tile = tile.child(div().absolute().right(px(-3.)).top(px(-3.)).w(px(11.)).h(px(11.)).rounded_full().bg(rgb(racks::NEEDS_YOU)).border(px(1.5)).border_color(rgb(racks::SURFACE_CARD)));
    }
    let dots = symbol("ellipsis", 15., racks::TEXT_TERTIARY);
    row.relative().flex().flex_row().items_center().gap(px(GAP_LARGE)).px(px(LIST_SIDE)).min_h(px(HOME_ROW + 10.))
        .child(tile)
        .child(div().flex_1().text_size(px(racks::size::ROW_TITLE)).text_color(rgb(racks::TEXT_PRIMARY)).truncate().child(space.name.clone()))
        .child(div().opacity(if working { 1. } else { 0. }).child(dots))
        .child(symbol("chevron.right", 15., racks::TEXT_TERTIARY))
}
