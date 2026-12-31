//! The composer's dictation (WheelUI's `Dictation`): one recorder for the app, which a window's
//! microphone press starts for one conversation and a second press stops and transcribes. The
//! text goes into the draft of the window that pressed, as typed text the person sends. This is
//! the state and its rules; `speech` in the app runs the microphone and the model it asks for.
use crate::speech_models::Model;
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Phase {
    #[default]
    Idle,
    /// The model is not on this Mac: the composer names what the download fetches and asks.
    Asking,
    /// The model downloads, `0..=1`.
    Downloading(f64),
    Recording,
    Transcribing,
}

impl Phase {
    pub fn name(&self) -> &'static str {
        match self {
            Phase::Idle => "idle",
            Phase::Asking => "asking",
            Phase::Downloading(_) => "downloading",
            Phase::Recording => "recording",
            Phase::Transcribing => "transcribing",
        }
    }
}

/// What one recording turned into, for the conversation and the window that recorded it. `id`
/// grows with each, so the same words twice reach the draft twice.
#[derive(Clone, Debug, PartialEq)]
pub struct Heard {
    pub owner: String,
    pub window: String,
    pub text: String,
    pub id: u64,
}

/// What the app's audio side does for a change of state.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Open the microphone (or the stand-in file) for recording `take`.
    Record { take: u64 },
    /// Close it and transcribe what `take` heard.
    Finish { take: u64 },
    /// Close it and throw away what it heard.
    Discard,
    Download,
    CancelDownload,
    /// Load the model ahead of the next press.
    Load,
}

/// The most levels kept for the waveform: more bars than the widest composer draws.
pub const LEVELS: usize = 240;

/// The recording as it is heard: what the composer shows before the words are its draft's.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Live {
    /// The words of the phrases a pause has ended; they no longer change.
    pub settled: String,
    /// The words so far of the phrase still being said.
    pub open: String,
    /// How loud each chunk of audio was, oldest first.
    pub levels: Vec<f32>,
    pub seconds: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Dictation {
    pub phase: Phase,
    /// The conversation recording, asked or downloading for; None while idle.
    pub owner: Option<String>,
    /// The window whose press started or last stopped it: only that window takes the text.
    pub window: Option<String>,
    /// Why the last attempt failed, and whose it was, until the next one starts.
    pub problem: Option<String>,
    pub problem_owner: Option<String>,
    pub heard: Option<Heard>,
    pub live: Live,
    /// The models the prompt names and its download fetches: those not on this Mac.
    pub needs: Vec<Model>,
    take: u64,
    heard_count: u64,
}

impl Dictation {
    /// The microphone in conversation `owner`, pressed in `window`: start recording, or stop and
    /// transcribe when `owner` is the one recording. With no model on the Mac it asks first. A
    /// press in another conversation while one records or transcribes changes nothing.
    pub fn toggle(&mut self, owner: &str, window: &str, missing: Vec<Model>) -> Vec<Effect> {
        match self.phase {
            Phase::Recording if self.owner.as_deref() == Some(owner) => {
                self.phase = Phase::Transcribing;
                self.window = Some(window.to_owned());
                vec![Effect::Finish { take: self.take }]
            }
            Phase::Idle | Phase::Asking if !missing.is_empty() => {
                self.needs = missing;
                self.owner = Some(owner.to_owned());
                self.window = Some(window.to_owned());
                self.phase = Phase::Asking;
                self.problem = None;
                vec![]
            }
            Phase::Idle | Phase::Asking => {
                self.problem = None;
                self.owner = Some(owner.to_owned());
                self.window = Some(window.to_owned());
                self.phase = Phase::Recording;
                self.live = Live::default();
                self.take += 1;
                vec![Effect::Record { take: self.take }, Effect::Load]
            }
            _ => vec![],
        }
    }

    /// The dictate chord went down over `owner`: what a press does, unless one already records or
    /// transcribes, which a held chord never ends.
    pub fn start(&mut self, owner: &str, window: &str, missing: Vec<Model>) -> Vec<Effect> {
        match self.phase {
            Phase::Idle | Phase::Asking => self.toggle(owner, window, missing),
            _ => vec![],
        }
    }

    /// Whether the microphone is open for dictation, which voice mode waits out.
    pub fn holds_mic(&self) -> bool {
        self.phase == Phase::Recording
    }

    /// The chord was let go: transcribe what `owner` recorded, if it is the one recording.
    pub fn stop(&mut self, owner: &str, window: &str) -> Vec<Effect> {
        if !self.recording_for(owner) {
            return vec![];
        }
        self.toggle(owner, window, vec![])
    }

    /// `owner`'s failure has been seen.
    pub fn dismiss(&mut self, owner: &str) {
        if self.problem_owner.as_deref() == Some(owner) {
            self.problem = None;
            self.problem_owner = None;
        }
    }

    /// Download what the prompt named.
    pub fn download(&mut self) -> Vec<Effect> {
        if self.phase != Phase::Asking {
            return vec![];
        }
        self.phase = Phase::Downloading(0.);
        vec![Effect::Download]
    }

    pub fn progress(&mut self, fraction: f64) {
        if let Phase::Downloading(_) = self.phase {
            self.phase = Phase::Downloading(fraction.clamp(0., 1.));
        }
    }

    /// The download ended: back to idle, so the next press records; a failure says why.
    pub fn downloaded(&mut self, result: Result<(), String>) -> Vec<Effect> {
        if !matches!(self.phase, Phase::Downloading(_)) {
            return vec![];
        }
        match result {
            Ok(()) => {
                self.phase = Phase::Idle;
                self.owner = None;
                vec![Effect::Load]
            }
            Err(why) => {
                self.fail(format!("The download stopped: {why}"));
                vec![]
            }
        }
    }

    /// Cancel: closes the prompt, stops a download or throws the recording away.
    pub fn cancel(&mut self) -> Vec<Effect> {
        let effects = match self.phase {
            Phase::Asking => vec![],
            Phase::Downloading(_) => vec![Effect::CancelDownload],
            Phase::Recording => vec![Effect::Discard],
            Phase::Idle | Phase::Transcribing => return vec![],
        };
        self.phase = Phase::Idle;
        self.owner = None;
        self.live = Live::default();
        effects
    }

    /// Take `take`'s words so far.
    pub fn words(&mut self, take: u64, settled: String, open: String) {
        if take == self.take && matches!(self.phase, Phase::Recording | Phase::Transcribing) {
            (self.live.settled, self.live.open) = (settled, open);
        }
    }

    /// A chunk of `take`'s audio was `level` loud, `seconds` into it.
    pub fn level(&mut self, take: u64, level: f32, seconds: f32) {
        if take == self.take && self.phase == Phase::Recording {
            if self.live.levels.len() == LEVELS {
                self.live.levels.remove(0);
            }
            self.live.levels.push(level);
            self.live.seconds = seconds;
        }
    }

    /// Whether `other` differs from this only in how loud the recording is and how long.
    pub fn same_but_level(&self, other: &Dictation) -> bool {
        let mut other = other.clone();
        other.live.levels.clone_from(&self.live.levels);
        other.live.seconds = self.live.seconds;
        *self == other
    }

    /// Whether `other` differs from this only in the recording itself: its words, level and length.
    pub fn same_but_live(&self, other: &Dictation) -> bool {
        let mut other = other.clone();
        other.live.clone_from(&self.live);
        *self == other
    }

    /// The words to show in `agent`'s composer in `window` while its recording there is not yet
    /// its draft's: the settled ones, then the open ones.
    pub fn live_for(&self, agent: &str, window: &str) -> Option<&Live> {
        let here = self.owner.as_deref() == Some(agent) && self.window.as_deref() == Some(window);
        (here && matches!(self.phase, Phase::Recording | Phase::Transcribing)).then_some(&self.live)
    }

    /// Recording `take` could not start (no permission, no microphone).
    pub fn failed(&mut self, take: u64, why: &str) -> Vec<Effect> {
        if take != self.take || !matches!(self.phase, Phase::Recording | Phase::Transcribing) {
            return vec![];
        }
        self.fail(why.to_owned());
        vec![Effect::Discard]
    }

    /// The model turned `take` into `result`.
    pub fn transcribed(&mut self, take: u64, result: Result<String, String>) {
        if take != self.take || self.phase != Phase::Transcribing {
            return;
        }
        let (Some(owner), Some(window)) = (self.owner.take(), self.window.clone()) else { return };
        self.phase = Phase::Idle;
        self.live = Live::default();
        match result.map(|t| t.trim().to_owned()) {
            Ok(text) if text.is_empty() => {
                self.problem = Some("Heard nothing.".into());
                self.problem_owner = Some(owner);
            }
            Ok(text) => {
                self.heard_count += 1;
                self.heard = Some(Heard { owner, window, text, id: self.heard_count });
            }
            Err(why) => {
                self.problem = Some(format!("Could not transcribe: {why}"));
                self.problem_owner = Some(owner);
            }
        }
    }

    fn fail(&mut self, why: String) {
        self.problem = Some(why);
        self.problem_owner = self.owner.take();
        self.phase = Phase::Idle;
        self.live = Live::default();
    }

    /// Whether `agent`'s microphone is the one recording, for its red stop.
    pub fn recording_for(&self, agent: &str) -> bool {
        self.phase == Phase::Recording && self.owner.as_deref() == Some(agent)
    }

    /// Whether `agent`'s microphone waits on the model (downloading or transcribing): dimmed.
    pub fn busy_for(&self, agent: &str) -> bool {
        self.owner.as_deref() == Some(agent) && matches!(self.phase, Phase::Downloading(_) | Phase::Transcribing)
    }

    /// Whether the prompt above `agent`'s composer is up: asking, or downloading with Cancel.
    pub fn prompt_for(&self, agent: &str) -> bool {
        self.owner.as_deref() == Some(agent) && matches!(self.phase, Phase::Asking | Phase::Downloading(_))
    }

    /// The line under `agent`'s composer while dictation works for it, or its failure there.
    pub fn note(&self, agent: &str) -> Option<String> {
        if self.owner.as_deref() == Some(agent) {
            return match self.phase {
                Phase::Downloading(p) => Some(format!("Downloading {}, {}%", self.needs.iter().map(|m| m.name).collect::<Vec<_>>().join(" and "), (p * 100.).floor() as u32)),
                Phase::Recording => Some("Listening…".into()),
                Phase::Transcribing => Some("Transcribing…".into()),
                _ => None,
            };
        }
        self.problem.clone().filter(|_| self.problem_owner.as_deref() == Some(agent))
    }
}

/// The draft after dictation hands it `text`: after what is there, with a space between unless the
/// draft is empty or already ends in whitespace.
pub fn dictated(draft: &str, text: &str) -> String {
    let gap = if draft.is_empty() || draft.ends_with(char::is_whitespace) { "" } else { " " };
    format!("{draft}{gap}{text}")
}

/// The prompt above the composer when the microphone is pressed with a model missing: what the
/// download fetches, how big, from where, and where it is kept (ADR-0013).
pub fn prompt(models: &[Model], root: &Path) -> String {
    let named = models.iter().map(|m| format!("{} ({})", m.name, m.size())).collect::<Vec<_>>().join(" and ");
    let sources = models.iter().map(|m| m.source).collect::<Vec<_>>().join(" and ");
    let kept = match models {
        [one] => one.dir(root),
        _ => root.to_owned(),
    };
    format!("Dictation needs {named}, downloaded once from {sources} into {}. Your voice never leaves this Mac.", kept.display())
}

/// Text after `draft`, the way dictation adds it, and where the part of it from `open` starts.
pub fn shown(draft: &str, live: &Live) -> (String, usize) {
    let mut text = draft.to_owned();
    if !live.settled.is_empty() {
        text = dictated(&text, &live.settled);
    }
    let at = text.len();
    if !live.open.is_empty() {
        text = dictated(&text, &live.open);
    }
    (text, at)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech_models::PARAKEET;

    #[test]
    fn with_no_model_the_press_asks_and_cancel_closes_it() {
        let mut d = Dictation::default();
        assert_eq!(d.toggle("a1", "w1", vec![PARAKEET]), vec![]);
        assert_eq!((d.phase.clone(), d.owner.as_deref()), (Phase::Asking, Some("a1")));
        assert!(d.prompt_for("a1") && !d.prompt_for("a2"));
        assert_eq!(d.download(), vec![Effect::Download]);
        d.progress(0.426);
        assert_eq!(d.note("a1").as_deref(), Some("Downloading Parakeet TDT 0.6b v3, 42%"));
        assert_eq!(d.cancel(), vec![Effect::CancelDownload]);
        assert_eq!((d.phase.clone(), d.owner.clone()), (Phase::Idle, None));
        // The download's own end, after the cancel, changes nothing.
        assert_eq!(d.downloaded(Err("cancelled".into())), vec![]);
        assert_eq!(d.problem, None);
    }

    #[test]
    fn two_presses_record_then_transcribe_into_the_window_that_pressed() {
        let mut d = Dictation::default();
        assert_eq!(d.toggle("a1", "w1", vec![]), vec![Effect::Record { take: 1 }, Effect::Load]);
        assert!(d.recording_for("a1") && !d.recording_for("a2"));
        // Another conversation's press waits its turn.
        assert_eq!(d.toggle("a2", "w2", vec![]), vec![]);
        assert_eq!(d.note("a1").as_deref(), Some("Listening…"));
        assert_eq!(d.note("a2"), None);
        assert_eq!(d.toggle("a1", "w3", vec![]), vec![Effect::Finish { take: 1 }]);
        assert!(d.busy_for("a1"));
        // An old take's text is not this one's.
        d.transcribed(0, Ok("stale".into()));
        assert_eq!(d.phase, Phase::Transcribing);
        d.transcribed(1, Ok(" run the tests ".into()));
        assert_eq!(d.heard, Some(Heard { owner: "a1".into(), window: "w3".into(), text: "run the tests".into(), id: 1 }));
        assert_eq!(d.phase, Phase::Idle);
        d.toggle("a1", "w1", vec![]);
        d.toggle("a1", "w1", vec![]);
        d.transcribed(2, Ok("".into()));
        assert_eq!((d.problem.as_deref(), d.note("a1").as_deref(), d.note("a2")), (Some("Heard nothing."), Some("Heard nothing."), None));
        assert_eq!(d.heard.as_ref().map(|h| h.id), Some(1));
    }

    #[test]
    fn a_recording_that_cannot_start_says_why_to_its_own_conversation() {
        let mut d = Dictation::default();
        d.toggle("a1", "w1", vec![]);
        assert_eq!(d.failed(1, "Wheel may not use the microphone."), vec![Effect::Discard]);
        assert_eq!((d.phase.clone(), d.problem_owner.as_deref()), (Phase::Idle, Some("a1")));
        assert_eq!(d.failed(1, "again"), vec![], "a failure after the take ended changes nothing");
    }

    #[test]
    fn a_held_chord_records_from_press_to_release() {
        let mut d = Dictation::default();
        assert!(d.stop("a1", "w").is_empty(), "nothing to stop");
        assert!(!d.start("a1", "w", vec![]).is_empty());
        assert!(d.start("a1", "w", vec![]).is_empty(), "a second press never ends a recording");
        assert!(d.stop("term:p1", "w").is_empty(), "another owner's release ends nothing");
        assert!(matches!(d.stop("a1", "w")[..], [Effect::Finish { .. }]));
        assert_eq!(d.phase, Phase::Transcribing);
    }

    #[test]
    fn words_show_after_the_draft_until_stop_and_cancel_drops_them() {
        let mut d = Dictation::default();
        d.toggle("a1", "w1", vec![]);
        d.words(1, "check the build".into(), "on the".into());
        d.words(0, "stale".into(), String::new());
        d.level(1, 0.5, 1.2);
        let live = d.live_for("a1", "w1").expect("recording here");
        assert_eq!(shown("Then", live), ("Then check the build on the".into(), "Then check the build".len()));
        assert_eq!((d.live_for("a1", "w2"), d.live_for("a2", "w1")), (None, None));
        let mut quieter = d.clone();
        quieter.level(1, 0.1, 1.3);
        assert!(d.same_but_level(&quieter));
        d.cancel();
        assert_eq!((d.live.clone(), d.live_for("a1", "w1")), (Live::default(), None));
    }

    #[test]
    fn dictated_text_follows_the_draft() {
        assert_eq!(dictated("", "run the tests"), "run the tests");
        assert_eq!(dictated("then", "run the tests"), "then run the tests");
        assert_eq!(dictated("then\n", "run the tests"), "then\nrun the tests");
    }

    #[test]
    fn the_prompt_names_the_model_its_size_source_and_folder() {
        let text = prompt(&[PARAKEET], Path::new("/m"));
        for named in ["Parakeet TDT 0.6b v3", "670.6 MB", "huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8", "/m/parakeet"] {
            assert!(text.contains(named), "{named} missing from {text}");
        }
    }
}
