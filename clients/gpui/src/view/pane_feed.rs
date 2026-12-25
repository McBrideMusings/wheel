//! The panes this window feeds to a watcher (ADR-0083): one picture after another, sent to wheeld
//! over HTTP, while wheeld says someone watches.
use super::{Client, settings::now_ms};
use gpui::Context;
use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    time::{Duration, Instant},
};
use wheel_gpui_core::native::FeedFrame;
use wheel_proto::{ClientMsg, ServerMsg};

/// The shortest time from one picture to the next: at most 15 a second.
const INTERVAL: Duration = Duration::from_millis(66);
/// The wait after a picture is at least this many times the main-thread time it took, so a feed
/// holds the main thread at most a tenth of the time.
const REST: u32 = 9;
const QUALITY: u8 = 90;

#[derive(Default)]
pub(super) struct PaneFeeds {
    /// The feed of each fed pane.
    live: HashMap<String, u64>,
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

    /// Once a connection, tell a wheeld that knows feeds that this window can send them.
    pub(super) fn offer_feeds(&mut self, known: bool) {
        if known && !self.pane_feeds.offered && self.solo.is_none() {
            self.pane_feeds.offered = true;
            self.send(&ClientMsg::FeedOffer {});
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
            ServerMsg::FeedInput { id, req, events } => {
                let applied = match self.pane_of_feed(*id) {
                    Some(pane) => self.native.feed_input(&pane, events),
                    None => Err("the pane is not being fed".into()),
                };
                self.send(&ClientMsg::FeedInputDone { id: *id, req: *req, error: applied.err() });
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
            self.native.feed_end(pane);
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
        self.send(&ClientMsg::FeedEnded { id, message: why.into() });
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

    /// Start the feeds wheeld asked for.
    pub(crate) fn run_pane_feeds(&mut self, cx: &mut Context<Self>) {
        for (id, pane) in std::mem::take(&mut self.pane_feeds.starts) {
            if let Err(message) = self.begin_feed(&pane) {
                self.send(&ClientMsg::FeedEnded { id, message });
                continue;
            }
            self.log(format!("pane {pane}: feed started"));
            self.pane_feeds.live.insert(pane.clone(), id);
            self.send_pictures(id, pane, cx);
        }
    }

    fn begin_feed(&mut self, pane: &str) -> Result<(), String> {
        if self.parked {
            return Err("not shown".into());
        }
        self.open_waiting_view(pane);
        match self.opened.get(pane).map(String::as_str) {
            Some("browser" | "web") => self.native.feed_begin(pane),
            Some(kind) => Err(format!("only browser and web panes can be fed, and this is a {kind} pane")),
            None => Err("not shown".into()),
        }
    }

    fn send_pictures(&mut self, id: u64, pane: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut last = None;
            loop {
                let started = Instant::now();
                let (send, receive) = futures::channel::oneshot::channel();
                let asked = this.update(cx, |this, _| {
                    let live = this.pane_feeds.live.get(&pane) == Some(&id);
                    if live {
                        this.native.feed_frame(&pane, Box::new(move |frame| { let _ = send.send(frame); }));
                    }
                    live
                });
                if !asked.unwrap_or(false) {
                    return;
                }
                let frame = match receive.await.unwrap_or_else(|_| Err("the page returned no picture".into())) {
                    Ok(frame) => frame,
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
    fn a_slow_picture_waits_nine_times_what_it_cost() {
        let ms = Duration::from_millis;
        assert_eq!(rest(ms(20), ms(2)), ms(46));
        assert_eq!(rest(ms(20), ms(30)), ms(270));
    }
}
