//! The agents list's motion: it eases in when it opens, a card whose group changes slides to its
//! new place, and a card or heading the list gains fades in. The same smooth spring as the grid
//! (`motion`), and the iPhone's list moves the same way.
use crate::motion::progress;
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How far the list starts above its place when it opens, in points.
pub const OPEN_RISE: f32 = 6.;

/// Where a row is drawn and how opaque.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Placed {
    pub y: f32,
    pub alpha: f32,
}

#[derive(Debug, Default)]
pub struct AgentsMotion {
    opened: Option<Instant>,
    started: Option<Instant>,
    /// Where the rows the last change kept were drawn when it began; a row not here is new.
    from: HashMap<String, f32>,
    to: HashMap<String, f32>,
}

impl AgentsMotion {
    /// The list closed: the next frame opens it again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// How far the list's own opening has come, 0 to 1.
    pub fn open_progress(&self, now: Instant, total: Duration) -> f32 {
        self.opened.map_or(1., |at| progress(now.saturating_duration_since(at).as_secs_f32(), total.as_secs_f32()))
    }

    /// Where each of `targets` (row id, y) is drawn at `now`, and whether anything still moves. The
    /// first call after `reset` puts every row in place and the list itself fades in; a later call
    /// with other targets slides the rows both lists hold from where they are drawn now and fades
    /// in the rest.
    pub fn frame(&mut self, now: Instant, targets: &[(String, f32)], total: Duration) -> (Vec<Placed>, bool) {
        let secs = total.as_secs_f32();
        let since = |at: Option<Instant>| at.map_or(1., |at| progress(now.saturating_duration_since(at).as_secs_f32(), secs));
        if self.opened.is_none() {
            self.opened = Some(now);
            self.from = targets.iter().cloned().collect();
            self.to = self.from.clone();
        } else if targets.len() != self.to.len() || targets.iter().any(|(id, y)| self.to.get(id) != Some(y)) {
            let p = since(self.started);
            let drawn: HashMap<String, f32> = self.to.iter().map(|(id, to)| (id.clone(), self.from.get(id).map_or(*to, |f| f + (to - f) * p))).collect();
            self.from = targets.iter().filter_map(|(id, _)| drawn.get(id).map(|y| (id.clone(), *y))).collect();
            self.to = targets.iter().cloned().collect();
            self.started = Some(now);
        }
        let p = since(self.started);
        let placed = targets.iter().map(|(id, to)| match self.from.get(id) {
            Some(f) => Placed { y: f + (to - f) * p, alpha: 1. },
            None => Placed { y: *to, alpha: p },
        }).collect();
        (placed, p < 1. || self.open_progress(now, total) < 1.)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOTAL: Duration = Duration::from_millis(220);

    fn rows(ys: &[(&str, f32)]) -> Vec<(String, f32)> {
        ys.iter().map(|(id, y)| (id.to_string(), *y)).collect()
    }

    #[test]
    fn a_row_that_moves_slides_and_a_new_row_fades_in() {
        let t0 = Instant::now();
        let mut m = AgentsMotion::default();
        let (first, _) = m.frame(t0, &rows(&[("a", 0.), ("b", 50.)]), TOTAL);
        assert_eq!(first.iter().map(|p| (p.y, p.alpha)).collect::<Vec<_>>(), [(0., 1.), (50., 1.)]);
        let t1 = t0 + Duration::from_millis(500);
        let (_, settled) = m.frame(t1, &rows(&[("a", 0.), ("b", 50.)]), TOTAL);
        assert!(!settled, "a list that has opened and not changed is at rest");
        let t2 = t1 + Duration::from_millis(110);
        let (mid, moving) = m.frame(t2, &rows(&[("b", 0.), ("a", 50.), ("c", 100.)]), TOTAL);
        assert!(moving);
        // At the instant of the change every kept row is still where it was and the new one is invisible.
        assert_eq!(mid[0], Placed { y: 50., alpha: 1. });
        assert_eq!(mid[1], Placed { y: 0., alpha: 1. });
        assert_eq!(mid[2], Placed { y: 100., alpha: 0. });
        let (done, moving) = m.frame(t2 + TOTAL, &rows(&[("b", 0.), ("a", 50.), ("c", 100.)]), TOTAL);
        assert!(!moving);
        assert_eq!(done.iter().map(|p| (p.y, p.alpha)).collect::<Vec<_>>(), [(0., 1.), (50., 1.), (100., 1.)]);
    }

    #[test]
    fn the_list_eases_in_when_it_opens_and_a_closed_one_has_nothing_to_ease() {
        let t0 = Instant::now();
        let mut m = AgentsMotion::default();
        let (_, moving) = m.frame(t0, &rows(&[("a", 0.)]), TOTAL);
        assert!(moving);
        assert_eq!(m.open_progress(t0, TOTAL), 0.);
        assert_eq!(m.open_progress(t0 + TOTAL, TOTAL), 1.);
        m.reset();
        assert_eq!(m.open_progress(t0 + TOTAL, TOTAL), 1., "a closed list has nothing to ease in");
    }
}
