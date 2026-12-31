//! The Mac's microphone and speaker for speech, through AVFoundation (objc2): an AVAudioEngine
//! whose input tap converts to 16 kHz mono samples, and for voice mode the same engine with voice
//! processing on, so the reply it plays through its AVAudioPlayerNode is cancelled from what the
//! microphone hears and the person can talk over it. The reply is AVSpeechSynthesizer's, written
//! to buffers and played on that engine. Engines are made and stopped on the main thread; the tap
//! blocks run on the audio thread and only send samples on.
use crate::speech_settings::{listed, VoiceOption};
use super::worker::Job;
use super::{Event, Msg, Purpose};
use block2::RcBlock;
use futures::channel::mpsc::UnboundedSender;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObject, ProtocolObject};
use objc2::{AllocAnyThread as _, DefinedClass as _, define_class, msg_send};
use objc2_avf_audio::{
    AVAudioApplication, AVAudioApplicationRecordPermission, AVAudioBuffer, AVAudioCommonFormat, AVAudioConverter, AVAudioConverterInputStatus,
    AVAudioConverterOutputStatus, AVAudioEngine, AVAudioFormat, AVAudioMixing as _, AVAudioPCMBuffer, AVAudioPlayerNode, AVAudioPlayerNodeBufferOptions, AVAudioTime, AVSpeechBoundary,
    AVSpeechSynthesisVoice, AVSpeechSynthesisVoiceTraits, AVSpeechSynthesizer,
    AVSpeechSynthesizerDelegate, AVSpeechUtterance,
};
use objc2_foundation::{NSArray, NSNumber, NSObjectProtocol, NSString};
use std::cell::Cell;
use std::path::Path;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub const DENIED: &str = "Wheel may not use the microphone. Allow it in System Settings › Privacy & Security › Microphone.";
const RATE: f64 = 16_000.;
/// What the voice stand-in feeds at a time, and how often: a quarter second, as spoken.
const FEED: usize = 4096;
const FEED_EVERY: Duration = Duration::from_millis(256);

/// A synthesizer buffer handed from its callback's thread to the main thread, which alone touches
/// it after.
pub struct SendBuffer(Retained<AVAudioBuffer>);

/// The voices this Mac can speak `language` with, novelty ones (Bells, Zarvox) left out.
pub fn installed_voices() -> (Vec<VoiceOption>, String, Option<String>) {
    // SAFETY: reading AVFoundation's installed voices, on the main thread.
    unsafe {
        let language = AVSpeechSynthesisVoice::currentLanguageCode();
        let fallback = AVSpeechSynthesisVoice::voiceWithLanguage(Some(&language)).map(|v| v.identifier().to_string());
        let language = language.to_string();
        let all = AVSpeechSynthesisVoice::speechVoices().iter()
            .filter(|v| !v.voiceTraits().contains(AVSpeechSynthesisVoiceTraits::IsNoveltyVoice))
            .map(|v| VoiceOption { id: v.identifier().to_string(), name: v.name().to_string(), language: v.language().to_string(), quality: v.quality().0 })
            .collect();
        (listed(all, &language), language, fallback)
    }
}

/// `text` in voice `id`; the system's default when there is none or it is gone.
fn utterance(text: &str, id: Option<&str>) -> Retained<AVSpeechUtterance> {
    // SAFETY: on the main thread.
    unsafe {
        let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(text));
        if let Some(voice) = id.and_then(|id| AVSpeechSynthesisVoice::voiceWithIdentifier(&NSString::from_str(id))) {
            utterance.setVoice(Some(&voice));
        }
        utterance
    }
}
// SAFETY: the callback gives the buffer up once it sends it; only the main thread uses it after.
unsafe impl Send for SendBuffer {}

define_class!(
    /// Hears the synthesizer end an utterance. Its last buffer is no mark of that: macOS 27.3
    /// ends a written utterance on a one-frame buffer, earlier releases on an empty one.
    #[unsafe(super(NSObject))]
    #[name = "WheelSpeechDone"]
    #[ivars = UnboundedSender<Msg>]
    struct Done;

    unsafe impl NSObjectProtocol for Done {}

    unsafe impl AVSpeechSynthesizerDelegate for Done {
        #[unsafe(method(speechSynthesizer:didFinishSpeechUtterance:))]
        fn finished(&self, _synthesizer: &AVSpeechSynthesizer, utterance: &AVSpeechUtterance) {
            let _ = self.ivars().unbounded_send(Msg::Event(Event::SpeechWritten { utterance: std::ptr::from_ref(utterance) as usize }));
        }
    }
);
// SAFETY: the only state is a channel sender, itself Send and Sync.
unsafe impl Send for Done {}
unsafe impl Sync for Done {}

impl Done {
    fn new(events: UnboundedSender<Msg>) -> Retained<Self> {
        let this = Self::alloc().set_ivars(events);
        // SAFETY: NSObject's init.
        unsafe { msg_send![super(this), init] }
    }
}

pub enum Permission {
    Granted,
    Denied,
    Undetermined,
}

pub fn permission() -> Permission {
    // SAFETY: a plain query of the shared instance.
    match unsafe { AVAudioApplication::sharedInstance().recordPermission() } {
        AVAudioApplicationRecordPermission::Granted => Permission::Granted,
        AVAudioApplicationRecordPermission::Denied => Permission::Denied,
        _ => Permission::Undetermined,
    }
}

/// Ask macOS for the microphone; the answer comes back as `Event::Permission` for `run`.
pub fn request_permission(events: UnboundedSender<Msg>, purpose: Purpose, run: u64) {
    let block = RcBlock::new(move |granted: Bool| {
        let _ = events.unbounded_send(Msg::Event(Event::Permission { granted: granted.as_bool(), purpose, run }));
    });
    // SAFETY: AVFoundation copies the block and calls it once, on any thread; it only sends.
    unsafe { AVAudioApplication::requestRecordPermissionWithCompletionHandler(&block) };
}

fn mono(rate: f64) -> Retained<AVAudioFormat> {
    // SAFETY: a standard deinterleaved float format, which AVAudioFormat always makes.
    unsafe { AVAudioFormat::initWithCommonFormat_sampleRate_channels_interleaved(AVAudioFormat::alloc(), AVAudioCommonFormat::PCMFormatFloat32, rate, 1, false) }
        .expect("a mono float format")
}

/// A stream of buffers in one format converted to another (rate, channels), keeping the
/// converter's state from buffer to buffer.
struct Converter {
    converter: Retained<AVAudioConverter>,
    to: Retained<AVAudioFormat>,
    ratio: f64,
}

impl Converter {
    fn new(from: &AVAudioFormat, to: Retained<AVAudioFormat>) -> Option<Self> {
        // SAFETY: both formats are valid PCM formats.
        let converter = unsafe { AVAudioConverter::initFromFormat_toFormat(AVAudioConverter::alloc(), from, &to) }?;
        // Several channels mixed down to one come out as silence with no error, so take the first.
        // SAFETY: the map names one input channel for the one output channel.
        unsafe {
            if from.channelCount() > 1 && to.channelCount() == 1 {
                converter.setChannelMap(&NSArray::from_retained_slice(&[NSNumber::new_i32(0)]));
            }
        }
        let ratio = unsafe { to.sampleRate() / from.sampleRate() };
        Some(Converter { converter, to, ratio })
    }

    fn convert(&self, buffer: &AVAudioPCMBuffer) -> Option<Retained<AVAudioPCMBuffer>> {
        // SAFETY: the buffer outlives the call, and the input block hands it over once.
        unsafe {
            let capacity = (f64::from(buffer.frameLength()) * self.ratio).ceil() as u32 + 64;
            let out = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &self.to, capacity)?;
            let given = Cell::new(false);
            let input = buffer as *const AVAudioPCMBuffer as *mut AVAudioBuffer;
            let block = RcBlock::new(move |_: u32, status: NonNull<AVAudioConverterInputStatus>| -> *mut AVAudioBuffer {
                if given.replace(true) {
                    *status.as_ptr() = AVAudioConverterInputStatus::NoDataNow;
                    std::ptr::null_mut()
                } else {
                    *status.as_ptr() = AVAudioConverterInputStatus::HaveData;
                    input
                }
            });
            let mut error = None;
            let status = self.converter.convertToBuffer_error_withInputFromBlock(&out, Some(&mut error), RcBlock::as_ptr(&block));
            (status != AVAudioConverterOutputStatus::Error).then_some(out)
        }
    }
}

/// The first channel's samples.
fn samples(buffer: &AVAudioPCMBuffer) -> Vec<f32> {
    // SAFETY: a float buffer's first channel holds `frameLength` samples.
    unsafe {
        let channels = buffer.floatChannelData();
        if channels.is_null() || buffer.frameLength() == 0 {
            return vec![];
        }
        std::slice::from_raw_parts((*channels).as_ptr(), buffer.frameLength() as usize).to_vec()
    }
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.;
    }
    (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
}

fn log_format(format: &AVAudioFormat) {
    // SAFETY: plain reads of a valid format.
    let (channels, rate) = unsafe { (format.channelCount(), format.sampleRate()) };
    crate::applog::info("speech", &format!("microphone: {channels} channel(s) at {rate} Hz"));
}

/// A 16 kHz WAV standing in for the microphone.
fn read_file(path: &Path) -> Result<Vec<f32>, String> {
    let (samples, rate) = sherpa_rs::read_audio_file(&path.to_string_lossy()).map_err(|e| format!("could not read {}: {e}", path.display()))?;
    if rate != RATE as u32 {
        return Err(format!("{} is {rate} Hz, not 16 kHz", path.display()));
    }
    Ok(samples)
}

/// Where a recording is heard as it goes: its levels to the entity, its audio to the worker.
pub struct Live {
    pub take: u64,
    pub events: UnboundedSender<Msg>,
    pub worker: Sender<Job>,
}

impl Live {
    /// Send `chunk` on; `heard` counts the samples so far.
    fn send(&self, chunk: Vec<f32>, heard: &AtomicU64) {
        let total = heard.fetch_add(chunk.len() as u64, Ordering::Relaxed) + chunk.len() as u64;
        let _ = self.events.unbounded_send(Msg::Event(Event::DictationLevel { take: self.take, level: rms(&chunk), seconds: total as f32 / RATE as f32 }));
        let _ = self.worker.send(Job::DictationAudio { take: self.take, samples: chunk });
    }
}

/// The samples a live stand-in file gives at a time: a tenth of a second.
const STAND_IN: usize = 1600;

/// Dictation's recorder: the microphone, or a file standing in for it, as 16 kHz mono samples.
pub struct Mic {
    engine: Option<Retained<AVAudioEngine>>,
    /// What a recording that is not live kept.
    heard: Arc<Mutex<Vec<f32>>>,
    live: bool,
    /// A live stand-in file being fed at speaking pace.
    feeding: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)>,
}

impl Mic {
    pub fn from_file(path: &Path, live: Option<Live>) -> Result<Self, String> {
        let samples = read_file(path)?;
        let Some(live) = live else {
            return Ok(Mic { engine: None, heard: Arc::new(Mutex::new(samples)), live: false, feeding: None });
        };
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        let thread = std::thread::Builder::new()
            .name("wheel-dictation-file".into())
            .spawn(move || {
                let count = AtomicU64::new(0);
                for chunk in samples.chunks(STAND_IN) {
                    live.send(chunk.to_vec(), &count);
                    // Stopped early, the rest goes at once, so a check's words never depend on its timing.
                    if !stopped.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Mic { engine: None, heard: Arc::default(), live: true, feeding: Some((stop, thread)) })
    }

    pub fn open(live: Option<Live>) -> Result<Self, String> {
        let heard = Arc::new(Mutex::new(Vec::new()));
        let is_live = live.is_some();
        // SAFETY: made and started on the main thread; the tap only converts, then appends or sends.
        unsafe {
            let engine = AVAudioEngine::new();
            let input = engine.inputNode();
            let format = input.outputFormatForBus(0);
            if format.sampleRate() <= 0. {
                return Err("No microphone is available.".into());
            }
            let converter = Converter::new(&format, mono(RATE)).ok_or("The microphone's audio cannot be converted.")?;
            log_format(&format);
            let into = heard.clone();
            let count = AtomicU64::new(0);
            let tap = RcBlock::new(move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                if let Some(out) = converter.convert(buffer.as_ref()) {
                    match &live {
                        Some(live) => live.send(samples(&out), &count),
                        None => into.lock().unwrap().extend(samples(&out)),
                    }
                }
            });
            input.installTapOnBus_bufferSize_format_block(0, 4096, Some(&format), RcBlock::as_ptr(&tap));
            engine.prepare();
            if let Err(error) = engine.startAndReturnError() {
                input.removeTapOnBus(0);
                return Err(format!("The microphone did not start: {}", error.localizedDescription()));
            }
            Ok(Mic { engine: Some(engine), heard, live: is_live, feeding: None })
        }
    }

    pub fn live(&self) -> bool {
        self.live
    }

    /// Close the microphone; a recording that is not live hands back everything it heard.
    pub fn stop(self) -> Vec<f32> {
        if let Some(engine) = &self.engine {
            // SAFETY: on the main thread, where the engine was made.
            unsafe {
                engine.inputNode().removeTapOnBus(0);
                engine.stop();
            }
        }
        if let Some((stop, thread)) = self.feeding {
            stop.store(true, Ordering::Relaxed);
            let _ = thread.join();
        }
        std::mem::take(&mut *self.heard.lock().unwrap())
    }
}

/// Voice mode's microphone (or a file fed at speaking pace, then silence) and speaker, on one
/// engine. Heard audio goes straight to the worker; levels and speech buffers to the entity.
pub struct VoiceAudio {
    engine: Retained<AVAudioEngine>,
    player: Retained<AVAudioPlayerNode>,
    /// The working sound's own player, on the same engine so the microphone does not hear it.
    ticks: Retained<AVAudioPlayerNode>,
    ticking: bool,
    /// Nothing is to be heard (the check's runs).
    silent: bool,
    synthesizer: Retained<AVSpeechSynthesizer>,
    /// The synthesizer holds its delegate weakly.
    _done: Retained<Done>,
    /// The utterance being written and the speech it is.
    utterance: Option<(Retained<AVSpeechUtterance>, u64)>,
    speech_format: Retained<AVAudioFormat>,
    uses_mic: bool,
    muted: Arc<AtomicBool>,
    /// The loudest level the microphone gave, as `f32` bits: 0 means it gave only silence.
    loudest: Arc<AtomicU32>,
    feeding: Option<Arc<AtomicBool>>,
    /// The speech playing now (0 for none): buffers of any other are dropped.
    current: Arc<AtomicU64>,
    queued: usize,
    finished: bool,
    converter: Option<(f64, u32, Converter)>,
}

impl VoiceAudio {
    pub fn start(file: Option<std::path::PathBuf>, silent: bool, session: u64, events: UnboundedSender<Msg>, worker: Sender<Job>) -> Result<Self, String> {
        let muted = Arc::new(AtomicBool::new(false));
        let loudest = Arc::new(AtomicU32::new(0));
        let speech_format = mono(22_050.);
        // SAFETY: made, wired and started on the main thread; taps only send.
        unsafe {
            let engine = AVAudioEngine::new();
            let player = AVAudioPlayerNode::new();
            engine.attachNode(&player);
            engine.connect_to_format(&player, &engine.mainMixerNode(), Some(&speech_format));
            let ticks = AVAudioPlayerNode::new();
            engine.attachNode(&ticks);
            engine.connect_to_format(&ticks, &engine.mainMixerNode(), Some(&speech_format));
            if silent {
                player.setVolume(0.);
                ticks.setVolume(0.);
            }
            let level = events.clone();
            let out_tap = RcBlock::new(move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                let _ = level.unbounded_send(Msg::Event(Event::OutputLevel(rms(&samples(buffer.as_ref())))));
            });
            player.installTapOnBus_bufferSize_format_block(0, 2048, Some(&speech_format), RcBlock::as_ptr(&out_tap));
            let mut feeding = None;
            if let Some(file) = &file {
                let heard = read_file(file);
                let heard = match heard {
                    Ok(h) => h,
                    Err(why) => {
                        player.removeTapOnBus(0);
                        return Err(why);
                    }
                };
                let stop = Arc::new(AtomicBool::new(false));
                feed(heard, session, stop.clone(), muted.clone(), events.clone(), worker);
                feeding = Some(stop);
            } else {
                let input = engine.inputNode();
                if let Err(error) = input.setVoiceProcessingEnabled_error(true) {
                    player.removeTapOnBus(0);
                    return Err(format!("Echo cancellation did not start: {}", error.localizedDescription()));
                }
                let format = input.outputFormatForBus(0);
                if format.sampleRate() <= 0. {
                    player.removeTapOnBus(0);
                    return Err("No microphone is available.".into());
                }
                log_format(&format);
                let converter = Converter::new(&format, mono(RATE)).ok_or("The microphone's audio cannot be converted.")?;
                let (hush, events, peak) = (muted.clone(), events.clone(), loudest.clone());
                let tap = RcBlock::new(move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
                    if hush.load(Ordering::Relaxed) {
                        return;
                    }
                    if let Some(out) = converter.convert(buffer.as_ref()) {
                        let heard = samples(&out);
                        let level = rms(&heard);
                        peak.fetch_max(level.to_bits(), Ordering::Relaxed);
                        let _ = events.unbounded_send(Msg::Event(Event::InputLevel(level)));
                        let _ = worker.send(Job::VoiceAudio { session, samples: heard, at: std::time::Instant::now() });
                    }
                });
                input.installTapOnBus_bufferSize_format_block(0, 4096, Some(&format), RcBlock::as_ptr(&tap));
            }
            engine.prepare();
            if let Err(error) = engine.startAndReturnError() {
                if let Some(stop) = &feeding {
                    stop.store(true, Ordering::Relaxed);
                }
                player.removeTapOnBus(0);
                if file.is_none() {
                    engine.inputNode().removeTapOnBus(0);
                }
                return Err(format!("The audio did not start: {}", error.localizedDescription()));
            }
            let synthesizer = AVSpeechSynthesizer::new();
            let done = Done::new(events.clone());
            synthesizer.setDelegate(Some(ProtocolObject::from_ref(&*done)));
            Ok(VoiceAudio {
                engine,
                player,
                ticks,
                ticking: false,
                silent,
                synthesizer,
                _done: done,
                utterance: None,
                speech_format,
                uses_mic: file.is_none(),
                muted,
                loudest,
                feeding,
                current: Arc::new(AtomicU64::new(0)),
                queued: 0,
                finished: false,
                converter: None,
            })
        }
    }

    pub fn set_muted(&self, on: bool) {
        self.muted.store(on, Ordering::Relaxed);
    }

    /// Loop two quiet ticks while `on`.
    pub fn set_working_sound(&mut self, on: bool) {
        if on == self.ticking {
            return;
        }
        self.ticking = on;
        let samples = ticks();
        // SAFETY: on the main thread; a mono float buffer filled within its capacity.
        unsafe {
            if !on {
                self.ticks.stop();
                return;
            }
            let Some(buffer) = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &self.speech_format, samples.len() as u32) else { return };
            buffer.setFrameLength(samples.len() as u32);
            std::ptr::copy_nonoverlapping(samples.as_ptr(), (*buffer.floatChannelData()).as_ptr(), samples.len());
            self.ticks.scheduleBuffer_atTime_options_completionHandler(&buffer, None, AVAudioPlayerNodeBufferOptions::Loops, std::ptr::null_mut());
            self.ticks.play();
        }
    }

    /// Say `text` as speech `speech`: the synthesizer writes buffers that come back through the
    /// entity to `play`.
    pub fn speak(&mut self, text: &str, voice: Option<&str>, speech: u64, events: &UnboundedSender<Msg>) {
        self.silence();
        self.current.store(speech, Ordering::Relaxed);
        self.queued = 0;
        self.finished = false;
        let (current, events) = (self.current.clone(), events.clone());
        let callback = RcBlock::new(move |buffer: NonNull<AVAudioBuffer>| {
            if current.load(Ordering::Relaxed) != speech {
                return;
            }
            // SAFETY: the synthesizer hands a valid buffer; retaining it keeps it past the callback.
            let Some(buffer) = (unsafe { Retained::retain(buffer.as_ptr()) }) else { return };
            let _ = events.unbounded_send(Msg::Event(Event::SpeechBuffer { speech, buffer: SendBuffer(buffer) }));
        });
        // SAFETY: on the main thread; AVFoundation copies the callback.
        unsafe {
            let utterance = utterance(text, voice);
            self.synthesizer.writeUtterance_toBufferCallback(&utterance, RcBlock::as_ptr(&callback));
            self.utterance = Some((utterance, speech));
        }
    }

    /// Play one buffer of speech `speech`.
    pub fn play(&mut self, speech: u64, buffer: SendBuffer, events: &UnboundedSender<Msg>) {
        if self.current.load(Ordering::Relaxed) != speech {
            return;
        }
        let Ok(pcm) = buffer.0.downcast::<AVAudioPCMBuffer>() else { return };
        // SAFETY: on the main thread, with buffers the synthesizer wrote.
        unsafe {
            if pcm.frameLength() == 0 {
                return;
            }
            let format = pcm.format();
            let key = (format.sampleRate(), format.channelCount());
            let same = format.commonFormat() == AVAudioCommonFormat::PCMFormatFloat32 && key == (22_050., 1) && !format.isInterleaved();
            let converted = if same {
                Some(pcm)
            } else {
                if self.converter.as_ref().is_none_or(|(rate, channels, _)| (*rate, *channels) != key) {
                    self.converter = Converter::new(&format, self.speech_format.clone()).map(|c| (key.0, key.1, c));
                }
                self.converter.as_ref().and_then(|(_, _, c)| c.convert(&pcm))
            };
            let Some(converted) = converted else { return };
            self.queued += 1;
            let events = events.clone();
            let played = RcBlock::new(move || {
                let _ = events.unbounded_send(Msg::Event(Event::BufferPlayed { speech }));
            });
            self.player.scheduleBuffer_completionHandler(&converted, RcBlock::as_ptr(&played));
            if !self.player.isPlaying() {
                self.player.play();
            }
        }
    }

    /// The synthesizer wrote all of `utterance`; its speech when nothing of it is left to play.
    pub fn written(&mut self, utterance: usize) -> Option<u64> {
        let (written, speech) = self.utterance.as_ref()?;
        let speech = *speech;
        if Retained::as_ptr(written) as usize != utterance || self.current.load(Ordering::Relaxed) != speech {
            return None;
        }
        self.finished = true;
        self.done(speech)
    }

    /// A buffer of speech `speech` played; the speech when it was the last.
    pub fn played(&mut self, speech: u64) -> Option<u64> {
        if self.current.load(Ordering::Relaxed) != speech {
            return None;
        }
        self.queued = self.queued.saturating_sub(1);
        self.done(speech)
    }

    fn done(&mut self, speech: u64) -> Option<u64> {
        (self.finished && self.queued == 0).then(|| {
            self.current.store(0, Ordering::Relaxed);
            speech
        })
    }

    /// The speech at a fifth of its volume, or back at full.
    pub fn duck(&self, on: bool) {
        let volume = match (self.silent, on) {
            (true, _) => 0.,
            (false, true) => 0.2,
            (false, false) => 1.,
        };
        // SAFETY: on the main thread.
        unsafe { self.player.setVolume(volume) }
    }

    /// Stop speaking at once; buffers of what was being said are dropped.
    pub fn silence(&mut self) {
        self.current.store(0, Ordering::Relaxed);
        self.queued = 0;
        self.finished = false;
        // SAFETY: on the main thread.
        unsafe {
            self.synthesizer.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            self.player.stop();
        }
    }

    pub fn loudest(&self) -> f32 {
        f32::from_bits(self.loudest.load(Ordering::Relaxed))
    }

    pub fn stop(mut self) {
        if let Some(stop) = &self.feeding {
            stop.store(true, Ordering::Relaxed);
        }
        self.silence();
        self.set_working_sound(false);
        // SAFETY: on the main thread, where the engine was made.
        unsafe {
            self.player.removeTapOnBus(0);
            if self.uses_mic {
                self.engine.inputNode().removeTapOnBus(0);
            }
            self.engine.stop();
        }
    }
}

/// One period of the working sound at 22,050 Hz: 1.5 s with a low soft tick and a fainter one,
/// after a lead of silence so it never cuts in on the end of a sentence.
fn ticks() -> Vec<f32> {
    const RATE: f32 = 22_050.;
    let mut out = vec![0f32; (1.5 * RATE) as usize];
    for (at, gain) in [(0.6, 0.09), (0.82, 0.06)] {
        let start = (at * RATE) as usize;
        for (i, sample) in out[start..start + (0.1 * RATE) as usize].iter_mut().enumerate() {
            let t = i as f32 / RATE;
            let envelope = (t / 0.008).min(1.) * (-t / 0.03).exp() * ((0.1 - t) / 0.02).min(1.);
            *sample = gain * envelope * (std::f32::consts::TAU * 330. * t).sin();
        }
    }
    out
}

/// Feed a stand-in file to the worker a quarter second at a time, as if spoken, then silence
/// until voice mode ends, so the VAD hears the turn end.
fn feed(heard: Vec<f32>, session: u64, stop: Arc<AtomicBool>, muted: Arc<AtomicBool>, events: UnboundedSender<Msg>, worker: Sender<Job>) {
    std::thread::Builder::new()
        .name("wheel-voice-file".into())
        .spawn(move || {
            let silence = vec![0f32; FEED];
            let mut chunks = heard.chunks(FEED).map(<[f32]>::to_vec).collect::<Vec<_>>().into_iter();
            while !stop.load(Ordering::Relaxed) {
                let chunk = chunks.next().unwrap_or_else(|| silence.clone());
                if !muted.load(Ordering::Relaxed) {
                    let _ = events.unbounded_send(Msg::Event(Event::InputLevel(rms(&chunk))));
                    if worker.send(Job::VoiceAudio { session, samples: chunk, at: std::time::Instant::now() }).is_err() {
                        break;
                    }
                }
                std::thread::sleep(FEED_EVERY);
            }
        })
        .expect("the voice stand-in thread starts");
}

/// What a voice-mode reply sounds like, from Settings › Speech: the same synthesizer and default
/// utterance voice mode writes its replies with, played straight out, with no microphone open.
pub struct Preview(Retained<AVSpeechSynthesizer>);

impl Preview {
    pub fn new() -> Self {
        // SAFETY: on the main thread.
        Preview(unsafe { AVSpeechSynthesizer::new() })
    }

    /// Speak `text`, cutting off a sample still playing.
    pub fn speak(&self, text: &str, voice: Option<&str>) {
        // SAFETY: on the main thread.
        unsafe {
            self.0.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            self.0.speakUtterance(&utterance(text, voice));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use objc2_avf_audio::AVAudioChannelLayout;
    use objc2_core_audio_types::kAudioChannelLayoutTag_DiscreteInOrder;

    #[test]
    fn the_working_sound_is_quiet_and_starts_with_silence() {
        let ticks = ticks();
        assert_eq!(ticks.len(), 33_075);
        assert!(ticks[..13_000].iter().all(|s| *s == 0.));
        let peak = ticks.iter().fold(0f32, |peak, s| peak.max(s.abs()));
        assert!(peak > 0.03 && peak < 0.1, "peak {peak}");
    }

    /// Voice processing hands the tap several discrete channels, the voice on the first.
    #[test]
    fn a_microphone_with_several_channels_is_still_heard() {
        // SAFETY: a float format with a discrete layout, and a buffer filled within its capacity.
        unsafe {
            let layout = AVAudioChannelLayout::initWithLayoutTag(AVAudioChannelLayout::alloc(), kAudioChannelLayoutTag_DiscreteInOrder | 5).unwrap();
            let format = AVAudioFormat::initWithCommonFormat_sampleRate_interleaved_channelLayout(AVAudioFormat::alloc(), AVAudioCommonFormat::PCMFormatFloat32, 48_000., false, &layout);
            let buffer = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), &format, 4800).unwrap();
            buffer.setFrameLength(4800);
            let channels = buffer.floatChannelData();
            for channel in 0..5 {
                let data = (*channels.add(channel)).as_ptr();
                for i in 0..4800 {
                    *data.add(i) = if channel == 0 { 0.5 * (i as f32 * std::f32::consts::TAU * 440. / 48_000.).sin() } else { 0. };
                }
            }
            let out = Converter::new(&format, mono(RATE)).unwrap().convert(&buffer).unwrap();
            let level = rms(&samples(&out));
            assert!(level > 0.3, "the tone came out at {level}");
        }
    }
}
