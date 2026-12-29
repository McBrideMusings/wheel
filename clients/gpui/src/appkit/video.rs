//! A plugin page's `ui.Video` in its embed slot, as WheelUI's `PaneVideo`: an AVPlayerView, with
//! its own controls unless the page sets `controls = false`. The page's `playing`, `seek` and `volume` drive
//! the player when they change, and an [`Observer`] reports where it is as `playback` frames. A web address plays as AVPlayer plays it. A file is on wheeld's machine:
//! AVFoundation asks this loader for the byte ranges it wants, and each is a `GET /file` with
//! wheeld's token and certificate trust, so seeking fetches only what is shown.

use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, Message, define_class, msg_send};
use objc2_av_foundation::{
    AVAssetImageGenerator, AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest, AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVPlayerItemVideoOutput, AVMediaTypeAudio, AVPlayerTimeControlStatus, AVURLAsset,
};
use objc2_app_kit::{NSBitmapImageFileType, NSBitmapImageRep};
use objc2_core_foundation::CGSize;
use objc2_av_kit::{AVPlayerView, AVPlayerViewControlsStyle};
use objc2_core_media::CMTime;
use objc2_uniform_type_identifiers::{UTType, UTTypeAudiovisualContent};
use objc2_foundation::{NSData, NSDictionary, NSError, NSKeyValueChangeKey, NSKeyValueObservingOptions, NSObject, NSObjectNSKeyValueObserverRegistration, NSObjectProtocol, NSString, NSURL};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::sync::Arc;
use super::video_stream::Picture;
use wheel_gpui_core::native::{BrowserEvent, Frame, Daemon, PictureSource, Pixels};

/// The player's properties the observer hears change: the item's readiness, the player's rate (play, pause, the end), and what decides whether it is heard.
const ITEM_KEYS: [&str; 1] = ["status"];
const PLAYER_KEYS: [&str; 4] = ["rate", "timeControlStatus", "volume", "muted"];

/// The most one request to wheeld asks for.
const CHUNK: u64 = 1 << 20;

/// The tallest first frame made, in pixels: `chat.images.max_height` at its most (600), at Retina scale.
const POSTER_HEIGHT: f64 = 1200.;

struct Source {
    path: String,
    /// The folder a relative `path` is read against.
    cwd: Option<String>,
    media: Daemon,
}

/// A loading request carried to the thread that answers it.
struct Request(Retained<AVAssetResourceLoadingRequest>);

// SAFETY: AVFoundation lets a delegate answer a request later, from any thread; one thread holds each.
unsafe impl Send for Request {}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the ivars are plain data.
    #[unsafe(super(NSObject))]
    #[name = "WheelVideoLoader"]
    #[ivars = Arc<Source>]
    struct Loader;

    unsafe impl NSObjectProtocol for Loader {}

    unsafe impl AVAssetResourceLoaderDelegate for Loader {
        // Each request is answered on its own thread: AVFoundation asks for the whole file and, before that
        // ends, for the index at the end of it.
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn should_wait(&self, _loader: &AVAssetResourceLoader, request: &AVAssetResourceLoadingRequest) -> bool {
            let source = self.ivars().clone();
            let request = Request(request.retain());
            std::thread::spawn(move || {
                let request = request;
                source.load(&request.0);
            });
            true
        }
    }
);

impl Loader {
    fn new(source: Source) -> Retained<Self> {
        let this = Self::alloc().set_ivars(Arc::new(source));
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

}

impl Source {
    /// Answer one request: what the file is, then the bytes asked for, a chunk at a time.
    fn load(&self, request: &AVAssetResourceLoadingRequest) {
        let source = self;
        // SAFETY: plain properties of the request AVFoundation handed this delegate.
        let (info, data) = unsafe { (request.contentInformationRequest(), request.dataRequest()) };
        let (mut next, mut end) = match &data {
            // SAFETY: as above.
            Some(data) => unsafe {
                let first = data.requestedOffset().max(0) as u64;
                let end = if data.requestsAllDataToEndOfResource() { u64::MAX } else { first + data.requestedLength().max(0) as u64 };
                (first, end)
            },
            None => (0, 1),
        };
        while next < end {
            // SAFETY: as above.
            if unsafe { request.isCancelled() } {
                return;
            }
            let last = next.saturating_add(CHUNK).min(end) - 1;
            let ask = wheel_proto::fetch::Ask { path: source.path.clone(), cwd: source.cwd.clone(), range: Some((next, last)), ..Default::default() };
            let reply = source.media.fetch(&ask).and_then(|reply| match (reply.status, reply.total) {
                (206, Some(total)) if !reply.body.is_empty() => Ok((reply, total)),
                _ => Err(reply.error()),
            });
            let (reply, total) = match reply {
                Ok(reply) => reply,
                Err(why) => {
                    eprintln!("video {}: {why}", source.path);
                    let domain = NSString::from_str("WheelVideo");
                    // SAFETY: an NSError with a domain and code and no user info.
                    unsafe { request.finishLoadingWithError(Some(&NSError::errorWithDomain_code_userInfo(&domain, 1, None))) };
                    return;
                }
            };
            if let Some(info) = &info {
                let kind = file_type(reply.mime.as_deref(), &source.path);
                // SAFETY: setters of the information request, before the request is finished.
                unsafe {
                    info.setContentType(Some(&kind));
                    info.setContentLength(total as i64);
                    info.setByteRangeAccessSupported(true);
                }
            }
            end = end.min(total);
            next += reply.body.len() as u64;
            if let Some(data) = &data {
                // SAFETY: bytes in order from the offset the data request named.
                unsafe { data.respondWithData(&NSData::with_bytes(&reply.body)) };
            }
        }
        // SAFETY: every byte asked for has been handed over.
        unsafe { request.finishLoading() };
    }
}

struct Watch {
    key: String,
    frames: UnboundedSender<Frame>,
    player: Retained<AVPlayer>,
    /// A seek the page asked for before the item could take one.
    pending_seek: Cell<Option<f64>>,
    /// What it last reported, so the same facts go out once.
    last: RefCell<Option<(f64, Option<f64>, bool)>>,
    /// Whether it plays, as last told to or reported by the player: a page's `playing` that
    /// matches it is the page sending back what it heard, and starts nothing.
    playing: Cell<Option<bool>>,
    /// Whether it makes sound, as last reported.
    sounding: Cell<bool>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements; it is made, observed and dropped on the main thread.
    #[unsafe(super(NSObject))]
    #[name = "WheelVideoObserver"]
    #[ivars = Watch]
    struct Observer;

    unsafe impl NSObjectProtocol for Observer {}

    impl Observer {
        #[unsafe(method(observeValueForKeyPath:ofObject:change:context:))]
        fn observe(&self, _key: Option<&NSString>, _object: Option<&AnyObject>, _change: Option<&NSDictionary<NSKeyValueChangeKey, AnyObject>>, _context: *mut c_void) {
            // The watch's cells are the main thread's; AVFoundation posts a main-thread player's changes there.
            if MainThreadMarker::new().is_none() {
                eprintln!("video {}: a change was posted off the main thread; skipped", self.ivars().key);
                return;
            }
            self.ready_seek();
            self.report();
            self.report_sound();
        }
    }
);

impl Observer {
    fn new(watch: Watch) -> Retained<Self> {
        let this = Self::alloc().set_ivars(watch);
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    fn ready(&self) -> bool {
        // SAFETY: plain properties of the player read on the main thread.
        unsafe { self.ivars().player.currentItem().is_some_and(|i| i.status() == AVPlayerItemStatus::ReadyToPlay) }
    }

    /// Seek to `seconds` now, or once the item is ready.
    fn seek(&self, seconds: f64) {
        self.ivars().pending_seek.set(Some(seconds));
        self.ready_seek();
    }

    fn ready_seek(&self) {
        if !self.ready() {
            return;
        }
        if let Some(seconds) = self.ivars().pending_seek.take() {
            // SAFETY: a seek on the main thread; zero tolerance lands on the second asked for.
            unsafe {
                let zero = CMTime::with_seconds(0., 600);
                self.ivars().player.seekToTime_toleranceBefore_toleranceAfter(CMTime::with_seconds(seconds, 600), zero, zero);
            }
        }
    }

    /// Whether the player makes sound now: it runs, it is turned up, and what it plays has sound.
    fn audible(&self) -> bool {
        let p = &self.ivars().player;
        // SAFETY: plain properties of the player and its item, read on the main thread.
        unsafe {
            p.timeControlStatus() == AVPlayerTimeControlStatus::Playing && p.volume() > 0. && !p.isMuted()
                && p.currentItem().is_some_and(|i| {
                    i.tracks().iter().any(|t| t.isEnabled() && t.assetTrack().is_some_and(|a| AVMediaTypeAudio.is_some_and(|audio| *a.mediaType() == *audio)))
                })
        }
    }

    fn report_sound(&self) {
        self.set_sounding(self.audible());
    }

    fn set_sounding(&self, playing: bool) {
        let w = self.ivars();
        if w.sounding.replace(playing) != playing {
            let _ = w.frames.unbounded_send(Frame::Event(BrowserEvent::Audio { pane: w.key.clone(), playing }));
        }
    }

    /// Send where the player is, once per change: nothing until the item is ready.
    fn report(&self) {
        if !self.ready() {
            return;
        }
        let w = self.ivars();
        // SAFETY: plain properties of the player and its item, read on the main thread.
        let (time, duration, playing) = unsafe {
            let duration = w.player.currentItem().map(|i| i.duration().seconds()).filter(|d| d.is_finite());
            (w.player.currentTime().seconds(), duration, w.player.rate() != 0.)
        };
        let time = if time.is_finite() { (time * 1000.).round() / 1000. } else { 0. };
        let facts = (time, duration, playing);
        if w.last.borrow().as_ref() == Some(&facts) {
            return;
        }
        *w.last.borrow_mut() = Some(facts);
        w.playing.set(Some(playing));
        let _ = w.frames.unbounded_send(Frame::Event(BrowserEvent::Playback { pane: w.key.clone(), time, duration, playing }));
    }
}

pub struct VideoEmbed {
    pub view: Retained<AVPlayerView>,
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    /// The frames the item shows, read for a pane shot: the player view's own drawing holds no picture.
    output: Retained<AVPlayerItemVideoOutput>,
    // AVFoundation holds its delegate weakly.
    _loader: Option<Retained<Loader>>,
    shown: (String, Option<Daemon>),
    observer: Retained<Observer>,
    time_observer: Retained<AnyObject>,
    /// The page's `controls`, `seek` and gain as last applied.
    applied: (bool, Option<f64>, f32),
}

impl VideoEmbed {
    /// A player for `url`: a web address, or with `media` a file on that wheeld's machine. Its
    /// playback goes to `frames` as embed `key`'s.
    pub fn new(url: &str, media: Option<&Daemon>, key: &str, frames: UnboundedSender<Frame>, frame: objc2_foundation::NSRect, mtm: MainThreadMarker) -> Option<Self> {
        // SAFETY: AVFoundation and AVKit objects made and wired on the main thread.
        unsafe {
            let (asset, loader) = asset(url, media, None)?;
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let output = AVPlayerItemVideoOutput::initWithPixelBufferAttributes(AVPlayerItemVideoOutput::alloc(), None);
            item.addOutput(&output);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            let view = AVPlayerView::initWithFrame(AVPlayerView::alloc(mtm), frame);
            view.setPlayer(Some(&player));
            let observer = Observer::new(Watch { key: key.to_owned(), frames, player: player.clone(), pending_seek: Cell::new(None), last: RefCell::new(None), playing: Cell::new(None), sounding: Cell::new(false) });
            for k in ITEM_KEYS {
                item.addObserver_forKeyPath_options_context(&observer, &NSString::from_str(k), NSKeyValueObservingOptions::New, std::ptr::null_mut());
            }
            for k in PLAYER_KEYS {
                player.addObserver_forKeyPath_options_context(&observer, &NSString::from_str(k), NSKeyValueObservingOptions::New, std::ptr::null_mut());
            }
            let tick = observer.clone();
            let block = RcBlock::new(move |_: CMTime| {
                tick.report();
                // The item's tracks load after it starts, and tell nobody.
                tick.report_sound();
            });
            let time_observer = player.addPeriodicTimeObserverForInterval_queue_usingBlock(CMTime::with_seconds(0.25, 600), None, &block);
            Some(Self { view, player, item, output, _loader: loader, shown: (url.to_owned(), media.cloned()), observer, time_observer, applied: (true, None, 1.) })
        }
    }

    /// Apply the page's `controls`, its `seek` and gain when they changed since last applied, and its
    /// `playing` when it differs from what the player last did.
    pub fn apply(&mut self, controls: bool, playing: Option<bool>, seek: Option<f64>, gain: f32) {
        let (was_controls, was_seek, was_gain) = self.applied;
        let was_playing = self.observer.ivars().playing.get();
        // SAFETY: AVKit and AVFoundation calls on the main thread.
        unsafe {
            if controls != was_controls {
                self.view.setControlsStyle(if controls { AVPlayerViewControlsStyle::Default } else { AVPlayerViewControlsStyle::None });
            }
            // Before it plays, so a quiet video never starts loud.
            if gain != was_gain {
                self.player.setVolume(gain);
            }
            if seek != was_seek && let Some(seconds) = seek {
                self.observer.seek(seconds);
            }
            if playing.is_some() && playing != was_playing {
                self.observer.ivars().playing.set(playing);
                match playing {
                    Some(true) => {
                        // Play at the end starts from the top, as the player's own button does.
                        let end = self.item.duration().seconds();
                        if end.is_finite() && self.player.currentTime().seconds() >= end {
                            self.observer.seek(0.);
                        }
                        self.player.play();
                    }
                    Some(false) => self.player.pause(),
                    None => {}
                }
            }
        }
        self.applied = (controls, seek, gain);
    }

    pub fn shows(&self, url: &str, media: Option<&Daemon>) -> bool {
        self.shown.0 == url && self.shown.1.as_ref() == media
    }

    /// The frame it shows, fitted into the view's shape on black as the player draws it.
    pub fn picture(&self) -> Option<PictureSource> {
        // SAFETY: the item's own output, read on the main thread.
        let buffer = unsafe { self.output.copyPixelBufferForItemTime_itemTimeForDisplay(self.item.currentTime(), std::ptr::null_mut()) }?;
        let frame = Picture::owned(buffer);
        let size = self.view.bounds().size;
        let aspect = size.width / size.height;
        Some(Box::new(move || letterbox(frame.pixels()?, aspect)))
    }

    /// What `/state` reports: whether AVFoundation could read the video, and how long it is.
    pub fn facts(&self) -> Value {
        // SAFETY: plain properties read on the main thread.
        let (status, duration) = unsafe { (self.item.status(), self.item.duration()) };
        let status = match status {
            AVPlayerItemStatus::ReadyToPlay => "ready",
            AVPlayerItemStatus::Failed => "failed",
            _ => "loading",
        };
        let seconds = (duration.timescale > 0).then(|| duration.value as f64 / f64::from(duration.timescale));
        // SAFETY: as above.
        let (time, rate, gain) = unsafe { (self.player.currentTime().seconds(), self.player.rate(), self.player.volume()) };
        json!({"url": self.shown.0, "status": status, "seconds": seconds, "time": time.is_finite().then_some(time), "playing": rate != 0.,
            "controls": self.applied.0, "gain": gain})
    }
}

/// The asset for `url`, and with `media` the loader reading it from that wheeld; the asset does not keep its loader.
fn asset(url: &str, media: Option<&Daemon>, cwd: Option<String>) -> Option<(Retained<AVURLAsset>, Option<Retained<Loader>>)> {
    // A custom scheme is what makes AVFoundation ask the loader.
    let address = match media {
        Some(_) => "wheel-file:///video",
        None => url,
    };
    let address = NSURL::URLWithString(&NSString::from_str(address))?;
    // SAFETY: an asset and its delegate, safe to make on any thread.
    unsafe {
        let asset = AVURLAsset::URLAssetWithURL_options(&address, None);
        let loader = media.map(|media| {
            let loader = Loader::new(Source { path: url.to_owned(), cwd, media: media.clone() });
            let queue = dispatch2::DispatchQueue::new("wheel.video-loader", None);
            asset.resourceLoader().setDelegate_queue(Some(ProtocolObject::from_ref(&*loader)), Some(&queue));
            loader
        });
        Some((asset, loader))
    }
}

/// The first frame of the video at `url` as a PNG: a web address, or with `media` a file on that
/// wheeld's machine read against `cwd`. It blocks on the reads, so it is called off the main thread.
// The replacement answers through a block; this thread has nothing else to do while it waits.
#[allow(deprecated)]
pub fn poster(url: &str, media: Option<&Daemon>, cwd: Option<String>) -> Result<Vec<u8>, String> {
    let (asset, _loader) = asset(url, media, cwd).ok_or("not an address")?;
    // SAFETY: an image generator and a bitmap of its frame, both safe on any thread.
    unsafe {
        let generator = AVAssetImageGenerator::assetImageGeneratorWithAsset(&asset);
        generator.setAppliesPreferredTrackTransform(true);
        generator.setMaximumSize(CGSize { width: 0., height: POSTER_HEIGHT });
        let frame = generator.copyCGImageAtTime_actualTime_error(CMTime::with_seconds(0., 600), std::ptr::null_mut()).map_err(|e| e.localizedDescription().to_string())?;
        let bitmap = NSBitmapImageRep::initWithCGImage(NSBitmapImageRep::alloc(), &frame);
        let png = bitmap.representationUsingType_properties(NSBitmapImageFileType::PNG, &NSDictionary::new()).ok_or("its first frame does not encode")?;
        Ok(png.to_vec())
    }
}

/// The type AVFoundation is told the bytes are, as the iPhone's `VideoLoader` tells it: wheeld's
/// content type, else the file's extension, whichever names audio or video, else MPEG-4.
fn file_type(mime: Option<&str>, path: &str) -> Retained<NSString> {
    let extension = std::path::Path::new(path).extension().and_then(|e| e.to_str()).unwrap_or("");
    let mime = mime.map(|m| m.split(';').next().unwrap_or(m).trim());
    // SAFETY: UTType lookups and a framework constant, safe on any thread.
    unsafe {
        let named = [mime.and_then(|m| UTType::typeWithMIMEType(&NSString::from_str(m))), UTType::typeWithFilenameExtension(&NSString::from_str(extension))];
        named.into_iter().flatten().find(|t| t.conformsToType(UTTypeAudiovisualContent)).map(|t| t.identifier()).unwrap_or_else(|| NSString::from_str("public.mpeg-4"))
    }
}

/// Whether AVFoundation plays a file with this extension, as the iPhone's Files pane asks.
// Its replacement, audiovisualContentTypes, needs macOS 26; the app runs on 15.
#[allow(deprecated)]
pub fn plays(extension: &str) -> bool {
    // SAFETY: UTType lookups and a class method, safe on any thread.
    unsafe {
        let Some(kind) = UTType::typeWithFilenameExtension(&NSString::from_str(extension)) else { return false };
        kind.conformsToType(UTTypeAudiovisualContent)
            && AVURLAsset::audiovisualTypes().iter().any(|t| UTType::typeWithIdentifier(&t).is_some_and(|t| kind.conformsToType(&t)))
    }
}

/// `frame` centred on black in a picture of `aspect` (width over height), scaled to fit.
fn letterbox(frame: Pixels, aspect: f64) -> Option<Pixels> {
    let frame = image::RgbaImage::from_raw(frame.width, frame.height, frame.rgba)?;
    let (w, h) = (f64::from(frame.width()), f64::from(frame.height()));
    if !aspect.is_finite() || aspect <= 0. || w < 1. || h < 1. {
        return None;
    }
    let (cw, ch) = if w / h > aspect { (w, (w / aspect).round()) } else { ((h * aspect).round(), h) };
    let mut out = image::RgbaImage::from_pixel(cw as u32, ch as u32, image::Rgba([0, 0, 0, 255]));
    image::imageops::replace(&mut out, &frame, ((cw - w) / 2.) as i64, ((ch - h) / 2.) as i64);
    Some(Pixels { width: out.width(), height: out.height(), rgba: out.into_raw() })
}

impl Drop for VideoEmbed {
    fn drop(&mut self) {
        // SAFETY: stops the sound before the view goes, and removes every observation added in `new`.
        unsafe {
            self.player.pause();
            // Ends the loads still being answered.
            self.item.asset().cancelLoading();
            self.player.removeTimeObserver(&self.time_observer);
            for k in ITEM_KEYS {
                self.item.removeObserver_forKeyPath(&self.observer, &NSString::from_str(k));
            }
            for k in PLAYER_KEYS {
                self.player.removeObserver_forKeyPath(&self.observer, &NSString::from_str(k));
            }
        }
        self.observer.set_sounding(false);
        self.view.removeFromSuperview();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 4×2 frame in a square view sits in the middle rows of a 4×4 black picture.
    #[test]
    fn a_frame_is_fitted_into_the_views_shape_on_black() {
        let frame = Pixels { width: 4, height: 2, rgba: [255, 0, 0, 255].repeat(8) };
        let out = letterbox(frame, 1.).unwrap();
        let out = image::RgbaImage::from_raw(out.width, out.height, out.rgba).unwrap();
        assert_eq!(out.dimensions(), (4, 4));
        assert_eq!(out.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(0, 1).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(3, 2).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(3, 3).0, [0, 0, 0, 255]);
    }

    /// A film with its index at the end is readable long before all of it is fetched: AVFoundation
    /// asks for the whole file and then for the index, and the second ask does not wait for the first.
    #[test]
    #[allow(deprecated)]
    fn an_index_at_the_end_is_read_without_fetching_the_whole_file() {
        use std::io::{BufRead as _, BufReader, Write as _};
        use std::sync::{Arc, atomic::{AtomicU64, Ordering}};

        // The tiny video with its media box grown by 64 MB, which puts the index that far in.
        const PAD: usize = 64 << 20;
        let mut file = include_bytes!("testdata/index-at-end.mp4").to_vec();
        let kind = file.windows(4).position(|w| w == b"mdat").unwrap();
        let start = kind - 4;
        let size = u32::from_be_bytes(file[start..kind].try_into().unwrap()) as usize;
        file[start..kind].copy_from_slice(&((size + PAD) as u32).to_be_bytes());
        file.splice(start + size..start + size, std::iter::repeat_n(0, PAD));
        let file = Arc::new(file);

        // A stand-in wheeld that answers `GET /file` ranges, slowly enough to count.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let ws = format!("ws://{}/ws?token=t", listener.local_addr().unwrap());
        let sent = Arc::new(AtomicU64::new(0));
        let (served, count) = (file.clone(), sent.clone());
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (file, count) = (served.clone(), count.clone());
                std::thread::spawn(move || {
                    let mut lines = BufReader::new(stream.try_clone().unwrap()).lines().map_while(Result::ok).take_while(|l| !l.is_empty());
                    let range = lines.find_map(|l| l.to_ascii_lowercase().strip_prefix("range: bytes=").map(str::to_owned));
                    lines.for_each(drop);
                    let Some((first, last)) = range.as_deref().and_then(|r| r.split_once('-')) else { return };
                    let first: usize = first.parse().unwrap();
                    let last = last.parse::<usize>().unwrap().min(file.len() - 1);
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    count.fetch_add((last + 1 - first) as u64, Ordering::SeqCst);
                    let mut stream = stream;
                    let head = format!("HTTP/1.1 206 Partial Content\r\nContent-Type: video/mp4\r\nContent-Range: bytes {first}-{last}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", file.len(), last + 1 - first);
                    let _ = stream.write_all(head.as_bytes()).and_then(|_| stream.write_all(&file[first..=last]));
                });
            }
        });

        let media = Daemon { ws, token: "t".into(), pin: None, server: None };
        let (asset, _loader) = asset("/film.mp4", Some(&media), None).unwrap();
        // SAFETY: a blocking load of a property, off the main thread.
        let duration = unsafe { asset.duration() };
        let fetched = sent.load(Ordering::SeqCst);
        assert!((duration.value as f64 / f64::from(duration.timescale) - 1.).abs() < 0.2, "the film's length was not read");
        assert!(fetched < file.len() as u64 / 2, "{fetched} of {} bytes were fetched before the length was known", file.len());

        // A player that goes away stops the fetching.
        // SAFETY: cancels the asset's outstanding loads, safe on any thread.
        unsafe { asset.cancelLoading() };
        std::thread::sleep(std::time::Duration::from_millis(500));
        let stopped = sent.load(Ordering::SeqCst);
        std::thread::sleep(std::time::Duration::from_millis(500));
        assert_eq!(sent.load(Ordering::SeqCst), stopped, "fetching went on after the load was cancelled");
    }

    #[test]
    fn a_file_avfoundation_cannot_play_is_not_the_players() {
        assert_eq!(["mp3", "wav", "mp4", "mov", "mkv", "pdf", ""].map(plays), [true, true, true, true, false, false, false]);
    }

    /// A sound is named as one, from wheeld's content type or else its extension, so AVFoundation opens it.
    #[test]
    fn a_file_is_named_by_its_content_type_or_extension() {
        let named = |mime: Option<&str>, path: &str| file_type(mime, path).to_string();
        assert_eq!(named(Some("audio/mpeg"), "/a/take"), "public.mp3");
        assert_eq!(named(None, "/a/take.m4a"), "com.apple.m4a-audio");
        assert_eq!(named(Some("text/plain"), "/a/clip.mov"), "com.apple.quicktime-movie");
        assert_eq!(named(None, "/a/notes"), "public.mpeg-4");
    }
}
