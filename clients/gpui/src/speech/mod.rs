//! Speech on this Mac, for every window: the composer's dictation and voice mode's audio, in Rust
//! (ADR-0056). One app-wide entity holds their state (`wheel_gpui_core::dictation` and `::voice`,
//! where the rules and their tests live) and runs what the state asks for: the microphone and the
//! system voice through AVFoundation (`audio`), Parakeet and Silero VAD through sherpa-onnx on a
//! worker thread (`worker`), and the models' download (`download`). Windows send it commands
//! through `send` and observe the entity; only the window that pressed takes dictated text, and
//! only the window holding the voice session acts on what the person said.
mod audio;
mod download;
mod turn;
mod worker;

use crate::dictation::{self, Dictation};
use crate::speech_models::{self, VOICE_ONLY};
use crate::speech_settings::{self, Manage};
use crate::voice::{self, Owner, Voice};
use futures::StreamExt as _;
use futures::channel::mpsc::{UnboundedSender, unbounded};
use gpui::{App, AppContext as _, Entity, Global};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// What a window asks of speech.
#[derive(Debug)]
pub enum Cmd {
    /// The microphone in `agent`'s composer, pressed in `window`.
    DictationToggle { agent: String, window: String },
    /// The dictate chord went down over `agent` (or a terminal, `term:<pane>`), and was let go.
    DictationStart { agent: String, window: String },
    DictationStop { agent: String, window: String },
    DictationDismiss { agent: String },
    DictationDownload,
    DictationCancel,
    /// Load Parakeet ahead of the first press, when it is on the Mac.
    DictationPrepare,
    VoiceStart(Owner),
    VoiceStop(Owner),
    VoiceDownload,
    VoiceMute(bool),
    VoiceInterrupt,
    /// Whether the voiced agent is working.
    VoiceWorking(bool),
    /// The window sent the turn the person said; `reached` is false when no link to wheeld took it.
    VoiceSent { reached: bool },
    /// Whether wheeld took that turn.
    VoiceAccepted(bool),
    /// Whether wheeld's voice agent is up.
    VoiceLine(crate::voice::Line),
    /// The link to the voiced agent's wheeld dropped.
    VoiceLost,
    /// The voiced agent stopped working.
    VoiceIdle,
    /// The agent's finished reply, as Markdown.
    VoiceSpeak(String),
    /// A chunk of what the voice agent says for the voiced agent's turn (`voice_said`).
    VoiceSaid { turn: u64, text: String, done: bool, reply: bool },
    /// Settings › Speech: download (or redownload), remove, cancel, and pick the speech-to-text
    /// model, each naming a model by its folder.
    ModelDownload(&'static str),
    ModelRemove(&'static str),
    ModelCancel,
    ModelChoose(&'static str),
    /// Settings › Speech: speak a sample reply in voice mode's voice.
    VoicePreview,
    /// Settings › Speech was opened: read the installed voices again.
    VoicesList,
    /// Settings › Speech: speak in this voice (an identifier from the list).
    VoiceChoose(String),
}

/// What a download is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Dictation,
    Voice,
    /// One model, from Settings › Speech.
    Settings,
}

/// What the audio thread, the worker and the download tell the entity.
pub enum Event {
    Permission { granted: bool, purpose: Purpose, run: u64 },
    Progress { purpose: Purpose, fraction: f64 },
    Downloaded { purpose: Purpose, result: Result<(), String> },
    Dictated { take: u64, result: Result<String, String>, ms: u128, seconds: f32 },
    /// The models for voice `session` loaded, or did not.
    VoiceReady { session: u64, result: Result<u128, String> },
    InputLevel(f32),
    OutputLevel(f32),
    /// Dictation's recording `take` so far.
    DictationWords { take: u64, settled: String, open: String },
    DictationLevel { take: u64, level: f32, seconds: f32 },
    HeardStart { session: u64 },
    /// The words of the turn still being spoken; the first `settled` bytes no longer change.
    Partial { session: u64, text: String, settled: usize },
    TurnEnded { session: u64 },
    /// `stopped` is when the person's speech ended.
    Said { session: u64, result: Result<String, String>, ms: u128, seconds: f32, stopped: Instant },
    /// A buffer of speech `speech` the synthesizer wrote, to play on the main thread.
    SpeechBuffer { speech: u64, buffer: audio::SendBuffer },
    BufferPlayed { speech: u64 },
    SpeechWritten { utterance: usize },
}

pub enum Msg {
    Cmd(Cmd),
    Event(Event),
}

static SENDER: OnceLock<UnboundedSender<Msg>> = OnceLock::new();

/// Ask speech for `cmd`. Before `init` (no window yet) it is dropped.
pub fn send(cmd: Cmd) {
    if let Some(tx) = SENDER.get() {
        let _ = tx.unbounded_send(Msg::Cmd(cmd));
    }
}

fn log(line: String) {
    crate::applog::info("speech", &line);
}

/// The app's speech entity, which windows observe.
pub struct SpeechGlobal(pub Entity<Speech>);
impl Global for SpeechGlobal {}

/// Make the entity and the task that feeds it, once.
pub fn init(cx: &mut App) {
    if cx.has_global::<SpeechGlobal>() {
        return;
    }
    let (tx, mut rx) = unbounded::<Msg>();
    let _ = SENDER.set(tx.clone());
    let entity = cx.new(|_| Speech::new(tx));
    cx.set_global(SpeechGlobal(entity.clone()));
    let weak = entity.downgrade();
    cx.spawn(async move |cx| {
        while let Some(msg) = rx.next().await {
            let open = weak.update(cx, |speech, cx| {
                if speech.handle(msg) {
                    cx.notify();
                }
            });
            if open.is_err() {
                break;
            }
        }
    })
    .detach();
}

/// The entity, once `init` made it.
pub fn entity(cx: &App) -> Option<Entity<Speech>> {
    cx.try_global::<SpeechGlobal>().map(|g| g.0.clone())
}

pub struct Speech {
    pub dictation: Dictation,
    pub voice: Voice,
    pub manage: Manage,
    tx: UnboundedSender<Msg>,
    worker: worker::Worker,
    mic: Option<audio::Mic>,
    voice_audio: Option<audio::VoiceAudio>,
    downloading: Option<(Purpose, Arc<AtomicBool>)>,
    preview: Option<audio::Preview>,
    epoch: Instant,
    /// When the person stopped saying the turn last heard, and the turn sent last.
    stopped: Option<Instant>,
    sending: Option<Instant>,
}

impl Speech {
    fn new(tx: UnboundedSender<Msg>) -> Self {
        let worker = worker::Worker::start(tx.clone());
        let manage = Manage { chosen: speech_models::chosen(&speech_models::root()), voice_id: speech_settings::voice(&speech_models::root()), ..Default::default() };
        Speech { dictation: Dictation::default(), voice: Voice::default(), manage, tx, worker, mic: None, voice_audio: None, downloading: None, preview: None, epoch: Instant::now(), stopped: None, sending: None }
    }

    /// Take one message; true when what windows show changed.
    fn handle(&mut self, msg: Msg) -> bool {
        let changed = match msg {
            Msg::Cmd(cmd) => self.command(cmd),
            Msg::Event(event) => self.event(event),
        };
        if let Some(audio) = self.voice_audio.as_mut() {
            audio.set_working_sound(self.voice.cue());
        }
        changed
    }

    fn command(&mut self, cmd: Cmd) -> bool {
        let root = speech_models::root();
        let stt = self.manage.chosen;
        // Dictation and voice mode never hold the microphone together: the second to ask is refused.
        let refused = match &cmd {
            Cmd::DictationToggle { .. } | Cmd::DictationStart { .. } => self.voice.owner.is_some() && !self.dictation.holds_mic(),
            Cmd::VoiceStart(_) => self.dictation.holds_mic(),
            _ => false,
        };
        if refused {
            log("speech: refused, the microphone is in use".into());
            return false;
        }
        match cmd {
            Cmd::DictationToggle { agent, window } => {
                let missing = dictation_missing(&agent, stt, &root);
                let effects = self.dictation.toggle(&agent, &window, missing);
                self.run_dictation(effects);
            }
            Cmd::DictationStart { agent, window } => {
                let missing = dictation_missing(&agent, stt, &root);
                let effects = self.dictation.start(&agent, &window, missing);
                self.run_dictation(effects);
            }
            Cmd::DictationStop { agent, window } => {
                let effects = self.dictation.stop(&agent, &window);
                self.run_dictation(effects);
            }
            Cmd::DictationDismiss { agent } => self.dictation.dismiss(&agent),
            Cmd::DictationDownload => {
                let effects = self.dictation.download();
                self.run_dictation(effects);
            }
            Cmd::DictationCancel => {
                let effects = self.dictation.cancel();
                self.run_dictation(effects);
            }
            Cmd::DictationPrepare => {
                if stt.on_disk(&root) {
                    self.worker.load(root, stt);
                }
                return false;
            }
            Cmd::VoiceStart(owner) => {
                log(format!("voice: open for {} in window {}", owner.agent, owner.window));
                let effects = self.voice.start(owner, stt.on_disk(&root) && VOICE_ONLY.iter().all(|m| m.on_disk(&root)));
                self.run_voice(effects);
            }
            Cmd::VoiceStop(owner) => {
                let effects = self.voice.stop(&owner);
                if effects.is_empty() {
                    log(format!("voice: a stop from window {} for {} left voice with {:?}", owner.window, owner.agent, self.voice.owner));
                }
                self.run_voice(effects);
            }
            Cmd::VoiceDownload => {
                let effects = self.voice.download();
                self.run_voice(effects);
            }
            Cmd::VoiceMute(on) => {
                let effects = self.voice.set_muted(on);
                self.run_voice(effects);
            }
            Cmd::VoiceInterrupt => {
                let effects = self.voice.interrupt();
                if !effects.is_empty() {
                    log("voice: interrupted".into());
                }
                self.run_voice(effects);
            }
            Cmd::VoiceWorking(on) => self.voice.set_working(on),
            Cmd::VoiceSent { reached } => {
                self.sending = self.stopped.take().filter(|_| reached);
                let effects = self.voice.sent();
                self.run_voice(effects);
            }
            Cmd::VoiceAccepted(ok) => {
                if let Some(stopped) = self.sending.take() {
                    log(format!("voice: wheeld {} the turn {} ms after the person stopped", if ok { "accepted" } else { "refused" }, stopped.elapsed().as_millis()));
                }
                self.voice.accepted(ok);
            }
            Cmd::VoiceLine(line) => self.voice.set_line(line),
            Cmd::VoiceLost => self.voice.lost(),
            Cmd::VoiceIdle => self.voice.idle(),
            Cmd::VoiceSpeak(reply) => {
                let effects = self.voice.speak(&reply);
                self.run_voice(effects);
            }
            Cmd::VoiceSaid { turn, text, done, reply } => {
                let effects = self.voice.voice_said(turn, &text, done, reply);
                self.run_voice(effects);
            }
            Cmd::ModelDownload(folder) | Cmd::ModelRemove(folder) | Cmd::ModelChoose(folder) if speech_models::named(folder).is_none() => {
                log(format!("settings: no model in folder {folder}"));
                return false;
            }
            Cmd::ModelDownload(folder) => {
                let effects = self.manage.download(speech_models::named(folder).expect("checked above"), &self.dictation, &self.voice);
                self.run_manage(effects);
            }
            Cmd::ModelRemove(folder) => {
                let effects = self.manage.remove(speech_models::named(folder).expect("checked above"), &self.dictation, &self.voice);
                self.run_manage(effects);
            }
            Cmd::VoicesList => {
                (self.manage.voices, self.manage.language, self.manage.default_voice) = audio::installed_voices();
                log(format!("settings: {} voices for {}, picked {:?}", self.manage.voices.len(), self.manage.language, self.manage.picked_voice().map(|v| &v.id)));
            }
            Cmd::VoiceChoose(id) => {
                if !self.manage.voices.iter().any(|v| v.id == id) {
                    log(format!("settings: no voice {id}"));
                    return false;
                }
                match speech_settings::choose_voice(&root, &id) {
                    Ok(()) => {
                        log(format!("settings: voice {id}"));
                        self.manage.voice_id = Some(id);
                    }
                    Err(why) => self.manage.problem = Some(why),
                }
            }
            Cmd::VoicePreview => {
                if self.voice.phase != voice::Phase::Off {
                    log("voice preview refused: voice mode is on".into());
                    return false;
                }
                log("voice preview: speaking the sample reply".into());
                self.preview.get_or_insert_with(audio::Preview::new).speak(speech_settings::SAMPLE_REPLY, self.manage.voice_id.as_deref());
                return false;
            }
            Cmd::ModelCancel => {
                let effects = self.manage.cancel();
                self.run_manage(effects);
            }
            Cmd::ModelChoose(folder) => {
                let model = speech_models::named(folder).expect("checked above");
                let effects = self.manage.choose(model, model.on_disk(&root), &self.dictation, &self.voice);
                self.run_manage(effects);
            }
        }
        if let Some(problem) = &self.manage.problem {
            log(format!("settings: {problem}"));
        }
        true
    }

    fn event(&mut self, event: Event) -> bool {
        match event {
            Event::Permission { granted, purpose: Purpose::Dictation, run } => {
                if !granted {
                    let effects = self.dictation.failed(run, audio::DENIED);
                    self.run_dictation(effects);
                } else if self.dictation.phase == dictation::Phase::Recording {
                    self.open_mic(run);
                }
            }
            Event::Permission { granted, purpose: Purpose::Voice, run } => {
                if granted {
                    self.open_voice_audio(run);
                } else {
                    let effects = self.voice.start_failed(run, audio::DENIED);
                    self.run_voice(effects);
                }
            }
            // Settings downloads ask for no microphone.
            Event::Permission { purpose: Purpose::Settings, .. } => return false,
            Event::Progress { purpose, fraction } => match purpose {
                Purpose::Dictation => self.dictation.progress(fraction),
                Purpose::Voice => self.voice.progress(fraction),
                Purpose::Settings => self.manage.progress(fraction),
            },
            Event::Downloaded { purpose, result } => {
                if self.downloading.as_ref().is_some_and(|(p, _)| *p == purpose) {
                    self.downloading = None;
                }
                log(format!("download for {purpose:?}: {}", result.as_ref().map_or_else(|e| e.clone(), |()| "done".into())));
                match purpose {
                    Purpose::Dictation => {
                        let effects = self.dictation.downloaded(result);
                        self.run_dictation(effects);
                    }
                    Purpose::Voice => {
                        let effects = self.voice.downloaded(result);
                        self.run_voice(effects);
                    }
                    Purpose::Settings => {
                        let effects = self.manage.downloaded(result, &self.dictation, &self.voice);
                        self.run_manage(effects);
                    }
                }
            }
            Event::Dictated { take, result, ms, seconds } => {
                match &result {
                    Ok(text) => log(format!("dictation: {} character(s) from {seconds:.1} s of audio in {ms} ms", text.trim().chars().count())),
                    Err(why) => log(format!("dictation: could not transcribe: {why}")),
                }
                self.dictation.transcribed(take, result);
            }
            Event::VoiceReady { session, result } => match result {
                Ok(ms) => {
                    log(format!("voice: models ready for session {session} in {ms} ms"));
                    self.ask_voice_audio(session);
                }
                Err(why) => {
                    let effects = self.voice.start_failed(session, &why);
                    self.run_voice(effects);
                }
            },
            Event::DictationWords { take, settled, open } => self.dictation.words(take, settled, open),
            Event::DictationLevel { take, level, seconds } => self.dictation.level(take, level, seconds),
            Event::InputLevel(rms) => return self.voice.input_level(rms, self.epoch.elapsed().as_millis() as u64),
            Event::OutputLevel(rms) => return self.voice.output_level(rms, self.epoch.elapsed().as_millis() as u64),
            Event::HeardStart { session } => {
                let effects = self.voice.heard_start(session);
                self.run_voice(effects);
            }
            Event::Partial { session, text, settled } => {
                let Some(effects) = self.voice.partial(session, text, settled) else { return false };
                if effects.contains(&voice::Effect::Silence) {
                    log("voice: quieted by words heard over the reply".into());
                }
                self.run_voice(effects);
            }
            Event::TurnEnded { session } => self.voice.turn_ended(session),
            Event::Said { session, result, ms, seconds, stopped } => {
                match &result {
                    Ok(text) => log(format!("voice: heard {} character(s) from {seconds:.1} s of audio, transcribed in {ms} ms, out {} ms after the person stopped", text.trim().chars().count(), stopped.elapsed().as_millis())),
                    Err(why) => log(format!("voice: could not transcribe: {why}")),
                }
                let said = self.voice.said_count();
                let effects = self.voice.transcribed(session, result);
                // Only a turn to send is timed, not a command, a filler or a noise.
                if self.voice.said_count() != said {
                    self.stopped = Some(stopped);
                }
                self.run_voice(effects);
            }
            Event::SpeechBuffer { speech, buffer } => {
                if let Some(audio) = self.voice_audio.as_mut() {
                    audio.play(speech, buffer, &self.tx);
                }
                return false;
            }
            Event::SpeechWritten { utterance } => {
                let Some(speech) = self.voice_audio.as_mut().and_then(|a| a.written(utterance)) else { return false };
                let effects = self.voice.spoke(speech);
                self.run_voice(effects);
            }
            Event::BufferPlayed { speech } => {
                let Some(speech) = self.voice_audio.as_mut().and_then(|a| a.played(speech)) else { return false };
                let effects = self.voice.spoke(speech);
                self.run_voice(effects);
            }
        }
        true
    }

    fn run_dictation(&mut self, effects: Vec<dictation::Effect>) {
        let root = speech_models::root();
        for effect in effects {
            match effect {
                dictation::Effect::Record { take } => self.ask_mic(take),
                dictation::Effect::Finish { take } => {
                    // A composer's recording has been heard as it went; a terminal's is transcribed whole.
                    let live = self.mic.as_ref().is_some_and(audio::Mic::live);
                    let samples = self.mic.take().map(audio::Mic::stop).unwrap_or_default();
                    if live {
                        self.worker.dictation_finish(take);
                    } else {
                        log(format!("dictation: {} samples ({:.1} s) to transcribe", samples.len(), samples.len() as f32 / 16_000.));
                        self.worker.transcribe(take, samples, root.clone(), self.manage.chosen);
                    }
                }
                dictation::Effect::Discard => {
                    if let Some(mic) = self.mic.take() {
                        mic.stop();
                    }
                    self.worker.dictation_discard();
                }
                dictation::Effect::Download => self.download(Purpose::Dictation, self.dictation.needs.clone()),
                dictation::Effect::CancelDownload => self.cancel_download(Purpose::Dictation),
                dictation::Effect::Load => self.worker.load(root.clone(), self.manage.chosen),
            }
        }
    }

    fn run_voice(&mut self, effects: Vec<voice::Effect>) {
        for effect in effects {
            match effect {
                voice::Effect::StartAudio { session } => self.worker.voice_begin(session, speech_models::root(), self.manage.chosen),
                voice::Effect::StopAudio => {
                    if let Some(audio) = self.voice_audio.take() {
                        log(format!("voice: microphone closed, loudest level {:.4}", audio.loudest()));
                        audio.stop();
                    }
                    self.worker.voice_end();
                }
                voice::Effect::Download => {
                    let missing = [self.manage.chosen].into_iter().chain(VOICE_ONLY).filter(|m| !m.on_disk(&speech_models::root())).collect();
                    self.download(Purpose::Voice, missing);
                }
                voice::Effect::CancelDownload => self.cancel_download(Purpose::Voice),
                voice::Effect::Speak { text, speech } => {
                    log(format!("voice: speaking {} character(s)", text.chars().count()));
                    if let Some(audio) = self.voice_audio.as_mut() {
                        audio.speak(&text, self.manage.voice_id.as_deref(), speech, &self.tx);
                    }
                }
                voice::Effect::Silence => {
                    if let Some(audio) = self.voice_audio.as_mut() {
                        audio.silence();
                    }
                }
                voice::Effect::Duck(on) => {
                    if let Some(audio) = self.voice_audio.as_ref() {
                        audio.duck(on);
                    }
                }
                voice::Effect::Mute(on) => {
                    if let Some(audio) = self.voice_audio.as_ref() {
                        audio.set_muted(on);
                    }
                    self.worker.voice_reset();
                }
            }
        }
    }

    fn run_manage(&mut self, effects: Vec<speech_settings::Effect>) {
        let root = speech_models::root();
        for effect in effects {
            match effect {
                speech_settings::Effect::Download(model) => self.download(Purpose::Settings, vec![model]),
                speech_settings::Effect::CancelDownload => self.cancel_download(Purpose::Settings),
                speech_settings::Effect::Remove(model) => {
                    if model == self.manage.chosen {
                        self.worker.unload();
                    }
                    let result = speech_models::remove(&root, &model);
                    log(format!("settings: removed {} from {}: {}", model.name, model.dir(&root).display(), result.as_ref().map_or_else(|e| e.clone(), |()| "done".into())));
                    self.manage.problem = result.err();
                }
                speech_settings::Effect::Save(model) => {
                    let result = speech_models::choose(&root, &model);
                    log(format!("settings: speech to text is {} ({})", model.name, result.as_ref().map_or_else(|e| e.clone(), |()| "saved".into())));
                    self.manage.problem = result.err();
                    // The model chosen before is let go; the next press loads this one.
                    self.worker.unload();
                }
            }
        }
    }

    /// Record `take`: from the stand-in file a check names, else from the microphone once the
    /// person allows it.
    fn ask_mic(&mut self, take: u64) {
        if stand_in("WHEEL_DICTATION_FILE").is_some() {
            return self.open_mic(take);
        }
        match audio::permission() {
            audio::Permission::Granted => self.open_mic(take),
            audio::Permission::Denied => {
                let effects = self.dictation.failed(take, audio::DENIED);
                self.run_dictation(effects);
            }
            audio::Permission::Undetermined => audio::request_permission(self.tx.clone(), Purpose::Dictation, take),
        }
    }

    fn open_mic(&mut self, take: u64) {
        let into_terminal = self.dictation.owner.as_deref().is_some_and(|o| o.starts_with("term:"));
        let live = (!into_terminal).then(|| {
            self.worker.dictation_begin(take, speech_models::root(), self.manage.chosen);
            audio::Live { take, events: self.tx.clone(), worker: self.worker.jobs() }
        });
        let opened = match stand_in("WHEEL_DICTATION_FILE") {
            Some(file) => audio::Mic::from_file(&file, live),
            None => audio::Mic::open(live),
        };
        match opened {
            Ok(mic) => {
                log(format!("dictation: recording take {take}"));
                self.mic = Some(mic);
            }
            Err(why) => {
                let effects = self.dictation.failed(take, &why);
                self.run_dictation(effects);
            }
        }
    }

    /// The models for `session` are loaded: open the audio, asking for the microphone first.
    fn ask_voice_audio(&mut self, session: u64) {
        if stand_in("WHEEL_VOICE_FILE").is_some() {
            return self.open_voice_audio(session);
        }
        match audio::permission() {
            audio::Permission::Granted => self.open_voice_audio(session),
            audio::Permission::Denied => {
                let effects = self.voice.start_failed(session, audio::DENIED);
                self.run_voice(effects);
            }
            audio::Permission::Undetermined => audio::request_permission(self.tx.clone(), Purpose::Voice, session),
        }
    }

    fn open_voice_audio(&mut self, session: u64) {
        if self.voice.phase != voice::Phase::Starting {
            return;
        }
        let silent = std::env::var("WHEEL_VOICE_SILENT").is_ok_and(|v| v == "1");
        match audio::VoiceAudio::start(stand_in("WHEEL_VOICE_FILE"), silent, session, self.tx.clone(), self.worker.jobs()) {
            Ok(audio) => {
                self.voice_audio = Some(audio);
                self.voice.started(session);
                log(format!("voice: listening, session {session}"));
            }
            Err(why) => {
                let effects = self.voice.start_failed(session, &why);
                self.run_voice(effects);
            }
        }
    }

    fn download(&mut self, purpose: Purpose, models: Vec<speech_models::Model>) {
        if let Some((running, _)) = &self.downloading {
            log(format!("download for {purpose:?} refused: the one for {running:?} is running"));
            let _ = self.tx.unbounded_send(Msg::Event(Event::Downloaded { purpose, result: Err("another download is running".into()) }));
            return;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        self.downloading = Some((purpose, cancel.clone()));
        let root = speech_models::root();
        log(format!("downloading {} into {}", models.iter().map(|m| m.described()).collect::<Vec<_>>().join(" and "), root.display()));
        download::spawn(models, root, purpose, self.tx.clone(), cancel);
    }

    fn cancel_download(&mut self, purpose: Purpose) {
        if let Some((p, cancel)) = &self.downloading
            && *p == purpose
        {
            cancel.store(true, Ordering::Relaxed);
        }
    }
}

/// The models `owner`'s dictation still needs: the speech-to-text one, and for a composer, whose
/// words show as they are said, the pause detector.
fn dictation_missing(owner: &str, stt: speech_models::Model, root: &std::path::Path) -> Vec<speech_models::Model> {
    let detector = (!owner.starts_with("term:")).then_some(speech_models::SILERO_VAD);
    [stt].into_iter().chain(detector).filter(|m| !m.on_disk(root)).collect()
}

/// A WAV file a check names to stand in for the microphone.
fn stand_in(var: &str) -> Option<PathBuf> {
    std::env::var_os(var).filter(|v| !v.is_empty()).map(PathBuf::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::channel::mpsc::UnboundedReceiver;
    use std::time::Duration;

    /// The next event, waiting up to `secs`.
    fn next(rx: &mut UnboundedReceiver<Msg>, secs: u64) -> Option<Event> {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            if let Ok(Msg::Event(e)) = rx.try_recv() {
                return Some(e);
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    /// The Mac audio path against the real models: a spoken clip transcribed for dictation, and the
    /// same clip fed through a voice engine as a turn the VAD hears and Parakeet transcribes. The
    /// reply's speech answers on the main queue, which a test thread does not run: the hidden
    /// check's `voice_mode` step speaks one. Needs `WHEEL_TEST_SPEECH_MODELS` (the models) and `WHEEL_TEST_CLIP` (a
    /// 16 kHz `say` clip); `cargo test --lib -p wheel-gpui speech -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn the_models_hear_a_clip_as_dictation_and_as_a_voice_turn() {
        let root = PathBuf::from(std::env::var("WHEEL_TEST_SPEECH_MODELS").expect("WHEEL_TEST_SPEECH_MODELS"));
        let clip = PathBuf::from(std::env::var("WHEEL_TEST_CLIP").expect("WHEEL_TEST_CLIP"));
        let (tx, mut rx) = unbounded::<Msg>();
        let worker = worker::Worker::start(tx.clone());
        let samples = audio::Mic::from_file(&clip, None).unwrap().stop();
        worker.transcribe(1, samples, root.clone(), speech_models::PARAKEET);
        match next(&mut rx, 120) {
            Some(Event::Dictated { take: 1, result: Ok(text), ms, seconds }) => {
                eprintln!("dictated {text:?} from {seconds:.1} s in {ms} ms");
                assert!(!text.is_empty());
            }
            _ => panic!("no transcription"),
        }
        worker.voice_begin(7, root.clone(), speech_models::PARAKEET);
        assert!(matches!(next(&mut rx, 60), Some(Event::VoiceReady { session: 7, result: Ok(_) })));
        let audio = audio::VoiceAudio::start(Some(clip), true, 7, tx.clone(), worker.jobs()).unwrap();
        let (mut started, mut ended, mut said, mut looks) = (false, false, None, 0);
        let end = Instant::now() + Duration::from_secs(60);
        while said.is_none() && Instant::now() < end {
            match next(&mut rx, 1) {
                Some(Event::HeardStart { session: 7 }) => started = true,
                Some(Event::Partial { session: 7, text, .. }) => {
                    eprintln!("so far {text:?}");
                    looks += 1;
                }
                Some(Event::TurnEnded { session: 7 }) => ended = true,
                Some(Event::Said { session: 7, result, ms, seconds, stopped }) => {
                    eprintln!("voice heard {result:?} from {seconds:.1} s in {ms} ms, {} ms after the clip went quiet", stopped.elapsed().as_millis());
                    said = result.ok();
                }
                _ => {}
            }
        }
        assert!(started && ended && said.is_some_and(|s| !s.is_empty()), "the VAD heard no turn");
        assert!(looks > 0, "no words showed before the turn ended");
        audio.stop();
    }
}
