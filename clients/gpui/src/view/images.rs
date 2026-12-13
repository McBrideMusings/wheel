//! A reply's inline images, the port of WheelUI's `ChatImageLoader`: a Markdown image of a file
//! is fetched from wheeld (`GET /file`, read against the agent's directory, so the file is the one
//! on the daemon's machine) and drawn at its own size up to 220 points tall; a click opens the file
//! beside the chat as a click on a link to it does. A web image stays a link to its page. `/state`
//! lists every image a reply drew under `chat_images`, by agent.
use super::*;
use crate::chat_links::{self, Target};
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// Each (row, source) a reply drew, with the directory it was read against.
type Drawn = BTreeMap<(usize, String), String>;

/// The tallest an image is drawn, in points (WheelKit's `chat.images.max_height` default).
pub const MAX_HEIGHT: f32 = 220.;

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
    loads: RefCell<HashMap<(String, String), Load>>,
    asks: RefCell<Vec<(String, String)>>,
    /// The images being fetched now.
    fetching: HashSet<(String, String)>,
    /// Counts reconnects, so an answer from a connection since dropped is ignored.
    connection: u64,
    /// Each agent's row count when its images were last asked about.
    rows_seen: HashMap<String, usize>,
    /// Per agent, each (row, source) a reply drew and the directory it was read against.
    shown: RefCell<HashMap<String, Drawn>>,
}

/// The file a Markdown image's address names, or None for a web or other-scheme address, which
/// stays a link. `file://` and percent escapes are undone, as WheelUI reads a scheme-less URL.
pub fn file_of(src: &str) -> Option<String> {
    let src = src.trim();
    if let Some(rest) = src.strip_prefix("file://") {
        return Some(chat_links::unescape(rest));
    }
    let scheme = src.split_once(':').is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)) && s.len() > 1);
    (!src.is_empty() && !scheme).then(|| chat_links::unescape(src))
}

/// wheeld's `mime` as the format GPUI decodes.
fn format_of(mime: Option<&str>) -> Option<gpui::ImageFormat> {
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
fn size_of(format: gpui::ImageFormat, bytes: &[u8]) -> Option<(u32, u32)> {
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
pub(super) fn source(image: Arc<gpui::Image>) -> gpui::ImageSource {
    gpui::ImageSource::Custom(Arc::new(move |window, cx| window.use_asset::<Frames>(&image, cx)))
}

enum Frames {}

impl gpui::Asset for Frames {
    type Source = Arc<gpui::Image>;
    type Output = Result<Arc<gpui::RenderImage>, gpui::ImageCacheError>;

    fn load(image: Self::Source, cx: &mut App) -> impl std::future::Future<Output = Self::Output> + Send + 'static {
        let svg = cx.svg_renderer();
        async move {
            if image.format == gpui::ImageFormat::Webp
                && let Some(frames) = webp_frames(&image.bytes)
            {
                return Ok(Arc::new(gpui::RenderImage::new(frames)));
            }
            image.to_image_data(svg).map_err(Into::into)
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
        self.loads.borrow().values().filter(|l| !matches!(l, Load::Waiting)).count()
    }

    /// Whether an image was queued that wheeld has not been asked for yet.
    pub fn unasked(&self) -> bool {
        !self.asks.borrow().is_empty()
    }

    /// What a plugin page's image of the file at absolute `path` on wheeld's machine shows now;
    /// one not asked about yet is queued for wheeld.
    pub fn page(&self, path: &str) -> Load {
        self.load((String::new(), path.to_owned()))
    }

    fn load(&self, key: (String, String)) -> Load {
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
    fn ask_again(&mut self, agent: &str) {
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

/// Whether a new answer shows what the old one showed: the same bytes, or the same failure.
fn same(old: &Load, new: &Load) -> bool {
    match (old, new) {
        (Load::Loaded { path: a, image: x, .. }, Load::Loaded { path: b, image: y, .. }) => a == b && x.bytes == y.bytes,
        (Load::Failed { path: a, error: x }, Load::Failed { path: b, error: y }) => a == b && x == y,
        _ => false,
    }
}

impl Client {
    /// Fetch from wheeld the images the last frame found.
    pub(super) fn ask_images(&mut self, cx: &mut Context<Self>) {
        if self.link != Link::Up {
            // Asked again once the link is up.
            let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
            let mut loads = self.images.loads.borrow_mut();
            for key in asks {
                loads.remove(&key);
            }
            return;
        }
        let grown: Vec<(String, usize)> = self.transcripts.iter()
            .filter(|(agent, t)| self.images.rows_seen.get(*agent) != Some(&t.rows.len()))
            .map(|(agent, t)| (agent.clone(), t.rows.len())).collect();
        for (agent, rows) in grown {
            self.images.rows_seen.insert(agent.clone(), rows);
            self.images.ask_again(&agent);
        }
        let asks: Vec<(String, String)> = self.images.asks.borrow_mut().drain(..).collect();
        for key in asks {
            let unless = match self.images.loads.borrow().get(&key) {
                Some(Load::Loaded { version, .. }) => version.clone(),
                _ => None,
            };
            let ask = wheel_proto::fetch::Ask { path: key.1.clone(), cwd: (!key.0.is_empty()).then(|| key.0.clone()), unless, range: None, pane: None, any: false };
            self.images.fetching.insert(key.clone());
            let (endpoint, connection) = (self.endpoint.clone(), self.images.connection);
            let (done, answer) = futures::channel::oneshot::channel();
            std::thread::spawn(move || done.send(endpoint.fetch(&ask)));
            cx.spawn(async move |this, cx| {
                let Ok(answer) = answer.await else { return };
                let _ = this.update(cx, |this, cx| {
                    if this.images.connection == connection {
                        this.on_image(key, answer);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
    }

    /// wheeld's answer to the image `key`.
    fn on_image(&mut self, key: (String, String), answer: Result<wheel_proto::fetch::Reply, String>) {
        self.images.fetching.remove(&key);
        // The file is still the one drawn: nothing was sent and nothing changes.
        if matches!(&answer, Ok(reply) if reply.status == 304) {
            return;
        }
        let load = loaded(&key.1, answer);
        // The same answer again (a re-ask after a row) changes nothing a reply draws.
        if self.images.loads.borrow().get(&key).is_some_and(|old| same(old, &load)) {
            return;
        }
        let kind = if key.0.is_empty() { "page" } else { "chat" };
        match &load {
            Load::Loaded { bytes, width, height, .. } => self.log(format!("{kind} image {} in {}: {width}x{height}, {bytes} bytes", key.1, key.0)),
            Load::Failed { error, .. } => self.log(format!("{kind} image {} in {}: {error}", key.1, key.0)),
            Load::Waiting => {}
        }
        // The row grows to the picture's height: the columns reading paths from its directory are measured again.
        self.links.moved_in(&key.0);
        self.images.loads.borrow_mut().insert(key, load);
        // A plugin page drawing the file lays out again.
        self.plugins.mark_all();
    }
}

/// What the image asked for as `asked` shows after `answer`.
fn loaded(asked: &str, answer: Result<wheel_proto::fetch::Reply, String>) -> Load {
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

/// One part of a sent message: words, or an attached picture's path.
#[derive(Debug, PartialEq)]
enum Part {
    Text(String),
    Picture(String),
}

const PICTURE_EXTENSIONS: [&str; 7] = ["png", "jpg", "jpeg", "gif", "webp", "svg", "heic"];

/// `text` with each line that is only a backticked path to a picture split out (the composer
/// puts an attachment's path after the message that way); other backticked lines lose their quotes.
fn split_attachments(text: &str) -> Vec<Part> {
    let mut parts: Vec<Part> = vec![];
    for line in text.split('\n') {
        let path = line.trim().strip_prefix('`').and_then(|l| l.strip_suffix('`')).filter(|p| p.starts_with('/') && !p.contains('`'));
        let picture = path.filter(|p| p.rsplit_once('.').is_some_and(|(_, e)| PICTURE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str())));
        match (picture, parts.last_mut()) {
            (Some(p), _) => parts.push(Part::Picture(p.to_owned())),
            (None, Some(Part::Text(t))) => {
                t.push('\n');
                t.push_str(path.unwrap_or(line));
            }
            (None, _) => parts.push(Part::Text(path.unwrap_or(line).to_owned())),
        }
    }
    parts.into_iter().filter_map(|p| match p {
        Part::Text(t) => Some(t.trim_matches('\n')).filter(|t| !t.is_empty()).map(|t| Part::Text(t.to_owned())),
        picture => Some(picture),
    }).collect()
}

impl Client {
    /// A sent message's bubble content: its words (pane references as chips) and each attached
    /// picture drawn, never the backticked path.
    pub(super) fn user_content(&self, agent: &str, text: &str, texts: &mut Texts, cx: &mut Context<Client>) -> gpui::Div {
        let mut column = div().flex().flex_col().gap_1();
        for part in split_attachments(text) {
            column = match part {
                Part::Text(words) => column.child(self.history_pieces(&words, |piece| texts.inline("user", &self.linked_text(agent, piece), crate::racks::TEXT_PRIMARY), cx)
                    .unwrap_or_else(|| texts.inline("user", &self.linked_text(agent, &words), crate::racks::TEXT_PRIMARY))),
                Part::Picture(path) => column.child(image_el(&path, "", texts, cx)),
            };
        }
        column
    }
}

/// The element a reply's image draws: the picture, a click on it opening the file beside the
/// chat, or a line saying why there is none. A web image is its alt text linked to its page.
pub(super) fn image_el(src: &str, alt: &str, texts: &mut Texts, cx: &mut Context<Client>) -> gpui::Div {
    let Some(path) = file_of(src) else {
        let text = if alt.is_empty() { src.to_owned() } else { alt.to_owned() };
        let runs = vec![crate::markdown::Run { range: 0..text.len(), mark: Mark { link: Some(src.to_owned()), ..Mark::default() } }];
        return div().child(texts.styled("reply", &text, &runs, crate::racks::TEXT_PRIMARY, None, false));
    };
    match texts.images.shown(&texts.agent, texts.row, &texts.dir, &path) {
        Load::Loaded { path: full, image, width, height, .. } => {
            let (w, h) = fitted(width, height);
            let (agent, address) = (texts.agent.clone(), Target::File { path: full, line: None }.address());
            div().child(div().id(gpui::ElementId::Name(format!("chat-image-{}-{}-{src}", texts.agent, texts.row).into())).cursor_pointer()
                .when(!alt.is_empty(), |d| d.tooltip(crate::tooltip::tip(alt)))
                .child(gpui::img(source(image)).w(px(w)).h(px(h)).max_w_full().object_fit(gpui::ObjectFit::Contain))
                .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.open_link(&agent, &address, super::links::held(&e.modifiers), cx);
                    cx.notify();
                })))
        }
        Load::Failed { error, .. } => div().text_xs().text_color(rgb(crate::racks::TEXT_SECONDARY)).child(format!("\u{1F5BC} {error}")),
        Load::Waiting => div().text_xs().text_color(rgb(crate::racks::TEXT_TERTIARY)).child(if alt.is_empty() { "Loading image\u{2026}".to_owned() } else { format!("Loading {alt}\u{2026}") }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_backticked_picture_path_is_a_picture_and_other_paths_lose_their_quotes() {
        let text = "see\n\n`/a b/Screen.PNG`\n`/a/notes.txt`\n`/c.jpg`";
        assert_eq!(split_attachments(text), vec![Part::Text("see".into()), Part::Picture("/a b/Screen.PNG".into()), Part::Text("/a/notes.txt".into()), Part::Picture("/c.jpg".into())]);
    }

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
