# Voice mode

Design from the 22 Nov 2026 session, written to be built on its own. It sits alongside the orchestrator redesign (`docs/orchestrator-redesign/index.md`, §8.9) and follows that doc's layout rules: one header row, the composer only on agent panes, badges, and the settings gear. Built so far: composer dictation (§5.8) and voice mode (§5.9 for the Mac; on the iPhone, WheelUI's `Voice` and `VoiceSession` behind a waveform button beside the mic, which the gear's Message field section can hide, as it can the mic).

## 1. What it is

A back-and-forth spoken conversation with **any agent pane**: the orchestrator, an agent in a space, or an agent opened from Agents mode. The voice button in an agent's composer turns that composer into voice mode, and the X turns it back. The chat stays in view.

The orchestrator is the main user: you talk through what's in the queue, give instructions and approve things while away from the keyboard.

## 2. Decisions already made

- **Transcription runs on the device**, on both the phone and the Mac. Text goes over the wire to wheeld, never audio.
- **Not Apple's built-in speech recognition** (`SFSpeechRecognizer`). Use a model that's downloaded after install and cached. Check existing libraries before writing one; WhisperKit (Whisper on Core ML) and whisper.cpp are the obvious candidates.
- **Replies use a system voice.** No voice cloning.
- **One call per client.** A Mac or an iPhone has one call at a time, and starting one there moves it. Another client's call is never cut off: two Macs and a phone on one wheeld can each have their own.
- **iOS keeps running in the background** through an active audio session, with the screen locked (§5.6).
- **Voice is a part any agent view can add**, not something built only for the orchestrator. If it's cheaper, it can run in the client natively.
- **Approvals are inferred from speech.** The agent says what it approved, and only irreversible actions need a spoken yes.

## 3. The conversation model

- **It's the same chat.** What you say is sent as your message; every reply is written into the chat as well as spoken. Voice and text mix freely, and leaving voice mode leaves the full transcript behind.
- **In the orchestrator, topics apply unchanged** (orchestrator doc §4.2): "next", "back to X" and "triage" work by voice, and nothing from the queue is spoken unless you ask.
- **Turn-taking:** detection on the device decides when you've stopped speaking (a voice-activity detector, e.g. Silero VAD), then sends the transcript. On the Mac a turn model also judges whether the words broke off part-way and, if they did, waits longer. Hold-to-talk is a setting for noisy places.
- **Interrupting:** tap the waveform, or talk while the agent speaks. A tap stops speech at once. On the Mac and the iPhone a sound over the reply first lowers it to a fifth of its volume; when the sound ends it is transcribed, and only words stop the reply and go to the agent as a turn. The Mac does not wait for the sound to end: as soon as the live words hold a real one, the reply goes quiet, and if the finished words turn out to be none, or only a hum or a nod, the interrupted sentence is said again from its start. Hums, clicks and nods ("yeah", "okay") let the reply carry on at full volume and are dropped; a hum or a click heard while listening is not sent either (`chat/src/voice.rs`, which the Mac shares). A stopped reply's unspoken rest is dropped from audio (it's still in the chat).
- **When the voice agent's process ends:** the phone and the Mac read each finished reply out instead, a reply still owed included, and the state reads “Listening · reading full replies”.
- **A voice agent speaks for the agent.** While a voice client holds its `voice` lease and names an agent (`agent_voice`), wheeld runs a second process of that agent's harness on its voice model (Claude `haiku` and Codex `gpt-6.1-terra` unless Settings › Speech › Narrator model, kept as `agent.claude.voice_model` and `agent.codex.voice_model` in the machine's `wheel.toml`, names another) that says aloud what the conversation shows, and the agent keeps writing its full reply (ADR-0059). The agent's turns also carry the voice line (`daemon/src/voice.md`) as hidden context: Claude's through a `UserPromptSubmit` hook, Codex's as `additionalContext` on `turn/start` and `turn/steer`. pi has no voice mode.
- **Showing things:** when the agent refers to a diff, pane or doc, it shows it in the transcript with `wheel agent card`. Tapping it opens it full screen.

## 4. Approvals

| Request | What happens |
|---|---|
| Reversible, and what you said covers it | Approved. A one-line green report on screen, and spoken in one short sentence |
| Reversible, not covered | Spoken question: "wheel-2 wants to run npm test. OK?" |
| Cannot be undone (push, delete, deploy, server restart) | An orange card on screen plus a spoken question. It waits for a clear yes or no. Tapping Allow or Deny on the card also works |

What counts as irreversible reuses wheel's existing check (`wheel_proto::is_irreversible`). Which rule applies stays configurable per the orchestrator doc: surface every request, let the agent decide, or use hooks to force it to ask.

## 5. Screens

Voice mode is a state of the agent's composer, on the phone and the Mac (§5.9 for the Mac). No screen covers the chat.

### 5.1 Listening
The keyboard closes. The words show in the draft's place as they are heard: grey while the phrase may still change, in the text colour once a pause settles it. The button row holds `+`, a waveform of the person's voice with the state word, mute and X. Stop or Send comes and goes left of mute, so mute and X never move.

### 5.2 Speaking
The waveform draws the reply's level and the word reads "Speaking · tap to interrupt". The reply is in the transcript above.

### 5.3 Approval by voice
A reversible approval reported in one line; an irreversible request as a card plus a spoken question.

### 5.4 Showing a pane
What the agent refers to appears as a card in the transcript.

### 5.5 Panes during voice
On any other pane, the panes list or home, voice floats as a pill (orb, caption, mute, end) and keeps listening and speaking. Its orb leads back to the voiced pane. Other agent panes keep their own composers.

### 5.6 Locked
![](images/vo6-lock.png)
A Live Activity on the lock screen and Dynamic Island shows the state (listening, speaking, thinking), the agent and its topic, with mute and end.

### 5.7 Any agent
A Spaces agent pane in voice mode looks the same as any other.

### Waveform states
| State | Look |
|---|---|
| Listening | Blue, at the person's level |
| Thinking | Grey, a ripple travelling across it; still under Reduce Motion |
| Speaking | Bright, at the output level |
| Muted | Flat and dimmed; the mute button is lit |

## 5.8 Composer dictation (built)

The microphone in an agent's composer, on the Mac (GPUI, in the row under the draft, left of the round button) and the iPhone (left of send). Press it, speak, press again: the recording becomes text added to the draft of the window that pressed, and the person sends it as typed text with `agent_send`. While it records, the composer's button row draws the voice as a waveform with the time and a cancel button, and the words show after the draft as they are said: grey while the phrase may still change, in the text colour once a pause settles it. Silero VAD marks the pauses (0.6 s on the Mac, FluidAudio's on the iPhone), so dictation downloads it with Parakeet. A settled phrase is not transcribed again; stopping transcribes only what follows the last one, and nothing is sent while words are still being heard. Over a terminal on the Mac, which has no composer, the whole recording is transcribed when it stops. Parakeet TDT 0.6b runs on the device, v3 (multilingual) unless the person picks v2 (English only) in Settings › Speech: on the iPhone through FluidAudio (WheelUI's `Dictation`, `docs/voice-mode/stt-engines.md`), on the Mac through sherpa-onnx in the GPUI client's own Rust (§5.9). The first press with a model it needs not on the device names what the download fetches, with Download and Cancel. Silero VAD is 1.1 MB from `huggingface.co/FluidInference/silero-vad-coreml` on the iPhone and 0.6 MB from `github.com/k2-fsa/sherpa-onnx` on the Mac; a terminal does not need it. Parakeet v3 is, on the iPhone, 483.1 MB from `huggingface.co/FluidInference/parakeet-tdt-0.6b-v3-coreml` into FluidAudio's cache, on the Mac 670.6 MB from `huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8` into `~/Library/Application Support/Wheel/Speech/parakeet`; for v2 464.4 MB from `huggingface.co/FluidInference/parakeet-tdt-0.6b-v2-coreml` on the iPhone and 661.3 MB from `huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v2-int8` into `…/Speech/parakeet-v2` on the Mac.

Settings › Speech on the Mac, and the gear's Speech and voice on the iPhone, list each model (both Parakeets and Silero VAD, and on the Mac Smart Turn) with its size, source, folder and whether it is on the device, with Download or Redownload and Remove, and the picker between v3 and v2. A model dictation or voice mode is using cannot be removed, replaced or swapped while it runs; picking a model that is not on the device offers its download first, and it becomes the choice once the download lands. Only one download runs at a time: a second, from Settings or the composer, is refused and says so. The choice persists on each device: the Mac keeps it in the speech folder's `speech-to-text` file, the iPhone in `UserDefaults` (`speech.stt`). The Mac checks every download against its pinned SHA-256; FluidAudio on the iPhone publishes no hashes to pin. Nothing in it talks to wheeld, so it works with wheeld out of reach until the send.

## 6. Where things run

| Part | Where |
|---|---|
| Microphone, voice detection, transcription | On the device (phone or Mac) |
| Text to speech | On the device, system voice |
| The conversation | The agent's own session in wheeld; voice sends text with `agent_send` and reads the transcript stream like any client |
| Lock to one active voice client | wheeld (a small generic lock per agent, or for the whole daemon) |
| Voice line while active | wheeld answers the Claude agent's `UserPromptSubmit` hook with it, or sends it as a Codex turn's `additionalContext`, while a `voice` lease holder names that agent (`agent_voice`); it clears with the lease (ADR-0055) |
| Panes during voice | Client: voice is a state of the agent's composer, so pane navigation is unchanged |

## 7. Settings

These sit under Settings in the orchestrator doc:
- **Voice:** the transcription model (download size, keep on device), the system voice and speed, hold-to-talk vs automatic turn-taking, and whether to speak replies.
- **Approvals by voice:** off / reversible only / all with a spoken yes for irreversible.

## 5.9 Voice mode on the Mac (built)

The round button at the right end of the composer's lower row is voice mode while the draft is empty and the agent idle, Send while there is a draft or a file, and Stop while the agent works; with a wheeld that lacks `lease_claim` or `agent_voice` the empty state is a dimmed Send. Voice mode is a state of the voiced agent's composer: its transcript stays in view, the words being heard show in the draft's place, and the button row holds the waveform and state word, then mute and X; Stop or Send comes and goes left of mute. Every other agent pane keeps its composer.

- **Audio, in Rust (ADR-0056):** `clients/gpui/src/speech/`, one app-wide GPUI entity every window observes, with its state and rules in `clients/gpui/core/src/dictation.rs` and `voice.rs`. The microphone and the speaker go through AVFoundation by objc2: one `AVAudioEngine` whose input node has voice processing on, an input tap converted by `AVAudioConverter` to 16 kHz mono, and the reply written by `AVSpeechSynthesizer` (`writeUtterance:toBufferCallback:`) and played by an `AVAudioPlayerNode` on the same engine, so the echo canceller hears what it plays and the person can talk over it. Dictation records through its own engine without voice processing. A worker thread holds the models through sherpa-onnx (`sherpa-rs`, linked statically): Silero VAD (0.6 MB from `github.com/k2-fsa/sherpa-onnx`; a pause of up to 1.2 s stays in one message, or of up to 3 s after a sentence Smart Turn hears as unfinished, a pause of 0.3 s or 15 s of unbroken speech ends a phrase that is transcribed once, and the words heard so far show in the composer while the person speaks) and Parakeet TDT 0.6b int8 (v3, or v2 when Settings › Speech picks it) on ONNX Runtime's CPU provider (two threads, which beat one and four on this Mac). Its Core ML provider runs this int8 model and gives the same text, but loaded in 8.3 to 9.3 s against 2.8 to 4.3 s and transcribed a 1.8 s clip in 0.41 to 1.58 s against 0.32 to 0.50 s, so the Mac stays on the CPU. FluidAudio, the iPhone's engine, is an iOS-only dependency of WheelUI and never reaches the Mac. A turn keeps the 0.4 s before the VAD heard speech start, which would otherwise lose the first word, and is padded to a second before Parakeet reads it. When the agent's turn ends, its reply (Markdown made speakable, `core/src/spoken.rs`) is spoken and captioned. A sound over the reply first lowers it to a fifth of its volume; a real word in its live transcript silences it, and the finished transcript decides: only words stop the speech, while hums, clicks and nods ("yeah", "okay") let the reply carry on at full volume and are dropped, and a hum or click heard while listening is not sent either (`chat/src/voice.rs`, which the iPhone shares). Smart Turn v3.2 (32 MB, BSD-2, from `huggingface.co/pipecat-ai/smart-turn-v3`; `speech/turn.rs`) is asked 0.6 s after a phrase's last sound whether the last 8 s of the turn sound finished, and takes 60 to 230 ms. tract runs it, in Rust, so no second ONNX Runtime is linked; it runs the float model because tract's arithmetic on the 8 MB int8 one differs enough from ONNX Runtime's to flip a verdict. Voice mode does not start without it, and a run that fails leaves the 1.2 s timer to end the turn. An acknowledgement still waiting when the person says something newer is not said; an answer still waiting is. Pressing the waveform or its state word, in the composer or the floating pill, stops the speech at once; the chat keeps the whole reply. A reply the Mac stops before it was all read is told to the agent with its next turn, as hidden context naming the last full sentence read (`agent_voice_heard`). On the Mac a turn that is only a command acts in the app and sends nothing: "hold on", "hang on" or "one second" stops the reading (the agent keeps working), "say that again" or "repeat that" reads the last reply's spoken words once more (and is an ordinary message while nothing has been read), and "show me that" brings the voiced agent's pane forward. The level changes at most 15 times a second.
- **Models (ADR-0013):** `~/Library/Application Support/Wheel/Speech/`, one folder per model (`parakeet`, `parakeet-v2`, `silero-vad`; `WHEEL_SPEECH_MODELS` moves it for a check). Before the first download the prompt above the composer names each model, its size, its source and the folder, with Download and Cancel. A download fills a staging folder beside the model's, checks each file's pinned SHA-256 and renames the folder into place, so a model is whole or absent; Cancel stops it and leaves nothing.
- **Measured on this Mac** (Apple silicon, other builds running): in the app Parakeet loads in 2.8 to 3.6 s with two threads, a 1.8 s dictated clip transcribes in 270 to 420 ms, and a 1.6 s voice turn in 210 ms to 1.4 s. Standalone, two threads transcribed a 1.8 s clip in 0.4 to 1 s against 0.8 to 1.5 s with one, and an 8.3 s clip in 4.3 to 10.6 s against 6.8 to 8.4 s with one; four threads were slower again under load.
- **Microphone permission:** the app asks macOS the first time a press needs the microphone (`AVAudioApplication`); the Info.plist's `NSMicrophoneUsageDescription` says why. Refused, the composer says where to allow it.
- **Several windows:** the app has one recorder and one voice audio. Only the window that pressed the microphone takes its text; only the window holding the voice session sends what the person said; a stop names its window and agent, so one window's X never ends another's voice, and voice opened in another window ends this one's voice mode.
- **wheeld:** opening claims a `voice.<id>` lease of the call's own, then names the agent with `agent_voice`; X or Esc clears both. While the agent is named, wheeld runs a voice agent beside it (ADR-0059: a `claude --model haiku` process with no tools) that says a sentence or two on each message the person sends and on each finished reply, and nothing partway through its turn, streamed to the lease holder as `voice_said`; a new message cuts off what it is still saying, and the agent's full reply goes only to the chat. Each call has a lease of its own, so another client starting voice leaves this one alone. After a dropped link the Mac takes its lease back with `lease_reclaim`, which succeeds only while the lease is free or held by a connection that claimed it with the same token, so it never takes the call from another client.
- **Composer:** the state word takes its colour (blue "Listening", which adds "voice starting" until wheeld's voice agent is up and "reading full replies" when there is none (wheeld refuses it, its process ends, or the link drops), and each finished reply is then read out; grey "Transcribing…", "Sending…" until wheeld takes the message, then "Sent"; cyan "Speaking" with "click to interrupt"; red "Muted" and "Not sent") beside the waveform. The words heard show in the draft's place, grey until a pause settles them; a typed draft comes back when nothing is heard. While the voiced agent works and the person has heard an answer to their turn, two quiet ticks repeat every 1.5 s on the same engine; they stop while either side talks and while the agent waits on a permission or a question. A spoken message wheeld does not take stays in the composer with a send-again button, and moves to the draft when voice mode closes. The first start with a model missing shows the download prompt above the composer.
- **Off screen it floats:** the person moves between panes freely. While the voiced pane is not drawn in the window (another session shown, another pane zoomed, the pane in the tray), a 52 pt pill floats at the window's top centre with the agent's name first, the state word, the spoken caption, mute and X; pressing the name shows the pane again. Voice ends only with X, Esc in the voiced pane, the pane closing, the window closing or another device taking the lease. A reply that arrives while the person is still speaking waits until their turn is sent.
- **Not yet:** hold-to-talk, the Voice settings of §7, and approvals by voice (§4).

## 8. Open items

1. Measure battery on the phone over a 10-minute voice session.
2. Wheeld lock for one active voice client.
3. Live Activity and audio session background on iOS.
4. The part shared by every agent view: the waveform, captions, the pill, and the approval card.

Design canvas: https://claude.ai/artifact/XfjmQGaLfjHkYHJ2338FcF (Mobile page, Voice mode row).

## Timing

The app log (category `speech`) holds one line per live preview, `voice: live words N ms after the audio`, one per finished phrase, `voice: phrase words N ms after it ended`, and two per sent turn, `out N ms after the person stopped` and `wheeld accepted the turn N ms after the person stopped`.
