//! What a layout change costs, recorded while a check asks (GridMotion.swift's GridMetrics):
//! `POST /metrics?action=start` begins a recording, `action=stop` ends it, and every reply is the
//! numbers so far. A frame's time is GPUI's work for it, from the window's render to the end of
//! its paint: a window never shown has no display link whose gaps could be timed. Pane bodies
//! and terminal resizes are the window's own counts (`Bodies::draws`, `Terms::sent_grids`) taken
//! at start and read against now, so recording costs nothing on the paths it counts.
use std::collections::HashMap;
use std::time::Instant;

#[derive(Default)]
pub struct Metrics {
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
    pub fn recording(&self) -> bool {
        self.recording
    }

    pub fn start(&mut self, bodies: HashMap<String, u64>, resizes: HashMap<String, usize>) {
        *self = Metrics { recording: true, started: Some(Instant::now()), cpu_at_start: thread_cpu_ms(), bodies_at_start: bodies, resizes_at_start: resizes, ..Metrics::default() };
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
        if self.recording {
            self.pressed = Some((space.to_owned(), Instant::now()));
        }
    }

    /// A frame begun at `began`, showing `space`, finished painting now.
    pub fn painted(&mut self, began: Instant, space: Option<&str>) {
        if !self.recording {
            return;
        }
        let now = Instant::now();
        let ms = ms_between(began, now);
        self.frames.push(ms);
        if ms > 34. {
            self.long.push((self.started.map_or(0., |s| ms_between(s, now)), ms));
        }
        if let Some((target, at)) = &self.pressed
            && space == Some(target.as_str())
        {
            self.switches.push(ms_between(*at, now).round() as u64);
            self.pressed = None;
        }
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
        let drew: HashMap<&String, u64> =
            bodies_now.iter().map(|(p, n)| (p, n - self.bodies_at_start.get(p).copied().unwrap_or(0).min(*n))).filter(|(_, n)| *n > 0).collect();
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
            "bodies_total": drew.values().sum::<u64>(),
            "term_resizes": by_pane.values().sum::<usize>(),
            "term_resizes_by_pane": by_pane,
        })
    }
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
        m.painted(began, Some("s1"));
        m.painted(began, Some("s2"));
        m.stop(HashMap::from([("p1".to_owned(), 7), ("p2".to_owned(), 2), ("p3".to_owned(), 1)]), HashMap::from([("t1".to_owned(), 4), ("t2".to_owned(), 1)]));
        // Counted after stop: the report reads the counts stop took.
        let later = HashMap::from([("p1".to_owned(), 99)]);
        let r = m.report(&later, &HashMap::new(), &HashMap::from([("t1".to_owned(), "p9".to_owned())]));
        assert_eq!(r["frames"], 2);
        assert_eq!(r["bodies"], serde_json::json!({"p1": 2, "p3": 1}));
        assert_eq!(r["bodies_total"], 3);
        assert_eq!(r["term_resizes"], 2);
        assert_eq!(r["term_resizes_by_pane"], serde_json::json!({"p9": 1, "t2": 1}));
        assert_eq!(r["switches"].as_array().unwrap().len(), 1);
        assert_eq!(r["recording"], false);
    }
}
