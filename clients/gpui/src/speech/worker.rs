//! The thread that runs the models: the chosen Parakeet TDT 0.6b (v3 or v2) through sherpa-onnx's transducer for
//! speech to text, and Silero VAD for where a voice turn ends. One thread holds both, so a model is
//! loaded once and never runs twice at once; the main thread and the audio threads hand it work
//! over a channel and hear back through the speech entity's.
use super::turn::TurnModel;
use super::{Event, Msg};
use crate::speech_models::{Model, SILERO_VAD, SMART_TURN};
use futures::channel::mpsc::UnboundedSender;
use sherpa_rs::silero_vad::{SileroVad, SileroVadConfig};
use sherpa_rs::transducer::{TransducerConfig, TransducerRecognizer};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};

const RATE: u32 = 16_000;
/// The threads one transcription uses: on this Mac two beat one and four (`docs/voice-mode/index.md` §5.9).
const THREADS: i32 = 2;
/// ONNX Runtime's CPU provider: with this int8 model its Core ML provider loaded in 8.3–9.3 s against 2.8–4.3 s and
/// was no faster per turn (§5.9).
const PROVIDER: &str = "cpu";
/// The samples Silero VAD judges at a time.
const VAD_WINDOW: usize = 512;
/// Audio kept from before the VAD said speech started: it says so a few windows into the first
/// word, which the turn would otherwise lose.
const PREROLL: usize = RATE as usize * 4 / 10;
/// The most audio kept while nobody speaks.
const KEPT: usize = RATE as usize * 2;
/// The pause that ends a phrase: it is transcribed once, and the turn may go on.
const PHRASE_PAUSE: f32 = 0.3;
/// The pause that settles a dictated phrase: longer than voice mode's, so a breath does not end a sentence.
const DICTATION_PAUSE: f32 = 0.6;
/// The most silence dictation keeps before cutting it off as a phrase of its own.
const SILENT_CUT: usize = RATE as usize * 20;
/// The longest pause one message may hold.
const TURN_PAUSE: f32 = 1.2;
/// The speech the VAD needs to hear before it says the person is speaking again.
const MIN_SPEECH: f32 = 0.25;
/// Silence after a phrase that ends the turn: the rest of the pause, and the VAD's time to notice speech.
const TURN_END: usize = ((TURN_PAUSE - PHRASE_PAUSE + MIN_SPEECH) * RATE as f32) as usize;
/// The longest silence that holds open a turn the model hears as unfinished (Pipecat's default).
const HOLD_PAUSE: f32 = 3.0;
/// Silence after a phrase that ends the turn whatever the model heard.
const HOLD_END: usize = ((HOLD_PAUSE - PHRASE_PAUSE) * RATE as f32) as usize;
/// Silence after a phrase at which the model is asked, 0.6 s after the last sound: its verdict on a
/// finished sentence still wavers with less quiet behind it.
const JUDGE_AT: usize = ((0.6 - PHRASE_PAUSE) * RATE as f32) as usize;
/// The audio the end-of-turn model reads.
const HEARD: usize = RATE as usize * 8;
/// New speech between one look at the words of the open phrase and the next.
const LOOK: usize = RATE as usize * 7 / 10;

pub enum Job {
    Load { root: PathBuf, model: Model },
    Transcribe { take: u64, samples: Vec<f32>, root: PathBuf, model: Model },
    VoiceBegin { session: u64, root: PathBuf, model: Model },
    /// Let go of a loaded speech-to-text model, whose folder is going.
    Unload,
    /// `at` is when the last of `samples` was captured, so time spent waiting for this thread counts.
    VoiceAudio { session: u64, samples: Vec<f32>, at: Instant },
    /// Drop a turn half heard (mute).
    VoiceReset,
    VoiceEnd,
    /// Recording `take` starts: its audio follows, and its words go back as they are heard.
    DictationBegin { take: u64, root: PathBuf, model: Model },
    DictationAudio { take: u64, samples: Vec<f32> },
    DictationFinish { take: u64 },
    DictationDiscard,
}

pub struct Worker {
    jobs: Sender<Job>,
}

impl Worker {
    pub fn start(events: UnboundedSender<Msg>) -> Self {
        let (jobs, rx) = channel();
        std::thread::Builder::new()
            .name("wheel-speech".into())
            .spawn(move || run(rx, events))
            .expect("the speech thread starts");
        Worker { jobs }
    }
    pub fn jobs(&self) -> Sender<Job> {
        self.jobs.clone()
    }
    pub fn load(&self, root: PathBuf, model: Model) {
        let _ = self.jobs.send(Job::Load { root, model });
    }
    pub fn transcribe(&self, take: u64, samples: Vec<f32>, root: PathBuf, model: Model) {
        let _ = self.jobs.send(Job::Transcribe { take, samples, root, model });
    }
    pub fn dictation_begin(&self, take: u64, root: PathBuf, model: Model) {
        let _ = self.jobs.send(Job::DictationBegin { take, root, model });
    }
    pub fn dictation_finish(&self, take: u64) {
        let _ = self.jobs.send(Job::DictationFinish { take });
    }
    pub fn dictation_discard(&self) {
        let _ = self.jobs.send(Job::DictationDiscard);
    }
    pub fn voice_begin(&self, session: u64, root: PathBuf, model: Model) {
        let _ = self.jobs.send(Job::VoiceBegin { session, root, model });
    }
    pub fn unload(&self) {
        let _ = self.jobs.send(Job::Unload);
    }
    pub fn voice_reset(&self) {
        let _ = self.jobs.send(Job::VoiceReset);
    }
    pub fn voice_end(&self) {
        let _ = self.jobs.send(Job::VoiceEnd);
    }
}

#[derive(Default)]
struct State {
    recognizer: Option<(PathBuf, Model, TransducerRecognizer)>,
    /// The voice session the VAD listens for, the VAD, samples short of a window, and whether the
    /// VAD heard speech in the last window.
    session: Option<u64>,
    vad: Option<(PathBuf, SileroVad)>,
    partial: Vec<f32>,
    speaking: bool,
    /// What the VAD was fed since its last turn, and the VAD's sample index of its first sample.
    kept: Vec<f32>,
    kept_from: usize,
    turn: Turn,
    /// Whether a turn sounds finished, and the turn's latest audio, which it judges.
    judge: Option<TurnModel>,
    recent: Vec<f32>,
}

/// The turn being spoken: the words of its finished phrases, and what was heard since.
#[derive(Default)]
struct Turn {
    words: String,
    /// Audio and transcribing time of the finished phrases.
    seconds: f32,
    ms: u128,
    /// A phrase has finished, so silence can end the turn.
    open: bool,
    /// Whether the last phrase ended part-way through a sentence, so a longer silence is waited out;
    /// none until the model has been asked.
    unfinished: Option<bool>,
    silent: usize,
    /// Speech since the last look at the open phrase.
    unseen: usize,
    /// A look took longer than the speech it looked for: the model is behind, so the turn's later
    /// words show only as its phrases finish, and looking never delays hearing the turn end.
    behind: bool,
}

impl Turn {
    fn join(&self, more: &str) -> String {
        [self.words.as_str(), more].iter().filter(|w| !w.is_empty()).copied().collect::<Vec<_>>().join(" ")
    }
}

/// One dictation recording: the audio since its last pause, and the words before it.
struct Take {
    take: u64,
    root: PathBuf,
    model: Model,
    /// None when it did not load: the whole recording is then transcribed at its end.
    vad: Option<SileroVad>,
    /// Samples short of a VAD window.
    partial: Vec<f32>,
    /// Every sample since the last cut, `kept[0]` being sample `kept_from`.
    kept: Vec<f32>,
    kept_from: usize,
    words: String,
    open: String,
    /// New speech since the last look, and how much to wait for before the next.
    unseen: usize,
    wait: usize,
    samples: usize,
    ms: u128,
}

fn joined(words: &str, more: &str) -> String {
    [words, more].into_iter().filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}

impl Take {
    /// Cut the first `len` samples kept off as a phrase: its words are settled.
    fn settle(&mut self, len: usize, recognizer: &mut TransducerRecognizer) {
        let len = len.min(self.kept.len());
        if len == 0 {
            return;
        }
        let phrase: Vec<f32> = self.kept.drain(..len).collect();
        self.kept_from += len;
        let started = Instant::now();
        let text = transcribe(recognizer, &phrase);
        self.ms += started.elapsed().as_millis();
        crate::applog::info("speech", &format!("dictation: phrase of {:.1} s settled, {} character(s) in {} ms", len as f32 / RATE as f32, text.chars().count(), started.elapsed().as_millis()));
        self.words = joined(&self.words, &text);
        self.open.clear();
        self.unseen = 0;
    }

    /// Feed `samples`; true when the words to show changed.
    fn hear(&mut self, samples: &[f32], recognizer: &mut TransducerRecognizer) -> bool {
        self.samples += samples.len();
        let Some(vad) = self.vad.as_mut() else {
            self.kept.extend_from_slice(samples);
            return false;
        };
        let before = (self.words.len(), self.open.clone());
        self.partial.extend_from_slice(samples);
        let whole = self.partial.len() / VAD_WINDOW * VAD_WINDOW;
        let windows: Vec<f32> = self.partial.drain(..whole).collect();
        let mut ends = vec![];
        let mut speaking = false;
        for window in windows.chunks(VAD_WINDOW) {
            vad.accept_waveform(window.to_vec());
            self.kept.extend_from_slice(window);
            speaking = vad.is_speech();
            if speaking {
                self.unseen += window.len();
            }
            while !vad.is_empty() {
                let segment = vad.front();
                vad.pop();
                ends.push(segment.start.max(0) as usize + segment.samples.len());
            }
        }
        for end in ends {
            let len = end.saturating_sub(self.kept_from);
            self.settle(len, recognizer);
        }
        if !speaking && self.kept.len() > SILENT_CUT {
            let len = self.kept.len() - PREROLL;
            self.settle(len, recognizer);
        }
        if speaking && self.unseen >= self.wait {
            self.unseen = 0;
            let started = Instant::now();
            self.open = transcribe(recognizer, &self.kept);
            // A model behind the speech looks less often, never not at all.
            self.wait = LOOK.max((started.elapsed().as_secs_f32() * 2. * RATE as f32) as usize);
        }
        before != (self.words.len(), self.open.clone())
    }

    /// The whole recording's words: the settled ones as they were, then what follows them.
    fn finish(mut self, recognizer: &mut TransducerRecognizer) -> (String, u128, f32) {
        let seconds = self.samples as f32 / RATE as f32;
        self.kept.append(&mut self.partial);
        let len = self.kept.len();
        self.settle(len, recognizer);
        (self.words, self.ms, seconds)
    }
}

fn run(jobs: Receiver<Job>, events: UnboundedSender<Msg>) {
    let mut take: Option<Take> = None;
    let mut state = State::default();
    let send = |event: Event| {
        let _ = events.unbounded_send(Msg::Event(event));
    };
    while let Ok(job) = jobs.recv() {
        match job {
            Job::Load { root, model } => {
                if let Err(why) = state.recognizer(&root, &model) {
                    crate::applog::warn("speech", &why.to_string());
                }
            }
            Job::Transcribe { take, samples, root, model } => {
                let seconds = samples.len() as f32 / RATE as f32;
                let started = Instant::now();
                let result = state.recognizer(&root, &model).map(|r| transcribe(r, &samples));
                send(Event::Dictated { take, result, ms: started.elapsed().as_millis(), seconds });
            }
            Job::VoiceBegin { session, root, model } => {
                let started = Instant::now();
                let result = state.recognizer(&root, &model).map(|_| ()).and_then(|()| Ok((vad(&root, PHRASE_PAUSE)?, judge(&root)?))).map(|(vad, judge)| {
                    state.judge = Some(judge);
                    state.vad = Some((root, vad));
                    state.session = Some(session);
                    state.listen_afresh();
                    started.elapsed().as_millis()
                });
                send(Event::VoiceReady { session, result });
            }
            Job::VoiceAudio { session, samples, at } => {
                if state.session == Some(session) {
                    state.hear(session, samples, at, &send);
                }
            }
            Job::VoiceReset => {
                // A fresh VAD, so its sample count starts again with what is kept.
                if let Some((root, _)) = state.vad.take() {
                    state.vad = vad(&root, PHRASE_PAUSE).ok().map(|v| (root, v));
                }
                state.listen_afresh();
            }
            Job::Unload => state.recognizer = None,
            Job::DictationBegin { take: id, root, model } => {
                let vad = state.recognizer(&root, &model).map(|_| ()).and_then(|()| vad(&root, DICTATION_PAUSE));
                if let Err(why) = &vad {
                    crate::applog::warn("speech", &format!("dictation: no live words: {why}"));
                }
                take = Some(Take { take: id, root, model, vad: vad.ok(), partial: vec![], kept: vec![], kept_from: 0, words: String::new(), open: String::new(), unseen: 0, wait: LOOK, samples: 0, ms: 0 });
            }
            Job::DictationAudio { take: id, samples } => {
                if let Some(t) = take.as_mut().filter(|t| t.take == id)
                    && let Ok(recognizer) = state.recognizer(&t.root, &t.model)
                    && t.hear(&samples, recognizer)
                {
                    send(Event::DictationWords { take: id, settled: t.words.clone(), open: t.open.clone() });
                }
            }
            Job::DictationFinish { take: id } => {
                if let Some(t) = take.take().filter(|t| t.take == id) {
                    let seconds = t.samples as f32 / RATE as f32;
                    let (result, ms, seconds) = match state.recognizer(&t.root, &t.model) {
                        Ok(recognizer) => {
                            let (words, ms, seconds) = t.finish(recognizer);
                            (Ok(words), ms, seconds)
                        }
                        Err(why) => (Err(why), 0, seconds),
                    };
                    send(Event::Dictated { take: id, result, ms, seconds });
                }
            }
            Job::DictationDiscard => take = None,
            Job::VoiceEnd => {
                state.session = None;
                state.vad = None;
                state.judge = None;
                state.listen_afresh();
            }
        }
    }
}

impl State {
    fn listen_afresh(&mut self) {
        self.partial.clear();
        self.speaking = false;
        self.kept.clear();
        self.kept_from = 0;
        self.recent.clear();
        self.turn = Turn::default();
    }

    /// `model`, loaded from `root` (again when the folder or the model changed).
    fn recognizer(&mut self, root: &Path, model: &Model) -> Result<&mut TransducerRecognizer, String> {
        if self.recognizer.as_ref().is_none_or(|(from, m, _)| from != root || m != model) {
            self.recognizer = None;
            if !model.on_disk(root) {
                return Err(format!("{} is not in {}", model.name, model.dir(root).display()));
            }
            let started = Instant::now();
            let path = |file: &str| model.path(root, file).to_string_lossy().into_owned();
            let recognizer = TransducerRecognizer::new(TransducerConfig {
                encoder: path("encoder.int8.onnx"),
                decoder: path("decoder.int8.onnx"),
                joiner: path("joiner.int8.onnx"),
                tokens: path("tokens.txt"),
                model_type: "nemo_transducer".into(),
                num_threads: THREADS,
                sample_rate: RATE as i32,
                feature_dim: 80,
                decoding_method: "greedy_search".into(),
                provider: Some(PROVIDER.into()),
                ..Default::default()
            })
            .map_err(|e| format!("{} did not load: {e}", model.name))?;
            crate::applog::info("speech", &format!("{} loaded in {} ms ({THREADS} threads)", model.name, started.elapsed().as_millis()));
            self.recognizer = Some((root.to_owned(), *model, recognizer));
        }
        Ok(&mut self.recognizer.as_mut().expect("loaded above").2)
    }

    /// Feed the VAD. A start of speech, the turn's words so far and each finished turn go back.
    fn hear(&mut self, session: u64, samples: Vec<f32>, at: Instant, send: &impl Fn(Event)) {
        self.partial.extend(samples);
        let whole = self.partial.len() / VAD_WINDOW * VAD_WINDOW;
        let windows: Vec<f32> = self.partial.drain(..whole).collect();
        for (i, window) in windows.chunks(VAD_WINDOW).enumerate() {
            // Audio captured after this window.
            let after = windows.len() - (i + 1) * VAD_WINDOW + self.partial.len();
            let Some((_, vad)) = self.vad.as_mut() else { return };
            vad.accept_waveform(window.to_vec());
            self.kept.extend_from_slice(window);
            self.recent.extend_from_slice(window);
            let speaking = vad.is_speech();
            if speaking && !self.speaking {
                send(Event::HeardStart { session });
            }
            self.speaking = speaking;
            if speaking {
                self.turn.silent = 0;
                self.turn.unseen += window.len();
            }
            while !vad.is_empty() {
                let segment = vad.front();
                vad.pop();
                let phrase = take_turn(&mut self.kept, &mut self.kept_from, segment.start.max(0) as usize, segment.samples.len());
                let started = Instant::now();
                if let Some((_, _, r)) = self.recognizer.as_mut() {
                    self.turn.words = self.turn.join(&transcribe(r, &phrase));
                }
                self.turn.ms += started.elapsed().as_millis();
                self.turn.seconds += phrase.len() as f32 / RATE as f32;
                self.turn.open = true;
                self.turn.silent = 0;
                self.turn.unseen = 0;
                send(Event::Partial { session, text: self.turn.words.clone(), settled: self.turn.words.len() });
                self.turn.unfinished = None;
                // Counted from the phrase's last sound, `PHRASE_PAUSE` before the VAD reported it.
                let since = at.elapsed() + Duration::from_secs_f32(PHRASE_PAUSE + after as f32 / RATE as f32);
                crate::applog::info("speech", &format!("voice: phrase words {} ms after it ended, from {:.1} s", since.as_millis(), phrase.len() as f32 / RATE as f32));
            }
            if !speaking && self.turn.open {
                self.turn.silent += window.len();
                if self.turn.silent >= JUDGE_AT && self.turn.unfinished.is_none() {
                    self.turn.unfinished = Some(self.judge.as_ref().is_some_and(|judge| unfinished(judge, &self.recent)));
                }
                if self.turn.silent >= HOLD_END || (self.turn.silent >= TURN_END && self.turn.unfinished != Some(true)) {
                    let turn = std::mem::take(&mut self.turn);
                    self.recent.clear();
                    send(Event::TurnEnded { session });
                    let result = match self.recognizer {
                        Some(_) => Ok(turn.words),
                        None => Err("the speech model is not loaded".into()),
                    };
                    // The VAD reports a phrase `PHRASE_PAUSE` into the silence; `silent` counts on.
                    let quiet = PHRASE_PAUSE + (turn.silent + after) as f32 / RATE as f32;
                    let stopped = at.checked_sub(Duration::from_secs_f32(quiet)).unwrap_or(at);
                    send(Event::Said { session, result, ms: turn.ms, seconds: turn.seconds, stopped });
                }
            }
            // Outside a turn only its run-up is kept; inside one, what the model reads.
            let most = if speaking || self.turn.open { HEARD } else { PREROLL };
            let old = self.recent.len().saturating_sub(most);
            self.recent.drain(..old);
            if !self.speaking && self.kept.len() > KEPT {
                let drop = self.kept.len() - PREROLL;
                self.kept.drain(..drop);
                self.kept_from += drop;
            }
        }
        if self.speaking && !self.turn.behind && self.turn.unseen >= LOOK {
            self.turn.unseen = 0;
            if let Some((_, _, r)) = self.recognizer.as_mut() {
                let started = Instant::now();
                let text = transcribe(r, &self.kept);
                let took = started.elapsed();
                if took.as_secs_f32() > LOOK as f32 / RATE as f32 {
                    self.turn.behind = true;
                    crate::applog::info("speech", &format!("voice: live words paused for this turn, a look at {:.1} s took {} ms", self.kept.len() as f32 / RATE as f32, took.as_millis()));
                }
                send(Event::Partial { session, text: self.turn.join(&text), settled: self.turn.words.len() });
                log_live_words(at, self.kept.len());
            }
        }
    }
}

/// One line per live preview: how long after its audio was captured the words were out.
fn log_live_words(at: Instant, samples: usize) {
    crate::applog::info("speech", &format!("voice: live words {} ms after the audio, from {:.1} s", at.elapsed().as_millis(), samples as f32 / RATE as f32));
}

/// The turn the VAD found at `start` for `len` samples, from what was kept (`kept[0]` being sample
/// `kept_from`), with up to `PREROLL` before it; what came before its end is dropped.
fn take_turn(kept: &mut Vec<f32>, kept_from: &mut usize, start: usize, len: usize) -> Vec<f32> {
    let from = start.saturating_sub(PREROLL).max(*kept_from) - *kept_from;
    let to = (start + len).saturating_sub(*kept_from).min(kept.len());
    let turn = kept.get(from..to).map(<[f32]>::to_vec).unwrap_or_default();
    kept.drain(..to);
    *kept_from += to;
    turn
}

/// Parakeet refuses less than a second of audio; silence after the words changes nothing.
fn transcribe(recognizer: &mut TransducerRecognizer, samples: &[f32]) -> String {
    let mut padded = samples.to_vec();
    if padded.len() < RATE as usize {
        padded.resize(RATE as usize, 0.);
    }
    recognizer.transcribe(RATE, &padded).trim().to_owned()
}

fn judge(root: &Path) -> Result<TurnModel, String> {
    if !SMART_TURN.on_disk(root) {
        return Err(format!("{} is not in {}", SMART_TURN.name, SMART_TURN.dir(root).display()));
    }
    TurnModel::load(&SMART_TURN.path(root, SMART_TURN.files[0].name)).map_err(|e| format!("{} did not load: {e}", SMART_TURN.name))
}

/// Whether `audio` breaks off part-way. A model that fails leaves the silence timer alone to end turns.
fn unfinished(judge: &TurnModel, audio: &[f32]) -> bool {
    let started = Instant::now();
    match judge.finished(audio) {
        Ok(p) => {
            crate::applog::info("speech", &format!("voice: turn finished {p:.2} from {:.1} s in {} ms", audio.len() as f32 / RATE as f32, started.elapsed().as_millis()));
            p <= 0.5
        }
        Err(why) => {
            crate::applog::warn("speech", &format!("voice: could not judge the turn: {why}"));
            false
        }
    }
}

fn vad(root: &Path, pause: f32) -> Result<SileroVad, String> {
    if !SILERO_VAD.on_disk(root) {
        return Err(format!("{} is not in {}", SILERO_VAD.name, SILERO_VAD.dir(root).display()));
    }
    SileroVad::new(
        SileroVadConfig {
            model: SILERO_VAD.path(root, "silero_vad.onnx").to_string_lossy().into_owned(),
            threshold: 0.5,
            min_silence_duration: pause,
            min_speech_duration: MIN_SPEECH,
            // The default ends a turn after half a second of speech.
            // A cut here ends a phrase, never the turn.
            max_speech_duration: 15.,
            sample_rate: RATE,
            window_size: VAD_WINDOW as i32,
            provider: Some(PROVIDER.into()),
            ..Default::default()
        },
        60.,
    )
    .map_err(|e| format!("{} did not load: {e}", SILERO_VAD.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_keeps_the_audio_just_before_the_vad_heard_it() {
        // Sample i holds i; the first 1000 samples were dropped earlier.
        let mut kept: Vec<f32> = (1000..30_000).map(|i| i as f32).collect();
        let mut from = 1000;
        let turn = take_turn(&mut kept, &mut from, 10_000, 5_000);
        assert_eq!(turn.first(), Some(&((10_000 - PREROLL) as f32)));
        assert_eq!(turn.last(), Some(&14_999.));
        assert_eq!((from, kept.first()), (15_000, Some(&15_000.)));
        // A turn starting inside the pre-roll of what is left starts at what is left.
        let turn = take_turn(&mut kept, &mut from, 15_100, 100);
        assert_eq!((turn.first(), turn.len()), (Some(&15_000.), 200));
    }

    /// The turns the real VAD finds in `speech`, `pause` seconds of silence, `speech` again.
    fn turns(root: &Path, speech: &[f32], pause: f32) -> usize {
        let mut state = State { vad: Some((root.to_owned(), vad(root, PHRASE_PAUSE).unwrap())), ..Default::default() };
        let mut audio = speech.to_vec();
        audio.resize(audio.len() + (pause * RATE as f32) as usize, 0.);
        audio.extend_from_slice(speech);
        audio.resize(audio.len() + 2 * RATE as usize, 0.);
        let ended = std::cell::Cell::new(0);
        for buffer in audio.chunks(1600) {
            state.hear(1, buffer.to_vec(), Instant::now(), &|event| {
                if matches!(event, Event::TurnEnded { .. }) {
                    ended.set(ended.get() + 1);
                }
            });
        }
        ended.get()
    }

    /// Needs `WHEEL_TEST_SPEECH_MODELS` and `WHEEL_TEST_TURNS`, a folder of 16 kHz `say` clips named
    /// `cut*.wav` (broken off) and `full*.wav`.
    #[test]
    #[ignore]
    fn a_sentence_broken_off_holds_the_turn_and_a_finished_one_does_not() {
        let root = PathBuf::from(std::env::var("WHEEL_TEST_SPEECH_MODELS").expect("WHEEL_TEST_SPEECH_MODELS"));
        let clips = PathBuf::from(std::env::var("WHEEL_TEST_TURNS").expect("WHEEL_TEST_TURNS"));
        for entry in std::fs::read_dir(&clips).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            if !name.ends_with(".wav") {
                continue;
            }
            let mut audio = crate::speech::audio::Mic::from_file(&path, None).unwrap().stop();
            audio.resize(audio.len() + 4 * RATE as usize, 0.);
            let mut state = State { vad: Some((root.clone(), vad(&root, PHRASE_PAUSE).unwrap())), judge: Some(judge(&root).unwrap()), ..Default::default() };
            // Samples fed when the turn ended.
            let (fed, ended) = (std::cell::Cell::new(0), std::cell::Cell::new(0));
            for buffer in audio.chunks(1600) {
                fed.set(fed.get() + buffer.len());
                state.hear(1, buffer.to_vec(), Instant::now(), &|event| {
                    if matches!(event, Event::TurnEnded { .. }) {
                        ended.set(fed.get());
                    }
                });
            }
            let quiet = (ended.get() as f32 - (audio.len() - 4 * RATE as usize) as f32) / RATE as f32;
            assert_eq!(quiet > 2., name.starts_with("cut"), "{name} ended after {quiet:.1} s of silence");
        }
    }

    /// Needs `WHEEL_TEST_SPEECH_MODELS` and `WHEEL_TEST_CLIP` (a 16 kHz `say` clip).
    #[test]
    #[ignore]
    fn a_short_pause_stays_in_one_turn_and_a_long_one_ends_it() {
        let root = PathBuf::from(std::env::var("WHEEL_TEST_SPEECH_MODELS").expect("WHEEL_TEST_SPEECH_MODELS"));
        let clip = PathBuf::from(std::env::var("WHEEL_TEST_CLIP").expect("WHEEL_TEST_CLIP"));
        let samples = crate::speech::audio::Mic::from_file(&clip, None).unwrap().stop();
        let start = samples.iter().position(|s| s.abs() > 0.02).expect("the clip has speech");
        let speech = &samples[start..start + RATE as usize * 3 / 2];
        for pause in [0.2, 0.45, 0.8, 1.1] {
            assert_eq!(turns(&root, speech, pause), 1, "a {pause} s pause split the message");
        }
        assert_eq!(turns(&root, speech, 1.8), 2);
    }
}
