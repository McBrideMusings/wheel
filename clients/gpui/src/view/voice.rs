//! The composer's microphone and voice mode in a window (wheel-e1xk.2, wheel-e1xk.11,
//! `docs/voice-mode/index.md`): dictation into this window's draft, and voice mode in the composer of
//! the agent pane that opened it, with a pill floating over the window while that pane is off screen. The audio and the
//! models are the app's one `crate::speech`; this window holds wheeld's `voice` lease while voice
//! mode is on and names the agent with `agent_voice`, so its turns carry the voice line
//! (ADR-0055).
use super::*;
use crate::dictation::Dictation;
use crate::speech::{self, Cmd};
use crate::voice::{self, Line, Phase, Session, Voice};

/// The pill's height, docked in the composer's place and floating (spike voice-pill-mac).
pub(super) const PILL: f32 = 52.;
/// The floating pill's width and its gap above the window's bottom row.
const FLOAT_W: f32 = 520.;
/// The level meter's bars: how many, and the tallest.
const BARS: usize = 7;
const BAR_H: f32 = 18.;

/// What the app's speech last said it was doing, as this window shows it.
#[derive(Clone, Default)]
pub(super) struct SpeechState {
    pub dictation: Dictation,
    pub voice: Voice,
    pub manage: crate::speech_settings::Manage,
}

/// What a change of speech draws again in one window.
#[derive(PartialEq)]
pub enum SpeechDraw {
    Nothing,
    /// Only the recording in this agent's composer moved.
    Composer(String),
    All,
}

impl Client {
    /// Speech changed: text dictated in this window goes into its draft, a turn said to this
    /// window's session goes to the agent on its own, and a session whose voice moved elsewhere ends.
    /// Returns what this window draws again.
    pub fn on_speech(&mut self, dictation: &Dictation, voice: &Voice, manage: &crate::speech_settings::Manage) -> SpeechDraw {
        let window = self.window_id().to_owned();
        if let Some(heard) = &dictation.heard
            && self.speech.dictation.heard.as_ref().map(|h| h.id) != Some(heard.id)
            && heard.window == self.dictation_key()
        {
            self.log(format!("dictation: {} chars into {}", heard.text.chars().count(), heard.owner));
            match heard.owner.strip_prefix("term:") {
                Some(pane) => {
                    if !self.term_paste_line(pane, &heard.text) {
                        self.log(format!("dictation: terminal pane {pane} took no text"));
                    }
                }
                None => {
                    let draft = self.draft(&heard.owner);
                    self.set_draft(&heard.owner, crate::dictation::dictated(&draft, &heard.text));
                }
            }
        }
        // Only the level moved: a window not showing the orb draws nothing new.
        // A recording's level is drawn only in the window that records.
        let waveform_moved = self.speech.dictation != *dictation && dictation.window.as_deref() == Some(self.dictation_key().as_str());
        let level_only = !waveform_moved && self.speech.dictation.same_but_level(dictation) && self.speech.voice.same_but_level(voice) && self.speech.manage == *manage;
        // The recording's words and level show in its own composer alone; a terminal's are not in one.
        let composer = dictation.owner.clone().filter(|o| !o.starts_with("term:")).filter(|_| {
            waveform_moved && self.voice.is_none() && self.speech.dictation.same_but_live(dictation) && self.speech.voice.same_but_level(voice) && self.speech.manage == *manage
        });
        self.speech = SpeechState { dictation: dictation.clone(), voice: voice.clone(), manage: manage.clone() };
        if let Some(s) = self.voice.as_mut() {
            if s.moved_away(&window, voice) {
                // Voice is another window's now: this layer goes, and the audio stays with it.
                let s = self.voice.take().expect("checked above");
                self.release_voice_lease(&s);
                self.unsent_to_draft(&s.agent);
                self.log(format!("voice: moved away from {}", s.agent));
                return SpeechDraw::All;
            }
            let show = s.take_show(&window, voice).then(|| s.pane.clone());
            let cut = s.take_cut(&window, voice);
            let said = s.take_said(&window, voice);
            let agent = s.agent.clone();
            // Before the turn that stopped it is sent, so that turn carries it.
            if let Some(heard) = cut
                && self.server_has("agent_voice_heard")
            {
                let req = self.req();
                self.send(&ClientMsg::AgentVoiceHeard { req: Some(req), agent: agent.clone(), heard });
            }
            if let Some(text) = said {
                self.log(format!("voice: said {} chars to {agent}", text.chars().count()));
                self.say(&agent, text);
            }
            if let Some(pane) = show {
                self.log(format!("voice: asked to show {pane}"));
                self.reveal_pane(&pane);
            }
        }
        // Docked in a composer, voice's level moves that composer alone; the floating pill is the window's.
        let composer = composer.or_else(|| self.voice_place().filter(|(_, place)| level_only && *place == voice::Place::Docked).map(|(agent, _)| agent));
        match composer {
            Some(agent) => SpeechDraw::Composer(agent),
            None if !level_only || self.voice.is_some() => SpeechDraw::All,
            None => SpeechDraw::Nothing,
        }
    }

    pub fn draft(&self, agent: &str) -> String {
        self.drafts.get(&self.keys.of(agent)).cloned().unwrap_or_default()
    }

    /// Whether `agent`'s composer holds a message to send: text or files.
    pub(super) fn holds_message(&self, agent: &str) -> bool {
        self.drafts.get(&self.keys.of(agent)).is_some_and(|d| !d.trim().is_empty()) || self.holds_attachments(agent)
    }

    /// The line under `agent`'s composer while dictation works for it.
    pub fn dictation_note(&self, agent: &str) -> Option<String> {
        self.speech.dictation.note(agent)
    }

    /// The download prompt's text, as drawn.
    pub fn dictation_prompt_text(&self) -> String {
        crate::dictation::prompt(&self.speech.dictation.needs, &crate::speech_models::root())
    }

    /// The microphone in `agent`'s composer.
    pub(super) fn toggle_dictation(&mut self, agent: &str) {
        self.press(format!("dictate {agent}"));
        speech::send(Cmd::DictationToggle { agent: agent.to_owned(), window: self.dictation_key() });
    }

    /// What dictation knows this client by: a window holds a client per wheeld, and their agent
    /// names repeat.
    pub(super) fn dictation_key(&self) -> String {
        format!("{}@{}", self.window_id(), self.server())
    }

    /// Where the dictate chord puts words now: the terminal with the keyboard, as `term:<pane>`,
    /// else the agent whose composer has it.
    pub(super) fn dictation_target(&self) -> Option<String> {
        // An embed is a terminal while it has a term; a pane only while it shows one, since
        // switching it to chat leaves its entry in `terms.panes`.
        let terminal = self.keyboard_target().filter(|t| match t.contains('#') {
            true => self.terms.panes.contains_key(t),
            false => self.focused_leaf().is_some_and(|l| l.id == *t && l.kind == "terminal" && l.term.is_some()),
        });
        match terminal {
            Some(pane) => Some(format!("term:{pane}")),
            None => self.typing_agent().map(|(agent, _)| agent),
        }
    }

    /// The dictate chord went down: record until it is let go.
    pub(super) fn talk_press(&mut self, k: &gpui::Keystroke) {
        let Some(owner) = self.dictation_target() else { return };
        let m = k.modifiers;
        if !self.talk_hold.press(&owner, &k.key, [m.control, m.alt, m.shift, m.platform]) {
            return;
        }
        self.press(format!("dictate hold {owner}"));
        speech::send(Cmd::DictationStart { agent: owner, window: self.dictation_key() });
    }

    pub fn talk_key_up(&mut self, k: &gpui::Keystroke) {
        let ended = self.talk_hold.key_up(&k.key);
        self.talk_end(ended);
    }

    pub fn talk_modifiers(&mut self, m: &gpui::Modifiers) {
        let ended = self.talk_hold.modifiers([m.control, m.alt, m.shift, m.platform]);
        self.talk_end(ended);
    }

    /// The window stopped being active, so no release will reach it.
    pub fn talk_release(&mut self) {
        let ended = self.talk_hold.release();
        self.talk_end(ended);
    }

    fn talk_end(&mut self, ended: Option<String>) {
        let Some(owner) = ended else { return };
        self.press(format!("dictate release {owner}"));
        speech::send(Cmd::DictationStop { agent: owner, window: self.dictation_key() });
    }

    /// Run from the palette, which holds nothing: start, or stop what is recording.
    pub(super) fn toggle_dictation_here(&mut self) {
        if let Some(owner) = self.dictation_target() {
            self.toggle_dictation(&owner);
        }
    }

    /// Something was typed into terminal `pane`: a dictation failure drawn over it has been seen.
    pub(super) fn dismiss_terminal_dictation(&mut self, pane: &str) {
        let owner = &self.speech.dictation.problem_owner;
        if owner.as_deref().and_then(|o| o.strip_prefix("term:")) == Some(pane) {
            speech::send(Cmd::DictationDismiss { agent: format!("term:{pane}") });
        }
    }

    pub(super) fn download_dictation_model(&mut self) {
        self.press("dictation download".into());
        speech::send(Cmd::DictationDownload);
    }

    pub(super) fn cancel_dictation(&mut self) {
        self.press("dictation cancel".into());
        speech::send(Cmd::DictationCancel);
    }

    /// The window is closing or leaving this wheeld: a recording started here stops, since
    /// nothing would show it.
    pub(super) fn drop_dictation(&mut self) {
        self.talk_hold.release();
        let d = &self.speech.dictation;
        if d.window.as_deref() == Some(self.dictation_key().as_str()) &&d.phase == crate::dictation::Phase::Recording {
            speech::send(Cmd::DictationCancel);
        }
    }

    /// Whether the round button may offer voice mode: wheeld lists the lease and the voice line.
    pub(super) fn voice_offered(&self) -> bool {
        self.server_has("lease_claim") && self.server_has("agent_voice")
    }

    /// The round button with an empty draft, or Move Voice to This Pane: voice mode talks to
    /// `agent` in `pane`, ending it wherever this window had it.
    pub(super) fn open_voice(&mut self, agent: &str, pane: &str) {
        if self.speech.dictation.holds_mic() || self.voice.as_ref().is_some_and(|s| s.agent == agent) {
            return;
        }
        self.close_voice();
        self.press(format!("voice {agent}"));
        let req = self.req();
        let sent = self.speech.voice.said.as_ref().map_or(0, |s| s.id);
        let streamed = self.server_has("voice_said");
        let token = uuid::Uuid::new_v4().to_string();
        // A key of this call's own, so no other call takes it, another window's on this socket included.
        let key = if self.server_has("voice_per_client") { format!("voice.{token}") } else { "voice".to_owned() };
        let session = Session { agent: agent.to_owned(), pane: pane.to_owned(), claim_req: Some(req), token: token.clone(), key: key.clone(), sent, streamed, ..Default::default() };
        speech::send(Cmd::VoiceStart(session.owner(self.window_id())));
        self.voice = Some(session);
        self.send(&ClientMsg::LeaseClaim { req: Some(req), key, token: Some(token) });
        self.log(format!("voice: open for {agent} in {pane}"));
    }

    /// X, Esc, the pane going, the window closing, or another client taking the lease: the
    /// microphone closes, speech stops, and wheeld drops the voice line and the lease. The stop
    /// names this window and its agent, so it never ends another window's voice.
    pub fn close_voice(&mut self) {
        let Some(s) = self.voice.take() else { return };
        speech::send(Cmd::VoiceStop(s.owner(self.window_id())));
        self.release_voice_lease(&s);
        self.unsent_to_draft(&s.agent);
        self.log(format!("voice: closed for {}", s.agent));
    }

    /// Send spoken words to `agent`; words wheeld does not take are kept to send again.
    pub fn say(&mut self, agent: &str, text: String) {
        let req = self.send_spoken(agent, text.clone());
        if let Some(s) = self.voice.as_mut().filter(|s| s.agent == agent) {
            s.send_req = req;
            s.owed = req.is_some();
        }
        speech::send(Cmd::VoiceSent { reached: req.is_some() });
        match req {
            Some(req) => {
                self.spoken_reqs.insert(req, (agent.to_owned(), text));
            }
            None => {
                self.keep_unsent(agent, &text);
                speech::send(Cmd::VoiceAccepted(false));
            }
        }
    }

    /// Keep `text` for `agent`: on the voice bar while voice talks to it, else in its draft.
    pub fn keep_unsent(&mut self, agent: &str, text: &str) {
        if self.voice.as_ref().is_some_and(|s| s.agent == agent) {
            let kept = self.unsent.entry(self.keys.of(agent)).or_default();
            *kept = crate::dictation::dictated(kept, text);
        } else {
            let draft = self.draft(agent);
            self.set_draft(agent, crate::dictation::dictated(&draft, text));
        }
    }

    /// Voice is leaving `agent`: what it kept goes where the person can still send it.
    fn unsent_to_draft(&mut self, agent: &str) {
        if let Some(text) = self.unsent.remove(&self.keys.of(agent)) {
            let draft = self.draft(agent);
            self.set_draft(agent, crate::dictation::dictated(&draft, &text));
        }
    }

    fn release_voice_lease(&self, s: &Session) {
        // A claim still out is given back too: it arrives first. wheeld ends the call with its key.
        if s.holder.is_some() || s.claim_req.is_some() {
            self.send(&ClientMsg::LeaseRelease { req: None, key: s.key.clone() });
        }
    }

    /// wheeld answered the claim: this connection holds the lease, so the agent gets the voice line.
    pub(super) fn on_lease_claimed(&mut self, req: u64, owner: &str) {
        let Some(s) = self.voice.as_mut().filter(|s| s.claim_req == Some(req)) else { return };
        s.claim_req = None;
        s.reclaiming = false;
        s.holder = Some(owner.to_owned());
        let agent = s.agent.clone();
        let line_req = self.req();
        if let Some(s) = self.voice.as_mut() {
            s.line_req = Some(line_req);
        }
        self.send(&ClientMsg::AgentVoice { req: Some(line_req), agent: Some(agent.clone()) });
        self.log(format!("voice: lease held as {owner}; voice line on for {agent}"));
    }

    /// wheeld answered `req`, which may be this session's voice agent or its last spoken turn.
    pub(super) fn voice_answered(&mut self, req: u64, refused: Option<&str>) {
        if let Some((agent, text)) = self.spoken_reqs.remove(&req)
            && refused.is_some()
        {
            self.keep_unsent(&agent, &text);
        }
        let Some(s) = self.voice.as_mut() else { return };
        if s.line_req == Some(req) {
            s.line_req = None;
            if let Some(why) = refused {
                let why = why.to_owned();
                self.log(format!("voice: no voice agent: {why}"));
            }
            if refused.is_none() {
                speech::send(Cmd::VoiceLine(Line::Ready));
            } else {
                self.voice_agent_gone();
            }
        } else if s.send_req == Some(req) {
            s.send_req = None;
            speech::send(Cmd::VoiceAccepted(refused.is_none()));
        }
    }

    /// The link to wheeld dropped: neither request will be answered.
    pub(super) fn voice_link_down(&mut self) {
        // Whether these arrived is unknown, so they are kept for the person to send, never sent unasked.
        for (agent, text) in std::mem::take(&mut self.spoken_reqs).into_values() {
            self.keep_unsent(&agent, &text);
            self.composer_errors.insert(self.keys.of(&agent), "The connection dropped; this may not have been sent.".into());
        }
        let Some(s) = self.voice.as_mut() else { return };
        s.link_down();
        speech::send(Cmd::VoiceLost);
    }

    /// The first `status` of a new connection: voice mode takes its lease back, unless another
    /// client took the call meanwhile. A `wheeld` that cannot say so is left alone.
    pub(super) fn voice_link_up(&mut self) {
        if !self.server_has("lease_reclaim") {
            return;
        }
        let req = self.req();
        let streamed = self.server_has("voice_said");
        let Some(s) = self.voice.as_mut() else { return };
        let Some(token) = s.reclaim(req) else { return };
        s.streamed = streamed;
        let key = s.key.clone();
        self.send(&ClientMsg::LeaseReclaim { req: Some(req), key, token });
        self.log("voice: link back; taking the call back".into());
    }

    /// wheeld refused the claim: voice mode closes and says why under the composer.
    pub(super) fn on_lease_refused(&mut self, req: u64, message: &str) {
        let Some((agent, reclaiming)) = self.voice.as_ref().filter(|s| s.claim_req == Some(req)).map(|s| (s.agent.clone(), s.reclaiming)) else { return };
        self.close_voice();
        let why = if reclaiming { "Voice mode moved to another device.".to_owned() } else { format!("Voice mode could not start: {message}") };
        self.composer_errors.insert(self.keys.of(&agent), why);
    }

    /// The `voice` lease changed hands: another client taking it ends voice mode here.
    pub(super) fn on_lease(&mut self, key: &str, owner: Option<&str>) {
        let Some(s) = self.voice.as_mut() else { return };
        if key != s.key || s.holder.is_none() || s.holder.as_deref() == owner {
            return;
        }
        // The lease is gone already: nothing to release.
        s.holder = None;
        let agent = s.agent.clone();
        self.close_voice();
        self.composer_errors.insert(self.keys.of(&agent), "Voice mode moved to another device.".into());
    }

    /// `agent`'s turn ended: in voice mode its reply is spoken, unless wheeld streams what the
    /// voice agent says instead.
    pub(super) fn voice_turn_ended(&mut self, agent: &str) {
        let Some(s) = self.voice.as_mut().filter(|s| s.agent == agent && s.speaks_reply()) else { return };
        s.owed = false;
        let text = self.transcripts.get(agent).and_then(Transcript::last_reply).unwrap_or_default();
        speech::send(Cmd::VoiceSpeak(text));
    }

    /// The voice agent's process ended: finished replies are read out instead, starting with the
    /// one it never got to.
    pub(super) fn on_voice_gone(&mut self, agent: &str) {
        if self.voice.as_ref().is_none_or(|s| s.agent != agent || s.holder.is_none()) {
            return;
        }
        self.log(format!("voice: the voice agent for {agent} ended"));
        self.voice_agent_gone();
    }

    /// No voice agent from here: read finished replies, the one still owed first.
    fn voice_agent_gone(&mut self) {
        let Some(s) = self.voice.as_mut() else { return };
        s.streamed = false;
        let (agent, owed) = (s.agent.clone(), s.owed);
        speech::send(Cmd::VoiceLine(Line::Failed));
        if owed && !self.transcripts.get(&agent).is_some_and(Transcript::busy) {
            self.voice_turn_ended(&agent);
        }
    }

    /// Tell the app's voice when the voiced agent starts or stops working. One waiting on a
    /// permission or a question is not working.
    pub(super) fn sync_voice_working(&mut self) {
        let Some(s) = self.voice.as_mut() else { return };
        let working = self.link == Link::Up && self.transcripts.get(&s.agent).is_some_and(Transcript::busy) && crate::perms::waiting(&self.perms, &s.agent).is_none();
        if s.working != working {
            s.working = working;
            speech::send(Cmd::VoiceWorking(working));
            if !working && !self.transcripts.get(&s.agent).is_some_and(Transcript::busy) {
                speech::send(Cmd::VoiceIdle);
            }
        }
    }

    /// `voice_said`: what the voice agent says for this window's voiced agent, spoken as it streams.
    pub(super) fn on_voice_said(&mut self, agent: &str, turn: u64, text: &str, done: bool, reply: bool) {
        if self.voice.as_ref().is_none_or(|s| s.agent != agent || s.holder.is_none()) {
            return;
        }
        let finished = done && reply && !self.transcripts.get(agent).is_some_and(Transcript::busy);
        if let Some(s) = self.voice.as_mut().filter(|_| finished) {
            s.owed = false;
        }
        speech::send(Cmd::VoiceSaid { turn, text: text.to_owned(), done, reply });
    }

    pub(super) fn voice_action(&mut self, action: &str) {
        self.press(format!("voice {action}"));
        match action {
            "end" => self.close_voice(),
            "mute" => speech::send(Cmd::VoiceMute(!self.speech.voice.muted)),
            "orb" => speech::send(Cmd::VoiceInterrupt),
            // The floating pill's name: back to the voiced pane, wherever it is.
            "name" => {
                if let Some(pane) = self.voice.as_ref().map(|s| s.pane.clone()) {
                    self.show_pane(&pane);
                }
            }
            "download" => speech::send(Cmd::VoiceDownload),
            "retry" => {
                if let Some(agent) = self.voice.as_ref().map(|s| s.agent.clone())
                    && let Some(text) = self.unsent.remove(&self.keys.of(&agent))
                {
                    self.say(&agent, text);
                }
            }
            _ => {}
        }
    }

    /// Whether this window's voice mode talks to `agent`, whose composer then shows it.
    pub(super) fn voiced(&self, agent: &str) -> bool {
        self.voice.as_ref().is_some_and(|s| s.agent == agent)
    }

    /// What the voiced composer shows in the draft's place, and where its unsettled words start: the
    /// words being heard, else words wheeld did not take.
    pub(super) fn voice_shown(&self, agent: &str) -> Option<(String, usize)> {
        if !self.voiced(agent) {
            return None;
        }
        let v = &self.speech.voice;
        if !v.muted && !v.heard.is_empty() && (v.over || matches!(v.phase, Phase::Hearing | Phase::Transcribing)) {
            let settled = if v.phase == Phase::Transcribing { v.heard.len() } else { v.settled };
            return Some((v.heard.clone(), settled.min(v.heard.len())));
        }
        // Never over a typed draft: its input stays on screen, and Send sends what shows.
        self.unsent.get(&self.keys.of(agent)).filter(|_| self.draft(agent).is_empty()).map(|u| (u.clone(), u.len()))
    }

    /// The button row's middle in voice mode: the level of whoever is talking and the state's word; a
    /// press stops the speech.
    pub(super) fn voice_row(&self, agent: &str, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.voiced(agent) {
            return None;
        }
        let v = &self.speech.voice;
        let look = voice::look(v);
        let thinking = !v.muted && v.phase == Phase::Thinking;
        let live = !v.muted && matches!(v.phase, Phase::Listening | Phase::Hearing | Phase::Speaking);
        let bars = if thinking {
            // Still under Reduce Motion: no frame is asked for.
            let time = if self.reduce_motion {
                0.
            } else {
                wheel_views::status::request_ambient_frame(window, cx);
                std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0., |d| (d.as_millis() % 100_000) as f32 / 1000.)
            };
            waveform::waveform(&ripple(time), look.color)
        } else {
            waveform::waveform(if live { &v.levels } else { &[] }, look.color)
        };
        // Why voice stopped shows where its state does.
        let (word, colour) = v.problem.as_deref().map_or((look.word, look.color), |why| (why, crate::racks::STOPPED));
        let row = div().id(gpui::ElementId::Name(format!("voice-orb-{agent}").into())).relative().flex_1().min_w_0().flex().items_center().gap(px(8.)).pl(px(8.)).cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.voice_action("orb");
                cx.notify();
            }))
            .child(bars)
            // In a narrow pane the word gives way first.
            .child(div().flex_shrink(1.).min_w_0().overflow_hidden().text_ellipsis().whitespace_nowrap().text_xs().text_color(rgb(colour)).child(word.to_owned()))
            .child(recorded(agent, "voice-orb", &self.controls))
            .child(recorded(agent, "voice-pill", &self.controls));
        Some(div().flex_1().min_w_0().flex().child(row))
    }

    /// A 30 pt round control of the voiced composer's row or the floating pill.
    fn voice_button(&self, agent: &str, id: &'static str, symbol: &str, fallback: &'static str, lit: bool, size: f32, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let icon = self.symbol(symbol, 14., if lit { crate::racks::BG_PANE } else { crate::racks::TEXT_PRIMARY }).unwrap_or_else(|| div().text_sm().child(fallback).into_any_element());
        div().id(gpui::ElementId::Name(format!("voice-{id}-{agent}").into())).relative().flex_none().size(px(size))
            .rounded_full().flex().items_center().justify_center().cursor_pointer()
            .bg(rgb(if lit { crate::racks::TEXT_PRIMARY } else { crate::racks::SURFACE_RAISED }))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.voice_action(id);
                cx.notify();
            }))
            .child(icon)
            .child(recorded(agent, &format!("voice-{id}"), &self.controls))
    }

    fn voice_mute_button(&self, agent: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let muted = self.speech.voice.muted;
        self.voice_button(agent, "mute", if muted { "mic.slash.fill" } else { "mic" }, "m", muted, composer::ROW_BUTTON, cx)
            .tooltip(crate::tooltip::tip(if muted { "Unmute" } else { "Mute" })).into_any_element()
    }

    /// The row's end in voice mode: Send again when words were not taken and `round` (Stop or Send) while
    /// it applies, then Mute and X, which so never move under the pointer.
    pub(super) fn voice_end_buttons(&self, agent: &str, round: Option<gpui::AnyElement>, cx: &mut Context<Self>) -> gpui::AnyElement {
        let retry = self.unsent.contains_key(&self.keys.of(agent)).then(|| {
            let why = self.composer_errors.get(&self.keys.of(agent)).map_or_else(|| "Send again".to_owned(), |w| format!("Send again: {w}"));
            self.voice_button(agent, "retry", "arrow.clockwise", "↻", false, composer::ROW_BUTTON, cx).tooltip(crate::tooltip::tip(&why))
        });
        let end = self.voice_button(agent, "end", "xmark", "×", false, composer::ROW_BUTTON, cx).tooltip(crate::tooltip::tip("End voice mode (Esc)"));
        div().flex_none().flex().items_center().gap(px(wheel_views::composer::ROW_GAP)).children(retry).children(round).child(self.voice_mute_button(agent, cx)).child(end).into_any_element()
    }

    /// The voice session and where its pill draws this frame, among the panes the window shows.
    pub(super) fn voice_place(&self) -> Option<(String, voice::Place)> {
        let s = self.voice.as_ref()?;
        // A grid pane another pane's zoom hides stays in the scene, slid past the grid's edge.
        let zoomed = self.zoomed_here().map(str::to_owned);
        let hidden = |id: &str| zoomed.as_deref().is_some_and(|z| z != id) && self.space().is_some_and(|sp| sp.root.holds(id));
        let scene = self.scene().0;
        Some((s.agent.clone(), s.place(scene.iter().map(|p| p.leaf.id.as_str()).filter(|id| !hidden(id)))))
    }

    /// The floating pill, over the window's top, clear of every composer, while the voiced pane is off screen.
    pub(super) fn voice_float(&self, w: f32, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (agent, place) = self.voice_place()?;
        if place != voice::Place::Floating {
            return None;
        }
        let label = self.voice.as_ref().and_then(|s| self.spaces.pane(&s.pane)).map(|l| self.pane_label(l)).unwrap_or_else(|| agent.clone());
        let width = FLOAT_W.min(w - 32.);
        Some(div().absolute().left(px((w - width) / 2.)).w(px(width)).top(px(crate::view::HEADER))
            .child(self.voice_pill(&agent, &label, cx))
            .into_any_element())
    }

    /// The room voice's download prompt takes above the composer while it asks or downloads.
    pub(super) fn voice_prompt_height(&self, agent: &str) -> f32 {
        let asking = matches!(self.speech.voice.phase, Phase::Asking | Phase::Downloading);
        if asking && self.voiced(agent) { composer::DICTATION_PROMPT + 4. } else { 0. }
    }

    /// What the speech models download fetches, how big, from where and where it is kept, with
    /// Download (ADR-0013); while it downloads, its progress. Above the composer, in the shape
    /// dictation's prompt has.
    pub(super) fn voice_prompt(&self, agent: &str, height: f32, cx: &mut Context<Self>) -> gpui::Div {
        let v = &self.speech.voice;
        let models = voice_models(self.speech.manage.chosen);
        let text = if v.phase == Phase::Downloading {
            format!("Downloading the speech models, {}%", (v.progress * 100.).floor() as u32)
        } else {
            format!("Voice mode turns your speech into text on this Mac, and hears when you finish, with models Wheel downloads once: {models}, into {}. Your voice never leaves the Mac; only the text you say is sent.", crate::speech_models::root().display())
        };
        div().flex_none().h(px(height)).mt_1().px_2().py_1().rounded_sm().bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_HAIRLINE))
            .flex().gap_2().text_xs().text_color(rgb(crate::racks::TEXT_PRIMARY)).overflow_hidden()
            .child(div().flex_1().min_w_0().h_full().overflow_hidden().child(text))
            .when(v.phase == Phase::Asking, |d| d.child(div().id(gpui::ElementId::Name(format!("voice-download-{agent}").into())).relative().flex_none().h(px(22.)).px_2().rounded_sm().cursor_pointer()
                .bg(rgb(crate::racks::SURFACE_RAISED)).text_color(rgb(crate::racks::TEXT_PRIMARY)).child("Download")
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    cx.stop_propagation();
                    this.voice_action("download");
                    cx.notify();
                }))
                .child(recorded(agent, "voice-download", &self.controls))))
    }

    /// The floating pill (spike voice-pill-mac): `name`, which takes the person back to the pane, the
    /// state word and the level meter, the spoken caption or what voice needs, mute and X.
    fn voice_pill(&self, agent: &str, name: &str, cx: &mut Context<Self>) -> gpui::AnyElement {
        let v = &self.speech.voice;
        let look = voice::look(v);
        let live = matches!(v.phase, Phase::Listening | Phase::Hearing | Phase::Speaking) && !v.muted;
        let meter = div().flex_none().h(px(BAR_H)).flex().items_center().gap(px(3.))
            .children(meter_bars(if live { v.level } else { 0. }).into_iter().map(|f| div().w(px(3.)).rounded(px(1.5)).h(px(3. + (BAR_H - 3.) * f)).bg(rgb(look.color)).when(!live, |d| d.opacity(0.35))));
        // The word and the meter interrupt speech when pressed, as the orb did.
        // In a narrow pane the word gives way first, so mute and X always stay inside the pill.
        let state = div().id(gpui::ElementId::Name(format!("voice-orb-{agent}").into())).relative().flex_shrink(1.).min_w_0().flex().items_center().gap(px(10.)).cursor_pointer()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.voice_action("orb");
                cx.notify();
            }))
            .child(div().min_w_0().overflow_hidden().text_ellipsis().text_sm().text_color(rgb(look.color)).whitespace_nowrap().child(look.word))
            .child(meter)
            .child(recorded(agent, "voice-orb", &self.controls));
        let caption = v.caption.as_deref().filter(|_| v.phase == Phase::Speaking).map(|c| voice::caption(c, 160));
        let note = v.problem.clone().map(|p| (p, crate::racks::STOPPED))
            .or_else(|| caption.map(|c| (c, crate::racks::TEXT_PRIMARY)));
        // The person's words as they speak. The spacer keeps a short line at the left; a long one
        // is cut at its start, so the newest words stay in view.
        let heard = Some(v.heard.clone()).filter(|h| v.problem.is_none() && !v.muted && !h.is_empty() && (v.over || matches!(v.phase, Phase::Hearing | Phase::Transcribing)));
        let unsent = self.unsent.get(&self.keys.of(agent));
        let note = note.or_else(|| unsent.map(|u| (u.clone(), crate::racks::TEXT_PRIMARY)));
        let text = div().flex_1().min_w_0().overflow_hidden().text_sm().whitespace_nowrap();
        let text = match heard {
            Some(words) => text.flex().justify_end()
                .child(div().flex_none().text_color(rgb(crate::racks::TEXT_PRIMARY)).child(voice::caption(&words, 400)))
                .child(div().flex_1()),
            None => text.text_ellipsis().children(note.map(|(n, color)| div().text_color(rgb(color)).overflow_hidden().text_ellipsis().child(n))),
        };
        let lead = div().id(gpui::ElementId::Name(format!("voice-name-{agent}").into())).relative().flex_none().max_w(px(200.)).cursor_pointer()
            .text_sm().font_weight(gpui::FontWeight::MEDIUM).text_color(rgb(crate::racks::TEXT_PRIMARY)).whitespace_nowrap().overflow_hidden().text_ellipsis().child(name.to_owned())
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.voice_action("name");
                cx.notify();
            }))
            .child(recorded(agent, "voice-name", &self.controls));
        div().id(gpui::ElementId::Name(format!("voice-pill-{agent}").into())).relative().flex_none().h(px(PILL)).w_full().rounded_full()
            .pl(px(14.)).pr(px(8.)).flex().items_center().gap(px(10.))
            .bg(rgb(crate::racks::SURFACE_CARD)).border_1().border_color(rgb(crate::racks::LINE_DIVIDER)).shadow_lg()
            // The pill takes its presses, so nothing under it moves.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(lead)
            .child(state)
            .child(text)
            .when(unsent.is_some(), |d| {
                let why = self.composer_errors.get(&self.keys.of(agent)).map_or_else(|| "Send again".to_owned(), |w| format!("Send again: {w}"));
                d.child(self.voice_button(agent, "retry", "arrow.clockwise", "↻", false, 34., cx).tooltip(crate::tooltip::tip(&why)))
            })
            .child(self.voice_button(agent, "mute", if v.muted { "mic.slash.fill" } else { "mic.slash" }, "m", v.muted, 34., cx))
            .child(self.voice_button(agent, "end", "xmark", "×", true, 34., cx))
            .child(recorded(agent, "voice-pill", &self.controls))
            .child(recorded(agent, "voice-float", &self.controls))
            .into_any_element()
    }
}

/// The thinking waveform's levels at `time`: a wave that travels toward the newest end.
fn ripple(time: f32) -> Vec<f32> {
    (0..crate::dictation::LEVELS).map(|i| ((i as f32 * 0.35 + time * 6.).sin().max(0.) * 0.14).powi(2)).collect()
}

/// The level meter's bar heights, `0..=1` of the tallest, for a level of `0..=1`: a fixed shape
/// scaled by the level, so a still level draws still bars.
fn meter_bars(level: f32) -> [f32; BARS] {
    const SHAPE: [f32; BARS] = [0.35, 0.7, 1., 0.55, 0.85, 0.4, 0.65];
    let level = level.clamp(0., 1.);
    SHAPE.map(|s| s * level)
}

/// What voice mode downloads, as one English list.
fn voice_models(chosen: crate::speech_models::Model) -> String {
    let mut names = [chosen].into_iter().chain(crate::speech_models::VOICE_ONLY).map(|m| m.described()).collect::<Vec<_>>();
    let last = names.pop().unwrap_or_default();
    if names.is_empty() { last } else { format!("{} and {last}", names.join(", ")) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_thinking_wave_moves_and_stays_low() {
        assert_ne!(super::ripple(0.), super::ripple(0.2));
        assert!(super::ripple(1.).iter().all(|&l| (0.0..0.03).contains(&l)));
    }

    #[test]
    fn the_meter_is_flat_at_silence_and_full_at_the_loudest() {
        assert!(super::meter_bars(0.).iter().all(|&b| b == 0.));
        assert_eq!(super::meter_bars(5.).iter().cloned().fold(0., f32::max), 1.);
    }
}
