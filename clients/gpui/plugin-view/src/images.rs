//! The images a page or a reply draws, as far as wheeld has answered for each: the bytes, their
//! size and the version wheeld named. The client fetches them; this keeps what came.
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant};

/// Each (row, source) a reply drew, with the directory it was read against.
pub type Drawn = BTreeMap<(usize, String), String>;

/// What starts the directory of a key in [`ImageState::loads`] whose file is on another server.
pub const SERVER_MARK: char = '@';

/// The server an image key's directory names, when it is another's ([`ImageState::page_on`]).
pub fn server_of(dir: &str) -> Option<&str> {
    dir.strip_prefix(SERVER_MARK)
}

/// The tallest an image is drawn, in points (WheelKit's `chat.images.max_height` default).
pub const MAX_HEIGHT: f32 = 220.;

/// The most decoded pixels the loaded pictures keep before the longest unused one goes.
const KEEP_BYTES: usize = 256 << 20;

/// A picture drawn this recently is never let go, so what is on screen is not fetched in a loop.
const KEEP_FOR: Duration = Duration::from_secs(30);

/// The decoded size of each picture [`Frames`] has decoded, by image id: every frame of an animated one.
static DECODED: LazyLock<Mutex<HashMap<u64, usize>>> = LazyLock::new(Default::default);

/// One image as far as wheeld has answered.
#[derive(Clone)]
pub enum Load {
    Waiting,
    /// `version` is wheeld's entity tag for the file as read, sent back so an unchanged file
    /// comes back without its bytes.
    Loaded { path: String, image: Arc<gpui::Image>, width: u32, height: u32, bytes: usize, version: Option<String> },
    Failed { path: String, error: String },
}

/// Every image the transcripts asked for, by (directory, path), and what each reply drew. An
/// agent's transcript that gains a row asks again about the images its replies drew, since a tool
/// may have written or rewritten them; each keeps its answer until the new one comes, and a loaded
/// one names its version so wheeld sends no bytes for a file that has not changed.
#[derive(Default)]
pub struct ImageState {
    pub loads: RefCell<HashMap<(String, String), Load>>,
    pub asks: RefCell<Vec<(String, String)>>,
    /// The images being fetched now.
    pub fetching: HashSet<(String, String)>,
    /// Counts reconnects, so an answer from a connection since dropped is ignored.
    pub connection: u64,
    /// Each agent's row count when its images were last asked about.
    pub rows_seen: HashMap<String, usize>,
    /// Per agent, each (row, source) a reply drew and the directory it was read against.
    pub shown: RefCell<HashMap<String, Drawn>>,
    /// When each picture was last asked for by a draw, or answered.
    used: RefCell<HashMap<(String, String), Instant>>,
    /// How many pictures have been let go.
    evicted: usize,
}

/// The file a Markdown image's address names, or None for a web or other-scheme address, which
/// stays a link. `file://` and percent escapes are undone, as WheelUI reads a scheme-less URL.
pub fn file_of(src: &str) -> Option<String> {
    let src = src.trim();
    if let Some(rest) = src.strip_prefix("file://") {
        return Some(wheel_gpui_core::chat_links::unescape(rest));
    }
    let scheme = src.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) && s.len() > 1);
    (!src.is_empty() && !scheme).then(|| wheel_gpui_core::chat_links::unescape(src))
}

/// wheeld's `mime` as the format GPUI decodes.
pub fn format_of(mime: Option<&str>) -> Option<gpui::ImageFormat> {
    Some(match mime? {
        "image/png" => gpui::ImageFormat::Png,
        "image/jpeg" => gpui::ImageFormat::Jpeg,
        "image/gif" => gpui::ImageFormat::Gif,
        "image/webp" => gpui::ImageFormat::Webp,
        "image/svg+xml" => gpui::ImageFormat::Svg,
        _ => return None,
    })
}

/// The pixel size of an image's `bytes`: a bitmap's from its header, an SVG's from its viewport.
pub fn size_of(format: gpui::ImageFormat, bytes: &[u8]) -> Option<(u32, u32)> {
    let (width, height) = if format == gpui::ImageFormat::Svg {
        let size = usvg::Tree::from_data(bytes, &usvg::Options::default()).ok()?.size();
        (size.width().ceil() as u32, size.height().ceil() as u32)
    } else {
        image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()?
    };
    (width > 0 && height > 0).then_some((width, height))
}

/// The source an `img` draws `image` from. GPUI's own decode of a `gpui::Image` keeps a WebP's
/// first frame only (a GIF keeps all of them); this one keeps every frame of an animated WebP, so
/// it plays as GPUI plays a GIF. It decodes off the main thread and keeps the result by image id.
pub fn source(image: Arc<gpui::Image>) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(move |window, cx| window.use_asset::<Frames>(&image, cx)))
}

pub enum Frames {}

/// Drop the decoded frames of pictures no longer kept: GPUI caches an asset until it is told to.
pub fn release(images: Vec<Arc<gpui::Image>>, cx: &mut gpui::App) {
    for image in images {
        cx.remove_asset::<Frames>(&image);
        DECODED.lock().unwrap().remove(&image.id);
    }
}

impl gpui::Asset for Frames {
    type Source = Arc<gpui::Image>;
    type Output = Result<Arc<gpui::RenderImage>, gpui::ImageCacheError>;

    fn load(image: Self::Source, cx: &mut gpui::App) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            let decoded: Self::Output = if image.format == gpui::ImageFormat::Webp
                && let Some(frames) = webp_frames(&image.bytes)
            {
                Ok(Arc::new(gpui::RenderImage::new(frames)))
            } else {
                image.to_image_data(svg).map_err(Into::into)
            };
            if let Ok(picture) = &decoded {
                let bytes = (0..picture.frame_count()).filter_map(|i| picture.as_bytes(i)).map(<[u8]>::len).sum();
                DECODED.lock().unwrap().insert(image.id, bytes);
            }
            decoded
        }
    }
}

/// Every frame of an animated WebP as GPUI draws them (BGRA), or None for a still one.
fn webp_frames(bytes: &[u8]) -> Option<smallvec::SmallVec<[image::Frame; 1]>> {
    use image::AnimationDecoder as _;
    let mut decoder = image::codecs::webp::WebPDecoder::new(std::io::Cursor::new(bytes)).ok()?;
    if !decoder.has_animation() {
        return None;
    }
    decoder.set_background_color(image::Rgba([0, 0, 0, 0])).ok()?;
    let frames: smallvec::SmallVec<[image::Frame; 1]> = decoder
        .into_frames()
        .filter_map(Result::ok)
        .map(|mut frame| {
            frame.buffer_mut().chunks_exact_mut(4).for_each(|pixel| pixel.swap(0, 2));
            frame
        })
        .collect();
    (!frames.is_empty()).then_some(frames)
}

/// The drawn size of a `width` by `height` image: its own, scaled down to `MAX_HEIGHT` tall.
pub fn fitted(width: u32, height: u32) -> (f32, f32) {
    let (w, h) = (width as f32, height as f32);
    let scale = (MAX_HEIGHT / h.max(1.)).min(1.);
    (w * scale, h * scale)
}

impl ImageState {
    /// What the image `src` in reply `row` of `agent`, read against `dir`, shows now; a file not
    /// asked about yet is queued for wheeld.
    pub fn shown(&self, agent: &str, row: usize, dir: &str, path: &str) -> Load {
        self.shown.borrow_mut().entry(agent.to_owned()).or_default().insert((row, path.to_owned()), dir.to_owned());
        self.load((dir.to_owned(), path.to_owned()))
    }

    /// How many images have loaded or failed: it grows as each answer arrives, so a layout that
    /// measured its images can tell one of them may have changed size.
    pub fn settled(&self) -> usize {
        self.loads.borrow().values().filter(|l| !matches!(l, Load::Waiting)).count() + self.evicted
    }

    /// Store the answer for `key`. Returns the pictures no longer kept, the one replaced and those
    /// let go to stay under [`KEEP_BYTES`], for [`release`].
    #[must_use]
    pub fn put(&mut self, key: (String, String), load: Load) -> Vec<Arc<gpui::Image>> {
        let now = Instant::now();
        self.used.get_mut().insert(key.clone(), now);
        let mut retired = vec![];
        if let Some(Load::Loaded { image, .. }) = self.loads.get_mut().insert(key, load) {
            retired.push(image);
        }
        retired.extend(self.trim(KEEP_BYTES, now));
        retired
    }

    /// Let the longest unused pictures go until what is loaded decodes to `keep` bytes or less.
    fn trim(&mut self, keep: usize, now: Instant) -> Vec<Arc<gpui::Image>> {
        let loads = self.loads.get_mut();
        let used = self.used.get_mut();
        let decoded = DECODED.lock().unwrap();
        let size = |l: &Load| match l {
            Load::Loaded { image, width, height, .. } => decoded.get(&image.id).copied().unwrap_or(*width as usize * *height as usize * 4),
            _ => 0,
        };
        let mut total: usize = loads.values().map(size).sum();
        let mut idle: Vec<(Instant, (String, String))> = loads.keys()
            .filter_map(|key| used.get(key).filter(|at| now.duration_since(**at) >= KEEP_FOR).map(|at| (*at, key.clone())))
            .collect();
        idle.sort();
        let mut retired = vec![];
        for (_, key) in idle {
            if total <= keep {
                break;
            }
            if let Some(load @ Load::Loaded { .. }) = loads.get(&key) {
                total -= size(load);
                if let Some(Load::Loaded { image, .. }) = loads.remove(&key) {
                    retired.push(image);
                }
                used.remove(&key);
                self.evicted += 1;
            }
        }
        retired
    }

    /// Whether an image has been asked for and not loaded or failed yet.
    pub fn waiting(&self) -> bool {
        self.loads.borrow().values().any(|l| matches!(l, Load::Waiting))
    }

    /// Whether an image was queued that wheeld has not been asked for yet.
    pub fn unasked(&self) -> bool {
        !self.asks.borrow().is_empty()
    }

    /// Whether an image was drawn that wheeld has not answered yet.
    pub fn unanswered(&self) -> bool {
        self.unasked() || self.loads.borrow().values().any(|l| matches!(l, Load::Waiting))
    }

    /// The decode of each loaded image GPUI has not finished, starting any not begun: an `img`
    /// draws nothing until its image's decode is done. Each resolves when that decode does.
    pub fn decoding(&self, cx: &mut gpui::App) -> Vec<futures::future::Shared<gpui::Task<<Frames as gpui::Asset>::Output>>> {
        use futures::FutureExt as _;
        let images: Vec<Arc<gpui::Image>> = self.loads.borrow().values().filter_map(|l| match l {
            Load::Loaded { image, .. } => Some(image.clone()),
            _ => None,
        }).collect();
        images.iter().map(|image| cx.fetch_asset::<Frames>(image).0).filter(|task| task.clone().now_or_never().is_none()).collect()
    }

    /// What a plugin page's image of the file at absolute `path` on wheeld's machine shows now;
    /// one not asked about yet is queued for wheeld.
    pub fn page(&self, path: &str) -> Load {
        self.load((String::new(), path.to_owned()))
    }

    /// [`ImageState::page`] for a file on server `server`, another the client is connected to
    /// (`""` for wheeld's own). Its key's directory is `@<server>`, which no real directory is.
    pub fn page_on(&self, server: &str, path: &str) -> Load {
        if server.is_empty() {
            return self.page(path);
        }
        self.load((format!("{SERVER_MARK}{server}"), path.to_owned()))
    }

    fn load(&self, key: (String, String)) -> Load {
        self.used.borrow_mut().insert(key.clone(), Instant::now());
        if let Some(load) = self.loads.borrow().get(&key) {
            return load.clone();
        }
        self.loads.borrow_mut().insert(key.clone(), Load::Waiting);
        self.asks.borrow_mut().push(key);
        Load::Waiting
    }

    /// Every image each agent's replies drew, as `/state` lists them (WheelUI's `images`).
    pub fn json(&self) -> Value {
        let loads = self.loads.borrow();
        let agents: serde_json::Map<String, Value> = self.shown.borrow().iter().map(|(agent, shown)| {
            let list: Vec<Value> = shown.iter().map(|((row, source), dir)| {
                let mut o = json!({"row": row, "source": source, "loaded": false, "remote": false, "width": 0, "height": 0, "bytes": 0, "path": null, "error": null});
                match loads.get(&(dir.clone(), source.clone())) {
                    Some(Load::Loaded { path, width, height, bytes, .. }) => {
                        let (w, h) = fitted(*width, *height);
                        o["loaded"] = json!(true);
                        o["path"] = json!(path);
                        o["width"] = json!(width);
                        o["height"] = json!(height);
                        o["bytes"] = json!(bytes);
                        o["drawn"] = json!([w, h]);
                    }
                    Some(Load::Failed { path, error }) => {
                        o["path"] = json!(path);
                        o["error"] = json!(error);
                    }
                    _ => {}
                }
                o
            }).collect();
            (agent.clone(), json!(list))
        }).collect();
        Value::Object(agents)
    }
}

impl ImageState {
    /// Forget the asks a dropped connection will never answer, so the next frame asks again.
    pub fn reconnected(&mut self) {
        self.fetching.clear();
        self.connection += 1;
        self.loads.get_mut().retain(|_, l| !matches!(l, Load::Waiting));
    }

    /// Queue again every answered image `agent`'s replies drew whose answer is not being waited for.
    pub fn ask_again(&mut self, agent: &str) {
        let Some(shown) = self.shown.get_mut().get(agent) else { return };
        let waiting = &self.fetching;
        let loads = self.loads.get_mut();
        let asks = self.asks.get_mut();
        for ((_, source), dir) in shown {
            let key = (dir.clone(), source.clone());
            if loads.get(&key).is_some_and(|l| !matches!(l, Load::Waiting)) && !waiting.contains(&key) && !asks.contains(&key) {
                asks.push(key);
            }
        }
    }
}

/// What the image asked for as `asked` shows after `answer`.
pub fn loaded(asked: &str, answer: Result<wheel_proto::fetch::Reply, String>) -> Load {
    let failed = |path: String, error: String| Load::Failed { path, error };
    let reply = match answer {
        Ok(reply) => reply,
        Err(error) => return failed(asked.to_owned(), error),
    };
    let path = reply.path.clone().unwrap_or_else(|| asked.to_owned());
    if reply.status != 200 {
        return failed(path, reply.error());
    }
    let read = format_of(reply.mime.as_deref()).and_then(|format| size_of(format, &reply.body).map(|size| (format, size)));
    let Some((format, (width, height))) = read else {
        return failed(path, "Cannot read the image".into());
    };
    let bytes = reply.body.len();
    Load::Loaded { path, image: Arc::new(gpui::Image::from_bytes(format, reply.body)), width, height, bytes, version: reply.etag }
}

/// Whether a new answer shows what the old one showed: the same bytes, or the same failure.
pub fn same(old: &Load, new: &Load) -> bool {
    match (old, new) {
        (Load::Loaded { path: a, image: x, .. }, Load::Loaded { path: b, image: y, .. }) => a == b && x.bytes == y.bytes,
        (Load::Failed { path: a, error: x }, Load::Failed { path: b, error: y }) => a == b && x == y,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_address_is_a_path_and_a_web_one_is_not() {
        assert_eq!(file_of("out/chart.png").as_deref(), Some("out/chart.png"));
        assert_eq!(file_of("/tmp/a%20b.png").as_deref(), Some("/tmp/a b.png"));
        assert_eq!(file_of("file:///tmp/x.png").as_deref(), Some("/tmp/x.png"));
        assert_eq!(file_of("~/x.png").as_deref(), Some("~/x.png"));
        assert_eq!(file_of("https://a.b/x.png"), None);
        assert_eq!(file_of("data:image/png;base64,AA"), None);
        assert_eq!(file_of(""), None);
    }

    #[test]
    fn an_svg_is_sized_by_its_viewport_and_a_bitmap_by_its_header() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="320" height="120"><rect width="320" height="120"/></svg>"#;
        assert_eq!(size_of(gpui::ImageFormat::Svg, svg), Some((320, 120)));
        let mut png = vec![];
        image::RgbaImage::new(7, 3).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(size_of(gpui::ImageFormat::Png, &png), Some((7, 3)));
        assert_eq!(size_of(gpui::ImageFormat::Png, b"not an image"), None);
        assert_eq!(format_of(Some("image/svg+xml")), Some(gpui::ImageFormat::Svg));
    }

    #[test]
    fn an_animated_webp_keeps_every_frame_and_a_still_one_none() {
        let frames = webp_frames(include_bytes!("testdata/two-frames.webp")).expect("frames");
        assert_eq!(frames.len(), 2);
        // Red then blue, swapped to BGRA (the encoder may round a channel by one).
        let bgra = |i: usize| frames[i].buffer().as_raw()[..4].to_vec();
        assert!(bgra(0)[0] < 2 && bgra(0)[2] > 253, "{:?}", bgra(0));
        assert!(bgra(1)[0] > 253 && bgra(1)[2] < 2, "{:?}", bgra(1));
        let mut still = vec![];
        image::RgbaImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut still), image::ImageFormat::WebP).unwrap();
        assert!(webp_frames(&still).is_none());
    }

    #[test]
    fn a_tall_image_fits_the_height_and_a_small_one_keeps_its_size() {
        assert_eq!(fitted(100, 50), (100., 50.));
        assert_eq!(fitted(880, 440), (440., 220.));
    }

    fn loaded(bytes: &[u8]) -> Load {
        Load::Loaded { path: "/a.png".into(), image: Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, bytes.to_vec())), width: 1, height: 1, bytes: bytes.len(), version: None }
    }

    #[test]
    fn an_answer_is_new_when_its_bytes_or_its_failure_differ() {
        let failed = |e: &str| Load::Failed { path: "/a.png".into(), error: e.into() };
        assert!(same(&loaded(b"x"), &loaded(b"x")));
        assert!(!same(&loaded(b"x"), &loaded(b"y")));
        assert!(same(&failed("No image"), &failed("No image")));
        assert!(!same(&failed("No image"), &loaded(b"x")));
    }

    #[test]
    fn an_unused_picture_goes_when_over_the_budget_and_a_replaced_one_is_handed_back() {
        let key = |n: &str| (String::new(), n.to_owned());
        let mut images = ImageState::default();
        assert!(images.put(key("a"), loaded(b"a")).is_empty());
        assert!(images.put(key("b"), loaded(b"b")).is_empty());
        assert_eq!(images.put(key("b"), loaded(b"b2")).len(), 1);
        // Both were just answered, so neither goes however small the budget.
        assert!(images.trim(0, Instant::now()).is_empty());
        let later = Instant::now() + KEEP_FOR;
        images.used.get_mut().insert(key("b"), later);
        let gone = images.trim(4, later);
        assert_eq!(gone.len(), 1);
        assert!(!images.loads.borrow().contains_key(&key("a")));
        assert!(images.loads.borrow().contains_key(&key("b")));
        assert_eq!(images.settled(), 2);
    }

    #[gpui::test]
    async fn a_picture_is_waited_for_until_answered_and_decoded(cx: &mut gpui::TestAppContext) {
        let state = ImageState::default();
        assert!(!state.unanswered());
        state.page("/a.png");
        state.page("/b.png");
        assert!(state.unanswered(), "a picture queued for wheeld is waited for");
        state.asks.borrow_mut().clear();
        assert!(state.unanswered(), "a picture asked and not answered is waited for");
        let mut png = vec![];
        image::RgbaImage::new(2, 2).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        state.loads.borrow_mut().insert((String::new(), "/a.png".into()), loaded(&png));
        state.loads.borrow_mut().insert((String::new(), "/b.png".into()), Load::Failed { path: "/b.png".into(), error: "No image".into() });
        assert!(!state.unanswered(), "a loaded or failed picture is answered");
        let decodes = cx.update(|cx| state.decoding(cx));
        assert_eq!(decodes.len(), 1, "only the loaded picture decodes");
        futures::future::join_all(decodes).await;
        assert!(cx.update(|cx| state.decoding(cx)).is_empty(), "a decoded picture is not waited for");
    }

    #[test]
    fn a_grown_transcript_asks_again_only_about_answered_images_not_waited_for() {
        let mut state = ImageState::default();
        assert!(matches!(state.shown("a", 1, "/d", "x.png"), Load::Waiting));
        state.shown("a", 2, "/d", "y.png");
        state.shown("a", 3, "/d", "z.png");
        state.asks.get_mut().clear();
        state.loads.get_mut().insert(("/d".into(), "x.png".into()), loaded(b"x"));
        state.loads.get_mut().insert(("/d".into(), "y.png".into()), Load::Failed { path: "/d/y.png".into(), error: "No image".into() });
        state.fetching.insert(("/d".into(), "y.png".into()));
        state.ask_again("a");
        state.ask_again("a");
        assert_eq!(*state.asks.get_mut(), vec![("/d".to_owned(), "x.png".to_owned())]);
        state.ask_again("b");
        assert_eq!(state.asks.get_mut().len(), 1);
    }
}
