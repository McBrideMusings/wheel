//! The WKWebView host for browser panes, web panes and artifact pages, with the `wheel-page`
//! scheme an artifact opens under. The Mac app's pane host and the iPhone app call it; what
//! differs between AppKit and UIKit is in `platform`.
use objc2::MainThreadMarker;

mod cookie_jar;
mod page_scheme;
mod pages;
mod platform;
#[cfg(target_os = "macos")]
mod popup;

pub use pages::{warm, Pages, shot_page, snapshot_image, snapshot_now};
pub use platform::{Image, Slot, WKWebView, cached_png, image_png};
#[cfg(target_os = "macos")]
pub use platform::{Pointer, feed_key, feed_pointer, is_sent_to_page};

static HIDDEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Test mode, from `--hidden` or `WHEEL_HIDDEN=1`: no window this app makes is ever shown or key.
pub fn set_hidden(hidden: bool) {
    HIDDEN.store(hidden, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the app runs in test mode (`set_hidden`).
pub fn is_hidden() -> bool {
    HIDDEN.load(std::sync::atomic::Ordering::Relaxed)
}

/// The main thread's marker. Every caller runs on the app's main thread, where WebKit lives.
pub fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("WebKit is called from the main thread")
}

/// `ms` since the Unix epoch as Finder writes a date: medium date, short time, in the device's locale.
pub fn date(ms: u64) -> String {
    use objc2::rc::Retained;
    use objc2::runtime::{AnyClass, AnyObject};
    use objc2_foundation::NSString;
    let (Some(dates), Some(formatter)) = (AnyClass::get(c"NSDate"), AnyClass::get(c"NSDateFormatter")) else { return String::new() };
    // SAFETY: NSDate's and NSDateFormatter's class methods; styles 2 (medium) and 1 (short).
    unsafe {
        let date: Retained<AnyObject> = objc2::msg_send![dates, dateWithTimeIntervalSince1970: ms as f64 / 1000.];
        let text: Retained<NSString> = objc2::msg_send![formatter, localizedStringFromDate: &*date, dateStyle: 2usize, timeStyle: 1usize];
        text.to_string()
    }
}

/// What a recording made: the movie's bytes, its frame count and its length.
pub struct Film {
    pub movie: Vec<u8>,
    pub frames: u64,
    pub millis: u64,
}

/// Kept while a page is pictured; dropping it ends the hold `Capture::hold` made.
pub type Hold = Box<dyn std::any::Any>;
/// Called once with a recorded movie or the reason there is none.
pub type Filmed = Box<dyn FnOnce(Result<Film, String>)>;
/// Called once the page is visible, with the `Hold` that keeps it so.
pub type Holding = Box<dyn FnOnce(Hold)>;

/// What the Mac adds to `Pages` to picture a page; the phone has none.
#[derive(Clone, Copy)]
pub struct Capture {
    /// Films a web view for some seconds (the `record` inspect op), or with `true` its composited
    /// layers (`record-composite`), into an H.264 movie.
    pub record: fn(&WKWebView, f64, bool, Filmed),
    /// The web view's layers as the compositor draws them now, as a PNG (the `composite` inspect op).
    pub composite: fn(&WKWebView) -> Result<Vec<u8>, String>,
    /// Makes the page visible, at its screen's pixel density, however its window is shown, and calls
    /// back once WebKit has told the page; the page stays visible until the `Hold` drops.
    pub hold: fn(&WKWebView, Holding),
}
