//! What a layout change costs, recorded while a check asks (GridMotion.swift's GridMetrics):
//! `POST /metrics?action=start` begins a recording, `action=stop` ends it, and every reply is the
//! numbers so far. A frame's time is GPUI's work for it, from the window's render to the end of
//! its paint: a window never shown has no display link whose gaps could be timed. Pane bodies
//! and terminal resizes are the window's own counts (`Bodies::draws`, `Terms::sent_grids`) taken
//! at start and read against now, so recording costs nothing on the paths it counts.
//!
//! Recording or not, a frame over `SLOW_FRAME_MS` and a space switch over `SLOW_SWITCH_MS` each
//! come back from `painted` as a line for the app log, at most one frame line a second.
use std::collections::HashMap;
use std::time::Instant;
use wheel_plugin_view::timing::PaneCost;

/// A frame this long (render to the end of paint) is a dropped frame at 60 Hz.
pub const SLOW_FRAME_MS: f64 = 20.;
/// A space switch this long, press to the frame that draws the space, is noticed.
pub const SLOW_SWITCH_MS: f64 = 100.;

/// A WKWebView costs the main thread 25 to 110 ms to make, so a frame makes one native view and the next frame the next.
#[derive(Default)]
pub struct ViewBudget {
    made: bool,
    /// A view was refused its turn: another frame is due.
    pub waiting: bool,
}

impl ViewBudget {
    /// A frame's budget: spent already in the frame that started the web content process.
    pub fn after(warmed: bool) -> Self {
        ViewBudget { made: warmed, waiting: false }
    }

    /// Whether this frame may make another view. A view the window may not make (`allowed` false)
    /// takes no turn and waits for nothing; one that is allowed but comes second asks for another frame.
    pub fn take(&mut self, allowed: bool) -> bool {
        if !allowed {
            return false;
        }
        if std::mem::replace(&mut self.made, true) {
            self.waiting = true;
            return false;
        }
        true
    }
}

/// Where a render spent its time: each named stage's ms since the one before it.
pub struct Stages {
    last: Instant,
    parts: Vec<(&'static str, f64)>,
}

impl Stages {
    pub fn begin(at: Instant) -> Self {
        Stages { last: at, parts: vec![] }
    }

    /// Ends the stage `name`, which began where the last one ended.
    pub fn mark(&mut self, name: &'static str) {
        let now = Instant::now();
        self.parts.push((name, ms_between(self.last, now)));
        self.last = now;
    }

    /// The costliest stages (at least 2 ms, at most three), largest first, as `name ms`.
    pub fn worst(&self) -> String {
        let mut parts: Vec<_> = self.parts.iter().filter(|(_, ms)| *ms >= 2.).collect();
        parts.sort_by(|a, b| b.1.total_cmp(&a.1));
        parts.iter().take(3).map(|(name, ms)| format!("{name} {ms:.0}")).collect::<Vec<_>>().join(", ")
    }
}

/// The frames drawn since the last summary line.
#[derive(Default)]
struct Minute {
    causes: HashMap<(&'static str, u32), u32>,
    /// The picture frames on the GPU at the last draw, and their bytes.
    pictures: (usize, u64),
    since: Option<Instant>,
    frames: Vec<f64>,
    /// Each pane's label, summed ms and the frames it drew in.
    panes: HashMap<String, (String, f64, u32)>,
}

fn named(pane: &str, label: &str) -> String {
    if label.is_empty() { pane.to_owned() } else { format!("{pane} {label}") }
}

/// The slow line's culprits: the three costliest panes of at least 2 ms, each with its two
/// costliest components and what no component accounts for.
fn culprits(panes: &[PaneCost]) -> String {
    let each = panes.iter().filter(|p| p.ms >= 2.).take(3).map(|p| {
        let mut kinds: Vec<String> = p.kinds.iter().filter(|(_, ms)| *ms >= 2.).take(2).map(|(kind, ms)| format!("{kind} {ms:.0}")).collect();
        if !kinds.is_empty() && p.other >= 2. {
            kinds.push(format!("layout and other {:.0}", p.other));
        }
        let inside = if kinds.is_empty() { String::new() } else { format!(" ({})", kinds.join(", ")) };
        format!("{} {:.0}{inside}", named(&p.pane, &p.label), p.ms)
    }).collect::<Vec<_>>().join(", ");
    if each.is_empty() { each } else { format!(": {each}") }
}

#[derive(Default)]
pub struct Metrics {
    minute: Minute,
    recording: bool,
    started: Option<Instant>,
    stopped: Option<Instant>,
    cpu_at_start: f64,
    cpu_at_stop: f64,
    /// Each frame's time in ms, and when each over 34 ms ended (ms since start).
    frames: Vec<f64>,
    long: Vec<(f64, f64)>,
    /// The counts at start, and at stop once stopped.
    bodies_at_start: HashMap<String, u64>,
    bodies_at_stop: Option<HashMap<String, u64>>,
    resizes_at_start: HashMap<String, usize>,
    resizes_at_stop: Option<HashMap<String, usize>>,
    /// A space row pressed and not yet drawn: the space, and when.
    pressed: Option<(String, Instant)>,
    /// Each press's time to the first frame that draws its space, in ms.
    switches: Vec<u64>,
    /// When a slow frame was last logged, and how many came since without a line.
    last_slow: Option<Instant>,
    unlogged_slow: u32,
}

/// This thread's CPU time in ms: the caller is the main thread.
fn thread_cpu_ms() -> f64 {
    let mut t = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: `t` is a valid timespec for the call to fill.
    if unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) } != 0 {
        return 0.;
    }
    t.tv_sec as f64 * 1000. + t.tv_nsec as f64 / 1e6
}

fn ms_between(a: Instant, b: Instant) -> f64 {
    b.saturating_duration_since(a).as_secs_f64() * 1000.
}

fn rounded(x: f64) -> f64 {
    (x * 100.).round() / 100.
}

impl Metrics {
    pub fn start(&mut self, bodies: HashMap<String, u64>, resizes: HashMap<String, usize>) {
        let minute = std::mem::take(&mut self.minute);
        *self = Metrics { minute, recording: true, started: Some(Instant::now()), cpu_at_start: thread_cpu_ms(), bodies_at_start: bodies, resizes_at_start: resizes, ..Metrics::default() };
    }

    pub fn stop(&mut self, bodies: HashMap<String, u64>, resizes: HashMap<String, usize>) {
        if !self.recording {
            return;
        }
        self.recording = false;
        self.stopped = Some(Instant::now());
        self.cpu_at_stop = thread_cpu_ms();
        self.bodies_at_stop = Some(bodies);
        self.resizes_at_stop = Some(resizes);
    }

    /// A press on `space`'s row: the frame that first draws it ends the switch.
    pub fn pressed(&mut self, space: &str) {
        self.pressed = Some((space.to_owned(), Instant::now()));
    }

    /// A frame begun at `began` whose render returned after `built_ms` and whose layout ended
    /// after `prepainted_ms`, showing `space`, finished painting now. The lines the app log should take: a slow frame (once a second)
    /// and a slow space switch.
    pub fn painted(&mut self, began: Instant, built_ms: f64, prepainted_ms: f64, stages: &str, space: Option<&str>, panes: &[PaneCost]) -> Vec<String> {
        let now = Instant::now();
        let ms = ms_between(began, now);
        let mut lines = vec![];
        self.minute.since.get_or_insert(began);
        self.minute.frames.push(ms);
        for p in panes {
            let seen = self.minute.panes.entry(p.pane.clone()).or_default();
            seen.0.clone_from(&p.label);
            seen.1 += p.ms;
            seen.2 += 1;
        }
        if self.recording {
            self.frames.push(ms);
            if ms > 34. {
                self.long.push((self.started.map_or(0., |s| ms_between(s, now)), ms));
            }
        }
        if ms > SLOW_FRAME_MS {
            if self.last_slow.is_none_or(|at| now.saturating_duration_since(at).as_secs_f64() >= 1.) {
                let more = std::mem::take(&mut self.unlogged_slow);
                lines.push(format!("slow frame: {ms:.0} ms (render {built_ms:.0}{}, layout and paint {:.0}: layout {:.0}, paint {:.0}) in space {}{}{}", if stages.is_empty() { String::new() } else { format!(": {stages}") }, ms - built_ms, prepainted_ms - built_ms, ms - prepainted_ms, space.unwrap_or("none"), culprits(panes), if more > 0 { format!(", {more} more since the last line") } else { String::new() }));
                self.last_slow = Some(now);
            } else {
                self.unlogged_slow += 1;
            }
        }
        if let Some((target, at)) = &self.pressed
            && space == Some(target.as_str())
        {
            let switch = ms_between(*at, now);
            if self.recording {
                self.switches.push(switch.round() as u64);
            }
            if switch > SLOW_SWITCH_MS {
                lines.push(format!("slow switch: {switch:.0} ms from the press on space {target} to the frame that draws it (this frame {ms:.0})"));
            }
            self.pressed = None;
        }
        lines
    }

    /// Draws each place in the code asked for (`Window::take_draw_causes`), for the next summary.
    pub fn asked(&mut self, causes: impl IntoIterator<Item = (&'static std::panic::Location<'static>, u32)>) {
        for (at, n) in causes {
            *self.minute.causes.entry((at.file(), at.line())).or_default() += n;
        }
    }

    /// What the window holds on the GPU in pictures (`Window::image_memory`), for the next summary.
    pub fn holds(&mut self, pictures: (usize, u64)) {
        self.minute.pictures = pictures;
    }

    /// What was drawn since the last summary, or nothing when no frame was.
    pub fn summary(&mut self) -> Option<String> {
        let minute = std::mem::take(&mut self.minute);
        let span = minute.since?.elapsed().as_secs_f64();
        let mut frames = minute.frames;
        frames.sort_by(f64::total_cmp);
        let at = |p: f64| frames[((frames.len() as f64 * p) as usize).min(frames.len() - 1)];
        let slowest = minute.panes.iter().max_by(|a, b| (a.1.1 / f64::from(a.1.2)).total_cmp(&(b.1.1 / f64::from(b.1.2))));
        let slowest = slowest.map_or_else(String::new, |(pane, (label, ms, n))| format!("; slowest pane {} {:.0} ms a frame over {n} frames", named(pane, label), ms / f64::from(*n)));
        Some(format!("frames: {} in {span:.0} s, typical {:.0} ms, 95th {:.0} ms, worst {:.0} ms, {} over {SLOW_FRAME_MS:.0} ms{slowest}", frames.len(), at(0.5), at(0.95), at(1.), frames.iter().filter(|m| **m > SLOW_FRAME_MS).count()) + &asked_by(&minute.causes) + &format!("; {} pictures, {} MB on the GPU", minute.pictures.0, minute.pictures.1 >> 20))
    }

    /// The report: `bodies` and `resizes` are the window's counts now, read while recording.
    /// `pane_of` names the pane showing a term.
    pub fn report(&self, bodies: &HashMap<String, u64>, resizes: &HashMap<String, usize>, pane_of: &HashMap<String, String>) -> serde_json::Value {
        let end = if self.recording { Instant::now() } else { self.stopped.unwrap_or_else(Instant::now) };
        let mut sorted = self.frames.clone();
        sorted.sort_by(f64::total_cmp);
        let at = |p: f64| if sorted.is_empty() { 0. } else { sorted[((sorted.len() as f64 * p) as usize).min(sorted.len() - 1)] };
        let mean = if sorted.is_empty() { 0. } else { sorted.iter().sum::<f64>() / sorted.len() as f64 };
        let bodies_now = self.bodies_at_stop.as_ref().unwrap_or(bodies);
        let drew = bodies_now.iter().map(|(scope, n)| (scope, n - self.bodies_at_start.get(scope).copied().unwrap_or(0).min(*n))).filter(|(_, n)| *n > 0);
        // A chat is drawn in two halves: `bodies` counts its foot, `conversations` the other.
        let (drew, conversations): (HashMap<&String, u64>, HashMap<&String, u64>) = drew.partition(|(scope, _)| super::body::scope_pane(scope) == *scope);
        let conversations: HashMap<&str, u64> = conversations.into_iter().map(|(scope, n)| (super::body::scope_pane(scope), n)).collect();
        let resizes_now = self.resizes_at_stop.as_ref().unwrap_or(resizes);
        let mut by_pane: HashMap<String, usize> = HashMap::new();
        for (term, n) in resizes_now {
            let sent = n - self.resizes_at_start.get(term).copied().unwrap_or(0).min(*n);
            if sent > 0 {
                *by_pane.entry(pane_of.get(term).cloned().unwrap_or_else(|| term.clone())).or_default() += sent;
            }
        }
        let slowdown = wheel_gpui_core::motion::slowdown(std::env::var("WHEEL_SLOW_ANIMATIONS").ok().as_deref());
        let cpu = if self.recording { thread_cpu_ms() } else { self.cpu_at_stop };
        serde_json::json!({
            "recording": self.recording,
            "slowdown": slowdown,
            "animation_ms": wheel_gpui_core::motion::length(slowdown).as_millis() as u64,
            "duration_ms": rounded(self.started.map_or(0., |s| ms_between(s, end))),
            "frames": sorted.len(),
            "frame_ms": {
                "mean": rounded(mean), "p50": rounded(at(0.5)), "p95": rounded(at(0.95)), "max": rounded(sorted.last().copied().unwrap_or(0.)),
                "over_17ms": sorted.iter().filter(|m| **m > 17.).count(), "over_34ms": sorted.iter().filter(|m| **m > 34.).count(),
            },
            "long_frames": self.long.iter().map(|(at, ms)| serde_json::json!({"at_ms": rounded(*at), "ms": rounded(*ms)})).collect::<Vec<_>>(),
            "switches": self.switches.iter().map(|ms| serde_json::json!({"press_to_frame_ms": ms})).collect::<Vec<_>>(),
            "main_cpu_ms": rounded((cpu - self.cpu_at_start).max(0.)),
            "bodies": drew,
            "conversations": conversations,
            "bodies_total": drew.values().sum::<u64>(),
            "term_resizes": by_pane.values().sum::<usize>(),
            "term_resizes_by_pane": by_pane,
        })
    }
}

/// The six places that asked for the most draws, each `file:line count`.
fn asked_by(causes: &HashMap<(&str, u32), u32>) -> String {
    let mut top: Vec<_> = causes.iter().collect();
    top.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let top: Vec<_> = top.iter().take(6).map(|((file, line), n)| {
        // The last two parts of the path: a build's absolute paths say where it was built, which nobody reading this needs.
        let start = file.rmatch_indices('/').nth(1).map_or(0, |(i, _)| i + 1);
        format!("{}:{line} {n}", &file[start..])
    }).collect();
    if top.is_empty() { String::new() } else { format!("; drawn for {}", top.join(", ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_only_what_changed_while_recording() {
        let mut m = Metrics::default();
        let before = HashMap::from([("p1".to_owned(), 5), ("p2".to_owned(), 2)]);
        m.start(before, HashMap::from([("t1".to_owned(), 3)]));
        m.pressed("s2");
        let began = Instant::now();
        m.painted(began, 0., 0., "", Some("s1"), &[]);
        m.painted(began, 0., 0., "", Some("s2"), &[]);
        m.stop(HashMap::from([("p1".to_owned(), 7), ("p2".to_owned(), 2), ("p3".to_owned(), 1), ("p3/column".to_owned(), 4)]), HashMap::from([("t1".to_owned(), 4), ("t2".to_owned(), 1)]));
        // Counted after stop: the report reads the counts stop took.
        let later = HashMap::from([("p1".to_owned(), 99)]);
        let r = m.report(&later, &HashMap::new(), &HashMap::from([("t1".to_owned(), "p9".to_owned())]));
        assert_eq!(r["frames"], 2);
        assert_eq!(r["bodies"], serde_json::json!({"p1": 2, "p3": 1}));
        assert_eq!(r["bodies_total"], 3);
        assert_eq!(r["conversations"], serde_json::json!({"p3": 4}));
        assert_eq!(r["term_resizes"], 2);
        assert_eq!(r["term_resizes_by_pane"], serde_json::json!({"p9": 1, "t2": 1}));
        assert_eq!(r["switches"].as_array().unwrap().len(), 1);
        assert_eq!(r["recording"], false);
    }

    #[test]
    fn a_frame_makes_one_view_and_the_next_frame_the_next() {
        let mut frame = ViewBudget::default();
        assert!(frame.take(true));
        assert!(!frame.waiting);
        assert!(!frame.take(true) && !frame.take(true));
        assert!(frame.waiting);
        // The frame it asked for starts a fresh budget.
        let mut next = ViewBudget::default();
        assert!(next.take(true) && !next.waiting);
        // The frame that warmed the web process makes none and asks for the next.
        let mut warming = ViewBudget::after(true);
        assert!(!warming.take(true) && warming.waiting);
    }

    #[test]
    fn a_view_the_window_may_not_make_spends_no_turn_and_asks_for_no_frame() {
        let mut frame = ViewBudget::default();
        assert!(!frame.take(false) && !frame.take(false));
        assert!(!frame.waiting);
        // The turn is still there for a view that may be made.
        assert!(frame.take(true));
        assert!(!frame.waiting);
    }

    #[test]
    fn stages_name_the_costliest_ones_over_two_ms() {
        let mut st = Stages::begin(Instant::now());
        st.parts = vec![("shell", 1.), ("sync_native", 90.), ("panes", 14.), ("chrome", 3.), ("files", 2.5)];
        assert_eq!(st.worst(), "sync_native 90, panes 14, chrome 3");
        assert_eq!(Stages::begin(Instant::now()).worst(), "");
    }

    #[test]
    fn a_slow_frame_and_a_slow_switch_make_log_lines_with_no_recording() {
        let mut m = Metrics::default();
        let long_ago = Instant::now() - std::time::Duration::from_millis(150);
        m.pressed = Some(("s2".to_owned(), long_ago));
        // Pressed 150 ms ago and drawn now: a slow frame and a slow switch.
        let lines = m.painted(long_ago, 30., 100., "sync_columns 25", Some("s2"), &[]);
        assert!(lines[0].starts_with("slow frame: ") && lines[0].contains("space s2") && lines[0].contains("render 30: sync_columns 25") && lines[0].contains("layout 70, paint "), "{lines:?}");
        assert!(lines[1].starts_with("slow switch: ") && lines[1].contains("space s2"), "{lines:?}");
        // A second slow frame within the second is counted, not logged; a fast one never is.
        assert!(m.painted(long_ago, 30., 100., "sync_columns 25", Some("s2"), &[]).is_empty());
        assert!(m.painted(Instant::now(), 0., 0., "", Some("s2"), &[]).is_empty());
    }

    #[test]
    fn a_slow_frame_names_its_panes_and_the_minute_names_the_slowest() {
        let mut m = Metrics::default();
        assert_eq!(m.summary(), None);
        let pane = |id: &str, label: &str, ms, kinds| PaneCost { pane: id.into(), label: label.into(), ms, kinds, other: 2.4 };
        let panes = [pane("p9", "audio-player/player", 180., vec![("Canvas", 177.6), ("Text", 0.4)]), pane("p8", "agent", 4., vec![])];
        let began = Instant::now() - std::time::Duration::from_millis(190);
        let lines = m.painted(began, 1., 100., "", Some("s1"), &panes);
        assert!(lines[0].ends_with("space s1: p9 audio-player/player 180 (Canvas 178, layout and other 2), p8 agent 4"), "{lines:?}");
        // A recording started for a check keeps the minute so far.
        m.start(HashMap::new(), HashMap::new());
        m.painted(Instant::now(), 0., 0., "", Some("s1"), &panes[1..]);
        let line = m.summary().unwrap();
        assert!(line.starts_with("frames: 2 in ") && line.contains("1 over 20 ms; slowest pane p9 audio-player/player 180 ms a frame over 1 frames"), "{line}");
        assert_eq!(m.summary(), None);
        let here = std::panic::Location::caller();
        m.painted(Instant::now(), 0., 0., "", Some("s1"), &[]);
        m.asked([(here, 3)]);
        m.holds((2, 3 << 20));
        let line = m.summary().unwrap();
        assert!(line.ends_with(&format!("; drawn for view/metrics.rs:{} 3; 2 pictures, 3 MB on the GPU", here.line())), "{line}");
    }
}
