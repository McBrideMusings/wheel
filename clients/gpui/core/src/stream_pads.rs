//! Which `VideoStream` a game controller drives: the stream in the focused pane, and no other.
//! A pad that was driving one stream and now has another (or none) is released on the first, so
//! the host it stopped driving never keeps a pad connected.
use std::collections::HashMap;

/// The pane an embed key (`<pane>#<node>`) belongs to.
pub(crate) fn pane_of(key: &str) -> &str {
    key.split_once('#').map_or(key, |(pane, _)| pane)
}

/// The first of `wanting` (embed keys of streams that take input, are connected and sit in the key
/// window) that lies in the focused pane.
pub fn target<'a>(wanting: &'a [String], focused_pane: Option<&str>) -> Option<&'a str> {
    let pane = focused_pane?;
    wanting.iter().map(String::as_str).find(|k| pane_of(k) == pane)
}

/// What to do for one pad event.
#[derive(Debug, PartialEq, Eq)]
pub struct Route {
    /// The stream the pad drove before, to be told the pad is gone.
    pub release: Option<String>,
    /// The stream that gets the event.
    pub send: Option<String>,
}

/// The stream each pad (by player index) last fed.
#[derive(Default)]
pub struct Pads {
    driving: HashMap<isize, String>,
}

impl Pads {
    /// A state event from `pad`, with `target` the stream that may take it now.
    pub fn state(&mut self, pad: isize, target: Option<&str>) -> Route {
        let before = self.driving.get(&pad).map(String::as_str);
        let release = before.filter(|b| Some(*b) != target).map(str::to_owned);
        match target {
            Some(t) => self.driving.insert(pad, t.to_owned()),
            None => self.driving.remove(&pad),
        };
        Route { release, send: target.map(str::to_owned) }
    }

    /// `pad` was unplugged: the stream it drove, which alone needs to hear it.
    pub fn disconnected(&mut self, pad: isize) -> Option<String> {
        self.driving.remove(&pad)
    }

    /// Focus or the key window changed: every pad driving a stream other than `target`, released.
    pub fn refocus(&mut self, target: Option<&str>) -> Vec<(isize, String)> {
        let mut gone: Vec<(isize, String)> = self.driving.iter().filter(|(_, k)| Some(k.as_str()) != target).map(|(p, k)| (*p, k.clone())).collect();
        gone.sort();
        for (pad, _) in &gone {
            self.driving.remove(pad);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn a_pad_drives_only_the_stream_in_the_focused_pane() {
        let streams = keys(&["p1#a", "p2#b"]);
        let mut pads = Pads::default();
        let on_p1 = target(&streams, Some("p1"));
        assert_eq!(on_p1, Some("p1#a"));
        assert_eq!(pads.state(0, on_p1), Route { release: None, send: Some("p1#a".into()) });
        // Focus moves to p2: the pad's next event goes there and p1#a is told the pad is gone.
        let on_p2 = target(&streams, Some("p2"));
        assert_eq!(pads.state(0, on_p2), Route { release: Some("p1#a".into()), send: Some("p2#b".into()) });
        assert_eq!(pads.state(0, on_p2), Route { release: None, send: Some("p2#b".into()) });
    }

    #[test]
    fn focus_moving_with_no_pad_event_releases_the_pad() {
        let streams = keys(&["p1#a", "p2#b"]);
        let mut pads = Pads::default();
        pads.state(0, target(&streams, Some("p1")));
        pads.state(1, target(&streams, Some("p1")));
        assert_eq!(pads.refocus(target(&streams, Some("p1"))), vec![]);
        assert_eq!(pads.refocus(target(&streams, Some("p3"))), vec![(0, "p1#a".into()), (1, "p1#a".into())]);
        assert_eq!(pads.refocus(None), vec![]);
    }

    #[test]
    fn no_focused_stream_takes_nothing_and_unplugging_tells_the_driver_only() {
        let streams = keys(&["p1#a"]);
        assert_eq!(target(&streams, None), None);
        assert_eq!(target(&streams, Some("p9")), None);
        let mut pads = Pads::default();
        pads.state(2, Some("p1#a"));
        assert_eq!(pads.disconnected(2), Some("p1#a".into()));
        assert_eq!(pads.disconnected(2), None);
    }
}
