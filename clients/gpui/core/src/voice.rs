//! Voice mode (wheel-e1xk.11, `docs/voice-mode/index.md` §3 and §5): the app's one voice audio
//! (WheelUI's `Voice`) and a window's session over one agent pane. The microphone stays open,
//! Silero VAD hears when the person stops, Parakeet turns the turn into text the window sends with
//! `agent_send`, and the agent's reply is spoken back. This is the state and its rules; `speech` in
//! the app runs the audio and the models they ask for.
use std::collections::VecDeque;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Off,
    /// A model is missing: the layer names what the download fetches and asks.
    Asking,
    Downloading,
    /// The models load and the microphone starts.
    Starting,
    Listening,
    /// Speech is under way.
    Hearing,
    Transcribing,
    /// The turn went to the agent; its reply has not come.
    Thinking,
    Speaking,
}

impl Phase {
    pub fn name(self) -> &'static str {
        match self {
            Phase::Off => "off",
            Phase::Asking => "asking",
            Phase::Downloading => "downloading",
            Phase::Starting => "starting",
            Phase::Listening => "listening",
            Phase::Hearing => "hearing",
            Phase::Transcribing => "transcribing",
            Phase::Thinking => "thinking",
            Phase::Speaking => "speaking",
        }
    }
}

/// Whose voice mode it is: the window that opened it and the conversation it talks to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Owner {
    pub window: String,
    pub agent: String,
}

/// One turn the person spoke. `id` grows with each.
#[derive(Clone, Debug, PartialEq)]
pub struct Said {
    pub owner: Owner,
    pub text: String,
    pub id: u64,
}

/// The voice agent's words for the voiced agent's latest turn, cut into sentences as they come.
#[derive(Clone, Debug, Default, PartialEq)]
struct Stream {
    /// The voiced agent's turn the words below belong to.
    turn: u64,
    /// Words of `turn` not yet known to end a sentence.
    partial: String,
    /// Finished sentences waiting for the one being spoken.
    sentences: VecDeque<Sentence>,
    /// `partial` is from the line about the finished reply, not the acknowledgement of a message.
    partial_reply: bool,
    /// Acknowledgements of turns up to this one are of messages the person has since followed.
    stale: u64,
    /// What plays now is one of `turn`'s sentences.
    speaking: bool,
    /// One of `turn`'s sentences has been said aloud.
    begun: bool,
    /// Nothing more of `turn` will come.
    done: bool,
    /// Turns up to this one were cut off: their later words are not spoken.
    cut_through: u64,
}

/// A finished sentence waiting to be said: the voiced agent's turn it is about, and whether it is
/// about that turn's reply or only acknowledges the message.
#[derive(Clone, Debug, PartialEq)]
struct Sentence {
    turn: u64,
    reply: bool,
    text: String,
}

impl Stream {
    /// The person has said something newer: an acknowledgement still waiting is dropped. An answer
    /// still waiting is said.
    fn drop_acknowledgements(&mut self) {
        self.stale = self.turn;
        self.sentences.retain(|s| s.reply);
        if !self.partial_reply {
            self.end();
        }
    }

    /// Whether the person is part-way through hearing `turn`: one of its sentences has been said,
    /// and another plays, waits, or may still come.
    fn live(&self) -> bool {
        self.begun && (self.speaking || !self.sentences.is_empty() || !self.done)
    }

    /// The source of the words is gone: a half-come sentence is never finished.
    fn end(&mut self) {
        self.partial.clear();
        self.done = true;
    }

    /// Nothing more of the current turn is spoken.
    fn cut(&mut self) {
        self.cut_through = self.cut_through.max(self.turn);
        self.partial.clear();
        self.sentences.clear();
        self.speaking = false;
        self.begun = false;
    }
}

/// `text` cut into sentences, blank ones left out, and the words after the last one known to be
/// finished. Unless `finished`, the last sentence is kept back: the next chunk may go on with it.
pub fn sentences(text: &str, finished: bool) -> (Vec<String>, String) {
    let mut bounds: Vec<&str> = text.split_sentence_bounds().collect();
    let rest = if finished { "" } else { bounds.pop().unwrap_or("") };
    let found = bounds.into_iter().map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).collect();
    (found, rest.to_owned())
}

/// Whether wheeld's voice agent can speak for the voiced agent yet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Line {
    #[default]
    Starting,
    Ready,
    /// There is none (refused, or its process ended): finished replies are read out instead.
    Failed,
}

/// What became of the person's last turn, until something answers it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Delivery {
    #[default]
    None,
    /// Written to wheeld, which has not answered.
    Sending,
    Sent,
    Failed,
}

/// A reply stopped part way: what its agent is told.
#[derive(Clone, Debug, PartialEq)]
pub struct Cut {
    pub owner: Owner,
    /// The last full sentence read, empty when none was.
    pub heard: String,
    pub id: u64,
}

/// What the app's audio side does for a change of state.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Load the models, then open the microphone for `session`.
    StartAudio { session: u64 },
    /// Close the microphone and stop speaking.
    StopAudio,
    Download,
    CancelDownload,
    /// Say `text`; `speech` names it, so the end of an older one changes nothing.
    Speak { text: String, speech: u64 },
    /// Stop speaking at once.
    Silence,
    /// Stop or resume hearing; a turn half heard is dropped.
    Mute(bool),
    /// Play the speech at a fifth of its volume while a sound that may be the person is judged.
    Duck(bool),
}

/// The fastest the level that moves the orb changes: fifteen times a second.
const LEVEL_EVERY_MS: u64 = 1000 / 15;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Voice {
    pub phase: Phase,
    pub owner: Option<Owner>,
    pub muted: bool,
    /// The microphone's level while listening, the speech's while speaking, `0..=1`.
    pub level: f32,
    pub said: Option<Said>,
    /// What is being spoken, for the caption.
    pub caption: Option<String>,
    /// The person's words, as far as the turn they are speaking has been heard.
    pub heard: String,
    /// How much of `heard` a pause has ended: those words no longer change.
    pub settled: usize,
    /// The levels behind `level`, oldest first, for the composer's waveform.
    pub levels: Vec<f32>,
    pub problem: Option<String>,
    /// How far the models' download has got, `0..=1`.
    pub progress: f64,
    pub line: Line,
    pub delivery: Delivery,
    /// The voiced agent is running a turn and waits on nothing from the person.
    working: bool,
    /// Something was said aloud since the person's last turn went, so they know it was heard.
    confirmed: bool,
    /// A sound began over the reply and its words are not yet known.
    pub over: bool,
    /// That sound had a real word in it, so what was playing is quiet until the words are all in.
    halted: bool,
    /// How many times the person has asked to be shown what was read.
    pub show: u64,
    /// The last reply stopped before all of it was read, to tell the agent.
    pub cut: Option<Cut>,
    /// The last full sentence read of the reply being read.
    heard_aloud: String,
    /// The sentences of a whole reply still to read after the one playing.
    reading: std::collections::VecDeque<String>,
    /// "Say that again" is playing: stopping it loses nothing not already noted.
    replaying: bool,
    /// Words of a streamed reply were read since the person last asked something.
    answering: bool,
    /// What was last read aloud, for "say that again": a streamed turn's sentences so far.
    last: String,
    /// The streamed turn `last` holds sentences of.
    last_turn: u64,
    /// The streamed turn that sound began over.
    over_turn: u64,
    /// A reply that came while the person was mid-turn, spoken once that turn is sent.
    waiting: Option<String>,
    /// What the voice agent says (`voice_said`, ADR-0059), spoken a sentence at a time.
    stream: Stream,
    session: u64,
    speech: u64,
    said_count: u64,
    level_at: Option<u64>,
}

impl Voice {
    /// Open voice mode for `owner`: ask for the models when they are missing, else load them and
    /// start listening. A start for another owner moves voice there.
    pub fn start(&mut self, owner: Owner, on_disk: bool) -> Vec<Effect> {
        let mut effects = if self.phase == Phase::Off { vec![] } else { vec![Effect::StopAudio] };
        if self.phase == Phase::Downloading {
            effects.push(Effect::CancelDownload);
        }
        self.reset();
        self.owner = Some(owner);
        self.problem = None;
        if on_disk {
            self.phase = Phase::Starting;
            self.session += 1;
            effects.push(Effect::StartAudio { session: self.session });
        } else {
            self.phase = Phase::Asking;
        }
        effects
    }

    /// Fetch what the layer named.
    pub fn download(&mut self) -> Vec<Effect> {
        if self.phase != Phase::Asking {
            return vec![];
        }
        self.phase = Phase::Downloading;
        self.progress = 0.;
        vec![Effect::Download]
    }

    pub fn progress(&mut self, fraction: f64) {
        if self.phase == Phase::Downloading {
            self.progress = fraction.clamp(0., 1.);
        }
    }

    /// The models' download ended: start, or say why it stopped.
    pub fn downloaded(&mut self, result: Result<(), String>) -> Vec<Effect> {
        if self.phase != Phase::Downloading {
            return vec![];
        }
        match result {
            Ok(()) => {
                self.phase = Phase::Starting;
                self.session += 1;
                vec![Effect::StartAudio { session: self.session }]
            }
            Err(why) => self.fail(format!("The download stopped: {why}")),
        }
    }

    /// The audio for `session` is open: listening.
    pub fn started(&mut self, session: u64) {
        if session == self.session && self.phase == Phase::Starting {
            self.phase = Phase::Listening;
        }
    }

    /// The audio for `session` could not open (no permission, no microphone, a model that failed).
    pub fn start_failed(&mut self, session: u64, why: &str) -> Vec<Effect> {
        if session != self.session || self.phase == Phase::Off {
            return vec![];
        }
        self.fail(why.to_owned())
    }

    /// End voice mode for `owner`: the microphone closes and speech stops. A stop from a window or
    /// conversation voice has since moved away from changes nothing.
    pub fn stop(&mut self, owner: &Owner) -> Vec<Effect> {
        if self.owner.as_ref() != Some(owner) {
            return vec![];
        }
        let mut effects = vec![Effect::StopAudio];
        if self.phase == Phase::Downloading {
            effects.push(Effect::CancelDownload);
        }
        self.reset();
        self.phase = Phase::Off;
        self.owner = None;
        effects
    }

    pub fn set_muted(&mut self, on: bool) -> Vec<Effect> {
        if self.phase == Phase::Off {
            return vec![];
        }
        self.muted = on;
        self.level = 0.;
        let mut effects = vec![Effect::Mute(on)];
        if on && self.over {
            self.over = false;
            effects.push(Effect::Duck(false));
            effects.extend(self.resume());
        }
        if on && self.phase == Phase::Hearing {
            // The half-heard turn is dropped: what waited for it is spoken now.
            self.phase = Phase::Listening;
            effects.extend(match self.waiting.take() {
                Some(reply) => self.speak(&reply),
                None => self.speak_next(),
            });
        }
        effects
    }

    /// The window sent the turn: the orb thinks until the reply is spoken, and a reply that came
    /// while the person spoke is spoken now.
    pub fn sent(&mut self) -> Vec<Effect> {
        self.confirmed = false;
        self.stream.drop_acknowledgements();
        self.delivery = Delivery::Sending;
        if self.phase == Phase::Listening {
            self.phase = Phase::Thinking;
        }
        match self.waiting.take() {
            Some(reply) => self.speak(&reply),
            None => self.speak_next(),
        }
    }

    /// wheeld answered the request for the voice agent.
    pub fn set_line(&mut self, line: Line) {
        // A voice agent after a lost one: a restarted agent numbers its turns afresh.
        if line == Line::Ready && self.line == Line::Failed {
            self.stream.turn = 0;
            self.stream.cut_through = 0;
            self.stream.stale = 0;
            self.stream.begun = false;
        }
        self.line = line;
        if line == Line::Failed {
            self.stream.end();
        }
    }

    /// The link to wheeld dropped, taking the lease and the voice agent with it. Whether an
    /// unanswered turn arrived is unknown, so nothing is claimed about it.
    pub fn lost(&mut self) {
        self.line = Line::Failed;
        self.stream.end();
        if self.delivery == Delivery::Sending {
            self.delivery = Delivery::None;
            if self.phase == Phase::Thinking {
                self.phase = Phase::Listening;
            }
        }
    }

    /// Something newer than a delivered or refused turn is on the bar. A turn wheeld has not
    /// answered yet is kept, so its refusal is still told.
    fn answered(&mut self) {
        if self.delivery != Delivery::Sending {
            self.delivery = Delivery::None;
        }
    }

    /// wheeld answered the turn sent last: it took it, or it did not.
    pub fn accepted(&mut self, ok: bool) {
        if self.delivery != Delivery::Sending {
            return;
        }
        self.delivery = if ok { Delivery::Sent } else { Delivery::Failed };
        if !ok && self.phase == Phase::Thinking {
            self.phase = Phase::Listening;
        }
    }

    /// The voiced agent stopped working. With no voice agent, a turn that ended with no reply (a
    /// stopped or failed one) leaves nothing to wait for.
    pub fn idle(&mut self) {
        if self.line == Line::Failed && self.delivery == Delivery::Sent && self.phase == Phase::Thinking {
            self.phase = Phase::Listening;
        }
    }

    /// `voice_said`: a chunk of what the voice agent says for the voiced agent's turn `turn`. Each
    /// sentence is spoken once it is finished, in order, one at a time; `done` finishes what is
    /// left. `reply` marks words about the turn's finished reply; the others acknowledge the
    /// message. Words of a newer turn drop an older one's queued acknowledgement and keep its
    /// queued answer, which only a newer answer replaces; words of a turn that was cut off are not
    /// spoken. Words that come while the person is mid-turn wait until it is sent, when a waiting
    /// acknowledgement is dropped.
    pub fn voice_said(&mut self, turn: u64, text: &str, done: bool, reply: bool) -> Vec<Effect> {
        if matches!(self.phase, Phase::Off | Phase::Asking | Phase::Downloading | Phase::Starting) {
            return vec![];
        }
        let s = &mut self.stream;
        if turn <= s.cut_through || turn < s.turn || (!reply && turn <= s.stale) {
            return vec![];
        }
        if turn > s.turn {
            s.turn = turn;
            s.partial.clear();
            s.sentences.retain(|s| s.reply);
            s.begun = false;
        }
        if reply {
            s.sentences.retain(|s| !s.reply || s.turn >= turn);
        }
        s.done = done;
        s.partial_reply = reply;
        s.partial.push_str(text);
        let (found, rest) = sentences(&s.partial, done);
        s.partial = rest;
        s.sentences.extend(found.into_iter().map(|text| Sentence { turn, reply, text }));
        self.speak_next()
    }

    /// Say the next finished sentence, unless something plays or the person is mid-turn.
    fn speak_next(&mut self) -> Vec<Effect> {
        if self.halted || !matches!(self.phase, Phase::Listening | Phase::Thinking) {
            return vec![];
        }
        while let Some(sentence) = self.stream.sentences.pop_front() {
            let text = crate::spoken::from(&sentence.text);
            if text.is_empty() {
                continue;
            }
            if !self.stream.begun || self.last_turn != sentence.turn {
                self.last.clear();
                self.heard_aloud.clear();
                self.last_turn = sentence.turn;
            } else {
                self.last.push(' ');
            }
            self.last.push_str(&text);
            self.stream.speaking = true;
            self.stream.begun = true;
            self.replaying = false;
            self.answering = true;
            self.answered();
            self.caption = Some(text.clone());
            self.phase = Phase::Speaking;
            self.speech += 1;
            return vec![Effect::Speak { text, speech: self.speech }];
        }
        vec![]
    }

    /// Say the agent's reply (Markdown). A reply that comes while the person is mid-turn waits
    /// until that turn is sent, so neither is lost.
    pub fn speak(&mut self, reply: &str) -> Vec<Effect> {
        match self.phase {
            Phase::Off | Phase::Asking | Phase::Downloading | Phase::Starting => return vec![],
            Phase::Hearing | Phase::Transcribing => {
                self.waiting = Some(reply.to_owned());
                return vec![];
            }
            _ => {}
        }
        let text = crate::spoken::from(reply);
        if text.is_empty() {
            if self.phase == Phase::Thinking {
                self.phase = Phase::Listening;
            }
            return vec![];
        }
        self.stream.speaking = false;
        self.answered();
        self.last = text.clone();
        self.heard_aloud.clear();
        self.replaying = false;
        let (found, rest) = sentences(&text, true);
        self.reading = found.into_iter().chain([rest]).filter(|s| !s.trim().is_empty()).collect();
        let first = self.reading.pop_front().unwrap_or(text);
        self.read(first)
    }

    fn read(&mut self, text: String) -> Vec<Effect> {
        self.caption = Some(text.clone());
        self.phase = Phase::Speaking;
        self.speech += 1;
        vec![Effect::Speak { text, speech: self.speech }]
    }

    /// Speech `speech` played to its end: the next sentence waiting is spoken.
    pub fn spoke(&mut self, speech: u64) -> Vec<Effect> {
        if self.phase != Phase::Speaking || speech != self.speech {
            return vec![];
        }
        self.phase = Phase::Listening;
        self.level = 0.;
        self.stream.speaking = false;
        self.confirmed = true;
        if !std::mem::take(&mut self.replaying) {
            self.heard_aloud = self.caption.clone().unwrap_or_default();
        }
        if let Some(next) = self.reading.pop_front() {
            return self.read(next);
        }
        let effects = self.speak_next();
        if !effects.is_empty() {
            return effects;
        }
        // The reply ended while a sound over it is still being heard.
        if self.over {
            self.phase = Phase::Hearing;
            return effects;
        }
        // A reply that came while "say that again" was said follows the one read again.
        match self.waiting.take() {
            Some(reply) => self.speak(&reply),
            None => effects,
        }
    }

    /// A press on the orb, or speech while it speaks: silence at once, and listen. The unspoken
    /// rest is dropped from audio only, with what the voice agent says later for the same turn; the
    /// chat keeps the whole reply.
    pub fn interrupt(&mut self) -> Vec<Effect> {
        if self.phase != Phase::Speaking {
            return vec![];
        }
        self.note_cut();
        self.stream.cut();
        self.reading.clear();
        self.halted = false;
        self.confirmed = true;
        self.speech += 1;
        self.phase = Phase::Listening;
        self.level = 0.;
        vec![Effect::Silence]
    }

    /// Whether the voiced agent is working, as its window sees it.
    pub fn set_working(&mut self, on: bool) {
        self.working = on;
    }

    /// Whether the working sound plays: the agent works, the person has heard an answer to their
    /// turn, and neither side is talking.
    pub fn cue(&self) -> bool {
        self.working && self.confirmed && !self.over && matches!(self.phase, Phase::Listening | Phase::Thinking)
    }

    /// The VAD heard speech start in `session`. Over a reply it may be noise, so the reply only
    /// gets quieter until the words are known.
    pub fn heard_start(&mut self, session: u64) -> Vec<Effect> {
        if session != self.session || self.muted || self.over {
            return vec![];
        }
        // A reply between two of its sentences is still being talked over.
        if self.phase == Phase::Speaking || (self.phase != Phase::Hearing && self.stream.live()) {
            self.over = true;
            self.over_turn = if self.phase == Phase::Speaking && self.stream.speaking { self.last_turn } else { self.stream.turn };
            self.heard.clear();
            self.settled = 0;
            return vec![Effect::Duck(true)];
        }
        if matches!(self.phase, Phase::Listening | Phase::Thinking) {
            self.heard.clear();
            self.settled = 0;
            self.answered();
            self.phase = Phase::Hearing;
        }
        vec![]
    }

    /// The words of a sound that began over a reply: real ones stop it and are sent, filler and
    /// noise let it go on.
    fn judged(&mut self, result: Result<String, String>) -> Vec<Effect> {
        self.over = false;
        self.heard.clear();
            self.settled = 0;
        let text = result.map(|t| t.trim().to_owned()).unwrap_or_default();
        if let Some(effects) = self.command(&text) {
            let mut all = [vec![Effect::Duck(false)], effects].concat();
            // "Show me that" leaves the reply being read; the others have said what follows.
            if wheel_chat::voice::command(&text) == Some(wheel_chat::voice::Command::Show) {
                all.extend(self.resume());
            }
            self.halted = false;
            return all;
        }
        let owner = self.owner.clone().filter(|_| !wheel_chat::voice::is_filler(&text, true));
        let Some(owner) = owner else {
            let mut effects = vec![Effect::Duck(false)];
            if matches!(self.phase, Phase::Hearing | Phase::Transcribing) {
                self.phase = Phase::Listening;
                self.halted = false;
                effects.extend(match self.waiting.take() {
                    Some(reply) => self.speak(&reply),
                    None => self.speak_next(),
                });
            }
            effects.extend(self.resume());
            return effects;
        };
        self.halted = false;
        let mut effects = vec![];
        if self.phase == Phase::Speaking || self.stream.turn == self.over_turn {
            self.note_cut();
        }
        if self.phase == Phase::Speaking {
            self.speech += 1;
            self.reading.clear();
            effects.push(Effect::Silence);
        }
        effects.push(Effect::Duck(false));
        // A newer turn's words, and a reply that waited, were not talked over: they follow the send.
        self.cut_talked_over();
        self.confirmed = true;
        self.answered();
        self.answering = false;
        self.said_count += 1;
        self.said = Some(Said { owner, text, id: self.said_count });
        self.phase = Phase::Thinking;
        effects
    }

    /// The reply is about to be stopped: note it when some of it has not been read.
    fn note_cut(&mut self) {
        let s = &self.stream;
        let playing = self.phase == Phase::Speaking && (!self.replaying || !self.reading.is_empty());
        let queued = !s.sentences.is_empty() || (!s.done && (s.begun || !s.partial.trim().is_empty()));
        if !playing && !queued {
            return;
        }
        // Words of a turn nothing has been read of: what was heard belongs to the one before.
        let fresh = self.phase != Phase::Speaking && (!s.begun || s.turn != self.last_turn);
        let heard = if fresh { String::new() } else { self.heard_aloud.clone() };
        self.cut(heard);
    }

    fn cut(&mut self, heard: String) {
        if let Some(owner) = self.owner.clone() {
            let id = self.cut.as_ref().map_or(1, |c| c.id + 1);
            self.cut = Some(Cut { owner, heard, id });
        }
    }

    /// Act on a turn that is only a command, in the app; none for a turn to send, which "say that
    /// again" is too while nothing has been read.
    fn command(&mut self, text: &str) -> Option<Vec<Effect>> {
        use wheel_chat::voice::Command;
        let command = wheel_chat::voice::command(text)?;
        if command == Command::Repeat && self.last.is_empty() {
            return None;
        }
        let mut effects = vec![];
        if command == Command::Hold {
            self.note_cut();
            // A reply that waited is read none of; one still being worked on is dropped too.
            if self.waiting.is_some() {
                self.cut(String::new());
            } else if self.working && self.answering && self.phase != Phase::Speaking {
                self.cut(self.heard_aloud.clone());
            }
        }
        if command != Command::Show && self.phase == Phase::Speaking {
            self.speech += 1;
            effects.push(Effect::Silence);
        }
        // A sound that ended no turn leaves the phase where the reply had it.
        if command != Command::Show || self.phase != Phase::Speaking {
            self.phase = Phase::Listening;
        }
        self.level = 0.;
        match command {
            Command::Hold => {
                let unread = self.stream.sentences.iter().map(|s| crate::spoken::from(&s.text)).collect::<Vec<_>>().join(" ");
                if !unread.is_empty() {
                    if self.stream.begun && self.last_turn == self.stream.turn {
                        self.last = format!("{} {unread}", self.last);
                    } else {
                        self.last = unread;
                    }
                }
                self.stream.cut();
                self.reading.clear();
                self.confirmed = true;
                if let Some(reply) = self.waiting.take() {
                    self.last = crate::spoken::from(&reply);
                }
            }
            Command::Repeat => {
                self.stream.speaking = false;
                self.reading.clear();
                self.replaying = true;
                self.caption = Some(self.last.clone());
                self.phase = Phase::Speaking;
                self.speech += 1;
                effects.push(Effect::Speak { text: self.last.clone(), speech: self.speech });
            }
            Command::Show => {
                self.show += 1;
                if self.phase == Phase::Listening {
                    effects.extend(match self.waiting.take() {
                        Some(reply) => self.speak(&reply),
                        None => self.speak_next(),
                    });
                }
            }
        }
        Some(effects)
    }

    /// The words of the turn being spoken in `session`: none when nothing changed, else what the
    /// audio does. A real word over a reply quiets it while the person is still talking; the
    /// finished words decide whether it stays stopped.
    pub fn partial(&mut self, session: u64, text: String, settled: usize) -> Option<Vec<Effect>> {
        let shows = session == self.session && (self.phase == Phase::Hearing || self.over) && !self.muted && (self.heard != text || self.settled != settled);
        if !shows {
            return None;
        }
        self.heard = text;
        self.settled = settled;
        if self.over && !self.halted && !wheel_chat::voice::is_filler(&self.heard, true) {
            self.halted = true;
            return Some(vec![Effect::Silence]);
        }
        Some(vec![])
    }

    /// What was quieted for a sound that turned out to stop nothing is said again, from the start
    /// of its sentence.
    fn resume(&mut self) -> Vec<Effect> {
        if !std::mem::take(&mut self.halted) {
            return vec![];
        }
        if self.phase != Phase::Speaking {
            return self.speak_next();
        }
        let Some(text) = self.caption.clone() else { return vec![] };
        self.speech += 1;
        vec![Effect::Speak { text, speech: self.speech }]
    }

    /// Drop the rest of the reply the sound began over. A newer turn's words were not talked over.
    fn cut_talked_over(&mut self) {
        if self.stream.turn == self.over_turn {
            self.stream.cut();
        } else {
            let over = self.over_turn;
            self.stream.cut_through = self.stream.cut_through.max(over);
            self.stream.sentences.retain(|s| s.turn > over);
            // The older turn's sentence is silenced, so no end of it will come to clear these.
            self.stream.speaking = false;
            self.stream.begun = false;
        }
    }

    /// The VAD heard the turn end in `session`; the model is transcribing it.
    pub fn turn_ended(&mut self, session: u64) {
        if session == self.session && self.phase == Phase::Hearing {
            self.phase = Phase::Transcribing;
        }
    }

    /// The model turned the turn into `result`: a turn to send, or back to listening.
    pub fn transcribed(&mut self, session: u64, result: Result<String, String>) -> Vec<Effect> {
        if session != self.session {
            return vec![];
        }
        if self.over {
            return self.judged(result);
        }
        if self.phase != Phase::Transcribing {
            return vec![];
        }
        let Some(owner) = self.owner.clone() else { return vec![] };
        if let Some(effects) = result.as_ref().ok().and_then(|t| self.command(t)) {
            return effects;
        }
        match result.map(|t| t.trim().to_owned()) {
            Ok(text) if !wheel_chat::voice::is_filler(&text, false) => {
                self.answering = false;
                self.said_count += 1;
                self.said = Some(Said { owner, text, id: self.said_count });
                self.phase = Phase::Thinking;
                vec![]
            }
            // Nothing to send: a reply that waited is spoken now.
            _ => {
                self.phase = Phase::Listening;
                match self.waiting.take() {
                    Some(reply) => self.speak(&reply),
                    None => self.speak_next(),
                }
            }
        }
    }

    /// The microphone's level at `now_ms`; true when the orb's level changed.
    pub fn input_level(&mut self, rms: f32, now_ms: u64) -> bool {
        matches!(self.phase, Phase::Listening | Phase::Hearing) && !self.muted && self.publish(rms, now_ms)
    }

    /// The speech's level at `now_ms`; true when the orb's level changed.
    pub fn output_level(&mut self, rms: f32, now_ms: u64) -> bool {
        self.phase == Phase::Speaking && self.publish(rms, now_ms)
    }

    fn publish(&mut self, rms: f32, now_ms: u64) -> bool {
        if self.level_at.is_some_and(|at| now_ms.saturating_sub(at) < LEVEL_EVERY_MS) {
            return false;
        }
        self.level_at = Some(now_ms);
        self.level = (rms * 8.).min(1.);
        if self.levels.len() == crate::dictation::LEVELS {
            self.levels.remove(0);
        }
        self.levels.push(rms);
        true
    }

    /// Whether `other` differs from this only in the orb's level.
    pub fn same_but_level(&self, other: &Voice) -> bool {
        let still = |v: &Voice| Voice { level: 0., level_at: None, levels: vec![], ..v.clone() };
        still(self) == still(other)
    }

    /// How many turns to send have been heard.
    pub fn said_count(&self) -> u64 {
        self.said_count
    }

    /// Whether a reply waits for the person's turn to be sent.
    pub fn reply_waiting(&self) -> bool {
        self.waiting.is_some()
    }

    fn reset(&mut self) {
        self.waiting = None;
        self.over = false;
        self.halted = false;
        self.last.clear();
        self.heard_aloud.clear();
        self.reading.clear();
        self.replaying = false;
        self.answering = false;
        self.working = false;
        self.confirmed = false;
        self.line = Line::default();
        self.delivery = Delivery::default();
        self.stream = Stream::default();
        self.muted = false;
        self.level = 0.;
        self.levels.clear();
        self.caption = None;
        self.progress = 0.;
    }

    fn fail(&mut self, why: String) -> Vec<Effect> {
        self.reset();
        self.problem = Some(why);
        self.phase = Phase::Off;
        vec![Effect::StopAudio]
    }
}

/// One window's voice session: the agent pane it covers and what it has done with wheeld.
#[derive(Clone, Debug, Default)]
pub struct Session {
    pub agent: String,
    pub pane: String,
    /// The `lease_claim` request, until wheeld answers it.
    pub claim_req: Option<u64>,
    /// This connection's id as the `voice` lease names its holder, once claimed.
    pub holder: Option<String>,
    /// The secret the lease was claimed with, to take it back with after a dropped link.
    pub token: String,
    /// The lease key this call holds.
    pub key: String,
    /// The link dropped and the lease has not been asked for again.
    pub lost: bool,
    /// The claim awaited is that taking back.
    pub reclaiming: bool,
    /// What the app's voice was last told of the agent working.
    pub working: bool,
    /// The last spoken turn already sent, so the same turn is never sent twice.
    pub sent: u64,
    /// The last stopped reply already told.
    pub told: u64,
    /// The last "show me that" already acted on.
    pub shown: u64,
    /// A spoken turn was sent and nothing has yet been said after the agent finished it.
    pub owed: bool,
    /// The `agent_voice` and the last spoken turn's `agent_send`, until wheeld answers each.
    pub line_req: Option<u64>,
    pub send_req: Option<u64>,
    /// wheeld streams the voice agent's words (`voice_said`); without it the last reply is spoken
    /// when the agent's turn ends.
    pub streamed: bool,
}

impl Session {
    /// The link to wheeld dropped, and the lease and both requests with it.
    pub fn link_down(&mut self) {
        // Anything asked of the lease, answered or not, is asked again.
        self.lost |= self.holder.take().is_some() | self.claim_req.take().is_some();
        self.line_req = None;
        self.send_req = None;
        // wheeld drops the voice agent with the connection, so replies are read out from here.
        self.streamed = false;
    }

    /// The link is back: take the lease back with request `req`; the token to name, or none when
    /// nothing was lost.
    pub fn reclaim(&mut self, req: u64) -> Option<String> {
        if !std::mem::take(&mut self.lost) {
            return None;
        }
        self.claim_req = Some(req);
        self.reclaiming = true;
        Some(self.token.clone())
    }

    pub fn owner(&self, window: &str) -> Owner {
        Owner { window: window.to_owned(), agent: self.agent.clone() }
    }

    /// Whether the app's voice now belongs to another window or conversation: this session ends
    /// without stopping it.
    pub fn moved_away(&self, window: &str, voice: &Voice) -> bool {
        voice.owner.as_ref().is_some_and(|o| *o != self.owner(window))
    }

    /// What this session's agent has not yet been told was heard of a reply the person stopped.
    pub fn take_cut(&mut self, window: &str, voice: &Voice) -> Option<String> {
        let cut = voice.cut.as_ref().filter(|c| c.owner == self.owner(window) && c.id > self.told)?;
        self.told = cut.id;
        Some(cut.heard.clone())
    }

    /// Whether the person asked, since last time, to be shown what this session's agent wrote.
    pub fn take_show(&mut self, window: &str, voice: &Voice) -> bool {
        let asked = voice.show > self.shown && voice.owner.as_ref().is_some_and(|o| *o == self.owner(window));
        if asked {
            self.shown = voice.show;
        }
        asked
    }

    /// A turn the person said to this session that it has not sent yet, once.
    pub fn take_said(&mut self, window: &str, voice: &Voice) -> Option<String> {
        let said = voice.said.as_ref().filter(|s| s.owner == self.owner(window) && s.id > self.sent)?;
        self.sent = said.id;
        Some(said.text.clone())
    }

    /// Whether the agent's last reply is spoken when its turn ends: only when wheeld streams no
    /// voice agent's words.
    pub fn speaks_reply(&self) -> bool {
        !self.streamed
    }

    /// Where its pill draws: in its pane's composer slot while the pane is among `shown`, else
    /// floating over the window, so the voice state and its X stay on screen.
    pub fn place<'a>(&self, mut shown: impl Iterator<Item = &'a str>) -> Place {
        if shown.any(|p| p == self.pane) { Place::Docked } else { Place::Floating }
    }
}

/// Where a session's pill draws (`Session::place`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Docked,
    Floating,
}

/// How the pill shows the voice state: the word and its colour (spike voice-r6-mac, variant
/// Line). Mute wins over the phase. The word says which of the steps is under way: microphone
/// ready, voice agent ready, transcribing, sending, sent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub color: u32,
    pub word: &'static str,
}

/// The reply's cyan, the phone's `.cyan`.
const REPLY: u32 = 0x64D2FF;

pub fn look(v: &Voice) -> Look {
    if v.muted {
        return Look { color: crate::racks::STOPPED, word: "Muted" };
    }
    match v.phase {
        Phase::Listening if v.delivery == Delivery::Failed => Look { color: crate::racks::STOPPED, word: "Not sent" },
        Phase::Listening | Phase::Hearing => Look {
            color: crate::racks::ACCENT,
            word: match v.line {
                Line::Starting => "Listening · voice starting",
                Line::Ready => "Listening",
                Line::Failed => "Listening · reading full replies",
            },
        },
        Phase::Transcribing => Look { color: crate::racks::TEXT_SECONDARY, word: "Transcribing…" },
        Phase::Thinking => Look {
            color: crate::racks::TEXT_SECONDARY,
            word: match v.delivery {
                Delivery::Sending => "Sending…",
                Delivery::Sent => "Sent",
                Delivery::None | Delivery::Failed => "Thinking",
            },
        },
        Phase::Speaking => Look { color: REPLY, word: "Speaking · click to interrupt" },
        Phase::Asking | Phase::Downloading => Look { color: crate::racks::TEXT_SECONDARY, word: "Needs the speech models" },
        Phase::Starting => Look { color: crate::racks::TEXT_SECONDARY, word: "Starting…" },
        Phase::Off => Look { color: crate::racks::TEXT_SECONDARY, word: "Off" },
    }
}

/// The pill's caption: what is being said, cut to its last `max` characters so the newest
/// words stay in view.
pub fn caption(text: &str, max: usize) -> String {
    let count = text.chars().count();
    if count <= max {
        return text.to_owned();
    }
    let tail: String = text.chars().skip(count - max + 1).collect();
    format!("…{}", tail.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owner(window: &str, agent: &str) -> Owner {
        Owner { window: window.into(), agent: agent.into() }
    }

    /// Voice open for w1/a1 and listening.
    fn listening() -> Voice {
        let mut v = Voice::default();
        assert_eq!(v.start(owner("w1", "a1"), true), vec![Effect::StartAudio { session: 1 }]);
        v.started(1);
        assert_eq!(v.phase, Phase::Listening);
        v
    }

    #[test]
    fn a_turn_is_heard_sent_and_its_reply_spoken() {
        let mut v = listening();
        v.heard_start(1);
        assert_eq!(v.phase, Phase::Hearing);
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok(" what is two plus two ".into())), vec![]);
        assert_eq!(v.said, Some(Said { owner: owner("w1", "a1"), text: "what is two plus two".into(), id: 1 }));
        assert_eq!(v.phase, Phase::Thinking);
        assert_eq!(v.sent(), vec![]);
        assert_eq!(v.speak("**Four.**"), vec![Effect::Speak { text: "Four.".into(), speech: 1 }]);
        assert_eq!((v.phase, v.caption.as_deref()), (Phase::Speaking, Some("Four.")));
        v.spoke(0);
        assert_eq!(v.phase, Phase::Speaking, "an older speech's end changes nothing");
        v.spoke(1);
        assert_eq!(v.phase, Phase::Listening);
    }

    #[test]
    fn a_reply_that_lands_mid_turn_waits_and_the_turn_is_still_sent() {
        let mut v = listening();
        v.heard_start(1);
        // The reply to an earlier turn arrives while the person speaks.
        assert_eq!(v.speak("The earlier answer."), vec![]);
        assert_eq!(v.phase, Phase::Hearing);
        assert!(v.reply_waiting());
        v.turn_ended(1);
        assert_eq!(v.speak("Still waiting."), vec![]);
        assert_eq!(v.transcribed(1, Ok("and the next question".into())), vec![]);
        assert_eq!(v.said.as_ref().map(|s| s.text.as_str()), Some("and the next question"), "the turn was not dropped");
        // Spoken once the turn is sent, the newest reply that waited.
        assert_eq!(v.sent(), vec![Effect::Speak { text: "Still waiting.".into(), speech: 1 }]);
        assert!(!v.reply_waiting());
    }

    #[test]
    fn the_words_heard_so_far_show_only_while_the_person_speaks() {
        let mut v = listening();
        assert_eq!(v.partial(1, "noise".into(), 0), None, "nobody is speaking");
        v.heard_start(1);
        assert!(v.partial(1, "what is".into(), 0).is_some());
        assert!(v.partial(1, "what is".into(), 4).is_some(), "a pause settled words");
        assert_eq!(v.settled, 4);
        assert_eq!(v.partial(1, "what is".into(), 4), None, "nothing changed");
        // A pause inside the turn keeps what was heard.
        v.heard_start(1);
        assert_eq!(v.heard, "what is");
        v.turn_ended(1);
        v.transcribed(1, Ok("what is two".into()));
        assert_eq!(v.partial(1, "late".into(), 0), None);
        v.heard_start(1);
        assert_eq!(v.heard, "", "a new turn starts empty");
    }

    #[test]
    fn a_waiting_reply_is_spoken_when_the_turn_had_no_words() {
        let mut v = listening();
        v.heard_start(1);
        v.speak("Here it is.");
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("  ".into())), vec![Effect::Speak { text: "Here it is.".into(), speech: 1 }]);
        assert_eq!(v.said, None);
    }

    #[test]
    fn a_stop_from_another_owner_changes_nothing() {
        let mut v = listening();
        assert_eq!(v.stop(&owner("w2", "a1")), vec![], "another window's stop");
        assert_eq!(v.stop(&owner("w1", "a2")), vec![], "another conversation's stop");
        assert_eq!(v.phase, Phase::Listening);
        assert_eq!(v.stop(&owner("w1", "a1")), vec![Effect::StopAudio]);
        assert_eq!((v.phase, v.owner.clone()), (Phase::Off, None));
    }

    #[test]
    fn a_start_elsewhere_moves_voice_and_ends_the_old_session() {
        let mut v = listening();
        let mut s = Session { agent: "a1".into(), pane: "p1".into(), ..Default::default() };
        assert!(!s.moved_away("w1", &v));
        assert_eq!(v.start(owner("w2", "a3"), true), vec![Effect::StopAudio, Effect::StartAudio { session: 2 }]);
        assert!(s.moved_away("w1", &v));
        // The old session's audio events are stale.
        v.started(1);
        assert_eq!(v.phase, Phase::Starting);
        v.heard_start(1);
        assert_eq!(v.phase, Phase::Starting);
        assert_eq!(s.take_said("w1", &v), None);
    }

    #[test]
    fn a_session_sends_each_turn_once_and_floats_when_its_pane_is_off_screen() {
        let mut v = listening();
        let mut s = Session { agent: "a1".into(), pane: "p1".into(), ..Default::default() };
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("hello".into()));
        assert_eq!(s.take_said("w2", &v), None, "another window's session takes nothing");
        assert_eq!(s.take_said("w1", &v).as_deref(), Some("hello"));
        assert_eq!(s.take_said("w1", &v), None);
        assert_eq!(s.place(["p0", "p1"].into_iter()), Place::Docked);
        assert_eq!(s.place(["p0"].into_iter()), Place::Floating, "off screen, the pill floats; voice does not end");
    }

    #[test]
    fn talking_over_speech_interrupts_it_and_mute_stops_hearing() {
        let mut v = listening();
        v.speak("A long answer.");
        assert_eq!(v.heard_start(1), vec![Effect::Duck(true)], "quieter until the words are known");
        assert_eq!(v.phase, Phase::Speaking);
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("stop there".into())), vec![Effect::Silence, Effect::Duck(false)]);
        assert_eq!((v.phase, v.said.as_ref().map(|s| s.text.as_str())), (Phase::Thinking, Some("stop there")));
        v.speak("Again.");
        v.heard_start(1);
        assert_eq!(v.set_muted(true), vec![Effect::Mute(true), Effect::Duck(false)]);
        assert_eq!(v.heard_start(1), vec![], "muted, nothing is heard");
        assert!(!v.input_level(0.5, 1_000));
        v.set_muted(false);
        v.speak("Again.");
        assert_eq!(v.interrupt(), vec![Effect::Silence]);
        assert_eq!(v.interrupt(), vec![]);
    }

    fn speak(text: &str, speech: u64) -> Vec<Effect> {
        vec![Effect::Speak { text: text.into(), speech }]
    }

    #[test]
    fn streamed_sentences_are_spoken_in_order_one_at_a_time() {
        let mut v = listening();
        assert_eq!(v.voice_said(1, "Hello there. How", false, false), speak("Hello there.", 1), "the first sentence goes before the turn ends");
        assert_eq!(v.voice_said(1, " are you? Fine", false, false), vec![], "one at a time");
        assert_eq!(v.spoke(1), speak("How are you?", 2));
        assert_eq!(v.spoke(2), vec![], "the last sentence waits for more words or done");
        assert_eq!(v.phase, Phase::Listening);
        assert_eq!(v.voice_said(1, "", true, false), speak("Fine.", 3));
        assert_eq!(v.caption.as_deref(), Some("Fine."));
        assert_eq!(v.spoke(3), vec![]);
        assert_eq!(v.phase, Phase::Listening);
    }

    #[test]
    fn an_interrupt_drops_the_queue_and_the_rest_of_its_turn() {
        let mut v = listening();
        v.voice_said(1, "One. Two. Three. ", true, false);
        assert_eq!(v.interrupt(), vec![Effect::Silence]);
        assert_eq!(v.spoke(1), vec![], "the cut sentence's end plays nothing more");
        assert_eq!(v.voice_said(1, "Four. ", true, false), vec![], "later words of a cut turn are not spoken");
        assert_eq!(v.voice_said(2, "A new turn. ", true, false), speak("A new turn.", 3));
    }

    #[test]
    fn talking_over_a_streamed_turn_cuts_it_even_between_sentences() {
        let mut v = listening();
        v.voice_said(1, "One. Two. ", true, false);
        assert_eq!(v.heard_start(1), vec![Effect::Duck(true)]);
        v.turn_ended(1);
        v.transcribed(1, Ok("stop".into()));
        assert_eq!(v.sent(), vec![], "the queued sentence was dropped");
        // A sound whose start is heard after a sentence ended, with the turn's next words still to come.
        let mut v = listening();
        v.voice_said(1, "One. Two", false, false);
        assert_eq!(v.spoke(1), vec![]);
        assert_eq!(v.heard_start(1), vec![Effect::Duck(true)]);
        v.turn_ended(1);
        v.transcribed(1, Ok("wait".into()));
        assert_eq!(v.voice_said(1, " and three.", true, false), vec![]);
        assert_eq!(v.sent(), vec![], "nothing more of the turn talked over is spoken");
    }

    #[test]
    fn a_link_dropped_mid_sentence_leaves_no_reply_to_talk_over() {
        let mut v = listening();
        v.voice_said(1, "One. Two", false, false);
        v.spoke(1);
        v.lost();
        assert_eq!(v.heard_start(1), vec![]);
        assert_eq!(v.phase, Phase::Hearing);
    }

    #[test]
    fn a_first_sentence_still_half_come_is_not_talked_over() {
        let mut v = listening();
        v.voice_said(2, "I'll run", false, false);
        assert_eq!(v.heard_start(1), vec![]);
        assert_eq!(v.voice_said(2, " the tests. Then", false, false), vec![], "it waits for the turn");
    }

    #[test]
    fn words_over_a_reply_keep_the_newer_reply_that_waited() {
        let mut v = listening();
        v.speak("Done.");
        v.heard_start(1);
        v.spoke(1);
        assert_eq!(v.speak("All tests passed."), vec![]);
        v.turn_ended(1);
        v.transcribed(1, Ok("what about lint".into()));
        assert_eq!(v.sent(), speak("All tests passed.", 2));
    }

    fn say(v: &mut Voice, text: &str) -> Vec<Effect> {
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok(text.into()))
    }

    #[test]
    fn hold_on_over_a_reply_stops_it_and_sends_nothing() {
        let mut v = listening();
        v.voice_said(1, "One. Two. ", true, false);
        assert_eq!(say(&mut v, "Hold on."), vec![Effect::Duck(false), Effect::Silence]);
        assert_eq!((v.phase, v.said.clone()), (Phase::Listening, None));
        assert_eq!(v.voice_said(1, "Three. ", true, false), vec![], "the rest of that turn stays unread");
    }

    #[test]
    fn say_that_again_reads_what_was_read_and_goes_on() {
        let mut v = listening();
        v.voice_said(1, "One. Two. Three. ", true, false);
        v.spoke(1);
        v.heard_start(1);
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("Say that again".into())), [vec![Effect::Duck(false), Effect::Silence], speak("One. Two.", 4)].concat());
        assert_eq!(v.said, None);
        assert_eq!(v.spoke(4), speak("Three.", 5), "then the rest");
    }

    #[test]
    fn hold_on_drops_sentences_that_had_not_started() {
        let mut v = listening();
        v.heard_start(1);
        assert_eq!(v.voice_said(2, "Running the tests.", true, false), vec![]);
        v.turn_ended(1);
        v.transcribed(1, Ok("hold on".into()));
        assert_eq!(v.sent(), vec![], "not read after the next send");
        assert_eq!(say(&mut v, "say that again"), speak("Running the tests.", 1));
    }

    #[test]
    fn a_reply_that_came_during_say_that_again_follows_it() {
        let mut v = listening();
        v.speak("Done.");
        v.spoke(1);
        v.heard_start(1);
        assert_eq!(v.speak("All tests pass."), vec![]);
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("say that again".into())), speak("Done.", 2));
        assert_eq!(v.spoke(2), speak("All tests pass.", 3));
    }

    #[test]
    fn with_nothing_read_say_that_again_is_a_message() {
        let mut v = listening();
        say(&mut v, "say that again");
        assert_eq!(v.said.map(|s| s.text), Some("say that again".to_owned()));
    }

    #[test]
    fn show_me_that_asks_for_the_pane_once_and_sends_nothing() {
        let mut v = listening();
        v.speak("Done.");
        v.spoke(1);
        assert_eq!(say(&mut v, "Show me that."), vec![]);
        assert_eq!((v.phase, v.said.clone()), (Phase::Listening, None));
        let mut s = Session { agent: "a1".into(), pane: "p1".into(), ..Default::default() };
        v.owner = Some(s.owner("w"));
        assert!(s.take_show("w", &v));
        assert!(!s.take_show("w", &v));
    }

    #[test]
    fn a_stopped_reply_tells_what_was_heard_and_a_finished_one_does_not() {
        let mut v = listening();
        v.voice_said(1, "One. Two. Three. ", true, false);
        v.spoke(1);
        v.interrupt();
        assert_eq!(v.cut.as_ref().map(|c| c.heard.as_str()), Some("One."));
        let mut s = Session { agent: "a1".into(), pane: "p1".into(), ..Default::default() };
        v.owner = Some(s.owner("w"));
        if let Some(c) = v.cut.as_mut() {
            c.owner = s.owner("w");
        }
        assert_eq!(s.take_cut("w", &v).as_deref(), Some("One."));
        assert_eq!(s.take_cut("w", &v), None);

        let mut v = listening();
        v.speak("Done.");
        v.spoke(1);
        say(&mut v, "hold on");
        assert_eq!(v.cut, None, "all of it was read");

        say(&mut v, "say that again");
        v.interrupt();
        assert_eq!(v.cut, None, "nor when it is stopped while read again");

        let mut v = listening();
        v.speak("One. Two. Three.");
        v.spoke(1);
        v.interrupt();
        assert_eq!(v.cut.as_ref().map(|c| c.heard.as_str()), Some("One."));

        let mut v = listening();
        v.voice_said(1, "Before. ", true, false);
        v.spoke(1);
        v.voice_said(2, "Half a sen", false, false);
        say(&mut v, "hold on");
        assert_eq!(v.cut.as_ref().map(|c| c.heard.as_str()), Some(""), "nothing of the new turn was read");
    }

    #[test]
    fn a_dropped_link_takes_the_lease_back_and_hears_the_new_voice_agent() {
        let mut s = Session { holder: Some("peer1".into()), token: "secret".into(), streamed: true, ..Default::default() };
        s.link_down();
        s.link_down();
        assert_eq!((s.holder.as_deref(), s.streamed), (None, false));
        assert_eq!(s.reclaim(7).as_deref(), Some("secret"));
        assert_eq!((s.claim_req, s.reclaim(8)), (Some(7), None));
        s.link_down();
        assert_eq!(s.reclaim(9).as_deref(), Some("secret"), "a link that drops again before the answer asks the same");

        let mut v = listening();
        v.voice_said(5, "Before. ", true, false);
        v.spoke(1);
        v.lost();
        v.set_line(Line::Ready);
        assert_eq!(v.voice_said(1, "After. ", true, false), speak("After.", 2));
    }

    #[test]
    fn a_newer_turn_drops_what_an_older_one_still_had_queued() {
        let mut v = listening();
        v.voice_said(1, "Old one. Old two. ", true, false);
        assert_eq!(v.voice_said(2, "New. ", true, false), vec![]);
        assert_eq!(v.spoke(1), speak("New.", 2));
        assert_eq!(v.voice_said(1, "Late old. ", true, false), vec![], "an older turn's words come too late");
    }

    #[test]
    fn streamed_words_that_come_mid_turn_wait_until_it_is_sent() {
        let mut v = listening();
        v.heard_start(1);
        assert_eq!(v.voice_said(3, "The answer. ", true, true), vec![]);
        v.turn_ended(1);
        assert_eq!(v.voice_said(3, "More. ", true, true), vec![]);
        assert_eq!(v.transcribed(1, Ok("next".into())), vec![]);
        assert_eq!(v.sent(), speak("The answer.", 1));
        assert_eq!(v.spoke(1), speak("More.", 2));
    }

    #[test]
    fn muting_mid_turn_speaks_what_waited_for_it() {
        let mut v = listening();
        v.heard_start(1);
        assert_eq!(v.voice_said(3, "The answer. ", true, false), vec![]);
        assert_eq!(v.set_muted(true), [vec![Effect::Mute(true)], speak("The answer.", 1)].concat());
    }

    #[test]
    fn the_reply_is_spoken_at_turn_end_only_without_streamed_words() {
        let s = Session { streamed: false, ..Default::default() };
        assert!(s.speaks_reply());
        let s = Session { streamed: true, ..Default::default() };
        assert!(!s.speaks_reply());
    }

    #[test]
    fn sentences_hold_the_last_until_finished() {
        assert_eq!(sentences("One. Two", false), (vec!["One.".into()], "Two".into()));
        assert_eq!(sentences("One. Two.", false), (vec!["One.".into()], "Two.".into()));
        assert_eq!(sentences("One. Two.", true), (vec!["One.".into(), "Two.".into()], String::new()));
        assert_eq!(sentences("  ", true), (vec![], String::new()));
    }

    #[test]
    fn with_no_models_it_asks_and_starts_once_they_are_here() {
        let mut v = Voice::default();
        assert_eq!(v.start(owner("w1", "a1"), false), vec![]);
        assert_eq!(v.phase, Phase::Asking);
        assert_eq!(v.download(), vec![Effect::Download]);
        v.progress(0.5);
        assert_eq!(v.downloaded(Ok(())), vec![Effect::StartAudio { session: 1 }]);
        assert_eq!(v.start_failed(1, "Wheel may not use the microphone."), vec![Effect::StopAudio]);
        assert_eq!((v.phase, v.problem.as_deref()), (Phase::Off, Some("Wheel may not use the microphone.")));
    }

    #[test]
    fn the_level_changes_at_most_fifteen_times_a_second() {
        let mut v = listening();
        assert!(v.input_level(0.0625, 1_000));
        assert_eq!(v.level, 0.5);
        assert!(!v.input_level(0.1, 1_030));
        assert!(v.input_level(1., 1_070));
        assert_eq!(v.level, 1.);
        assert!(!v.output_level(0.1, 2_000), "not speaking");
        let before = v.clone();
        v.input_level(0.01, 3_000);
        assert!(v.same_but_level(&before) && v != before);
    }

    #[test]
    fn the_pill_names_the_phase_and_mute_wins() {
        let word = |phase, muted| look(&Voice { phase, muted, line: Line::Ready, ..Default::default() }).word;
        assert_eq!(word(Phase::Hearing, false), "Listening");
        assert_eq!(word(Phase::Speaking, false), "Speaking · click to interrupt");
        assert_eq!(word(Phase::Speaking, true), "Muted");
    }

    #[test]
    fn the_working_sound_plays_between_the_answer_and_the_reply() {
        let mut v = listening();
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("run the tests".into()));
        v.sent();
        v.set_working(true);
        assert!(!v.cue(), "nothing has been said back yet");
        v.voice_said(1, "Running them. ", true, false);
        assert!(!v.cue(), "not over speech");
        v.spoke(1);
        assert!(v.cue());
        v.heard_start(1);
        assert!(!v.cue(), "not while the person speaks");
        v.turn_ended(1);
        v.transcribed(1, Ok(String::new()));
        assert!(v.cue());
        v.set_working(false);
        assert!(!v.cue());
    }

    #[test]
    fn words_that_arrive_during_a_pause_in_a_message_are_still_spoken() {
        let mut v = listening();
        v.heard_start(1);
        v.voice_said(1, "Running them. ", true, true);
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("run the tests and then lint".into()));
        assert_eq!(v.sent(), vec![Effect::Speak { text: "Running them.".into(), speech: 1 }]);
    }

    #[test]
    fn each_step_of_a_turn_has_its_own_word() {
        let mut v = listening();
        let mut words = vec![look(&v).word];
        v.set_line(Line::Ready);
        words.push(look(&v).word);
        v.heard_start(1);
        v.turn_ended(1);
        words.push(look(&v).word);
        v.transcribed(1, Ok("run the tests".into()));
        v.sent();
        words.push(look(&v).word);
        v.accepted(true);
        words.push(look(&v).word);
        assert_eq!(words, ["Listening · voice starting", "Listening", "Transcribing…", "Sending…", "Sent"]);
        v.sent();
        v.accepted(false);
        assert_eq!(look(&v).word, "Not sent");
        v.heard_start(1);
        assert_eq!(look(&v).word, "Listening");
    }

    #[test]
    fn a_refusal_that_arrives_while_a_reply_plays_is_still_told() {
        let mut v = listening();
        v.heard_start(1);
        v.speak("The earlier answer.");
        v.turn_ended(1);
        v.transcribed(1, Ok("and lint".into()));
        assert_eq!(v.sent().len(), 1, "the waiting reply plays");
        v.accepted(false);
        v.spoke(1);
        assert_eq!(look(&v).word, "Not sent");
    }

    #[test]
    fn with_no_voice_agent_the_reply_is_still_waited_for_and_read() {
        let mut v = listening();
        v.set_line(Line::Failed);
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("run the tests".into()));
        v.sent();
        v.accepted(true);
        assert_eq!(look(&v).word, "Sent");
        assert_eq!(v.speak("All passed."), vec![Effect::Speak { text: "All passed.".into(), speech: 1 }]);
        v.spoke(1);
        assert_eq!(look(&v).word, "Listening · reading full replies");

        let mut v = listening();
        v.set_line(Line::Ready);
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("run the tests".into()));
        v.sent();
        v.lost();
        assert_eq!((v.phase, look(&v).word), (Phase::Listening, "Listening · reading full replies"));
    }

    #[test]
    fn sending_kept_words_again_does_not_drop_the_turn_being_transcribed() {
        let mut v = listening();
        v.heard_start(1);
        v.turn_ended(1);
        v.sent();
        assert_eq!(v.phase, Phase::Transcribing);
        v.transcribed(1, Ok("the second sentence".into()));
        assert_eq!(v.said.as_ref().map(|s| s.text.as_str()), Some("the second sentence"));
    }

    #[test]
    fn with_no_voice_agent_a_stopped_turn_leaves_nothing_to_wait_for() {
        let mut v = listening();
        v.set_line(Line::Failed);
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("run the tests".into()));
        v.sent();
        v.accepted(true);
        v.idle();
        assert_eq!(v.phase, Phase::Listening);
    }

    #[test]
    fn a_held_acknowledgement_is_dropped_once_something_newer_is_said_and_an_answer_is_not() {
        let mut v = listening();
        v.heard_start(1);
        assert_eq!(v.voice_said(1, "Got it. ", true, false), vec![]);
        v.turn_ended(1);
        v.transcribed(1, Ok("and another thing".into()));
        assert_eq!(v.sent(), vec![]);
        assert_eq!(v.voice_said(1, "Still got it. ", true, false), vec![], "its late words too");

        v.heard_start(1);
        v.voice_said(2, "The answer. ", true, true);
        v.turn_ended(1);
        v.transcribed(1, Ok("one more".into()));
        assert_eq!(v.sent(), speak("The answer.", 1));
        assert_eq!(v.voice_said(3, "Looking. ", true, false), vec![]);
        assert_eq!(v.spoke(1), speak("Looking.", 2));

        // A held answer outlives a newer message's acknowledgement.
        let mut v = listening();
        v.heard_start(1);
        v.voice_said(1, "The answer. ", true, true);
        v.voice_said(2, "Looking. ", true, false);
        v.set_muted(true);
        assert_eq!((v.phase, v.caption.as_deref()), (Phase::Speaking, Some("The answer.")));
        assert_eq!(v.spoke(1), speak("Looking.", 2));
    }

    #[test]
    fn stopping_a_held_answer_leaves_no_reply_to_talk_over() {
        let mut v = listening();
        v.heard_start(1);
        v.voice_said(1, "The answer. ", true, true);
        v.voice_said(2, "Looking", false, false);
        v.turn_ended(1);
        v.transcribed(1, Ok("go on".into()));
        v.sent();
        say(&mut v, "stop");
        assert_eq!(v.heard_start(1), vec![], "nothing plays");
        v.turn_ended(1);
        v.transcribed(1, Ok("yes".into()));
        assert_eq!(v.said.as_ref().map(|s| s.text.as_str()), Some("yes"));
    }

    #[test]
    fn a_real_word_over_a_reply_quiets_it_before_the_turn_ends() {
        let mut v = listening();
        v.voice_said(1, "One. Two. Three. ", true, true);
        v.heard_start(1);
        assert_eq!(v.partial(1, "Hmm, yeah".into(), 0), Some(vec![]), "a nod lets it go on");
        assert_eq!(v.partial(1, "no wait".into(), 0), Some(vec![Effect::Silence]));
        assert_eq!(v.partial(1, "no wait the".into(), 0), Some(vec![]));
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("no wait the other one".into())), vec![Effect::Silence, Effect::Duck(false)]);
        assert_eq!(v.said.as_ref().map(|s| s.text.as_str()), Some("no wait the other one"));
        assert_eq!(v.sent(), vec![], "nothing of the stopped reply follows");

        // A live word the finished transcription takes back: the sentence is said again.
        for noise in ["", "Yeah."] {
            let mut v = listening();
            v.voice_said(1, "One. Two. ", true, true);
            v.heard_start(1);
            v.partial(1, "Oak".into(), 0);
            v.turn_ended(1);
            assert_eq!(v.transcribed(1, Ok(noise.into())), [vec![Effect::Duck(false)], speak("One.", 2)].concat(), "{noise}");
            assert_eq!(v.spoke(2), speak("Two.", 3));
            assert_eq!(v.said, None);
        }

        // Commands act on the whole phrase, however early it was quieted.
        let mut v = listening();
        v.voice_said(1, "One. Two. ", true, true);
        v.heard_start(1);
        v.partial(1, "say".into(), 0);
        v.turn_ended(1);
        v.transcribed(1, Ok("say that again".into()));
        assert_eq!(v.spoke(3), speak("Two.", 4), "then the rest");

        let mut v = listening();
        v.speak("Done.");
        v.heard_start(1);
        v.partial(1, "show me".into(), 0);
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("show me that".into())), [vec![Effect::Duck(false)], speak("Done.", 2)].concat());

        // Muting while quieted resumes.
        let mut v = listening();
        v.speak("Done.");
        v.heard_start(1);
        v.partial(1, "wait".into(), 0);
        assert_eq!(v.set_muted(true), [vec![Effect::Mute(true), Effect::Duck(false)], speak("Done.", 2)].concat());
    }

    #[test]
    fn noise_and_nods_over_a_reply_let_it_go_on() {
        for noise in ["", "Hmm.", "Yeah, okay."] {
            let mut v = listening();
            v.voice_said(1, "One. Two. ", true, false);
            v.heard_start(1);
            v.turn_ended(1);
            assert_eq!(v.transcribed(1, Ok(noise.into())), vec![Effect::Duck(false)], "{noise}");
            assert_eq!((v.phase, &v.said), (Phase::Speaking, &None), "{noise}");
            assert_eq!(v.spoke(1), speak("Two.", 2), "{noise}");
        }
    }

    #[test]
    fn a_reply_that_ends_under_a_sound_leaves_it_being_heard() {
        let mut v = listening();
        v.speak("Done.");
        v.heard_start(1);
        v.spoke(1);
        assert_eq!(v.phase, Phase::Hearing);
        assert!(v.partial(1, "and now".into(), 0).is_some());
        v.turn_ended(1);
        assert_eq!(v.transcribed(1, Ok("Hmm.".into())), vec![Effect::Duck(false)]);
        assert_eq!(v.phase, Phase::Listening);
    }

    #[test]
    fn a_hum_while_listening_is_not_sent() {
        let mut v = listening();
        v.heard_start(1);
        v.turn_ended(1);
        v.transcribed(1, Ok("Hmm.".into()));
        assert_eq!((v.phase, &v.said), (Phase::Listening, &None));
    }

    #[test]
    fn a_long_caption_keeps_its_end() {
        assert_eq!(caption("short", 10), "short");
        assert_eq!(caption("one two three four", 10), "…hree four");
        assert_eq!(caption("one two three four", 10).chars().count(), 10);
    }
}
