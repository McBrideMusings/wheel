//! SF Symbols drawn by UIKit for plugin pages, as the Mac client draws them through AppKit.
use objc::runtime::{Class, Object};
use objc::{class, msg_send, sel, sel_impl};

#[repr(C)]
#[derive(Clone, Copy)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct CGRect {
    x: f64,
    y: f64,
    width: f64,
    height: f64,
}

#[link(name = "UIKit", kind = "framework")]
unsafe extern "C" {
    fn UIGraphicsBeginImageContextWithOptions(size: CGSize, opaque: bool, scale: f64);
    fn UIGraphicsGetImageFromCurrentImageContext() -> *mut Object;
    fn UIGraphicsEndImageContext();
    fn UIImagePNGRepresentation(image: *mut Object) -> *mut Object;
}

/// `UIImageSymbolWeightRegular`.
const WEIGHT_REGULAR: isize = 4;
/// `UIImageRenderingModeAlwaysOriginal`: the tint is baked into the pixels.
const ALWAYS_ORIGINAL: isize = 1;

/// SF Symbol `name` at `size` points in `rgba` (sRGB, 0...1), at the screen's scale: the PNG's bytes
/// and its size in points, or None for a name the system lacks. Call on the main thread.
pub fn symbol(name: &str, size: f64, rgba: [f64; 4]) -> Option<(Vec<u8>, f64, f64)> {
    let name = std::ffi::CString::new(name).ok()?;
    // SAFETY: every message goes to a UIKit class or an object UIKit returned, checked for nil, on
    // the main thread the page draws on; the image context is ended on every path that began it.
    unsafe {
        let ns_name: *mut Object = msg_send![class!(NSString), stringWithUTF8String: name.as_ptr()];
        let config: *mut Object = msg_send![class!(UIImageSymbolConfiguration),
            configurationWithPointSize: size weight: WEIGHT_REGULAR];
        let image: *mut Object = msg_send![class!(UIImage), systemImageNamed: ns_name withConfiguration: config];
        if image.is_null() {
            return None;
        }
        let color_class: &Class = class!(UIColor);
        let color: *mut Object = msg_send![color_class, colorWithRed: rgba[0] green: rgba[1] blue: rgba[2] alpha: rgba[3]];
        let tinted: *mut Object = msg_send![image, imageWithTintColor: color renderingMode: ALWAYS_ORIGINAL];
        if tinted.is_null() {
            return None;
        }
        let points: CGSize = msg_send![tinted, size];
        if points.width <= 0. || points.height <= 0. {
            return None;
        }
        UIGraphicsBeginImageContextWithOptions(points, false, 0.);
        let rect = CGRect { x: 0., y: 0., width: points.width, height: points.height };
        let _: () = msg_send![tinted, drawInRect: rect];
        let drawn = UIGraphicsGetImageFromCurrentImageContext();
        UIGraphicsEndImageContext();
        if drawn.is_null() {
            return None;
        }
        let data = UIImagePNGRepresentation(drawn);
        if data.is_null() {
            return None;
        }
        let len: usize = msg_send![data, length];
        let bytes: *const u8 = msg_send![data, bytes];
        if bytes.is_null() {
            return None;
        }
        Some((std::slice::from_raw_parts(bytes, len).to_vec(), points.width, points.height))
    }
}
