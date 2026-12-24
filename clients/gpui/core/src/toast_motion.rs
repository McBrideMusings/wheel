//! How the notices move (DESIGN.md Motion): each one slides up in and down out, and a pill whose
//! words change rolls the old line up and out for the new one, so one notice can follow a restart
//! from the offer to the result. The model is pure, the clock passed in.
use crate::{design::motion::{EASE_IN, EASE_OUT}, toasts::Toast};

/// The y of the cubic bezier (x1, y1, x2, y2) at x = `t`.
pub(crate) fn bezier(t: f32, [x1, y1, x2, y2]: [f32; 4]) -> f32 {
    if t <= 0. {
        return 0.;
    }
    if t >= 1. {
        return 1.;
    }
    let at = |s: f32, a: f32, b: f32| 3. * (1. - s) * (1. - s) * s * a + 3. * (1. - s) * s * s * b + s * s * s;
    let (mut low, mut high) = (0., 1.);
    for _ in 0..24 {
        let mid = (low + high) / 2.;
        if at(mid, x1, x2) < t { low = mid } else { high = mid }
    }
    at((low + high) / 2., y1, y2)
}

fn part(now: u64, from: u64, length: u64) -> f32 {
    (now.saturating_sub(from) as f32 / length.max(1) as f32).min(1.)
}

/// Things arrive on this curve.
fn arrive(t: f32) -> f32 {
    bezier(t, EASE_OUT)
}

/// And leave on this one.
fn leave(t: f32) -> f32 {
    bezier(t, EASE_IN)
}

#[derive(Clone, Debug)]
pub struct Item {
    pub slot: String,
    pub toast: Toast,
    /// The pill this one is rolling over, and how wide it was drawn.
    pub was: Option<(Toast, Option<f32>)>,
    entered: u64,
    changed: u64,
    left: Option<u64>,
}

/// Where one notice is at a moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    /// 1 is in place, 0 is gone: its opacity, and how far it has slid.
    pub shown: f32,
    /// How far the new line has replaced the old one; 1 when nothing is changing.
    pub rolled: f32,
    pub leaving: bool,
}

#[derive(Debug, Default)]
pub struct Stack {
    pub items: Vec<Item>,
    length: u64,
}

impl Stack {
    pub fn new(length: u64) -> Self {
        Stack { items: vec![], length }
    }

    /// The notices to show now are `list`. One that is gone stays, leaving, until it has left.
    /// `width` is how wide a slot's pill was last drawn.
    pub fn sync(&mut self, now: u64, list: &[Toast], width: impl Fn(&str) -> Option<f32>) {
        let length = self.length;
        // Kept by position, so a leaving notice goes back where it stood.
        let mut old: Vec<Option<Item>> = std::mem::take(&mut self.items).into_iter().map(Some).collect();
        let mut next = vec![];
        for toast in list {
            let slot = toast.slot().to_owned();
            let item = match old.iter_mut().find(|i| i.as_ref().is_some_and(|i| i.slot == slot)).and_then(Option::take) {
                Some(mut item) => {
                    let back = item.left.take().is_some();
                    if back {
                        item.entered = 0;
                    }
                    // A line finishes its roll before the next one starts, so neither jumps.
                    if item.was.is_some() && now < item.changed + length {
                    } else if item.toast.face() != toast.face() {
                        item.was = (item.toast.compact() && toast.compact()).then(|| (item.toast.clone(), width(&slot)));
                        item.changed = now;
                        item.toast = toast.clone();
                    } else {
                        item.was = None;
                        item.toast = toast.clone();
                    }
                    item
                }
                None => Item { slot, toast: toast.clone(), was: None, entered: now, changed: now, left: None },
            };
            next.push(item);
        }
        for (at, item) in old.into_iter().enumerate() {
            let Some(mut item) = item else { continue };
            let left = *item.left.get_or_insert(now);
            if now < left + length {
                next.insert(at.min(next.len()), item);
            }
        }
        self.items = next;
    }

    pub fn frame(&self, item: &Item, now: u64) -> Frame {
        let entered = arrive(part(now, item.entered, self.length));
        let out = item.left.map_or(0., |left| leave(part(now, left, self.length)));
        let rolled = if item.was.is_some() { arrive(part(now, item.changed, self.length)) } else { 1. };
        Frame { shown: entered * (1. - out), rolled, leaving: item.left.is_some() }
    }

    /// Whether another frame is owed.
    pub fn moving(&self, now: u64) -> bool {
        self.items.iter().any(|i| i.left.is_some() || now < i.entered + self.length || (i.was.is_some() && now < i.changed + self.length))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{design::motion::SLOW, toasts::Level};

    fn toast(id: &str, text: &str) -> Toast {
        Toast::posted(id.into(), Level::Notice, text.into(), None)
    }

    #[test]
    fn a_notice_slides_in_rolls_to_its_new_words_and_slides_out() {
        let mut stack = Stack::new(SLOW.into());
        stack.sync(1000, &[toast("a", "one")], |_| None);
        assert_eq!(stack.frame(&stack.items[0], 1000).shown, 0.);
        assert!(stack.moving(1100));
        assert_eq!(stack.frame(&stack.items[0], 1220).shown, 1.);
        assert!(!stack.moving(1220));
        stack.sync(2000, &[toast("a", "two")], |_| Some(90.));
        assert_eq!(stack.items[0].was.as_ref().map(|(t, w)| (t.text.as_str(), *w)), Some(("one", Some(90.))));
        assert_eq!(stack.frame(&stack.items[0], 2000).rolled, 0.);
        assert_eq!(stack.frame(&stack.items[0], 2220).rolled, 1.);
        stack.sync(3000, &[], |_| None);
        assert!(stack.items[0].left.is_some() && stack.moving(3000));
        assert_eq!(stack.frame(&stack.items[0], 3220).shown, 0.);
        stack.sync(3220, &[], |_| None);
        assert!(stack.items.is_empty());
    }

    #[test]
    fn a_leaving_notice_keeps_its_place_and_one_that_returns_stays() {
        let mut stack = Stack::new(SLOW.into());
        stack.sync(0, &[toast("a", "a"), toast("b", "b"), toast("c", "c")], |_| None);
        stack.sync(500, &[toast("a", "a"), toast("c", "c")], |_| None);
        assert_eq!(stack.items.iter().map(|i| i.slot.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        stack.sync(550, &[toast("a", "a"), toast("b", "b"), toast("c", "c")], |_| None);
        assert_eq!(stack.frame(&stack.items[1], 550), Frame { shown: 1., rolled: 1., leaving: false });
    }

    #[test]
    fn a_line_finishes_its_roll_before_the_next_starts() {
        let mut stack = Stack::new(SLOW.into());
        stack.sync(0, &[toast("a", "one")], |_| None);
        stack.sync(1000, &[toast("a", "two")], |_| None);
        stack.sync(1100, &[toast("a", "three")], |_| None);
        assert_eq!(stack.items[0].toast.text, "two");
        assert!(stack.moving(1100));
        stack.sync(1220, &[toast("a", "three")], |_| None);
        assert_eq!((stack.items[0].toast.text.as_str(), stack.items[0].was.as_ref().map(|(t, _)| t.text.as_str())), ("three", Some("two")));
    }

    #[test]
    fn the_curves_start_and_end_where_they_should() {
        assert!(arrive(0.) < 0.001 && arrive(1.) == 1. && arrive(0.5) > 0.8);
        assert!(leave(0.) < 0.001 && leave(1.) == 1. && leave(0.5) < 0.4);
    }
}
