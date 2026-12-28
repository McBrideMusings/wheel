//! The panes this window feeds to a watcher (ADR-0083): one picture after another, sent to wheeld
//! over HTTP, while wheeld says someone watches. A browser or web pane's pictures are its page's
//! own; any other pane's, and the whole window's, are cut from a drawing of the window.
use super::{Client, pane_image::draw_embeds, recorded, settings::now_ms};
use gpui::{AsyncWindowContext, Context, InteractiveElement as _, IntoElement as _, ParentElement as _, StatefulInteractiveElement as _, Styled as _, WeakEntity, Window, div, px, rgb};
use std::{
    collections::{HashMap, HashSet},
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use wheel_gpui_core::{layout::Rect, native::FeedFrame};
use wheel_proto::{ClientMsg, ServerMsg};

/// The shortest time from one picture to the next: at most 15 a second.
const INTERVAL: Duration = Duration::from_millis(66);
/// The wait after a picture is at least this many times the main-thread time it took, so a feed
/// holds the main thread at most a tenth of the time.
const REST: u32 = 9;
const QUALITY: u8 = 90;
/// The target that is the whole window rather than one pane.
pub(super) const APP: &str = "app";
const STOP_W: f32 = 140.;
const STOP_H: f32 = 28.;
/// The red frame round a watched window.
pub(super) const FRAME: f32 = 3.;

#[derive(Default)]
pub(super) struct PaneFeeds {
    /// The feed of each fed pane.
    live: HashMap<String, u64>,
    /// The fed panes whose pictures are cut from the window: they are watched only.
    drawn: HashSet<String>,
    /// Feeds asked for, started where the window has a context.
    starts: Vec<(u64, String)>,
    /// This connection was told the window can send feeds.
    offered: bool,
}

impl Client {
    /// Whether a watcher is being sent pictures of `pane`.
    pub fn fed(&self, pane: &str) -> bool {
        self.pane_feeds.live.contains_key(pane)
    }

    pub(super) fn any_fed(&self) -> bool {
        !self.pane_feeds.live.is_empty()
    }

    /// Where the button that stops the watching of the whole window lies: at the grid's lower
    /// right, clear of the strip under it, and cut out of the native views it covers.
    pub(super) fn window_feed_stop_rect(&self) -> Option<(Rect, f64)> {
        let (w, h) = self.win.viewport;
        self.fed(APP).then(|| (Rect { x: w - STOP_W - 16., y: h - crate::view::BOTTOM - STOP_H - 8., w: STOP_W, h: STOP_H }, f64::from(STOP_H / 2.)))
    }

    /// The watched window's frame, side by side, cut out of the native views that reach an edge.
    pub(super) fn window_feed_frame_rects(&self) -> impl Iterator<Item = (Rect, f64)> {
        let (w, h) = self.win.viewport;
        let sides = [(0., 0., w, FRAME), (0., h - FRAME, w, FRAME), (0., 0., FRAME, h), (w - FRAME, 0., FRAME, h)];
        self.fed(APP).then_some(sides).into_iter().flatten().map(|(x, y, w, h)| (Rect { x, y, w, h }, 0.))
    }

    /// While the whole window is watched: the button that stops it.
    pub(super) fn window_feed_stop(&self, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (at, _) = self.window_feed_stop_rect()?;
        Some(div().id("stop-window-feed").absolute().left(px(at.x)).top(px(at.y)).w(px(at.w)).h(px(at.h)).occlude()
            .flex().items_center().justify_center().rounded(px(STOP_H / 2.)).cursor_pointer()
            .bg(rgb(crate::racks::SURFACE_RAISED)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE)).text_sm().text_color(rgb(crate::racks::TEXT_PRIMARY))
            .child("Stop Watching")
            .child(recorded(APP, "stop-feed", &self.controls))
            .on_click(cx.listener(|this, _, _, cx| {
                this.end_feed(APP, "stopped at the window");
                cx.notify();
            }))
            .into_any_element())
    }

    /// Once a connection, tell a wheeld that knows feeds that this window can send them.
    pub(super) fn offer_feeds(&mut self, known: bool) {
        if known && !self.pane_feeds.offered && self.solo.is_none() {
            self.pane_feeds.offered = true;
            self.send(&ClientMsg::FeedOffer {});
        }
    }

    /// Say `message` about a feed. A pane drawn alone is fed on behalf of the subscription wheeld
    /// asked, which is the one it hears.
    pub(super) fn send_feed(&mut self, message: &ClientMsg) {
        match self.solo.as_ref().and_then(|s| s.feed_out.as_ref()) {
            Some(out) => {
                if let ClientMsg::FeedEnded { id, .. } = message {
                    super::alone::forget_feed(self.endpoint.server(), *id);
                }
                let _ = out.send(crate::daemon::frame(message));
            }
            None => self.send(message),
        }
    }

    pub(super) fn on_feed_message(&mut self, message: &ServerMsg) -> bool {
        match message {
            ServerMsg::FeedStart { id, pane } => self.pane_feeds.starts.push((*id, pane.clone())),
            ServerMsg::FeedStop { id } => {
                if let Some(pane) = self.pane_of_feed(*id) {
                    self.forget_feed(&pane);
                }
            }
            ServerMsg::FeedInput { id, input, events } => {
                let applied = match self.pane_of_feed(*id) {
                    Some(pane) if self.pane_feeds.drawn.contains(&pane) => Err("this feed can only be watched".into()),
                    Some(pane) => self.native.feed_input(&pane, events),
                    None => Err("the pane is not being fed".into()),
                };
                self.send_feed(&ClientMsg::FeedInputDone { id: *id, input: *input, error: applied.err() });
            }
            _ => return false,
        }
        true
    }

    fn pane_of_feed(&self, id: u64) -> Option<String> {
        self.pane_feeds.live.iter().find(|(_, live)| **live == id).map(|(pane, _)| pane.clone())
    }

    fn forget_feed(&mut self, pane: &str) {
        if self.pane_feeds.live.remove(pane).is_some() {
            if !self.pane_feeds.drawn.remove(pane) {
                self.native.feed_end(pane);
            }
            self.log(format!("pane {pane}: feed ended"));
        }
    }

    /// End feed `id`, unless another feed of `pane` has taken its place.
    fn end_own_feed(&mut self, id: u64, pane: &str, why: &str) {
        if self.pane_feeds.live.get(pane) == Some(&id) {
            self.end_feed(pane, why);
        }
    }

    /// End the feed of `pane` from this side, telling wheeld why.
    pub(super) fn end_feed(&mut self, pane: &str, why: &str) {
        let Some(id) = self.pane_feeds.live.get(pane).copied() else { return };
        self.forget_feed(pane);
        self.send_feed(&ClientMsg::FeedEnded { id, message: why.into() });
    }

    pub(super) fn end_feeds(&mut self, why: &str) {
        for pane in self.pane_feeds.live.keys().cloned().collect::<Vec<_>>() {
            self.end_feed(&pane, why);
        }
    }

    /// The connection is gone, and every feed with it.
    pub(super) fn drop_feeds(&mut self) {
        self.pane_feeds.offered = false;
        self.pane_feeds.starts.clear();
        for pane in self.pane_feeds.live.keys().cloned().collect::<Vec<_>>() {
            self.forget_feed(&pane);
        }
    }

    pub(crate) fn has_feed_starts(&self) -> bool {
        !self.pane_feeds.starts.is_empty()
    }

    /// Start the feeds wheeld asked for.
    pub(crate) fn run_pane_feeds(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (id, pane) in std::mem::take(&mut self.pane_feeds.starts) {
            let drawn = match self.begin_feed(&pane) {
                Ok(drawn) => drawn,
                Err(message) => {
                    self.send_feed(&ClientMsg::FeedEnded { id, message });
                    continue;
                }
            };
            self.log(format!("pane {pane}: feed started"));
            self.pane_feeds.live.insert(pane.clone(), id);
            if drawn {
                self.pane_feeds.drawn.insert(pane.clone());
            }
            self.send_pictures(id, pane, window, cx);
        }
    }

    /// Whether the feed of `pane` is cut from the window's drawing.
    fn begin_feed(&mut self, pane: &str) -> Result<bool, String> {
        // A parked client draws no window, but a page it holds is pictured where it is.
        let held = matches!(self.opened.get(pane).map(String::as_str), Some("browser" | "web"));
        if self.parked && !held {
            return Err("not shown".into());
        }
        if pane == APP {
            return Ok(true);
        }
        self.open_waiting_view(pane);
        if matches!(self.opened.get(pane).map(String::as_str), Some("browser" | "web")) {
            return self.native.feed_begin(pane).map(|()| false);
        }
        if !self.scene().0.iter().any(|p| p.leaf.id == pane) {
            return Err("not shown".into());
        }
        Ok(true)
    }

    fn send_pictures(&mut self, id: u64, pane: String, window: &mut Window, cx: &mut Context<Self>) {
        let drawn = self.pane_feeds.drawn.contains(&pane);
        cx.spawn_in(window, async move |this, cx| {
            let mut last = None;
            loop {
                let started = Instant::now();
                if !this.update(cx, |this, _| this.pane_feeds.live.get(&pane) == Some(&id)).unwrap_or(false) {
                    return;
                }
                let frame = if drawn {
                    let Some(frame) = drawn_frame(&this, &pane, cx).await else { return };
                    frame
                } else {
                    let (send, receive) = futures::channel::oneshot::channel();
                    if this.update(cx, |this, _| this.native.feed_frame(&pane, Box::new(move |frame| { let _ = send.send(frame); }))).is_err() {
                        return;
                    }
                    receive.await.unwrap_or_else(|_| Err("the page returned no picture".into())).map(Some)
                };
                let frame = match frame {
                    Ok(Some(frame)) => frame,
                    // Off screen: the pictures wait until it is shown again.
                    Ok(None) => {
                        cx.background_executor().timer(INTERVAL).await;
                        continue;
                    }
                    Err(why) => {
                        let _ = this.update(cx, |this, _| this.end_own_feed(id, &pane, &why));
                        return;
                    }
                };
                let cost = frame.cost;
                let time = now_ms();
                // Off the main thread: a full page is several megabytes to hash and encode.
                let picture = cx.background_executor().spawn(async move { picture(frame, time, last) }).await;
                match picture {
                    Ok(Some((hash, query, jpeg))) => {
                        last = Some(hash);
                        let Ok(put) = this.update(cx, |this, _| this.out.put_feed_picture(id, query, jpeg)) else { return };
                        // wheeld says the feed is over, or could not be reached: `FeedStop` or the
                        // lost connection ends it here too.
                        if put.await != Ok(true) {
                            let _ = this.update(cx, |this, _| this.end_own_feed(id, &pane, "a picture did not reach wheeld"));
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(why) => {
                        let _ = this.update(cx, |this, _| this.end_own_feed(id, &pane, &why));
                        return;
                    }
                }
                cx.background_executor().timer(rest(started.elapsed(), cost)).await;
            }
        })
        .detach();
    }
}

/// A picture of a pane, or of the whole window, cut from a drawing of the window made now, with
/// the native views GPUI's frame leaves empty drawn in. None when the client is gone; Ok(None)
/// while the pane is not on screen. The pointer is labelled while the window is active and the
/// pointer is inside the picture; no keys or buttons are.
async fn drawn_frame(this: &WeakEntity<Client>, target: &str, cx: &mut AsyncWindowContext) -> Option<Result<Option<FeedFrame>, String>> {
    let shown = this.update(cx, |this, _| {
        let panes: Vec<String> = this.scene().0.into_iter().map(|p| p.leaf.id).filter(|id| target == APP || id == target).collect();
        (target == APP || !panes.is_empty()).then_some(panes)
    }).ok()?;
    let Some(panes) = shown else { return Some(Ok(None)) };
    let started = Instant::now();
    cx.update(|window, cx| wheel_views::terminal::draw_whole(window, cx)).ok()?;
    let cut = this.update_in(cx, |this, window, _| {
        let rect = if target == APP {
            let size = window.viewport_size();
            [0., 0., f32::from(size.width), f32::from(size.height)]
        } else {
            let rect = this.scene().0.into_iter().find(|p| p.leaf.id == target).map(|p| p.rect).ok_or("the pane is not shown")?;
            [rect.x, rect.y, rect.w, rect.h]
        };
        let (frame, scale) = this.cut_rect(rect, window)?;
        let mouse = window.mouse_position();
        let (x, y) = (f32::from(mouse.x) - rect[0], f32::from(mouse.y) - rect[1]);
        let inside = window.is_window_active() && x >= 0. && y >= 0. && x < rect[2] && y < rect[3];
        Ok::<_, String>((frame, rect.map(f64::from), scale, inside.then(|| ((x * scale) as _, (y * scale) as _))))
    }).ok()?;
    let cost = started.elapsed();
    let (mut frame, at, scale, pointer) = match cut {
        Ok(cut) => cut,
        Err(why) => return Some(Err(why)),
    };
    for pane in panes {
        let (send, receive) = futures::channel::oneshot::channel();
        let page = this.update(cx, |this, _| {
            this.native.embed_pictures(&pane, Box::new(move |pictures| { let _ = send.send(pictures); }));
            // A single fed pane holds no page of its own: those are fed from the page itself.
            let placed = this.native_on_screen(&pane).then(|| this.placed.get(&pane)).flatten().map(|(rect, _, holes, _)| (*rect, holes.clone()));
            placed.map(|(rect, holes)| {
                let holes: Vec<_> = holes.iter().copied().zip(this.hole_radii(&holes)).collect();
                (rect, holes, this.render_native_owned(&pane, false))
            })
        }).ok()?;
        let pictures = receive.await.unwrap_or_default();
        let page = match page {
            Some((rect, holes, png)) => png.await.ok().and_then(Result::ok).map(|png| (rect, holes, png)),
            None => None,
        };
        if pictures.is_empty() && page.is_none() {
            continue;
        }
        // Off the main thread: each picture is decoded or converted and resized here.
        frame = cx.background_executor().spawn(async move {
            if let Some((rect, holes, png)) = page
                && let Ok(shot) = image::load_from_memory(&png)
            {
                draw_page(&mut frame, &shot.to_rgba8(), rect, &holes, at, f64::from(scale));
            }
            draw_embeds(frame, at, scale, pictures)
        }).await;
    }
    let (width, height) = (frame.width(), frame.height());
    let mut bgra = frame.into_raw();
    bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
    Some(Ok(Some(FeedFrame { bgra, width: width as _, height: height as _, pointer, buttons: vec![], keys: vec![], cost })))
}

/// `shot`, a page's own picture, over `frame` (the window at `at`, `scale` pixels a point) where
/// the page lies (`rect`), except in the `holes` the window draws over it, each with its corner
/// radius. All in window points.
fn draw_page(frame: &mut image::RgbaImage, shot: &image::RgbaImage, rect: [f64; 4], holes: &[([f64; 4], f64)], at: [f64; 4], scale: f64) {
    let (w, h) = ((rect[2] * scale).round() as u32, (rect[3] * scale).round() as u32);
    if w == 0 || h == 0 {
        return;
    }
    let shot = image::imageops::resize(shot, w, h, image::imageops::FilterType::Triangle);
    let (left, top) = (((rect[0] - at[0]) * scale).round() as i64, ((rect[1] - at[1]) * scale).round() as i64);
    for (x, y, pixel) in shot.enumerate_pixels() {
        let (fx, fy) = (left + i64::from(x), top + i64::from(y));
        if fx < 0 || fy < 0 || fx >= i64::from(frame.width()) || fy >= i64::from(frame.height()) {
            continue;
        }
        let (px, py) = (at[0] + (fx as f64 + 0.5) / scale, at[1] + (fy as f64 + 0.5) / scale);
        if holes.iter().any(|(hole, radius)| in_hole(*hole, *radius, px, py)) {
            continue;
        }
        frame.put_pixel(fx as u32, fy as u32, *pixel);
    }
}

/// Whether (`x`, `y`) is inside the rounded rect `hole`.
fn in_hole(hole: [f64; 4], radius: f64, x: f64, y: f64) -> bool {
    let [left, top, w, h] = hole;
    if x < left || y < top || x >= left + w || y >= top + h {
        return false;
    }
    let r = radius.min(w / 2.).min(h / 2.);
    let (dx, dy) = ((left + r - x).max(x - (left + w - r)).max(0.), (top + r - y).max(y - (top + h - r)).max(0.));
    dx * dx + dy * dy <= r * r
}

fn rest(taken: Duration, cost: Duration) -> Duration {
    INTERVAL.saturating_sub(taken).max(cost * REST)
}

/// The picture's labels as the query of its upload, and its JPEG; None when it and its labels are
/// the ones last sent.
fn picture(frame: FeedFrame, time: u64, last: Option<u64>) -> Result<Option<(u64, String, Vec<u8>)>, String> {
    let mut hasher = DefaultHasher::new();
    (&frame.bgra, frame.width, frame.pointer, &frame.buttons, &frame.keys).hash(&mut hasher);
    let hash = hasher.finish();
    if last == Some(hash) {
        return Ok(None);
    }
    let pointer = frame.pointer.map(|(x, y)| format!("{x},{y}")).unwrap_or_default();
    let query = format!("time={time}&pointer={}&buttons={}&keys={}", escape(&pointer), escape(&frame.buttons.join(",")), escape(&frame.keys.join(",")));
    let rgb: Vec<u8> = frame.bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0]]).collect();
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, QUALITY)
        .encode(&rgb, frame.width as u32, frame.height as u32, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("a picture could not be encoded ({e})"))?;
    Ok(Some((hash, query, jpeg)))
}

fn escape(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b",-._".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(keys: &[&str]) -> FeedFrame {
        FeedFrame { bgra: vec![0, 0, 255, 255], width: 1, height: 1, pointer: Some((0, 0)), buttons: vec!["left"], keys: keys.iter().map(|k| (*k).to_owned()).collect(), cost: Duration::ZERO }
    }

    #[test]
    fn a_picture_is_sent_again_only_when_it_or_its_labels_change() {
        let (hash, query, jpeg) = picture(frame(&["a", "&"]), 7, None).unwrap().unwrap();
        assert_eq!(query, "time=7&pointer=0,0&buttons=left&keys=a,%26");
        assert!(jpeg.starts_with(&[0xff, 0xd8]));
        assert!(picture(frame(&["a", "&"]), 8, Some(hash)).unwrap().is_none());
        assert!(picture(frame(&[]), 9, Some(hash)).unwrap().is_some());
    }

    #[test]
    fn a_page_is_drawn_where_it_lies_and_not_over_what_covers_it() {
        let mut frame = image::RgbaImage::from_pixel(4, 2, image::Rgba([0, 0, 0, 255]));
        let shot = image::RgbaImage::from_pixel(2, 2, image::Rgba([9, 9, 9, 255]));
        draw_page(&mut frame, &shot, [11., 20., 2., 2.], &[([12., 20., 1., 1.], 0.)], [10., 20., 4., 2.], 1.);
        let lit: Vec<(u32, u32)> = frame.enumerate_pixels().filter(|(_, _, p)| p.0[0] == 9).map(|(x, y, _)| (x, y)).collect();
        assert_eq!(lit, [(1, 0), (1, 1), (2, 1)]);
        // A rounded hole leaves the page showing in its corners.
        assert!(in_hole([0., 0., 10., 10.], 5., 5., 5.) && !in_hole([0., 0., 10., 10.], 5., 0.5, 0.5));
    }

    #[test]
    fn a_slow_picture_waits_nine_times_what_it_cost() {
        let ms = Duration::from_millis;
        assert_eq!(rest(ms(20), ms(2)), ms(46));
        assert_eq!(rest(ms(20), ms(30)), ms(270));
    }
}
