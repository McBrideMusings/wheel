//! `pane_render`: wheeld draws a pane itself, with no client and no window (ADR-0076).
//!
//! The drawing is the GPUI client's own platform-free crates (`wheel-plugin-view`, `wheel-luau`)
//! on GPUI's headless app, rendered offscreen by wgpu on whatever adapter the machine has: a GPU
//! first, a software one (lavapipe, llvmpipe) last. Everything GPUI runs on one thread of its own,
//! which owns the device and takes one job at a time.
//!
//! A render must never take wheeld down, so every job is bounded: its size and scale are capped
//! before it is queued, a panic inside it is caught and answered as an error, and a job that does
//! not answer within [`RENDER_TIMEOUT`] is abandoned with its thread, the next job starting a new
//! one. After [`MAX_WEDGED`] abandoned threads the renderer refuses until wheeld restarts. A crash
//! inside the GPU driver itself (a signal, not a panic) is the one failure this cannot contain.
//!
//! wheeld starts with no renderer: the first job makes the device, so a machine with no GPU and
//! no software driver runs wheeld as before, and each render answers "no renderer: <why>".

mod panes;

pub use panes::{ChatShot, FileShot, FilesShot, HomeShot, SpaceShot, TermShot};
use panes::{Body, ChatBody, TermBody};

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant};

use gpui::{AppContext as _, Context, HeadlessAppContext, IntoElement, ParentElement, PlatformHeadlessRenderer, Render, Styled, Window, div, px, rgb, size};
use gpui_component::Root;
use gpui_wgpu::{OffscreenAdapter, WgpuContext, WgpuHeadlessRenderer};
use tokio::sync::oneshot;
use wheel_plugin_view::{Control, ImageState, PluginClient, PluginHost, PluginHosts, Scoped, Symbols};

/// How long one render may take before its thread is abandoned.
const RENDER_TIMEOUT: Duration = Duration::from_secs(30);
/// Abandoned render threads after which the renderer refuses every render.
const MAX_WEDGED: u32 = 2;
/// The largest side of a picture, in device pixels.
const MAX_SIDE: u32 = 8192;
/// The most device pixels in one picture (about 160 MB of RGBA).
const MAX_PIXELS: u64 = 40_000_000;
/// After the device failed to start, how long until a render tries again.
const RETRY_AFTER: Duration = Duration::from_secs(30);

/// The family the system font (`.SystemUIFont`) draws in. wheeld carries it, so every machine
/// draws the same text whatever it has installed; static faces, because the text system draws a
/// variable font only at its default instance.
const SYSTEM_FONT: &str = "Inter";

/// Every weight a page can name (200 to 900) and the italics, as SIL OFL faces from Inter 4.1.
const SYSTEM_FONT_FACES: [&[u8]; 10] = [
    include_bytes!("../../clients/gpui/vendor/inter/Inter-ExtraLight.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Light.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Regular.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Italic.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Medium.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-SemiBold.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Bold.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-BoldItalic.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-ExtraBold.ttf"),
    include_bytes!("../../clients/gpui/vendor/inter/Inter-Black.ttf"),
];

/// The text system: the carried system font, and the machine's own fonts for the characters it
/// lacks (emoji, scripts Inter does not cover).
fn fonts() -> Result<Arc<gpui_wgpu::CosmicTextSystem>, String> {
    use gpui::PlatformTextSystem as _;
    let fonts = gpui_wgpu::CosmicTextSystem::new(SYSTEM_FONT);
    fonts
        .add_fonts(SYSTEM_FONT_FACES.iter().map(|face| std::borrow::Cow::Borrowed(*face)).chain(wheel_views::terminal::fonts()).collect())
        .map_err(|e| format!("loading the carried font {SYSTEM_FONT}: {e:#}"))?;
    Ok(Arc::new(fonts))
}

/// Which device a picture is drawn for: its default size and scale, and the part of the screen
/// the system's bars cover.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    /// An iPhone: 390 × 844 points at 3×, 47 points of status bar and 34 of home indicator.
    Phone,
    /// An iPad: 768 × 1024 points at 2×, 24 points of status bar and 20 of home indicator.
    Tablet,
    /// A Mac window: 1440 × 900 points at 2×, nothing covered.
    Desktop,
    /// The size and scale given, nothing covered.
    Custom,
}

impl Profile {
    pub fn parse(name: Option<&str>) -> Result<Profile, String> {
        match name {
            None | Some("desktop") => Ok(Profile::Desktop),
            Some("phone") => Ok(Profile::Phone),
            Some("tablet") => Ok(Profile::Tablet),
            Some("custom") => Ok(Profile::Custom),
            Some(other) => Err(format!("profile takes phone, tablet, desktop or custom, not {other}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Phone => "phone",
            Profile::Tablet => "tablet",
            Profile::Desktop => "desktop",
            Profile::Custom => "custom",
        }
    }

    /// Width and height in points, and device pixels per point.
    fn defaults(self) -> Option<(f32, f32, f32)> {
        match self {
            Profile::Phone => Some((390., 844., 3.)),
            Profile::Tablet => Some((768., 1024., 2.)),
            Profile::Desktop => Some((1440., 900., 2.)),
            Profile::Custom => None,
        }
    }

    /// Points covered at the top and the bottom.
    fn insets(self) -> (f32, f32) {
        match self {
            Profile::Phone => (47., 34.),
            Profile::Tablet => (24., 20.),
            Profile::Desktop | Profile::Custom => (0., 0.),
        }
    }
}

/// One picture asked for, checked against the caps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Spec {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    pub profile: Profile,
}

impl Spec {
    /// The picture `profile` draws, with any of its size and scale replaced; `custom` needs a size.
    pub fn new(profile: Profile, width: Option<f32>, height: Option<f32>, scale: Option<f32>) -> Result<Spec, String> {
        let (dw, dh, ds) = profile.defaults().unwrap_or((0., 0., 2.));
        let spec = Spec { width: width.unwrap_or(dw), height: height.unwrap_or(dh), scale: scale.unwrap_or(ds), profile };
        if !(spec.width >= 1. && spec.height >= 1.) {
            return Err("a render needs a width and a height of at least 1 point".into());
        }
        if !(0.5..=4.).contains(&spec.scale) {
            return Err(format!("scale {} is outside 0.5 to 4", spec.scale));
        }
        let (w, h) = spec.device();
        if w > MAX_SIDE || h > MAX_SIDE {
            return Err(format!("{w}x{h} device pixels is over the {MAX_SIDE} pixel side a render may have"));
        }
        if u64::from(w) * u64::from(h) > MAX_PIXELS {
            return Err(format!("{w}x{h} device pixels is over the {MAX_PIXELS} pixels a render may have"));
        }
        Ok(spec)
    }

    /// The picture's size in device pixels.
    pub fn device(&self) -> (u32, u32) {
        ((self.width * self.scale).round() as u32, (self.height * self.scale).round() as u32)
    }
}

/// What a render draws: a plugin's page, or a pane whose state wheeld holds.
pub enum Subject {
    Page(Page),
    Terminal(TermShot),
    Agent(ChatShot),
    Files(FilesShot),
    Home(HomeShot),
    Space(SpaceShot),
}

/// A plugin pane's script, with what each feed it reads answered. Its
/// actions do not run: a headless page is never pressed.
pub struct Page {
    pub source: String,
    pub modules: std::collections::HashMap<String, String>,
    pub chunk: String,
    pub feeds: Vec<Answered>,
}

/// A feed the page reads, with its params, and wheeld's answer: the value and whether it is
/// stale, or why there is none.
pub type Answered = (String, serde_json::Value, Result<(Option<serde_json::Value>, bool), String>);

/// The client-local feed of device-local plugin values (ADR-0073), which no wheeld holds.
const LOCAL_FEED: &str = "wheel.local";
/// Rounds of feeds a page may ask for because of what an earlier feed answered.
const FEED_ROUNDS: usize = 4;
/// The largest picture file a page may show in a render.
const MAX_PICTURE: u64 = 64 << 20;
/// Rounds of drawing, each loading the pictures the one before asked for.
const PICTURE_ROUNDS: usize = 4;

/// A drawn picture.
pub struct Drawn {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// The adapter that drew it, as in `llvmpipe (LLVM 21.1.0, 256 bits) Vulkan Cpu`.
    pub renderer: String,
    /// How long the drawing took on the render thread, the device's start excluded.
    pub took: Duration,
}

struct Job {
    subject: Subject,
    spec: Spec,
    reply: oneshot::Sender<Result<Drawn, String>>,
}

/// wheeld's renderer: the thread that draws and the jobs waiting for it.
pub struct Headless {
    worker: Mutex<Worker>,
    adapter: OffscreenAdapter,
    disabled: Option<String>,
}

#[derive(Default)]
struct Worker {
    jobs: Option<mpsc::Sender<Job>>,
    wedged: u32,
}

impl Default for Headless {
    fn default() -> Self {
        Self::from_env()
    }
}

impl Headless {
    /// The renderer `WHEELD_RENDER_ADAPTER` asks for: `software` holds it to a software adapter,
    /// `none` turns it off (a host that must not touch its GPU, and the tests of a renderless host);
    /// any adapter otherwise.
    pub fn from_env() -> Self {
        let (adapter, disabled) = match std::env::var("WHEELD_RENDER_ADAPTER").as_deref() {
            Ok("software") => (OffscreenAdapter::Software, None),
            Ok("none") => (OffscreenAdapter::Any, Some("WHEELD_RENDER_ADAPTER is none".to_owned())),
            _ => (OffscreenAdapter::Any, None),
        };
        Headless { worker: Mutex::default(), adapter, disabled }
    }

    /// Draws `subject` as `spec` asks, on the render thread, within [`RENDER_TIMEOUT`].
    pub async fn render(&self, subject: Subject, spec: Spec) -> Result<Drawn, String> {
        if let Some(why) = &self.disabled {
            return Err(format!("no renderer: {why}"));
        }
        let (reply, answer) = oneshot::channel();
        self.send(Job { subject, spec, reply })?;
        match tokio::time::timeout(RENDER_TIMEOUT, answer).await {
            Ok(Ok(drawn)) => drawn,
            Ok(Err(_)) => Err("the render thread ended without answering".into()),
            Err(_) => {
                let mut worker = self.worker.lock().unwrap();
                worker.jobs = None;
                worker.wedged += 1;
                tracing::error!(wedged = worker.wedged, "a render did not finish in {}s; its thread is abandoned", RENDER_TIMEOUT.as_secs());
                Err(format!("the render did not finish in {}s", RENDER_TIMEOUT.as_secs()))
            }
        }
    }

    fn send(&self, job: Job) -> Result<(), String> {
        let mut worker = self.worker.lock().unwrap();
        if worker.wedged >= MAX_WEDGED {
            return Err(format!("no renderer: {} renders hung; restart wheeld to draw again", worker.wedged));
        }
        // A thread that ended (a panic outside a job) hands the job back; a new thread takes it.
        let job = match &worker.jobs {
            Some(jobs) => match jobs.send(job) {
                Ok(()) => return Ok(()),
                Err(mpsc::SendError(job)) => job,
            },
            None => job,
        };
        let (tx, rx) = mpsc::channel();
        let adapter = self.adapter;
        std::thread::Builder::new()
            .name("wheeld-render".into())
            .spawn(move || run(rx, adapter))
            .map_err(|e| format!("no renderer: cannot start its thread: {e}"))?;
        tx.send(job).map_err(|_| "no renderer: its thread ended at once".to_owned())?;
        worker.jobs = Some(tx);
        Ok(())
    }
}

/// The render thread: makes the device on its first job, then draws every job it is sent.
fn run(jobs: mpsc::Receiver<Job>, adapter: OffscreenAdapter) {
    // Loading the machine's fonts takes longer than drawing a page: once per thread.
    let mut loaded: Option<Result<Arc<gpui_wgpu::CosmicTextSystem>, String>> = None;
    let mut kept: Option<Result<Kept, (String, Instant)>> = None;
    for job in jobs {
        if matches!(&kept, Some(Err((_, at))) if at.elapsed() >= RETRY_AFTER) {
            kept = None;
        }
        let state = kept.get_or_insert_with(|| {
            let made = catch_unwind(|| WgpuContext::new_offscreen_on(adapter));
            match made {
                Ok(Ok(context)) => {
                    tracing::info!(adapter = %context.adapter_summary(), "render device ready");
                    match loaded.get_or_insert_with(fonts).clone() {
                        Ok(fonts) => Ok(Kept { context: Arc::new(context), fonts }),
                        Err(e) => Err((e, Instant::now())),
                    }
                }
                Ok(Err(e)) => Err((format!("{e:#}"), Instant::now())),
                Err(panic) => Err((format!("starting the device panicked: {}", panic_text(&panic)), Instant::now())),
            }
        });
        let result = match state {
            Ok(state) => {
                let drawn = catch_unwind(AssertUnwindSafe(|| draw(&state.context, &state.fonts, job.subject, job.spec)));
                // After a panic or a lost device the next render starts on a new device.
                if drawn.is_err() || state.context.device_lost() {
                    kept = None;
                }
                drawn.unwrap_or_else(|panic| Err(format!("the render panicked: {}", panic_text(&panic))))
            }
            Err((why, _)) => Err(format!("no renderer: {why}")),
        };
        if let Err(e) = &result {
            tracing::warn!(error = %e, "render failed");
        }
        let _ = job.reply.send(result);
    }
}

fn panic_text(panic: &Box<dyn std::any::Any + Send>) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|s| (*s).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "no message".to_owned())
}

/// What the render thread keeps between renders: the device and the fonts.
struct Kept {
    context: Arc<WgpuContext>,
    fonts: Arc<gpui_wgpu::CosmicTextSystem>,
}

const PANE: &str = "render";

/// The address `pane_render` takes for home, the screen of spaces, in place of a pane id.
pub const HOME: &str = "home";
/// The address prefix `pane_render` takes for a space's grid: `space:<space id>`.
pub const SPACE: &str = "space:";

/// A client with no wheeld connection and no platform: it holds one page and draws it.
struct Pane {
    plugins: PluginHosts<()>,
    controls: Rc<Scoped<Control>>,
    symbols: Symbols,
    images: ImageState,
    spec: Spec,
    body: Body,
}

impl PluginClient for Pane {
    type Native = ();

    fn plugins(&self) -> &PluginHosts<()> {
        &self.plugins
    }
    fn plugins_mut(&mut self) -> &mut PluginHosts<()> {
        &mut self.plugins
    }
    fn controls(&self) -> &Rc<Scoped<Control>> {
        &self.controls
    }
    fn symbols(&self) -> &Symbols {
        &self.symbols
    }
    fn images(&self) -> &ImageState {
        &self.images
    }
    fn drain_plugin(&mut self, _pane: &str) {}
    fn flush_plugin_copies(&mut self, _cx: &mut gpui::App) {}
    fn focus_pane(&mut self, _key: &str) {}
    fn keyboard_pane(&self) -> Option<&str> {
        None
    }
    fn log(&mut self, line: String) {
        tracing::debug!(%line, "render page");
    }
    fn frames(&self) -> u64 {
        0
    }
}

impl Render for Pane {
    // The page inside the part of the screen the system leaves it, as the iPhone app lays it out.
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.controls.enter(wheel_plugin_view::scoped::SHELL);
        let (top, bottom) = self.spec.profile.insets();
        let (w, h) = (self.spec.width, self.spec.height - top - bottom);
        div()
            .size_full()
            .bg(rgb(wheel_gpui_core::racks::BG_PANE))
            .pt(px(top))
            .pb(px(bottom))
            .child(self.body_element(w, h.max(1.), window, cx))
    }
}

/// The pane's script run, with every feed `page` answered given to it.
fn host(page: Page) -> Result<PluginHost<()>, String> {
    let mut host = PluginHost::default();
    run_page(&mut host.pane, &page)?;
    Ok(host)
}

/// Runs the script and gives it each answer. Only a script that does not load fails: a refused
/// feed is drawn as a client draws it.
fn run_page(pane: &mut wheel_luau::pane::PluginPane, page: &Page) -> Result<(), String> {
    pane.load(&page.source, page.modules.clone(), &page.chunk);
    if let Some(e) = pane.error() {
        return Err(format!("{}: {e}", page.chunk));
    }
    for (feed, params, answer) in &page.feeds {
        match answer {
            Ok((value, stale)) => pane.feed_update(feed, params, value.as_ref(), None, *stale),
            Err(why) => pane.feed_failed(feed, params, why),
        }
    }
    Ok(())
}

/// The feeds `page`'s script reads, with what it has given them, that `page` does not answer yet.
/// Runs the script, so it runs off the async threads.
fn unanswered(page: &Page) -> Result<Vec<(String, serde_json::Value)>, String> {
    let mut pane = wheel_luau::pane::PluginPane::default();
    run_page(&mut pane, page)?;
    Ok(pane
        .feeds()
        .into_iter()
        .filter(|(feed, params)| !page.feeds.iter().any(|(f, p, _)| f == feed && wheel_luau::same_params(p, params)))
        .collect())
}

/// The first read of `path` in the Files folder `root`, as `GET /file?pane=…` answers a client's:
/// held to the folder, and no further than the editor's 10 MB.
fn read_file(root: &str, path: &str) -> Result<wheel_proto::fetch::Reply, String> {
    use std::io::Read as _;
    let file = crate::fs_pane::inside(std::path::Path::new(root), path, true).map_err(|crate::fs_pane::Refused(_, why)| why)?;
    let opened = std::fs::File::open(&file).map_err(|e| format!("{path}: {e}"))?;
    let total = opened.metadata().map_err(|e| format!("{path}: {e}"))?.len();
    let mut body = Vec::new();
    opened.take(wheel_gpui_core::files::TEXT_MOST).read_to_end(&mut body).map_err(|e| format!("{path}: {e}"))?;
    Ok(wheel_proto::fetch::Reply { status: 200, path: Some(file.to_string_lossy().into_owned()), mime: None, etag: None, total: Some(total), body })
}

/// What a page shows for the picture file `path` on this machine, read as `GET /file` would
/// serve it to a client.
fn picture(path: &str) -> wheel_plugin_view::Load {
    let read = std::fs::metadata(path).map_err(|e| format!("{path}: {e}")).and_then(|meta| {
        if meta.len() > MAX_PICTURE {
            return Err(format!("{path}: {} bytes is over the {MAX_PICTURE} a render reads", meta.len()));
        }
        std::fs::read(path).map_err(|e| format!("{path}: {e}"))
    });
    let reply = read.map(|body| wheel_proto::fetch::Reply {
        status: 200,
        path: Some(path.to_owned()),
        mime: mime_guess::from_path(path).first().map(|m| m.essence_str().to_owned()),
        etag: None,
        total: None,
        body,
    });
    wheel_plugin_view::images::loaded(path, reply)
}

/// What `subject` draws `w` by `h` points; each plugin page's script, run, goes in `hosts`.
fn body_of(subject: Subject, spec: &Spec, w: f32, h: f32, hosts: &mut Vec<(String, PluginHost<()>)>) -> Result<Body, String> {
    Ok(match subject {
        Subject::Page(page) => {
            let key = format!("{PANE}{}", hosts.len());
            hosts.push((key.clone(), host(page)?));
            Body::Page(key)
        }
        Subject::Terminal(shot) => Body::Term(TermBody::new(shot, spec.profile)?),
        Subject::Agent(shot) => Body::Chat(Box::new(ChatBody::new(shot, spec.profile))),
        Subject::Files(shot) => panes::files_body(shot),
        Subject::Home(shot) => panes::home_body(shot)?,
        Subject::Space(shot) => panes::space_body(shot, w, h.max(1.), |subject| body_of(subject, spec, w, h, hosts))?,
    })
}

/// Draws one subject on `context`'s device. Runs on the render thread.
fn draw(context: &Arc<WgpuContext>, fonts: &Arc<gpui_wgpu::CosmicTextSystem>, subject: Subject, spec: Spec) -> Result<Drawn, String> {
    let started = Instant::now();
    let mut hosts = Vec::new();
    let body = body_of(subject, &spec, spec.width, spec.height - spec.profile.insets().0 - spec.profile.insets().1, &mut hosts)?;
    let scripted = started.elapsed();
    let device = context.clone();
    let mut cx = HeadlessAppContext::with_platform(fonts.clone(), Arc::new(()), move || {
        Some(Box::new(WgpuHeadlessRenderer::with_context(device.clone())) as Box<dyn PlatformHeadlessRenderer>)
    });
    cx.update(|cx| {
        wheel_plugin_view::init(cx);
        gpui_component::Theme::change(gpui_component::ThemeMode::Dark, None, cx);
    });
    let pane = Pane { plugins: PluginHosts::default(), controls: Rc::default(), symbols: Symbols::default(), images: ImageState::default(), spec, body };
    let held: Rc<std::cell::RefCell<Option<gpui::Entity<Pane>>>> = Rc::default();
    let hold = held.clone();
    let window = cx
        .open_window_scaled(size(px(spec.width), px(spec.height)), spec.scale, move |window, cx| {
            let mut pane = pane;
            for (key, host) in hosts {
                pane.plugins.insert(key, host);
            }
            panes::make_inputs(&mut pane.body, window, cx);
            let view = cx.new(|_| pane);
            *hold.borrow_mut() = Some(view.clone());
            cx.new(|cx| Root::new(view, window, cx))
        })
        .map_err(|e| format!("open the window: {e:#}"))?;
    let view = held.borrow_mut().take().ok_or("the window built no page")?;
    let opened = started.elapsed();
    for _ in 0..PICTURE_ROUNDS {
        // The first frame measures (a canvas's size, a list's rows); the second draws with what it measured.
        for _ in 0..2 {
            cx.run_until_parked();
            cx.update_window(window.into(), |_, window, _| window.refresh()).map_err(|e| format!("draw: {e:#}"))?;
        }
        cx.run_until_parked();
        // The pictures those frames asked for, read from disk as a client would fetch them.
        let asked: Vec<(String, String)> = cx.update(|cx| view.read(cx).images.asks.borrow_mut().drain(..).collect());
        if asked.is_empty() {
            break;
        }
        let loads: Vec<_> = asked.into_iter().map(|key| {
            let load = picture(&key.1);
            (key, load)
        }).collect();
        cx.update(|cx| view.read(cx).images.loads.borrow_mut().extend(loads));
    }
    let laid_out = started.elapsed();
    let image = cx.capture_screenshot(window.into()).map_err(|e| format!("capture: {e:#}"))?;
    let captured = started.elapsed();
    let (width, height) = image.dimensions();
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(image)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .map_err(|e| format!("encode the PNG: {e}"))?;
    tracing::debug!(scripted_ms = scripted.as_millis() as u64, opened_ms = opened.as_millis() as u64, laid_out_ms = laid_out.as_millis() as u64, captured_ms = captured.as_millis() as u64, encoded_ms = started.elapsed().as_millis() as u64, "render phases");
    Ok(Drawn { png, width, height, renderer: format!("{}, system font {SYSTEM_FONT}", context.adapter_summary()), took: started.elapsed() })
}

/// A finished `pane_render`: the PNG kept for `GET /file`, and how it was drawn.
pub struct Rendered {
    path: String,
    bytes: u64,
    width: u32,
    height: u32,
    profile: Profile,
    renderer: String,
    took: Duration,
}

impl Rendered {
    pub fn reply(self, req: u64, pane: String) -> wheel_proto::ServerMsg {
        wheel_proto::ServerMsg::PaneRendered {
            req,
            pane,
            path: self.path,
            bytes: self.bytes,
            width: self.width,
            height: self.height,
            profile: self.profile.as_str().to_owned(),
            renderer: self.renderer,
            ms: self.took.as_millis() as u64,
        }
    }
}

/// Why wheeld cannot draw a pane of `kind` itself, or `None` when it can.
fn unrenderable(kind: &wheel_proto::PaneKind) -> Option<&'static str> {
    use wheel_proto::PaneKind;
    match kind {
        PaneKind::Plugin { .. } => None,
        PaneKind::Web { .. } | PaneKind::Browser { .. } => Some("a web page is drawn by each client's own web view, which wheeld does not have"),
        PaneKind::Terminal { .. } | PaneKind::Agent { .. } => None,
        PaneKind::Files { .. } => None,
        PaneKind::Mirror { .. } => Some("a mirror shows another machine's pane, which wheeld does not hold"),
        PaneKind::Empty { .. } => Some("an empty pane draws its chooser in the client"),
        PaneKind::Unknown(_) => Some("this wheeld does not know the pane's kind"),
    }
}

impl crate::server::AppState {
    /// Draws `pane` with wheeld's own renderer, keeps the PNG with the other drawings and says
    /// where.
    pub async fn pane_render(
        self: &Arc<Self>,
        pane: &str,
        profile: Option<&str>,
        width: Option<f32>,
        height: Option<f32>,
        scale: Option<f32>,
    ) -> Result<Rendered, String> {
        let profile = Profile::parse(profile)?;
        let spec = Spec::new(profile, width, height, scale)?;
        let subject = match pane.strip_prefix(SPACE) {
            Some(space) => self.space_subject(space).await?,
            None => self.render_subject(pane).await?,
        };
        let drawn = self.headless.render(subject, spec).await?;
        let dir = self.instance_dir.join(crate::server::DRAWINGS);
        let png = drawn.png;
        let (path, bytes) = tokio::task::spawn_blocking(move || crate::server::keep_drawing(&dir, &png).map(|p| (p, png.len() as u64)))
            .await
            .map_err(|e| format!("keeping the picture failed: {e}"))??;
        tracing::info!(%pane, profile = profile.as_str(), width = drawn.width, height = drawn.height, renderer = %drawn.renderer, ms = drawn.took.as_millis() as u64, "pane render");
        Ok(Rendered { path, bytes, width: drawn.width, height: drawn.height, profile, renderer: drawn.renderer, took: drawn.took })
    }

    /// Space `space`'s grid: what each pane in it draws, or why not.
    async fn space_subject(self: &Arc<Self>, space: &str) -> Result<Subject, String> {
        let crate::spaces::Spaces { spaces, sessions } = self.listing();
        let held = spaces.iter().find(|s| s.id == space).ok_or_else(|| format!("no space {space}"))?;
        fn walk(node: &wheel_proto::Node, out: &mut Vec<String>) {
            match node {
                wheel_proto::Node::Pane { id, .. } => out.push(id.clone()),
                wheel_proto::Node::Split { a, b, .. } => {
                    walk(a, out);
                    walk(b, out);
                }
            }
        }
        let mut ids = Vec::new();
        walk(&held.root, &mut ids);
        let mut panes = Vec::new();
        for id in ids {
            let subject = self.render_subject(&id).await;
            panes.push((id, subject));
        }
        Ok(Subject::Space(SpaceShot { space: space.to_owned(), spaces: wheel_proto::ServerMsg::Spaces { spaces, sessions }, panes }))
    }

    /// What `pane` draws, gathered as wheeld hands it to a client: a plugin page with its feeds
    /// answered, a terminal's screen and its space's look, or an agent's transcript.
    async fn render_subject(self: &Arc<Self>, pane: &str) -> Result<Subject, String> {
        enum Of {
            Page,
            Terminal { term: String, space: String },
            Agent { space: String },
            Files { root: String, free: bool, file: Option<String> },
        }
        let of = if pane == HOME {
            let crate::spaces::Spaces { spaces, sessions } = self.listing();
            return Ok(Subject::Home(HomeShot { name: self.instance_name(), spaces: wheel_proto::ServerMsg::Spaces { spaces, sessions } }));
        } else if wheel_proto::parse_view_address(pane).is_some() {
            Of::Page
        } else {
            let spaces = self.spaces.lock().unwrap();
            let (space, kind, _) = crate::spaces::shown_in(&spaces, pane).ok_or_else(|| format!("no pane {pane}"))?;
            if let Some(why) = unrenderable(kind) {
                return Err(format!("not renderable headlessly: {why}"));
            }
            match kind {
                wheel_proto::PaneKind::Terminal { term, .. } => Of::Terminal { term: term.clone(), space: space.id.clone() },
                wheel_proto::PaneKind::Agent { .. } => Of::Agent { space: space.id.clone() },
                wheel_proto::PaneKind::Files { root, free, file, .. } => Of::Files { root: root.clone(), free: *free, file: file.clone() },
                _ => Of::Page,
            }
        };
        match of {
            Of::Page => {
                let read = {
                    let state = self.clone();
                    let pane = pane.to_owned();
                    tokio::task::spawn_blocking(move || state.plugin_source(&pane)).await
                };
                let (_, _, script) = read.map_err(|e| format!("reading the pane's script failed: {e}"))??;
                let page = Page { source: script.source, modules: script.modules.into_iter().collect(), chunk: script.chunk, feeds: Vec::new() };
                Ok(Subject::Page(self.answer_feeds(pane, page).await?))
            }
            Of::Terminal { term, space } => {
                let held = self.term(&term).ok_or_else(|| format!("{pane}'s terminal {term} is not running"))?;
                let info = held.info();
                let attachment = held.attach(false).await.ok_or_else(|| format!("{pane}'s terminal {term} did not answer"))?;
                let settings = self.settings_ls(Some(&space)).map(|(_, s)| s).unwrap_or_default();
                let look = wheel_gpui_core::terminal::Look::from_settings(&settings);
                Ok(Subject::Terminal(TermShot { replay: attachment.replay, cols: info.cols, rows: info.rows, look }))
            }
            Of::Files { root, free, file } => {
                let gathered = {
                    let root = root.clone();
                    tokio::task::spawn_blocking(move || {
                        let listed = crate::fs_pane::list(std::path::Path::new(&root), "");
                        // The pane names its file by its full path; the viewer by its path in the folder.
                        let file = file.map(|f| f.strip_prefix(&format!("{root}/")).map(str::to_owned).unwrap_or(f));
                        let file = file.map(|path| FileShot { read: read_file(&root, &path), path });
                        (listed, file)
                    })
                    .await
                };
                let (listed, file) = gathered.map_err(|e| format!("reading the folder failed: {e}"))?;
                let (entries, error) = match listed {
                    Ok(entries) => (entries, None),
                    Err(e) => (Vec::new(), Some(e)),
                };
                Ok(Subject::Files(FilesShot { root, free, entries, error, file }))
            }
            Of::Agent { space } => {
                let agent = self.resolve_agent(pane)?.agent;
                let settings = self.settings_ls(Some(&space)).map(|(_, s)| s).unwrap_or_default().into_iter().map(|s| (s.key, s.value)).collect();
                let crate::spaces::Spaces { spaces, sessions } = self.listing();
                let leaf = wheel_gpui_core::layout::parse_layout(&wheel_proto::ServerMsg::Spaces { spaces, sessions })
                    .and_then(|layout| layout.spaces.iter().flat_map(|s| s.all()).find(|l| l.id == pane).cloned());
                let crate::agent::AgentAttachment { state, events, config, context, .. } = agent.attach();
                let name = agent.name.clone();
                let messages = vec![
                    wheel_proto::ServerMsg::AgentAttached { req: None, agent: name.clone(), state, events, config, context, now: wheel_proto::unix_ms_now() },
                    wheel_proto::ServerMsg::AgentFooter { agent: name.clone(), footer: agent.footer() },
                ];
                Ok(Subject::Agent(ChatShot { agent: name, messages, leaf, settings, agents: self.agent_table(), board: self.usage_board() }))
            }
        }
    }

    /// `page` with every feed its script reads answered as wheeld answers a client's
    /// `feed_subscribe`: the value it holds now, or why not. A feed asked for because of another's
    /// value is answered in the next round, up to [`FEED_ROUNDS`].
    async fn answer_feeds(self: &Arc<Self>, pane: &str, mut page: Page) -> Result<Page, String> {
        for _ in 0..FEED_ROUNDS {
            let (back, asked) = tokio::task::spawn_blocking(move || {
                let asked = unanswered(&page);
                (page, asked)
            })
            .await
            .map_err(|e| format!("running the pane's script failed: {e}"))?;
            page = back;
            let asked = asked?;
            if asked.is_empty() {
                break;
            }
            for (feed, params) in asked {
                let answer = if feed == LOCAL_FEED {
                    Err("device-local values live in each client, not in wheeld".to_owned())
                } else {
                    // The subscription ends when dropped here: a render reads each feed once.
                    self.feed_subscribe(pane, &feed, &params).await.map(|(_, value, stale, _)| (value, stale))
                };
                if let Err(why) = &answer {
                    tracing::info!(%pane, %feed, %why, "render: feed not answered");
                }
                page.feeds.push((feed, params, answer));
            }
        }
        Ok(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_weight_a_page_names_draws_in_its_own_carried_face() {
        use gpui::PlatformTextSystem as _;
        let fonts = fonts().unwrap();
        let mut faces: Vec<gpui::FontId> = [200., 300., 400., 500., 600., 700., 800., 900.]
            .into_iter()
            .map(|weight| fonts.font_id(&gpui::Font { weight: gpui::FontWeight(weight), ..gpui::font(SYSTEM_FONT) }).unwrap())
            .collect();
        let italic = fonts.font_id(&gpui::Font { style: gpui::FontStyle::Italic, ..gpui::font(SYSTEM_FONT) }).unwrap();
        faces.push(italic);
        let count = faces.len();
        faces.sort_by_key(|id| id.0);
        faces.dedup();
        assert_eq!(faces.len(), count, "two weights fell back to one face");
    }

    #[test]
    fn a_profile_fills_in_what_was_not_given() {
        let phone = Spec::new(Profile::Phone, None, None, None).unwrap();
        assert_eq!(phone.device(), (1170, 2532));
        let wide = Spec::new(Profile::Desktop, Some(800.), None, Some(1.)).unwrap();
        assert_eq!(wide.device(), (800, 900));
        assert!(Spec::new(Profile::Custom, None, None, None).is_err(), "custom needs a size");
    }

    #[test]
    fn a_render_past_the_caps_is_refused_before_it_is_drawn() {
        assert!(Spec::new(Profile::Custom, Some(5000.), Some(100.), Some(2.)).unwrap_err().contains("side"));
        assert!(Spec::new(Profile::Custom, Some(4000.), Some(4000.), Some(2.)).unwrap_err().contains("pixels"));
        assert!(Spec::new(Profile::Desktop, None, None, Some(8.)).unwrap_err().contains("scale"));
        assert!(Spec::new(Profile::Desktop, Some(f32::NAN), None, None).is_err());
    }

    /// A page drawn on whatever adapter this machine has; a machine with none says so and passes.
    #[tokio::test]
    async fn a_page_draws_at_the_size_and_scale_asked() {
        let headless = Headless::from_env();
        let page = || Page {
            source: r#"return { view = function() return ui.Column{ ui.Text("Hello"), ui.Button{ child = ui.Text("Go") } } end }"#.into(),
            modules: Default::default(),
            chunk: "t.luau".into(),
            feeds: Vec::new(),
        };
        let spec = Spec::new(Profile::Custom, Some(200.), Some(100.), Some(1.5)).unwrap();
        let drawn = match headless.render(Subject::Page(page()), spec).await {
            Ok(drawn) => drawn,
            Err(e) if e.starts_with("no renderer:") => return eprintln!("skipped: {e}"),
            Err(e) => panic!("{e}"),
        };
        assert_eq!((drawn.width, drawn.height), (300, 150));
        assert!(drawn.png.starts_with(b"\x89PNG"));
        // The same thread and device draw the next one.
        let again = headless.render(Subject::Page(page()), Spec::new(Profile::Phone, None, None, Some(1.)).unwrap()).await.unwrap();
        assert_eq!((again.width, again.height), (390, 844));
    }

    /// A terminal, an agent's chat and a Files pane each draw through the clients' drawing at the
    /// size asked; a machine with no adapter says so and passes.
    #[tokio::test]
    async fn every_pane_kind_wheeld_holds_draws_at_the_size_asked() {
        let headless = Headless::from_env();
        let spec = || Spec::new(Profile::Custom, Some(320.), Some(240.), Some(1.)).unwrap();
        let term = Subject::Terminal(TermShot { replay: b"\x1b[1;32mhello\x1b[0m \xe6\x97\xa5\xe6\x9c\xac\r\n$ ".to_vec(), cols: 80, rows: 24, look: Default::default() });
        let chat = Subject::Agent(ChatShot { agent: "w1".into(), messages: Vec::new(), leaf: None, settings: Vec::new(), agents: Vec::new(), board: Default::default() });
        let files = Subject::Files(FilesShot { root: "/nowhere".into(), free: false, entries: Vec::new(), error: Some("no such folder".into()), file: None });
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.md"), "# Title\n\nSome *text* and `code`.\n").unwrap();
        std::fs::write(dir.path().join("a.rs"), "fn main() {}\n").unwrap();
        std::fs::write(dir.path().join("a.bin"), [0u8, 1, 2, 3]).unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let one = |path: &str| Subject::Files(FilesShot { root: root.clone(), free: false, entries: Vec::new(), error: None, file: Some(FileShot { path: path.into(), read: read_file(&root, path) }) });
        let subjects = [("terminal", term), ("agent", chat), ("files", files), ("markdown", one("a.md")), ("text", one("a.rs")), ("card", one("a.bin")), ("missing", one("gone.txt"))];
        for (name, subject) in subjects {
            let drawn = match headless.render(subject, spec()).await {
                Ok(drawn) => drawn,
                Err(e) if e.starts_with("no renderer:") => return eprintln!("skipped: {e}"),
                Err(e) => panic!("{name}: {e}"),
            };
            assert_eq!((drawn.width, drawn.height), (320, 240), "{name}");
            assert!(drawn.png.starts_with(b"\x89PNG"), "{name}");
        }
    }

    #[test]
    fn a_one_file_pane_reads_only_inside_its_folder() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join("in")).unwrap();
        std::fs::write(dir.path().join("in/a.txt"), "hi").unwrap();
        std::fs::write(dir.path().join("out.txt"), "secret").unwrap();
        let root = dir.path().join("in").to_string_lossy().into_owned();
        assert_eq!(read_file(&root, "a.txt").unwrap().body, b"hi");
        assert!(read_file(&root, "../out.txt").is_err());
    }

    #[test]
    fn a_kind_no_shared_crate_draws_says_why() {
        use wheel_proto::PaneKind;
        let extra = || Default::default();
        assert!(unrenderable(&PaneKind::Browser { url: "https://example.com".into(), extra: extra() }).unwrap().contains("web view"));
        assert!(unrenderable(&PaneKind::Files { root: "/".into(), file: Some("/a".into()), free: false, extra: extra() }).is_none());
        assert!(unrenderable(&PaneKind::Files { root: "/".into(), file: None, free: false, extra: extra() }).is_none());
    }

    #[test]
    fn a_feed_the_page_reads_is_asked_for_until_it_is_answered() {
        let source = r#"return { view = function(_, data)
            local v = data.feed("t.f", { n = 1 })
            if type(v) == "table" then data.feed("t.second", { of = v.msg }) end
            return ui.Text("x")
        end }"#;
        let mut page = Page { source: source.into(), modules: Default::default(), chunk: "t.luau".into(), feeds: Vec::new() };
        let asked = unanswered(&page).unwrap();
        assert_eq!(asked, vec![("t.f".to_owned(), serde_json::json!({"n": 1.0}))]);
        page.feeds.push(("t.f".into(), serde_json::json!({"n": 1}), Ok((Some(serde_json::json!({"msg": "hi"})), false))));
        // The first answer makes the page read a second feed, asked for in the next round.
        assert_eq!(unanswered(&page).unwrap(), vec![("t.second".to_owned(), serde_json::json!({"of": "hi"}))]);
        page.feeds.push(("t.second".into(), serde_json::json!({"of": "hi"}), Err("refused".into())));
        assert!(unanswered(&page).unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_page_that_fails_to_run_is_an_error_not_a_panic() {
        let headless = Headless::from_env();
        let page = Page { source: "error('broken page')".into(), modules: Default::default(), chunk: "bad.luau".into(), feeds: Vec::new() };
        let e = headless.render(Subject::Page(page), Spec::new(Profile::Desktop, None, None, Some(1.)).unwrap()).await.err().unwrap();
        assert!(e.contains("broken page") || e.starts_with("no renderer:"), "{e}");
    }
}
