//! Where focus went, drawn (DESIGN.md Pane frame): when focus moves without a press in the pane
//! taking it (a link, a key, a request), a ring travels from the pane it left to the one it is on.
//! A press in a pane and a space switch call `focus_pane`; a move aimed at one pane calls `jump_to`.
//! The pane focus arrives on, however it got it, has an accent border that fades to white.
use super::*;
use crate::motion;
use std::time::Instant;

/// The ring's border and how opaque it is.
const BORDER: f32 = 2.;
const ALPHA: u32 = 0xb3;
/// A pane's resting border.
const RESTING: f32 = 1.;
/// A watched pane's red frame.
pub(super) const WATCHED: f32 = 2.;
/// The height of a row cut from a rounded corner: one pixel of a 2x screen.
const ROW: f32 = 0.5;

#[derive(Default)]
pub struct FocusRing {
    /// The focused pane and where the last frame drew it: where the next ring starts.
    at: Option<(String, Rect)>,
    /// The running ring: where it started, when, and the pane it goes to.
    run: Option<(Rect, Instant, String)>,
    /// Where this frame draws it, and how opaque.
    frame: Option<(Rect, f32)>,
    /// The pane that held the focus last.
    focused: Option<String>,
    /// The running border flash: when focus arrived.
    flash: Option<Instant>,
    /// How much of the accent the focused border shows this frame.
    accent: f32,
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
        // A frame with no focus keeps the last one, so the focus that follows still arrives.
        if self.focus.current.is_some() && self.ring.focused != self.focus.current {
            // The window's first focus is not an arrival.
            self.ring.flash = self.ring.focused.is_some().then(Instant::now);
            self.ring.focused = self.focus.current.clone();
        }
        let slowdown = motion::slowdown(std::env::var("WHEEL_SLOW_ANIMATIONS").ok().as_deref());
        self.ring.accent = 0.;
        if let Some(started) = self.ring.flash {
            let t = self.motion_hold.unwrap_or_else(|| started.elapsed().as_secs_f32() / (motion::FLASH * slowdown));
            self.ring.accent = motion::flash(t);
            if t >= 1. {
                self.ring.flash = None;
            }
        }
        let focused = self.focus.current.as_deref();
        let drawn = layers.iter().flat_map(|l| &l.leaves).find(|p| Some(p.leaf.id.as_str()) == focused).map(|p| p.rect);
        self.ring.frame = None;
        if let Some((from, started, pane)) = &self.ring.run {
            let length = std::time::Duration::from_secs_f32(motion::RING * slowdown);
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
        if self.ring.run.is_some() || self.ring.flash.is_some() {
            self.next_frame(window, cx, |client| &mut client.ring.clock);
        }
        // Kept while the focused pane is not drawn (its space just left), so the ring starts there.
        if let (Some(pane), Some(rect)) = (self.focus.current.clone(), drawn) {
            self.ring.at = Some((pane, rect));
        }
    }
    /// The bands cut from native views so the passing ring shows.
    pub(super) fn ring_cuts(&self) -> Vec<Rect> {
        let Some((r, _)) = self.ring.frame else { return vec![] };
        let (x, y, w, h, band) = (r.x, r.y, r.w, r.h, BORDER);
        vec![Rect { x, y, w, h: band }, Rect { x, y: y + h - band, w, h: band }, Rect { x, y, w: band, h }, Rect { x: x + w - band, y, w: band, h }]
    }
    /// The parts of `pane`'s native view cut away so its frame shows.
    pub(super) fn frame_cuts(&self, pane: &str, rect: Rect) -> Vec<Rect> {
        // A watched pane's red frame is wider than the others' line.
        border_cuts(rect, if self.fed(pane) { WATCHED } else { RESTING })
    }
    /// The focused pane's border colour: the accent as focus arrives, then white.
    pub(super) fn focus_colour(&self) -> u32 {
        motion::mix(crate::racks::TEXT_PRIMARY, crate::racks::ACCENT, self.ring.accent)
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
            "border": format!("#{:06x}", self.focus_colour()),
            "frame": self.ring.frame.map(|(r, o)| serde_json::json!({"rect": [r.x, r.y, r.w, r.h], "opacity": o})),
        })
    }
}

/// A border `line` wide down the sides of `rect` and along its bottom, and, row by row, what lies
/// outside its two rounded bottom corners.
fn border_cuts(rect: Rect, line: f32) -> Vec<Rect> {
    let (left, right, bottom) = (rect.x + line, rect.x + rect.w - line, rect.y + rect.h - line);
    let mut cuts = vec![
        Rect { x: rect.x, y: rect.y, w: line, h: rect.h },
        Rect { x: right, y: rect.y, w: line, h: rect.h },
        Rect { x: rect.x, y: bottom, w: rect.w, h: line },
    ];
    let radius = crate::racks::desktop::PANE_RADIUS - line;
    for row in 0..(radius / ROW) as usize {
        let down = (row as f32 + 0.5) * ROW;
        let inset = radius - (radius * radius - down * down).sqrt();
        let y = bottom - radius + row as f32 * ROW;
        cuts.extend([Rect { x: left, y, w: inset, h: ROW }, Rect { x: right - inset, y, w: inset, h: ROW }]);
    }
    cuts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_native_view_is_cut_to_the_panes_rounded_border() {
        let cuts = border_cuts(Rect { x: 0., y: 0., w: 100., h: 100. }, 1.);
        let cut = |x: f32, y: f32| cuts.iter().any(|c| x >= c.x && x < c.x + c.w && y >= c.y && y < c.y + c.h);
        // The sides, the bottom and both corners' outsides go; the middle and the corners' insides stay.
        assert!(cut(0.5, 50.) && cut(99.5, 50.) && cut(50., 99.5));
        assert!(cut(1.5, 98.5) && cut(98.5, 98.5));
        assert!(!cut(1.5, 50.) && !cut(50., 98.5) && !cut(4., 96.) && !cut(96., 96.));
    }
}
