//! What an agent pane shows while its wheeld restarts: a banner under the header, then "Wheel server restarted" for
//! two seconds. The directory records that a server said it was stopping (`Group::restarting`);
//! this reads that, adds when the agents attached again, and keeps the phase and its animation.
use crate::motion::progress;

/// How long the banner takes to come in, and the text to swap, in ms.
pub const ENTER_MS: u64 = 220;
pub const SWAP_MS: u64 = 200;
/// How long "Back" stays before the banner leaves, and how long leaving takes, in ms.
pub const BACK_MS: u64 = 2000;
pub const LEAVE_MS: u64 = 200;
/// A server that is up again but whose agents never attached: the banner gives up after this.
pub const GIVE_UP_MS: u64 = 15_000;
/// The banner's height in px when fully in.
pub const HEIGHT: f32 = 44.;
/// How far the banner slides down while it fades in, in px.
pub const SLIDE: f32 = 6.;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Phase {
    #[default]
    Idle,
    Restarting,
    Back,
}

#[derive(Clone, Debug, Default)]
pub struct Banner {
    phase: Phase,
    /// When the phase began, ms.
    since: u64,
    /// When the server was last seen up with agents not yet attached, ms.
    waiting_since: Option<u64>,
}

/// What the banner draws this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    /// The banner's height, 0 to [`HEIGHT`]: the transcript below gives up exactly this.
    pub height: f32,
    pub opacity: f32,
    /// Pixels the banner is still above its place.
    pub offset: f32,
    pub back: bool,
    /// 0 to 1: how far the text has swapped to "restarted".
    pub swap: f32,
    /// The check's scale: 0.6 up to 1.12 and settling to 1, once `back`.
    pub check: f32,
}

impl Banner {
    /// `restarting`: the directory heard `stopping` and has not heard the server back. `resumed`:
    /// the server is up and every agent attached again. Returns whether a frame is still due.
    pub fn step(&mut self, now: u64, restarting: bool, resumed: bool) -> bool {
        match self.phase {
            Phase::Idle if restarting => self.go(Phase::Restarting, now),
            Phase::Restarting if !restarting && resumed => self.go(Phase::Back, now),
            Phase::Restarting if !restarting => {
                let since = *self.waiting_since.get_or_insert(now);
                if now.saturating_sub(since) >= GIVE_UP_MS {
                    self.go(Phase::Idle, now);
                }
            }
            Phase::Restarting => self.waiting_since = None,
            Phase::Back if now.saturating_sub(self.since) >= BACK_MS + LEAVE_MS => self.go(Phase::Idle, now),
            _ => {}
        }
        self.phase != Phase::Idle
    }

    fn go(&mut self, phase: Phase, now: u64) {
        self.phase = phase;
        self.since = now;
        self.waiting_since = None;
    }

    /// Controls that act on the server ignore clicks while this holds.
    pub fn paused(&self) -> bool {
        self.phase == Phase::Restarting
    }

    /// The footer's "no agent" is not shown from the server's `stopping` until the agent is back.
    pub fn quiet(&self) -> bool {
        self.phase != Phase::Idle
    }

    pub fn phase(&self) -> Phase {
        self.phase
    }

    pub fn look(&self, now: u64) -> Option<Look> {
        let t = |ms: u64, total: u64| progress(now.saturating_sub(ms) as f32, total as f32);
        let age = now.saturating_sub(self.since);
        match self.phase {
            Phase::Idle => None,
            Phase::Restarting => {
                let p = t(self.since, ENTER_MS);
                Some(Look { height: HEIGHT * p, opacity: p, offset: SLIDE * (1. - p), back: false, swap: 0., check: 0. })
            }
            Phase::Back => {
                let swap = t(self.since, SWAP_MS);
                let out = age.saturating_sub(BACK_MS) as f32 / LEAVE_MS as f32;
                let out = progress(out.clamp(0., 1.), 1.);
                // 0.6 to 1.12 over the first 140 ms, then back to 1 over 100 ms.
                let check = if age < 140 { 0.6 + 0.52 * progress(age as f32, 140.) } else { 1.12 - 0.12 * progress((age - 140) as f32, 100.) };
                Some(Look { height: HEIGHT * (1. - out), opacity: 1. - out, offset: 0., back: true, swap, check })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn controls_stay_disabled_while_the_server_restarts_and_enable_when_it_is_back() {
        let mut b = Banner::default();
        assert!(!b.paused());
        b.step(0, true, false);
        assert!(b.paused() && b.quiet());
        // Up again but the agent has not attached: still paused.
        b.step(3_000, false, false);
        assert!(b.paused());
        b.step(4_000, false, true);
        assert_eq!(b.phase(), Phase::Back);
        assert!(!b.paused() && b.quiet());
        assert!(b.look(4_000).unwrap().back);
        // Two seconds of "restarted", then it fades out and the transcript has its room again.
        b.step(4_000 + BACK_MS + LEAVE_MS, false, true);
        assert_eq!(b.phase(), Phase::Idle);
        assert!(!b.quiet() && b.look(9_000).is_none());
    }

    #[test]
    fn a_server_that_never_returns_its_agents_gives_the_banner_up() {
        let mut b = Banner::default();
        b.step(0, true, false);
        b.step(1_000, false, false);
        b.step(1_000 + GIVE_UP_MS, false, false);
        assert_eq!(b.phase(), Phase::Idle);
    }

    #[test]
    fn the_banner_pushes_the_transcript_down_by_its_height() {
        let mut b = Banner::default();
        b.step(0, true, false);
        assert_eq!(b.look(0).unwrap().height, 0.);
        assert_eq!(b.look(ENTER_MS).unwrap().height, HEIGHT);
    }
}
