//! Icons as images, cached by name, size and colour: a Lucide icon (by its own name or the SF Symbol
//! or Material name that maps to it, `wheel_gpui_core::icons`) drawn from its SVG on every platform,
//! else an SF Symbol the platform draws; and the named colours a page may give one.
use gpui::{Image, ImageFormat, ImageSource, img, prelude::*, px};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// The symbols drawn so far, by name, size (tenths of a point) and colour.
pub type Symbols = RefCell<HashMap<(String, u32, u32), Option<(Arc<Image>, f32, f32)>>>;

/// Draws symbol `name` at `size` points in colour `rgba` as a PNG and its size; None for a name
/// the system lacks.
pub type Raster = fn(name: &str, size: f64, rgba: [f64; 4]) -> Option<(Vec<u8>, f64, f64)>;

/// The named colours a `tint` may name (macOS's dark system colours); anything else draws in the
/// primary colour.
pub fn tint(name: Option<&str>) -> Option<u32> {
    Some(match name? {
        "red" => 0xff453a,
        "orange" => 0xff9f0a,
        "yellow" => 0xffd60a,
        "green" => 0x30d158,
        "mint" => 0x63e6e2,
        "teal" => 0x40c8e0,
        "cyan" => 0x64d2ff,
        "blue" => 0x0a84ff,
        "indigo" => 0x5e5ce6,
        "purple" => 0xbf5af2,
        "pink" => 0xff375f,
        "brown" => 0xac8e68,
        "gray" | "grey" => 0x8e8e93,
        _ => return None,
    })
}

/// Symbol `name` as an image `raster` drew, cached in `cache`; None for a name it lacks.
pub fn symbol(cache: &Symbols, raster: Raster, name: &str, size: f32, color: u32) -> Option<gpui::AnyElement> {
    symbol_image(cache, raster, name, size, color).map(|(image, w, h)| img(ImageSource::Image(image)).w(px(w)).h(px(h)).flex_none().into_any_element())
}

/// The image `symbol` draws, cached by name, size and colour, and its size.
pub fn symbol_image(cache: &Symbols, raster: Raster, name: &str, size: f32, color: u32) -> Option<(Arc<Image>, f32, f32)> {
    let key = (name.to_owned(), (size * 10.) as u32, color);
    let mut cache = cache.borrow_mut();
    let channel = |shift: u32| f64::from((color >> shift) & 255) / 255.;
    cache.entry(key).or_insert_with(|| {
        if let Some(svg) = wheel_gpui_core::icons::svg(name, size, color) {
            return Some((Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes())), size, size));
        }
        raster(name, f64::from(size), [channel(16), channel(8), channel(0), 1.])
            .map(|(png, w, h)| (Arc::new(Image::from_bytes(ImageFormat::Png, png)), w as f32, h as f32))
    }).clone()
}

/// The raster of a platform with no symbols.
pub fn no_symbols(_: &str, _: f64, _: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
    None
}
