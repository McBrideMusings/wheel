//! The WKWebView host for browser panes, web panes and artifact pages, with the `wheel-page`
//! scheme an artifact opens under. The Mac app's pane host and the iPhone app call it; what
//! differs between AppKit and UIKit is in `platform`.
use objc2::MainThreadMarker;

mod cookie_jar;
mod page_scheme;
mod pages;
mod platform;

pub use pages::{Pages, shot_page, snapshot_image, snapshot_now};
pub use platform::{Image, Slot, WKWebView, cached_png, image_png};

/// The main thread's marker. Every caller runs on the app's main thread, where WebKit lives.
pub fn main_thread() -> MainThreadMarker {
    MainThreadMarker::new().expect("WebKit is called from the main thread")
}

/// What a recording made: the movie's bytes, its frame count and its length.
pub struct Film {
    pub mov: Vec<u8>,
    pub frames: u64,
    pub millis: u64,
}

/// Records a web view for some seconds (the `record` inspect op). The Mac passes its AVFoundation
/// recorder to `Pages::new`; the phone has none.
pub type Recorder = fn(&WKWebView, f64, Box<dyn FnOnce(Result<Film, String>)>);
