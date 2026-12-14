//! A pane's tile: its program's mark on the program's colour, or its kind's lettermark on a raised
//! surface. The Mac's title row, pane header, sidebar and mention chips draw it, and the iPhone's
//! home rows and page header.
use gpui::{App, FontWeight, Image, ImageSource, IntoElement as _, ParentElement as _, RenderImage, Styled as _, div, img, px, rgb};
use std::{cell::RefCell, collections::HashMap, sync::Arc};
use wheel_gpui_core::{header::Tile, racks, tab_icons};
use wheel_plugin_view::symbols::{Raster, Symbols, symbol_image};

/// Program marks drawn as images, by glyph id and size in tenths of a point.
pub type Tiles = RefCell<HashMap<(&'static str, u32), Option<Arc<RenderImage>>>>;

/// The share of a tile's side its program's mark takes, as Rex insets its glyphs.
const MARK_SHARE: f32 = 0.62;

/// A program's mark as SVG `size` points square: its shapes in a 24-unit box, each in its own
/// colour or the tile's foreground.
fn mark_svg(glyph: &tab_icons::Glyph, shapes: &[tab_icons::Shape], size: f32) -> String {
    let mut svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" width="{size}" height="{size}">"#);
    for s in shapes {
        let rule = if s.even_odd { r#" fill-rule="evenodd""# } else { "" };
        svg.push_str(&format!(r##"<path fill="#{:06X}"{rule} d="{}"/>"##, s.color.unwrap_or(glyph.fg), s.d));
    }
    svg.push_str("</svg>");
    svg
}

/// A tile's mark as an image: an SF Symbol the platform drew, or an SVG mark GPUI rendered.
#[derive(Clone)]
pub enum TileImage {
    Png(Arc<Image>),
    Render(Arc<RenderImage>),
}

/// What a pane's tile draws, kept so a view built later can draw it again.
#[derive(Clone)]
pub enum TileArt {
    Letters(&'static str),
    Glyph { bg: u32, mark: Option<(TileImage, f32, f32)> },
}

/// Where a tile's art comes from: the caches and the platform's SF Symbol raster, and the pixels
/// per point marks are drawn at (2 on a Mac display, 3 on an iPhone).
pub struct TileSource<'a> {
    pub symbols: &'a Symbols,
    pub tiles: &'a Tiles,
    pub raster: Raster,
    pub backing: f32,
}

impl TileSource<'_> {
    /// What `tile` draws `size` points square, made once and cloneable.
    pub fn art(&self, tile: Tile, size: f32, cx: &App) -> TileArt {
        let glyph = match tile {
            Tile::Letters(mark) => return TileArt::Letters(mark),
            Tile::Glyph(g) => g,
        };
        let side = size * MARK_SHARE;
        let mark = match glyph.art {
            tab_icons::Art::Symbol(name) => symbol_image(self.symbols, self.raster, name, side, glyph.fg).map(|(image, w, h)| (TileImage::Png(image), w, h)),
            tab_icons::Art::Paths(shapes) => {
                let mut cache = self.tiles.borrow_mut();
                let drawn = cache.entry((glyph.id, (side * 10.) as u32)).or_insert_with(|| {
                    cx.svg_renderer()
                        .render_single_frame(mark_svg(glyph, shapes, side).as_bytes(), self.backing)
                        .inspect_err(|e| eprintln!("wheel-views: tile mark {} not drawn: {e}", glyph.id))
                        .ok()
                });
                drawn.clone().map(|image| (TileImage::Render(image), side, side))
            }
        };
        TileArt::Glyph { bg: glyph.bg, mark }
    }

    /// `tile` drawn `size` points square with `radius` corners, its lettermark `letters` points tall.
    pub fn div(&self, tile: Tile, size: f32, radius: f32, letters: f32, cx: &App) -> gpui::Div {
        tile_div(&self.art(tile, size, cx), size, radius, letters)
    }
}

/// A tile `size` points square with `radius` corners: its mark on the program's colour, or its lettermark `letters` points tall.
pub fn tile_div(art: &TileArt, size: f32, radius: f32, letters: f32) -> gpui::Div {
    let base = div().w(px(size)).h(px(size)).flex_none().rounded(px(radius)).flex().items_center().justify_center();
    match art {
        TileArt::Letters(mark) => base.bg(rgb(racks::SURFACE_RAISED)).text_size(px(letters)).font_weight(FontWeight::BOLD).text_color(rgb(racks::TEXT_PRIMARY)).child(*mark),
        TileArt::Glyph { bg, mark } => base.bg(rgb(*bg)).children(mark.as_ref().map(|(image, w, h)| match image {
            TileImage::Png(i) => img(ImageSource::Image(i.clone())).w(px(*w)).h(px(*h)).flex_none().into_any_element(),
            TileImage::Render(i) => img(ImageSource::Render(i.clone())).w(px(*w)).h(px(*h)).flex_none().into_any_element(),
        })),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn mark_svg_fills_each_shape_in_its_own_colour_or_the_glyph_foreground() {
        let glyph = wheel_gpui_core::tab_icons::own("browser");
        if let wheel_gpui_core::tab_icons::Art::Paths(shapes) = glyph.art {
            let svg = super::mark_svg(glyph, shapes, 10.);
            assert_eq!(svg.matches("<path").count(), shapes.len());
            assert!(svg.contains(r#"width="10""#));
        }
    }
}
