//! The header's Copy Pane Image (AppModel.copyPaneImage): the pane is drawn as `wheel pane shot`
//! draws it, the PNG goes on the clipboard, and a notice says which pane; a later copy replaces the
//! notice and restarts its 3 s. A browser or web pane's WKWebView draws its page. A pane with no
//! native view is the window's own drawing: its rectangle is cut from the window's last frame, and
//! a plugin page's embeds (web pages, maps, videos and video streams in native slots) are drawn over its cut.
use super::*;
use super::settings::now_ms;
use crate::toasts::{Level, Toast};
use wheel_gpui_core::native::EmbedPicture;

/// The notice's id, and how long it stays.
const NOTICE: &str = "pane-image";
const NOTICE_MS: u64 = 3000;
/// The bit that marks a render request as this client's own, so its answer never goes to wheeld
/// as the answer to a `render_pane` of the same number.
const OWN: u64 = 1 << 63;
/// How long a recording lasts at most, and the time one frame takes at best.
const RECORDING_LIMIT: std::time::Duration = std::time::Duration::from_secs(300);
const RECORDING_FRAME: std::time::Duration = std::time::Duration::from_millis(100);
/// The least a recording waits after a frame, so the main thread takes clicks and keys between frames.
const RECORDING_GAP: std::time::Duration = std::time::Duration::from_millis(30);

/// The wait after a frame that took `took`. Never zero: GPUI's zero timer is ready at once, and a plugin
/// or window-drawn frame awaits nothing else, so the loop would hold the main thread until the limit.
fn pause_after(took: std::time::Duration) -> std::time::Duration {
    RECORDING_FRAME.saturating_sub(took).max(RECORDING_GAP)
}

/// The colour of a filming pane's Record button: red breathing between bright and dim, one breath a second.
pub(super) fn recording_pulse() -> u32 {
    let breath = ((now_ms() % 1000) as f32 / 1000. * std::f32::consts::TAU).sin() * 0.5 + 0.5;
    let mix = |bright: u32, dim: u32| (dim as f32 + (bright as f32 - dim as f32) * breath).round() as u32;
    let (r, g, b) = (mix(0xFF, 0x80), mix(0x69, 0x38), mix(0x61, 0x34));
    r << 16 | g << 8 | b
}

/// Keep a movie under the temp folder, named for the pane and the minute it ended, and return its path.
fn write_movie(pane: &str, movie: &[u8]) -> Result<std::path::PathBuf, String> {
    let dir = std::env::temp_dir().join("wheel-recordings");
    std::fs::create_dir_all(&dir).map_err(|e| format!("the folder for movies could not be made ({e})"))?;
    let path = dir.join(format!("{pane}-{}.mp4", now_ms() / 1000));
    std::fs::write(&path, movie).map_err(|e| format!("the movie could not be saved ({e})"))?;
    Ok(path)
}
/// A render the debug window snapshot asked for: its id and the channel its PNG comes down.
pub type SnapshotRender = (u64, futures::channel::oneshot::Receiver<Result<Vec<u8>, String>>);

/// The renders asked for the clipboard, their answers, and when the notice goes.
#[derive(Default)]
pub struct PaneImages {
    next: u64,
    asked: HashMap<u64, String>,
    /// Panes the window draws itself, to be cut from the next frame.
    window_shots: Vec<String>,
    /// `render_pane` requests from wheeld for panes the window draws itself: the id and the pane.
    wheeld_shots: Vec<(u64, String)>,
    /// Plugin pages to cut from the next frame with their embeds drawn in: wheeld's render id, or
    /// None for the clipboard, and the pane.
    plugin_shots: Vec<(Option<u64>, String)>,
    /// Answers waiting for a render: the pane and its PNG or the reason it was refused.
    ready: Vec<(String, Result<Vec<u8>, String>)>,
    until: Option<u64>,
    /// Panes whose Record was pressed since the last render.
    record_toggles: Vec<String>,
    /// Panes being filmed, each with its movie.
    recordings: HashMap<String, wheel_movie::Movie>,
    /// Renders the debug window snapshot waits on, each answered down its channel.
    snapshots: HashMap<u64, futures::channel::oneshot::Sender<Result<Vec<u8>, String>>>,
    /// Scripts the debug server's `/web/eval` waits on: the result as JSON text, or the page's error.
    evals: HashMap<u64, futures::channel::oneshot::Sender<Result<String, String>>>,
}

/// Whether a native view's last placement leaves it showing on screen: not hidden under a card or
/// out of the window, and not faded out. No placement yet counts as showing (a card's page view).
fn shows_native(placement: Option<&Placement>) -> bool {
    placement.is_none_or(|(_, hidden, _, alpha)| !hidden && *alpha > 0.)
}

impl PaneImages {
    /// Answer wheeld's render `id` of `pane` with a cut of the window's next frame.
    pub fn render_for_wheeld(&mut self, id: u64, pane: &str) {
        self.wheeld_shots.push((id, pane.to_owned()));
    }
    /// Answer wheeld's render `id` (None: the clipboard's copy) of plugin pane `pane` with its page
    /// cut from the window's next frame, each embed's native view drawn in.
    pub fn render_plugin(&mut self, id: Option<u64>, pane: &str) {
        self.plugin_shots.push((id, pane.to_owned()));
    }
    /// Keep the answer to script `id` when it was asked here; false when it is wheeld's.
    pub fn answered_text(&mut self, id: u64, result: Result<String, String>) -> bool {
        let Some(waiter) = self.evals.remove(&id) else { return false };
        let _ = waiter.send(result);
        true
    }
    /// Keep the picture answering render `id` when it was asked here; false when it is wheeld's.
    pub fn answered_png(&mut self, id: u64, result: Result<Vec<u8>, String>) -> bool {
        if let Some(waiter) = self.snapshots.remove(&id) {
            let _ = waiter.send(result);
            return true;
        }
        let Some(pane) = self.asked.remove(&id) else { return false };
        self.ready.push((pane, result));
        true
    }
}

impl Client {
    /// For the debug window snapshot: the native status (where each native view is and what is
    /// cut from it), and per native pane either a render asked of it (its id, its PNG down the
    /// channel) or None when the window does not show it (hidden or faded out).
    pub fn render_native_for_snapshot(&mut self) -> (serde_json::Value, Vec<(String, Option<SnapshotRender>)>) {
        let status = self.native.status();
        // The artifact cards' page views in agent transcripts are pasted as the panes' are.
        let renders = self.native_panes.clone().into_iter().chain(self.card_views.keys().cloned()).map(|pane| {
            if !shows_native(self.placed.get(&pane)) {
                return (pane, None);
            }
            let (send, receive) = futures::channel::oneshot::channel();
            let id = OWN | self.pane_images.next;
            self.pane_images.next += 1;
            self.pane_images.snapshots.insert(id, send);
            if !self.native.render(id, &pane, false) {
                self.pane_images.answered_png(id, Err("its view holds no page".into()));
            }
            (pane, Some((id, receive)))
        }).collect();
        (status, renders)
    }
    /// Stop waiting for snapshot renders and scripts no view answered.
    pub fn forget_snapshot_renders(&mut self, ids: &[u64]) {
        for id in ids {
            self.pane_images.snapshots.remove(id);
            self.pane_images.evals.remove(id);
        }
    }
    /// Whether `pane`'s picture is the bridge's render of its native view: it has one and it is on
    /// screen. Otherwise the window's own drawing is what the person sees (a chat, a browser pane
    /// whose load failed under its card, a pane whose view is hidden) and its picture is cut from it.
    pub fn native_on_screen(&self, pane: &str) -> bool {
        self.native_panes.iter().any(|p| p == pane) && shows_native(self.placed.get(pane))
    }
    /// `wheel pane shot` of a pane the window may not draw itself: the bridge's render of its native
    /// view when it is on screen, else a cut of the window's next frame. False when this client does not show it.
    pub fn render_opened_for_wheeld(&mut self, id: u64, pane: &str) -> bool {
        if !self.opened.contains_key(pane) {
            return false;
        }
        if self.native_on_screen(pane) {
            return self.native.render(id, pane, false);
        }
        self.pane_images.render_for_wheeld(id, pane);
        true
    }
    /// Run `js` in web or browser pane `pane`'s page for the debug server: its id, and the channel
    /// its result (JSON text) or the page's error comes down.
    pub fn eval_for_debug(&mut self, pane: &str, js: &str) -> (u64, futures::channel::oneshot::Receiver<Result<String, String>>) {
        let (send, receive) = futures::channel::oneshot::channel();
        let id = OWN | self.pane_images.next;
        self.pane_images.next += 1;
        self.pane_images.evals.insert(id, send);
        self.native.inspect(id, pane, "eval", Some(js));
        (id, receive)
    }
    /// Draw `pane` and put its PNG on the clipboard once it is drawn.
    pub fn copy_pane_image(&mut self, pane: &str) {
        self.log(format!("pane {pane}: copy image asked"));
        if self.plugins.contains_key(pane) || self.files.has(pane) {
            self.pane_images.render_plugin(None, pane);
            return;
        }
        if !self.native_on_screen(pane) {
            // The window draws this pane itself (a chat, a terminal, a browser pane whose load failed or whose view is hidden).
            self.pane_images.window_shots.push(pane.to_owned());
            return;
        }
        let id = OWN | self.pane_images.next;
        self.pane_images.next += 1;
        self.pane_images.asked.insert(id, pane.to_owned());
        if !self.native.render(id, pane, false) {
            self.pane_images.answered_png(id, Err("its view holds no page".into()));
        }
    }
    /// Render `pane`'s native view (its whole page with `full`) for this client itself: its PNG comes
    /// down the channel, never to wheeld.
    pub(super) fn render_native_owned(&mut self, pane: &str, full: bool) -> futures::channel::oneshot::Receiver<Result<Vec<u8>, String>> {
        let (send, receive) = futures::channel::oneshot::channel();
        let id = OWN | self.pane_images.next;
        self.pane_images.next += 1;
        self.pane_images.snapshots.insert(id, send);
        if !self.native.render(id, pane, full) {
            self.pane_images.answered_png(id, Err("its view holds no page".into()));
        }
        receive
    }
    /// Answer wheeld's render `id` (`render_pane`, or an `inspect_pane` shot): the PNG's bytes over
    /// HTTP, or the refusal on the socket.
    pub(super) fn answer_render(&self, id: u64, result: Result<Vec<u8>, String>) {
        if self.link != Link::Up {
            return;
        }
        match result {
            Ok(png) => self.out.put_render(id, None, png),
            Err(message) => self.send(&ClientMsg::RenderRefused { id, message }),
        }
    }
    /// `pane`'s rectangle of the window's last frame as a PNG, in the frame's own pixels.
    pub(super) fn cut_pane(&self, pane: &str, window: &Window) -> Result<Vec<u8>, String> {
        encode(self.cut_pane_image(pane, window)?)
    }
    fn cut_pane_image(&self, pane: &str, window: &Window) -> Result<image::RgbaImage, String> {
        let rect = self.scene().0.into_iter().find(|p| p.leaf.id == pane).map(|p| p.rect).ok_or("the pane is not shown")?;
        Ok(self.cut_rect([rect.x, rect.y, rect.w, rect.h], window)?.0)
    }
    /// `rect` (window points) of the window's last frame, in the frame's own pixels, and how many of them a point is.
    pub(super) fn cut_rect(&self, rect: [f32; 4], window: &Window) -> Result<(image::RgbaImage, f32), String> {
        let frame = window.render_to_image().map_err(|e| format!("the window could not be drawn ({e})"))?;
        let scale = frame.width() as f32 / f32::from(window.viewport_size().width).max(1.);
        let (x, y) = ((rect[0] * scale).round().max(0.) as u32, (rect[1] * scale).round().max(0.) as u32);
        let (w, h) = (((rect[2] * scale).round() as u32).min(frame.width().saturating_sub(x)), ((rect[3] * scale).round() as u32).min(frame.height().saturating_sub(y)));
        Ok((image::imageops::crop_imm(&frame, x, y, w, h).to_image(), scale))
    }
    /// Plugin pane `pane`'s page from the window's last frame, as the `body` it recorded, with where
    /// it lies; a pane with no page (a Files pane) is its whole rectangle.
    fn cut_plugin(&self, pane: &str, window: &Window) -> Result<(image::RgbaImage, [f64; 4], f32), String> {
        let scene = || self.scene().0.into_iter().find(|p| p.leaf.id == pane).map(|p| (p.rect.x, p.rect.y, p.rect.w, p.rect.h));
        let (x, y, w, h) = self.control_bounds(pane, "body").or_else(scene).ok_or("the pane is not shown")?;
        let (cut, scale) = self.cut_rect([x, y, w, h], window)?;
        Ok((cut, [x, y, w, h].map(f64::from), scale))
    }
    /// Whether `pane` is being filmed.
    pub fn recording(&self, pane: &str) -> bool {
        self.pane_images.recordings.contains_key(pane)
    }
    /// The header's Record: start filming `pane`, or stop and copy the movie.
    pub fn toggle_recording(&mut self, pane: &str) {
        // On a fed pane the same button stops the watching, and films nothing.
        if self.fed(pane) {
            return self.end_feed(pane, "stopped at the pane");
        }
        self.pane_images.record_toggles.push(pane.to_owned());
    }
    /// Film `pane` until it is stopped: a frame about every 100 ms, from whatever draws it.
    fn start_recording(&mut self, pane: String, window: &mut Window, cx: &mut Context<Self>) {
        self.log(format!("pane {pane}: recording started"));
        self.pane_images.recordings.insert(pane.clone(), wheel_movie::Movie::new());
        cx.spawn_in(window, async move |this, cx| {
            let started = std::time::Instant::now();
            let mut failure = None;
            while this.update(cx, |this, _| this.recording(&pane)).unwrap_or(false) {
                if started.elapsed() >= RECORDING_LIMIT {
                    failure = Some(format!("it stopped at the {} minute limit", RECORDING_LIMIT.as_secs() / 60));
                    break;
                }
                let tick = std::time::Instant::now();
                let Some(frame) = frame_of(&this, &pane, cx).await else { return };
                let appended = this.update(cx, |this, _| {
                    let Some(movie) = this.pane_images.recordings.get(&pane) else { return Ok(()) };
                    let frame = frame?;
                    let (width, height) = (frame.width() as usize, frame.height() as usize);
                    movie.push_rgba(frame.into_raw(), width, height)
                });
                match appended {
                    Ok(Ok(())) => {}
                    Ok(Err(message)) => {
                        failure = Some(message);
                        break;
                    }
                    Err(_) => return,
                }
                cx.background_executor().timer(pause_after(tick.elapsed())).await;
            }
            // The loop ended because the pane was stopped (its sink is already taken) or failed.
            if let Some(message) = failure {
                this.update(cx, |this, cx| {
                    this.finish_recording(&pane, Some(message), cx);
                })
                .ok();
            }
        })
        .detach();
    }
    /// Stop filming `pane`: write the movie, put it on the clipboard as a file and say so. `problem`
    /// says why the recording ended on its own.
    fn finish_recording(&mut self, pane: &str, problem: Option<String>, cx: &mut Context<Self>) {
        let Some(movie) = self.pane_images.recordings.remove(pane) else { return };
        let finished = cx.background_executor().spawn(async move { movie.finish() });
        let pane = pane.to_owned();
        cx.spawn(async move |this, cx| {
            let film = finished.await;
            this.update(cx, |this, cx| {
                let toast = match film.and_then(|f| write_movie(&pane, &f.mp4).map(|path| (path, f.millis, f.frames))) {
                    Ok((path, millis, frames)) => {
                        this.log(format!("pane {pane}: recorded {millis} ms, {frames} frames to {}", path.display()));
                        let copied = crate::appkit::clipboard::set_file(&path);
                        let note = problem.map(|p| format!(" ({p})")).unwrap_or_default();
                        Toast::posted(NOTICE.into(), Level::Notice, format!("Recorded {pane} for {} s{} as {}{note}", millis / 1000, if copied { ", copied as a file" } else { "" }, path.display()), None)
                    }
                    Err(message) => Toast::posted(NOTICE.into(), Level::Error, format!("Could not record {pane}: {message}"), None),
                };
                this.post(toast);
                this.pane_images.until = Some(now_ms() + NOTICE_MS * 2);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
    /// Each render: put what was drawn on the clipboard with its notice, and take the notice
    /// down 3 s after the last copy.
    pub fn tick_pane_image(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in std::mem::take(&mut self.pane_images.record_toggles) {
            if self.recording(&pane) {
                self.finish_recording(&pane, None, cx);
            } else {
                self.start_recording(pane, window, cx);
            }
        }
        self.start_pane_shots(window, cx);
        self.post_pane_images(cx);
    }
    /// Whether a shot or a copy waits to be drawn.
    pub fn has_pane_shots(&self) -> bool {
        let p = &self.pane_images;
        !(p.window_shots.is_empty() && p.wheeld_shots.is_empty() && p.plugin_shots.is_empty())
    }
    /// Draw each waiting shot now and cut its pane from the drawing. Each draws the window itself, so
    /// it runs when it is asked, not on the window's next frame: macOS draws no frame for a window it
    /// does not show (covered, minimized, on another desktop), and a shot waiting for one never ends.
    pub fn start_pane_shots(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for pane in std::mem::take(&mut self.pane_images.window_shots) {
            // After this render, drawn the way the debug snapshot is, every terminal's text whole: a hidden
            // window has no display link to call a next-frame callback, and render_to_image needs a
            // current frame.
            cx.spawn_in(window, async move |this, cx| {
                cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok();
                this.update_in(cx, |this, window, cx| {
                    let result = this.cut_pane(&pane, window);
                    this.pane_images.ready.push((pane, result));
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        for (id, pane) in std::mem::take(&mut self.pane_images.wheeld_shots) {
            cx.spawn_in(window, async move |this, cx| {
                cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok();
                this.update_in(cx, |this, window, _| {
                    let result = this.cut_pane(&pane, window);
                    this.answer_render(id, result);
                })
                .ok();
            })
            .detach();
        }
        for (id, pane) in std::mem::take(&mut self.pane_images.plugin_shots) {
            cx.spawn_in(window, async move |this, cx| {
                let Some(result) = plugin_png(&this, &pane, cx).await else { return };
                this.update(cx, |this, cx| {
                    match id {
                        Some(id) => this.answer_render(id, result),
                        None => this.pane_images.ready.push((pane, result)),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
    }
    fn post_pane_images(&mut self, cx: &mut Context<Self>) {
        for (pane, result) in std::mem::take(&mut self.pane_images.ready) {
            let toast = match result {
                Ok(png) => {
                    self.log(format!("pane {pane}: image copied ({} bytes)", png.len()));
                    cx.write_to_clipboard(gpui::ClipboardItem { entries: vec![gpui::ClipboardEntry::Image(gpui::Image::from_bytes(gpui::ImageFormat::Png, png))] });
                    Toast::posted(NOTICE.into(), Level::Notice, format!("Copied {pane} as an image"), None)
                }
                Err(message) => Toast::posted(NOTICE.into(), Level::Error, format!("Could not copy {pane}: {message}"), None),
            };
            self.post(toast);
            self.pane_images.until = Some(now_ms() + NOTICE_MS);
        }
        // The Record button pulses while any pane films, so the window draws again every 120 ms.
        if !self.pane_images.recordings.is_empty() || self.any_fed() {
            self.redraw_in(120, cx);
        }
        if let Some(until) = self.pane_images.until {
            let now = now_ms();
            if now >= until {
                self.remove_toast(NOTICE);
                self.pane_images.until = None;
            } else {
                self.redraw_in(until - now, cx);
            }
        }
    }
}

/// Plugin pane `pane`'s page as a PNG, drawn now and cut from the window, each embed's native view
/// drawn in. None when the client is gone.
pub(super) async fn plugin_png(this: &gpui::WeakEntity<Client>, pane: &str, cx: &mut gpui::AsyncWindowContext) -> Option<Result<Vec<u8>, String>> {
    Some(plugin_image(this, pane, cx).await?.and_then(encode))
}

/// Plugin pane `pane`'s page as a bitmap, drawn now and cut from the window, each embed's native
/// view drawn in. None when the client is gone.
async fn plugin_image(this: &gpui::WeakEntity<Client>, pane: &str, cx: &mut gpui::AsyncWindowContext) -> Option<Result<image::RgbaImage, String>> {
    cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok();
    let cut = this.update_in(cx, |this, window, _| this.cut_plugin(pane, window)).ok()?;
    Some(match cut {
        Ok((page, at, scale)) => {
            let (send, receive) = futures::channel::oneshot::channel();
            this.update(cx, |this, _| this.native.embed_pictures(pane, Box::new(move |pictures| { let _ = send.send(pictures); }))).ok();
            let pictures = receive.await.unwrap_or_default();
            // Off the main thread: each picture is decoded or converted and resized here.
            Ok(cx.background_executor().spawn(async move { draw_embeds(page, at, scale, pictures) }).await)
        }
        Err(message) => Err(message),
    })
}

/// One frame of `pane` as it looks now, the way Copy Pane Image draws it. None when the client is gone.
async fn frame_of(this: &gpui::WeakEntity<Client>, pane: &str, cx: &mut gpui::AsyncWindowContext) -> Option<Result<image::RgbaImage, String>> {
    let (plugin, native) = this.update(cx, |this, _| (this.plugins.contains_key(pane) || this.files.has(pane), this.native_on_screen(pane))).ok()?;
    if plugin {
        return plugin_image(this, pane, cx).await;
    }
    if native {
        let png = this.update(cx, |this, _| this.render_native_owned(pane, false)).ok()?.await.unwrap_or_else(|_| Err("its view went away".into()));
        return Some(match png {
            Ok(png) => cx.background_executor().spawn(async move { image::load_from_memory(&png).map(|i| i.to_rgba8()).map_err(|e| format!("a frame could not be read ({e})")) }).await,
            Err(message) => Err(message),
        });
    }
    cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok();
    this.update_in(cx, |this, window, _| this.cut_pane_image(pane, window)).ok()
}

fn encode(image: image::RgbaImage) -> Result<Vec<u8>, String> {
    let mut png = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut png, image::ImageFormat::Png).map_err(|e| format!("the drawing could not be encoded as a PNG ({e})"))?;
    Ok(png.into_inner())
}

/// `page`, a cut of the window at `at` (window points, `scale` pixels a point), with each embed's
/// picture drawn over the parts of its slot not cut out: GPUI's frame has only empty slots there.
pub(super) fn draw_embeds(mut page: image::RgbaImage, at: [f64; 4], scale: f32, pictures: Vec<EmbedPicture>) -> image::RgbaImage {
    let s = f64::from(scale);
    for picture in pictures {
        let Some(pixels) = (picture.source)() else { continue };
        let Some(shot) = image::RgbaImage::from_raw(pixels.width, pixels.height, pixels.rgba) else { continue };
        let f = picture.frame;
        // As the layer shows it: the picture keeps its shape, fitted inside the slot or covering it.
        let (sx, sy) = (f[2] / f64::from(shot.width()), f[3] / f64::from(shot.height()));
        let k = if picture.cover { sx.max(sy) } else { sx.min(sy) };
        let (w, h) = (f64::from(shot.width()) * k, f64::from(shot.height()) * k);
        let (left, top) = (f[0] + (f[2] - w) / 2., f[1] + (f[3] - h) / 2.);
        let shot = image::imageops::resize(&shot, (w * s).round().max(1.) as u32, (h * s).round().max(1.) as u32, image::imageops::FilterType::Triangle);
        let r = picture.radius.min(f[2] / 2.).min(f[3] / 2.);
        for v in &picture.visible {
            // The part of this rect inside the page and the picture.
            let (x0, y0) = (v[0].max(at[0]).max(left), v[1].max(at[1]).max(top));
            let (x1, y1) = ((v[0] + v[2]).min(at[0] + at[2]).min(left + w), (v[1] + v[3]).min(at[1] + at[3]).min(top + h));
            let px = |n: f64| (n * s).round().max(0.) as u32;
            for y in px(y0 - at[1])..px(y1 - at[1]).min(page.height()) {
                for x in px(x0 - at[0])..px(x1 - at[0]).min(page.width()) {
                    // The pixel's centre in window points; outside a rounded corner's arc the slot shows nothing.
                    let (cx, cy) = (at[0] + (f64::from(x) + 0.5) / s, at[1] + (f64::from(y) + 0.5) / s);
                    let (dx, dy) = ((f[0] + r - cx).max(cx - (f[0] + f[2] - r)).max(0.), (f[1] + r - cy).max(cy - (f[1] + f[3] - r)).max(0.));
                    if dx * dx + dy * dy > r * r {
                        continue;
                    }
                    let (ix, iy) = (((cx - left) * s) as u32, ((cy - top) * s) as u32);
                    page.put_pixel(x, y, *shot.get_pixel(ix.min(shot.width() - 1), iy.min(shot.height() - 1)));
                }
            }
        }
    }
    page
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_recording_always_waits_between_frames() {
        let ms = std::time::Duration::from_millis;
        assert_eq!(pause_after(ms(20)), ms(80));
        assert_eq!(pause_after(ms(100)), RECORDING_GAP);
        assert_eq!(pause_after(ms(900)), RECORDING_GAP);
    }

    #[test]
    fn a_rounded_slot_cuts_the_picture_at_its_corners() {
        let red = image::RgbaImage::from_pixel(8, 8, image::Rgba([255, 0, 0, 255]));
        let picture = EmbedPicture { frame: [0., 0., 8., 8.], visible: vec![[0., 0., 8., 8.]], source: pixels(red), radius: 4., cover: false };
        let out = draw_embeds(image::RgbaImage::new(8, 8), [0., 0., 8., 8.], 1., vec![picture]);
        assert_eq!(out.get_pixel(0, 0).0[3], 0);
        assert_eq!(out.get_pixel(4, 4).0, [255, 0, 0, 255]);
    }

    fn pixels(image: image::RgbaImage) -> wheel_gpui_core::native::PictureSource {
        Box::new(move || Some(wheel_gpui_core::native::Pixels { width: image.width(), height: image.height(), rgba: image.into_raw() }))
    }

    #[test]
    fn a_view_hidden_under_a_card_or_faded_out_is_not_what_is_on_screen() {
        let placed = |hidden, alpha| ([0.; 4], hidden, vec![], alpha);
        assert!(shows_native(None));
        assert!(shows_native(Some(&placed(false, 1.))));
        assert!(!shows_native(Some(&placed(true, 1.))));
        assert!(!shows_native(Some(&placed(false, 0.))));
    }

    #[test]
    fn an_embed_draws_only_its_visible_part_inside_the_page() {
        // A 10x10 page at (100, 50), 2 pixels a point; an embed at (104, 46) 4x8, its top 4 points cut by the page's edge.
        let page = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        let red = image::RgbaImage::from_pixel(8, 16, image::Rgba([255, 0, 0, 255]));
        let picture = EmbedPicture { frame: [104., 46., 4., 8.], visible: vec![[104., 46., 4., 8.]], source: pixels(red), radius: 0., cover: false };
        let out = draw_embeds(page, [100., 50., 10., 10.], 2., vec![picture]);
        assert_eq!(out.get_pixel(8, 0)[0], 255, "the embed's part inside the page draws");
        assert_eq!(out.get_pixel(8, 7)[0], 255);
        assert_eq!(out.get_pixel(8, 8)[0], 0, "below the embed the page stays");
        assert_eq!(out.get_pixel(7, 0)[0], 0, "left of the embed the page stays");
        // A hole over the embed's lower half leaves the page there.
        let page = image::RgbaImage::from_pixel(20, 20, image::Rgba([0, 0, 0, 255]));
        let red = image::RgbaImage::from_pixel(8, 16, image::Rgba([255, 0, 0, 255]));
        let picture = EmbedPicture { frame: [104., 50., 4., 8.], visible: vec![[104., 50., 4., 4.]], source: pixels(red), radius: 0., cover: false };
        let out = draw_embeds(page, [100., 50., 10., 10.], 2., vec![picture]);
        assert_eq!((out.get_pixel(8, 7)[0], out.get_pixel(8, 8)[0]), (255, 0));
    }
}
