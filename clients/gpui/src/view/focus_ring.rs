//! Where focus went, drawn (DESIGN.md Pane frame): when focus moves without a press in the pane
//! taking it (a link, a key, a request), a ring travels from the pane it left to the one it is on.
//! A press in a pane and a space switch call `focus_pane`; a move aimed at one pane calls `jump_to`.
use super::*;
use crate::motion;
use std::time::Instant;

/// The ring's border and how opaque it is.
const BORDER: f32 = 2.;
const ALPHA: u32 = 0xb3;
/// The focused pane's resting border.
const RESTING: f32 = 1.;
/// A watched pane's red frame.
pub(super) const WATCHED: f32 = 2.;

#[derive(Default)]
pub struct FocusRing {
    /// The focused pane and where the last frame drew it: where the next ring starts.
    at: Option<(String, Rect)>,
    /// The running ring: where it started, when, and the pane it goes to.
    run: Option<(Rect, Instant, String)>,
    /// Where this frame draws it, and how opaque.
    frame: Option<(Rect, f32)>,
    clock: Option<gpui::Task<()>>,
    /// Rings started, for `/state`.
    started: u64,
}

impl Client {
    /// Give `pane` the keyboard and show the person where it went.
    pub fn jump_to(&mut self, pane: &str) {
        let pane_id = pane.split_once('#').map_or(pane, |(host, _)| host);
        match self.ring.at.clone() {
            Some((from, rect)) if from != pane_id => {
                self.log(format!("focus ring: {from} to {pane_id}"));
                self.ring.run = Some((rect, Instant::now(), pane_id.to_owned()));
                self.ring.started += 1;
            }
            _ => self.ring.run = None,
        }
        self.focus_pane(pane);
    }
    /// Once per frame, before the native views are placed: where the ring draws now.
    pub(super) fn tick_ring(&mut self, layers: &[Layer], window: &mut Window, cx: &mut Context<Self>) {
        let focused = self.focus.current.as_deref();
        let drawn = layers.iter().flat_map(|l| &l.leaves).find(|p| Some(p.leaf.id.as_str()) == focused).map(|p| p.rect);
        self.ring.frame = None;
        if let Some((from, started, pane)) = &self.ring.run {
            let length = std::time::Duration::from_secs_f32(motion::RING * motion::slowdown(std::env::var("WHEEL_SLOW_ANIMATIONS").ok().as_deref()));
            let t = self.motion_hold.unwrap_or_else(|| started.elapsed().as_secs_f32() / length.as_secs_f32());
            // Focus moved on, or the pane is no longer drawn: the ring ends.
            match drawn.filter(|_| focused == Some(pane.as_str()) && t < 1.) {
                Some(to) => {
                    // Under Reduce Motion it only fades, where focus went.
                    let from = if self.reduce_motion { to } else { *from };
                    self.ring.frame = Some(motion::ring(from, to, t));
                }
                None => self.ring.run = None,
            }
        }
        if self.ring.run.is_some() {
            self.next_frame(window, cx, |client| &mut client.ring.clock);
        }
        // Kept while the focused pane is not drawn (its space just left), so the ring starts there.
        if let (Some(pane), Some(rect)) = (self.focus.current.clone(), drawn) {
            self.ring.at = Some((pane, rect));
        }
    }
    /// The parts of `pane`'s native view cut away so what GPUI draws under it shows: the ring as
    /// it passes, and the focused pane's resting border down its sides and along its bottom.
    pub(super) fn ring_cuts(&self, pane: &str, rect: Rect) -> Vec<Rect> {
        let mut cuts = vec![];
        if let Some((r, _)) = self.ring.frame {
            let (x, y, w, h, band) = (r.x, r.y, r.w, r.h, BORDER);
            cuts.extend([
                Rect { x, y, w, h: band },
                Rect { x, y: y + h - band, w, h: band },
                Rect { x, y, w: band, h },
                Rect { x: x + w - band, y, w: band, h },
            ]);
        }
        // A watched pane's red frame is cut for its full width, wider than the focused one's line.
        let line = if self.fed(pane) { WATCHED } else { RESTING };
        if self.focus.current.as_deref() == Some(pane) || self.fed(pane) {
            cuts.extend([
                Rect { x: rect.x, y: rect.y, w: line, h: rect.h },
                Rect { x: rect.x + rect.w - RESTING, y: rect.y, w: line, h: rect.h },
                Rect { x: rect.x, y: rect.y + rect.h - RESTING, w: rect.w, h: line },
            ]);
        }
        cuts
    }
    /// The ring over every pane.
    pub(super) fn ring_element(&self) -> Option<gpui::Div> {
        let (r, opacity) = self.ring.frame?;
        Some(div().absolute().left(px(r.x)).top(px(r.y)).w(px(r.w)).h(px(r.h)).opacity(opacity)
            .rounded(px(crate::racks::desktop::PANE_RADIUS)).border(px(BORDER)).border_color(rgba((crate::racks::ACCENT << 8) | ALPHA)))
    }
    /// What `/state` reports of the ring.
    pub(super) fn ring_json(&self) -> serde_json::Value {
        serde_json::json!({
            "started": self.ring.started,
            "frame": self.ring.frame.map(|(r, o)| serde_json::json!({"rect": [r.x, r.y, r.w, r.h], "opacity": o})),
        })
    }
}
