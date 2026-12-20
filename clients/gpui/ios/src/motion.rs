//! What moves on the phone. The app's state changes at once; each render compares it with what the
//! last one drew (`Phone::follow`), and what changed goes to its new place over a fraction of a
//! second: a sheet rises and falls, a screen or a sheet's page pushes the last one aside, the
//! overview and pairing fade, a space's pages slide, and a row's contents grow and shrink in place.
//! Reduce Motion puts everything there at once. `WHEEL_SLOW_ANIMATIONS=<n>` makes it `n` times slower.
use crate::app::{Phone, Route};
use crate::overview::Overview;
use crate::sheet::Sheet;
use gpui::Entity;
use std::{collections::HashMap, time::Instant};
use wheel_gpui_core::motion::{Glide, slowdown};

/// Lengths in seconds.
const RISE: f32 = 0.4;
const PUSH: f32 = 0.35;
const FADE: f32 = 0.22;
const PAGE: f32 = 0.3;
const FOLD: f32 = 0.25;
/// The most the clock moves between two frames: a frame that took long to draw holds the motion up
/// and skips none of it.
const FRAME: f64 = 1. / 24.;

unsafe extern "C" {
    fn UIAccessibilityIsReduceMotionEnabled() -> bool;
}

/// Which screen shows, under any sheet.
#[derive(Clone, PartialEq)]
pub struct Place {
    pub route: Route,
    pub overview: Option<Overview>,
    pub panes_open: bool,
    pub tray_open: Option<String>,
    pub pair: Option<Entity<crate::pair::PairScreen>>,
}

/// How one screen takes another's place.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Move {
    /// The new one comes from the right (or, going back, from the left) and pushes the old one out.
    Push { forward: bool },
    /// The new one fades in over the old one, or the old one fades out over the new.
    Fade { opening: bool },
}

impl Place {
    /// The screen's element id, the same for as long as it shows.
    pub fn name(&self) -> &'static str {
        match &self.route {
            _ if self.pair.is_some() => "pair screen",
            _ if self.overview.is_some() => "overview screen",
            Route::Home => "home screen",
            Route::Space { .. } if self.panes_open => "panes screen",
            Route::Space { .. } => "space screen",
        }
    }

    /// A space's pages or panes list, which paint their own background.
    pub fn in_space(&self) -> bool {
        self.pair.is_none() && self.overview.is_none() && matches!(self.route, Route::Space { .. })
    }

    /// How `to` takes this screen's place; None when it is the same screen, or another space's.
    fn to(&self, to: &Place) -> Option<Move> {
        if self.pair.is_some() != to.pair.is_some() {
            return Some(Move::Fade { opening: to.pair.is_some() });
        }
        if to.pair.is_some() {
            return None;
        }
        if self.overview.is_some() != to.overview.is_some() {
            return Some(Move::Fade { opening: to.overview.is_some() });
        }
        if to.overview.is_some() {
            return None;
        }
        match (&self.route, &to.route) {
            (Route::Home, Route::Space { .. }) => Some(Move::Push { forward: true }),
            (Route::Space { .. }, Route::Home) => Some(Move::Push { forward: false }),
            (Route::Space { server: a, space: b, .. }, Route::Space { server: c, space: d, .. }) if (a, b) == (c, d) && self.panes_open != to.panes_open => Some(Move::Push { forward: to.panes_open }),
            (a, b) if a == b && self.tray_open != to.tray_open => Some(Move::Push { forward: to.tray_open.is_some() }),
            _ => None,
        }
    }

    /// Whether `to` is another page of the space this shows.
    fn turns_to(&self, to: &Place) -> bool {
        matches!((&self.route, &to.route), (Route::Space { server: a, space: b, .. }, Route::Space { server: c, space: d, .. }) if (a, b) == (c, d))
            && self.in_space()
            && self.to(to).is_none()
    }
}

#[derive(Default)]
pub struct Motion {
    /// Seconds of motion so far, and when it last moved on; it stands while nothing moves.
    clock: f64,
    last: Option<Instant>,
    /// What every length is multiplied by: 0 with Reduce Motion on.
    pace: f32,
    /// What the last render drew.
    place: Option<Place>,
    sheet: Option<Sheet>,
    /// The screen being left, while it or the pages move.
    held: Option<(Place, Option<Move>)>,
    screen: Glide,
    /// Where the pages stand, in pages.
    page: Glide,
    /// The sheet going away, and how far up the sheet is (0 to 1).
    held_sheet: Option<Sheet>,
    rise: Glide,
    /// The sheet's page being left and whether the new one comes forward.
    step: Option<(Sheet, bool)>,
    turn: Glide,
    /// What opens and closes in place, by key: how much of it shows.
    folds: HashMap<String, Glide>,
    /// The folds inside a chat's row: the chat's key and the row, measured again as they go.
    rows: HashMap<String, (String, usize)>,
    /// The screen being drawn is the one being left: it draws its shown page only.
    pub alone: bool,
}

impl Motion {
    fn moving(&self) -> bool {
        let now = self.clock;
        self.screen.moving(now) || self.page.moving(now) || self.rise.moving(now) || self.turn.moving(now) || !self.folds.is_empty()
    }

    fn tick(&mut self) {
        let now = Instant::now();
        if let Some(last) = self.last {
            self.clock += (now - last).as_secs_f64().min(FRAME);
        }
        // SAFETY: a UIKit function of no arguments, called on the main thread.
        let reduced = unsafe { UIAccessibilityIsReduceMotionEnabled() };
        self.pace = if reduced { 0. } else { slowdown(std::env::var("WHEEL_SLOW_ANIMATIONS").ok().as_deref()) };
    }

    /// The screen being left and how, while it moves, and how far along the change is.
    pub fn leaving(&self) -> Option<(Place, Move, f32)> {
        let (place, how) = self.held.as_ref()?;
        Some((place.clone(), (*how)?, self.screen.at(self.clock)))
    }

    /// The screens whose panes stay live: the last one drawn and the one being left.
    pub fn kept(&self) -> impl Iterator<Item = &Place> {
        self.place.iter().chain(self.held.iter().map(|(place, _)| place))
    }

    /// The sheet still going away.
    pub fn leaving_sheet(&self) -> Option<&Sheet> {
        self.held_sheet.as_ref()
    }

    /// How far up the sheet is, 0 to 1.
    pub fn risen(&self) -> f32 {
        self.rise.at(self.clock)
    }

    /// The sheet's page being left, whether the new one comes forward, and how far along that is.
    pub fn step(&self) -> Option<(Sheet, bool, f32)> {
        let (sheet, forward) = self.step.as_ref()?;
        Some((sheet.clone(), *forward, self.turn.at(self.clock)))
    }

    /// Where the pages stand, in pages, and the page they left.
    pub fn pages(&self, page: usize) -> (f32, usize) {
        if self.alone || self.page.target() != page as f32 || !self.page.moving(self.clock) { (page as f32, page) } else { (self.page.at(self.clock), self.page.from().round().max(0.) as usize) }
    }

    /// A swipe let the pages go `by` pages from where they stood; the next render takes them on.
    pub fn let_go(&mut self, by: f32) {
        self.page = Glide::still(self.page.at(self.clock) + by);
    }

    /// `key`'s contents open or close in place.
    pub fn fold(&mut self, key: String, open: bool) {
        let (clock, length) = (self.clock, FOLD * self.pace);
        self.folds.entry(key).or_insert_with(|| Glide::still(if open { 0. } else { 1. })).go(if open { 1. } else { 0. }, clock, length);
    }

    /// `fold` for `key` in row `row` of chat `chat`.
    pub fn fold_row(&mut self, chat: &str, row: usize, key: &str, open: bool) {
        let key = line_key(chat, key);
        self.rows.insert(key.clone(), (chat.to_owned(), row));
        self.fold(key, open);
    }

    /// How much of `key`'s contents shows while they open or close; None at rest.
    pub fn grown(&self, key: &str) -> Option<f32> {
        self.folds.get(key).map(|g| g.at(self.clock))
    }
}

/// The fold of line `key` of chat `chat`.
pub fn line_key(chat: &str, key: &str) -> String {
    format!("line {chat} {key}")
}

impl Phone {
    /// Which screen the state asks for.
    pub(crate) fn place(&self) -> Place {
        Place { route: self.route.clone(), overview: self.overview.clone(), panes_open: self.panes_open, tray_open: self.tray_open.clone(), pair: self.pair.clone() }
    }

    /// Exchange the screen the state asks for with `place`, to draw that one.
    pub(crate) fn swap_place(&mut self, place: &mut Place) {
        std::mem::swap(&mut self.route, &mut place.route);
        std::mem::swap(&mut self.overview, &mut place.overview);
        std::mem::swap(&mut self.panes_open, &mut place.panes_open);
        std::mem::swap(&mut self.tray_open, &mut place.tray_open);
        std::mem::swap(&mut self.pair, &mut place.pair);
    }

    /// At a render's start: move the clock on, and send what changed since the last render to its
    /// new place. Returns whether anything moves, so another frame is due.
    pub(crate) fn follow(&mut self, window: &mut gpui::Window) -> bool {
        let place = self.place();
        let m = &mut self.motion;
        m.tick();
        let (now, pace) = (m.clock, m.pace);
        let before = m.place.replace(place.clone());
        let mut resync = before.as_ref() != Some(&place);
        if let Some(before) = before.filter(|b| *b != place) {
            // A page being left gives up the keyboard, though it still draws; the new one takes it as it draws.
            if before.in_space() && place.pair.is_none() {
                window.blur();
            }
            if let Some(how) = before.to(&place) {
                log::info!("wheel-ios: motion: {how:?}");
                // Turned back on the way, it leaves from where it stands.
                let back = m.held.as_ref().is_some_and(|(left, _)| *left == place);
                m.screen = Glide::still(if back { 1. - m.screen.at(now) } else { 0. });
                m.screen.go(1., now, pace * if matches!(how, Move::Push { .. }) { PUSH } else { FADE });
                m.held = Some((before, Some(how)));
            } else if before.turns_to(&place) {
                m.held = Some((before, None));
            } else {
                m.held = None;
            }
        }
        if let Route::Space { page, .. } = &place.route {
            let to = *page as f32;
            if m.page.target() != to {
                // The pages slide to another page of the same space, and back from a swipe that turned none.
                let slides = place.in_space() && m.held.as_ref().is_none_or(|(_, how)| how.is_none()) && (m.page.at(now).fract() != 0. || m.held.is_some());
                if slides { m.page.go(to, now, pace * PAGE) } else { m.page = Glide::still(to) }
            }
        }
        if m.held.is_some() && !m.screen.moving(now) && !m.page.moving(now) {
            m.held = None;
            resync = true;
        }
        let was = std::mem::replace(&mut m.sheet, self.sheet.clone());
        match (was, &self.sheet) {
            (None, Some(_)) => {
                m.held_sheet = None;
                m.rise.go(1., now, pace * RISE);
            }
            (Some(was), None) => {
                m.held_sheet = Some(was);
                m.step = None;
                m.rise.go(0., now, pace * RISE);
            }
            (Some(was), Some(sheet)) if std::mem::discriminant(&was) == std::mem::discriminant(sheet) && was.depth() != sheet.depth() => {
                let forward = sheet.depth() > was.depth();
                m.step = Some((was, forward));
                m.turn = Glide::still(0.);
                m.turn.go(1., now, pace * PUSH);
            }
            _ => {}
        }
        if !m.rise.moving(now) {
            m.held_sheet = None;
        }
        if !m.turn.moving(now) {
            m.step = None;
        }
        // A chat's row is measured again at each step of what opens in it, the last one too.
        for (chat, row) in m.rows.values() {
            if let Some(chat) = self.chats.get(chat) {
                chat.remeasure(*row);
            }
        }
        m.folds.retain(|_, g| g.moving(now));
        let Motion { rows, folds, .. } = m;
        rows.retain(|key, _| folds.contains_key(key));
        let moving = m.moving();
        m.last = moving.then(Instant::now);
        if resync {
            self.sync_plugins();
        }
        moving
    }
}
