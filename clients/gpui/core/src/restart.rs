//! One server's restart, the only record every surface draws: the darkened panes, the greyed
//! sidebar rows, the pill notice and the marks. The directory holds one per server and drives
//! it from the click, `stopping`, the link and the windows' agents; the clock is passed in.

/// A restart not finished this long after it began is drawn as failed: the 30 s a staged version
/// gets, and the rollback after it.
pub const DEADLINE_MS: u64 = 45_000;
/// How long "Server restarted" stays.
pub const BACK_MS: u64 = 2_000;
/// A server that is up again but whose agents never attached is taken as back after this.
pub const GIVE_UP_MS: u64 = 15_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Step {
    Stop,
    Start,
    Reconnect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Running,
    Back,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Done,
    Now,
    Failed,
    Next,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Restart {
    phase: Phase,
    step: Option<Step>,
    /// When the phase began, ms.
    since: u64,
    /// When the server answered again, ms.
    up_since: u64,
    up: bool,
    /// A remote Restart Server, which must end on the staged version.
    updating: bool,
    /// The server answered, still on the version it ran before.
    kept_old: bool,
}

impl Restart {
    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn step(&self) -> Option<Step> {
        self.step
    }

    pub fn kept_old(&self) -> bool {
        self.kept_old
    }

    /// Anything to show: from the click until "Server restarted" leaves.
    pub fn shown(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// The server's panes are darkened and take no input. A failed restart whose server answers
    /// leaves them usable.
    pub fn blocks(&self) -> bool {
        self.phase == Phase::Running || (self.phase == Phase::Failed && !self.up)
    }

    /// What stands beside the server's name while it is out.
    pub fn word(&self) -> &'static str {
        if self.phase == Phase::Failed { "Not responding" } else { "Restarting…" }
    }

    /// The old server is gone, so nothing it was running still runs.
    pub fn stopped(&self) -> bool {
        self.blocks() && self.step > Some(Step::Stop)
    }

    /// Restart Server was pressed. A second press while one runs changes nothing.
    pub fn begin(&mut self, now: u64, up: bool, updating: bool) {
        if self.phase == Phase::Running {
            return;
        }
        *self = Restart { phase: Phase::Running, step: Some(if up { Step::Stop } else { Step::Start }), since: now, up_since: 0, up, updating, kept_old: false };
    }

    /// The server said `stopping`: a restart started here or anywhere else.
    pub fn stopping(&mut self, now: u64) {
        self.begin(now, true, false);
    }

    /// The link dropped. A drop outside a restart is not one.
    pub fn down(&mut self) {
        // A failure the server answered through is over: this drop is an ordinary one.
        if self.phase == Phase::Failed && self.up {
            self.clear();
        }
        self.up = false;
        if self.phase == Phase::Running {
            self.step = Some(Step::Start);
        }
    }

    pub fn up(&mut self, now: u64) {
        self.up = true;
        // Up with no drop since the click is the old server still answering.
        if (self.phase == Phase::Running && self.step != Some(Step::Stop)) || self.phase == Phase::Failed {
            (self.phase, self.step, self.up_since) = (Phase::Running, Some(Step::Reconnect), now);
        }
    }

    /// The server is up and its agents attached again.
    pub fn resumed(&mut self, now: u64) {
        if self.phase == Phase::Running && self.step == Some(Step::Reconnect) {
            (self.phase, self.since) = (Phase::Back, now);
        }
    }

    /// The restart could not be run, or did not end.
    pub fn fail(&mut self) {
        if self.phase == Phase::Running {
            self.phase = Phase::Failed;
        }
    }

    /// The server answered on the version it ran before: its update was rolled back.
    pub fn kept_old_version(&mut self) {
        let answered = self.phase == Phase::Back || (self.phase == Phase::Running && self.step == Some(Step::Reconnect));
        if self.updating && answered {
            (self.phase, self.step, self.kept_old) = (Phase::Failed, Some(Step::Start), true);
        }
    }

    pub fn clear(&mut self) {
        *self = Restart { up: self.up, ..Restart::default() };
    }

    /// Returns whether anything changed.
    pub fn tick(&mut self, now: u64) -> bool {
        let before = *self;
        match self.phase {
            Phase::Running if self.step == Some(Step::Reconnect) && now >= self.up_since + GIVE_UP_MS => (self.phase, self.since) = (Phase::Back, now),
            // Never stopped: the restart was not taken, and the server is as it was.
            Phase::Running if self.step == Some(Step::Stop) && now >= self.since + DEADLINE_MS => self.clear(),
            Phase::Running if self.step == Some(Step::Start) && now >= self.since + DEADLINE_MS => self.phase = Phase::Failed,
            Phase::Back if now >= self.since + BACK_MS => self.clear(),
            _ => {}
        }
        before != *self
    }

    /// When `tick` next has something to do.
    pub fn next_due(&self) -> Option<u64> {
        match self.phase {
            Phase::Running if self.step == Some(Step::Reconnect) => Some(self.up_since + GIVE_UP_MS),
            Phase::Running => Some(self.since + DEADLINE_MS),
            Phase::Back => Some(self.since + BACK_MS),
            Phase::Idle | Phase::Failed => None,
        }
    }

    /// The three steps the pill names and dots.
    pub fn steps(&self) -> [(&'static str, Mark); 3] {
        [(Step::Stop, "Stop the old server"), (Step::Start, "Start the new server"), (Step::Reconnect, "Reconnect agents")].map(|(step, words)| {
            let mark = match self.step {
                Some(at) if step < at => Mark::Done,
                Some(at) if step == at => if self.phase == Phase::Failed { Mark::Failed } else { Mark::Now },
                _ => Mark::Next,
            };
            (words, mark)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refused_restart_leaves_the_panes_live_and_a_later_drop_is_not_one() {
        let mut r = Restart::default();
        r.up(0);
        r.begin(0, true, false);
        r.fail();
        assert!(r.shown() && !r.blocks());
        r.down();
        assert!(!r.shown() && !r.blocks());
    }

    #[test]
    fn a_restart_walks_its_three_steps_and_leaves() {
        let mut r = Restart::default();
        r.begin(0, true, false);
        assert!(r.blocks() && !r.stopped());
        r.stopping(100);
        r.up(150);
        assert_eq!(r.step(), Some(Step::Stop), "the old server still answering is not the new one");
        r.down();
        assert!(r.stopped());
        r.up(3_000);
        assert_eq!(r.steps().map(|s| s.1), [Mark::Done, Mark::Done, Mark::Now]);
        r.resumed(4_000);
        assert!(r.shown() && !r.blocks());
        assert!(r.tick(4_000 + BACK_MS));
        assert!(!r.shown());
    }

    #[test]
    fn a_server_that_never_answers_fails_at_the_step_it_reached_and_recovers() {
        let mut r = Restart::default();
        r.begin(0, true, false);
        r.down();
        assert!(!r.tick(DEADLINE_MS - 1));
        r.tick(DEADLINE_MS);
        assert_eq!((r.phase(), r.steps()[1].1), (Phase::Failed, Mark::Failed));
        assert!(r.blocks());
        r.up(60_000);
        assert_eq!(r.phase(), Phase::Running);
    }

    #[test]
    fn a_server_that_never_stops_is_left_as_it_was() {
        let mut r = Restart::default();
        r.begin(0, true, false);
        r.tick(DEADLINE_MS);
        assert!(!r.shown());
    }

    #[test]
    fn agents_that_never_attach_do_not_hold_the_restart() {
        let mut r = Restart::default();
        r.begin(0, true, false);
        r.down();
        r.up(1_000);
        r.tick(1_000 + GIVE_UP_MS);
        assert_eq!(r.phase(), Phase::Back);
    }

    #[test]
    fn a_rolled_back_update_is_a_failure_that_leaves_the_panes_usable() {
        let mut r = Restart::default();
        r.begin(0, true, true);
        r.down();
        r.up(1_000);
        r.resumed(2_000);
        r.kept_old_version();
        assert_eq!(r.phase(), Phase::Failed);
        assert!(r.kept_old() && !r.blocks());
    }
}
