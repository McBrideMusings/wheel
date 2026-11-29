//! What each browser pane's page has written to its console since its last page load, kept
//! apart for each side that draws its own copy of the page: the Mac's, and the phone's.

use std::collections::{HashMap, VecDeque};
use std::time::{Duration, Instant};

use wheel_proto::ConsoleEntry;

use crate::render::Side;

/// How many messages a pane keeps; the oldest go first.
pub const CAP: usize = 1000;

/// The most characters of one message kept; the rest is cut.
pub const MAX_TEXT: usize = 4096;

/// How many of one side's messages wheeld's log takes in each `LOG_WINDOW`; the buffer keeps them all.
pub const LOG_LINES: usize = 20;

/// The window `LOG_LINES` counts over.
pub const LOG_WINDOW: Duration = Duration::from_secs(10);

#[derive(Debug, Default)]
pub struct ConsoleBuffers {
    panes: HashMap<(String, Side), VecDeque<ConsoleEntry>>,
    logged: HashMap<(String, Side), LogWindow>,
}

#[derive(Debug)]
struct LogWindow {
    start: Instant,
    lines: usize,
    dropped: u64,
}

/// What wheeld's log takes of a batch of messages.
#[derive(Debug, PartialEq, Eq)]
pub struct LogShare {
    /// How many of the batch, from its start, go to the log.
    pub lines: usize,
    /// Messages the log left out in the window that just ended, to say so once.
    pub dropped: u64,
}

impl ConsoleBuffers {
    pub fn append(&mut self, pane: &str, side: Side, entries: Vec<ConsoleEntry>) {
        let buffer = self.panes.entry((pane.to_string(), side)).or_default();
        buffer.extend(entries);
        while buffer.len() > CAP {
            buffer.pop_front();
        }
    }

    /// Forget what one side's page wrote: that side loaded the page again.
    pub fn clear(&mut self, pane: &str, side: Side) {
        self.panes.remove(&(pane.to_string(), side));
    }

    /// Forget both sides' messages: the pane went. Returns the messages the log left out in
    /// each side's last window, to say so once.
    pub fn forget(&mut self, pane: &str) -> Vec<(Side, u64)> {
        self.panes.retain(|(p, _), _| p != pane);
        let mut dropped = Vec::new();
        self.logged.retain(|(p, side), window| {
            if p != pane {
                return true;
            }
            if window.dropped > 0 {
                dropped.push((*side, window.dropped));
            }
            false
        });
        dropped
    }

    /// How many of `count` messages one side's page just wrote go to wheeld's log at `now`: at
    /// most `LOG_LINES` in each `LOG_WINDOW`, so a page that logs in a loop cannot bury the log.
    /// A page load does not reset it, so a page that reloads in a loop is capped too.
    pub fn log_share(&mut self, pane: &str, side: Side, now: Instant, count: usize) -> LogShare {
        let window = self.logged.entry((pane.to_string(), side)).or_insert(LogWindow {
            start: now,
            lines: 0,
            dropped: 0,
        });
        let mut dropped = 0;
        if now.duration_since(window.start) >= LOG_WINDOW {
            dropped = window.dropped;
            *window = LogWindow {
                start: now,
                lines: 0,
                dropped: 0,
            };
        }
        let lines = count.min(LOG_LINES - window.lines);
        window.lines += lines;
        window.dropped += (count - lines) as u64;
        LogShare { lines, dropped }
    }

    /// What one side's page wrote, oldest first; with `since`, only those written after that time.
    pub fn read(&self, pane: &str, side: Side, since: Option<u64>) -> Vec<ConsoleEntry> {
        self.panes
            .get(&(pane.to_string(), side))
            .into_iter()
            .flatten()
            .filter(|e| since.is_none_or(|t| e.time > t))
            .cloned()
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(time: u64, text: &str) -> ConsoleEntry {
        ConsoleEntry {
            time,
            level: "log".into(),
            text: text.into(),
            url: None,
            line: None,
        }
    }

    #[test]
    fn it_stores_caps_reads_since_and_clears_on_load() {
        let mut buffers = ConsoleBuffers::default();
        buffers.append("p1", Side::Mac, vec![entry(1, "a"), entry(2, "b")]);
        buffers.append("p2", Side::Mac, vec![entry(1, "other pane")]);
        assert_eq!(buffers.read("p1", Side::Mac, None).len(), 2);
        assert_eq!(buffers.read("p1", Side::Mac, Some(1)), vec![entry(2, "b")]);

        let many = (0..CAP as u64 + 5).map(|i| entry(10 + i, "x")).collect();
        buffers.append("p1", Side::Mac, many);
        let kept = buffers.read("p1", Side::Mac, None);
        assert_eq!(kept.len(), CAP);
        assert_eq!(kept.last().unwrap().time, 10 + CAP as u64 + 4);
        assert_eq!(kept.first().unwrap().time, 10 + 5);

        buffers.clear("p1", Side::Mac);
        assert!(buffers.read("p1", Side::Mac, None).is_empty());
        assert_eq!(buffers.read("p2", Side::Mac, None).len(), 1);
    }

    #[test]
    fn the_log_takes_a_bounded_share_and_says_once_what_it_left_out() {
        let mut buffers = ConsoleBuffers::default();
        let t0 = Instant::now();
        assert_eq!(buffers.log_share("p1", Side::Mac, t0, 15), LogShare { lines: 15, dropped: 0 });
        assert_eq!(buffers.log_share("p1", Side::Mac, t0, 10), LogShare { lines: 5, dropped: 0 });
        assert_eq!(buffers.log_share("p1", Side::Mac, t0, 3), LogShare { lines: 0, dropped: 0 });
        // Another side and another pane count on their own.
        assert_eq!(buffers.log_share("p1", Side::Phone, t0, 1), LogShare { lines: 1, dropped: 0 });
        assert_eq!(buffers.log_share("p2", Side::Mac, t0, 1), LogShare { lines: 1, dropped: 0 });
        // The next window logs again and reports the 8 the last one left out, once.
        let t1 = t0 + LOG_WINDOW;
        assert_eq!(buffers.log_share("p1", Side::Mac, t1, 1), LogShare { lines: 1, dropped: 8 });
        assert_eq!(buffers.log_share("p1", Side::Mac, t1, 30), LogShare { lines: 19, dropped: 0 });
        // A pane that goes reports what its last window left out.
        assert_eq!(buffers.forget("p1"), vec![(Side::Mac, 11)]);
        assert_eq!(buffers.log_share("p1", Side::Mac, t1, 1), LogShare { lines: 1, dropped: 0 });
    }

    #[test]
    fn each_side_keeps_its_own_page_and_a_load_clears_only_its_own() {
        let mut buffers = ConsoleBuffers::default();
        buffers.append("p1", Side::Mac, vec![entry(1, "from mac")]);
        buffers.append("p1", Side::Phone, vec![entry(2, "from phone")]);
        assert_eq!(buffers.read("p1", Side::Mac, None), vec![entry(1, "from mac")]);
        assert_eq!(buffers.read("p1", Side::Phone, None), vec![entry(2, "from phone")]);

        buffers.clear("p1", Side::Phone);
        assert!(buffers.read("p1", Side::Phone, None).is_empty());
        assert_eq!(buffers.read("p1", Side::Mac, None), vec![entry(1, "from mac")]);

        buffers.append("p1", Side::Phone, vec![entry(3, "again")]);
        buffers.forget("p1");
        assert!(buffers.read("p1", Side::Mac, None).is_empty());
        assert!(buffers.read("p1", Side::Phone, None).is_empty());
    }
}
