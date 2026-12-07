//! A plugin page's `ui.Video` in its embed slot, as WheelUI's `PaneVideo`: an AVPlayerView with
//! its own controls. A web address plays as AVPlayer plays it. A file is on wheeld's machine:
//! AVFoundation asks this loader for the byte ranges it wants, and each is a `GET /file` with
//! wheeld's token and certificate trust, so seeking fetches only what is shown.

use objc2::rc::Retained;
use objc2::runtime::ProtocolObject;
use objc2::{AllocAnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send};
use objc2_av_foundation::{
    AVAssetResourceLoader, AVAssetResourceLoaderDelegate, AVAssetResourceLoadingRequest, AVPlayer, AVPlayerItem, AVPlayerItemStatus, AVURLAsset,
};
use objc2_av_kit::AVPlayerView;
use objc2_foundation::{NSData, NSError, NSObject, NSObjectProtocol, NSString, NSURL};
use serde_json::{Value, json};
use wheel_gpui_core::native::Media;

/// The most one request to wheeld asks for.
const CHUNK: u64 = 1 << 20;

struct Source {
    path: String,
    media: Media,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the ivars are plain data.
    #[unsafe(super(NSObject))]
    #[name = "WheelVideoLoader"]
    #[ivars = Source]
    struct Loader;

    unsafe impl NSObjectProtocol for Loader {}

    unsafe impl AVAssetResourceLoaderDelegate for Loader {
        // Runs on the loader's own serial queue, so fetching here blocks nothing else.
        #[unsafe(method(resourceLoader:shouldWaitForLoadingOfRequestedResource:))]
        fn should_wait(&self, _loader: &AVAssetResourceLoader, request: &AVAssetResourceLoadingRequest) -> bool {
            self.load(request);
            true
        }
    }
);

impl Loader {
    fn new(source: Source) -> Retained<Self> {
        let this = Self::alloc().set_ivars(source);
        // SAFETY: NSObject's designated initializer.
        unsafe { msg_send![super(this), init] }
    }

    /// Answer one request: what the file is, then the bytes asked for, a chunk at a time.
    fn load(&self, request: &AVAssetResourceLoadingRequest) {
        let source = self.ivars();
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
            let ask = wheel_proto::fetch::Ask { path: source.path.clone(), range: Some((next, last)), ..Default::default() };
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
                let kind = if reply.mime.as_deref() == Some("video/quicktime") { "com.apple.quicktime-movie" } else { "public.mpeg-4" };
                // SAFETY: setters of the information request, before the request is finished.
                unsafe {
                    info.setContentType(Some(&NSString::from_str(kind)));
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

pub struct VideoEmbed {
    pub view: Retained<AVPlayerView>,
    player: Retained<AVPlayer>,
    item: Retained<AVPlayerItem>,
    // AVFoundation holds its delegate weakly.
    _loader: Option<Retained<Loader>>,
    shown: (String, Option<Media>),
}

impl VideoEmbed {
    /// A player for `url`: a web address, or with `media` a file on that wheeld's machine.
    pub fn new(url: &str, media: Option<&Media>, frame: objc2_foundation::NSRect, mtm: MainThreadMarker) -> Option<Self> {
        // A custom scheme is what makes AVFoundation ask the loader.
        let address = match media {
            Some(_) => "wheel-file:///video".to_owned(),
            None => url.to_owned(),
        };
        let address = NSURL::URLWithString(&NSString::from_str(&address))?;
        // SAFETY: AVFoundation and AVKit objects made and wired on the main thread.
        unsafe {
            let asset = AVURLAsset::URLAssetWithURL_options(&address, None);
            let loader = media.map(|media| {
                let loader = Loader::new(Source { path: url.to_owned(), media: media.clone() });
                let queue = dispatch2::DispatchQueue::new("wheel.video-loader", None);
                asset.resourceLoader().setDelegate_queue(Some(ProtocolObject::from_ref(&*loader)), Some(&queue));
                loader
            });
            let item = AVPlayerItem::playerItemWithAsset(&asset, mtm);
            let player = AVPlayer::playerWithPlayerItem(Some(&item), mtm);
            let view = AVPlayerView::initWithFrame(AVPlayerView::alloc(mtm), frame);
            view.setPlayer(Some(&player));
            Some(Self { view, player, item, _loader: loader, shown: (url.to_owned(), media.cloned()) })
        }
    }

    pub fn shows(&self, url: &str, media: Option<&Media>) -> bool {
        self.shown.0 == url && self.shown.1.as_ref() == media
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
        json!({"url": self.shown.0, "status": status, "seconds": seconds})
    }
}

impl Drop for VideoEmbed {
    fn drop(&mut self) {
        // SAFETY: stops the sound before the view goes.
        unsafe { self.player.pause() };
        self.view.removeFromSuperview();
    }
}
