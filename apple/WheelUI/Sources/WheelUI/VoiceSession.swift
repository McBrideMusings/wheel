#if os(iOS)
import Foundation
import NaturalLanguage
import Observation

/// What voice mode's session needs of the audio: `Voice` on a device, a fake in a test.
@MainActor
public protocol VoiceEngine: AnyObject {
    func start(for owner: String)
    func stop(for owner: String)
    func sent()
    /// Say `text`; `done` is told true once it has played, false when it was cut off or never played.
    func speak(_ text: String, done: @escaping @MainActor (Bool) -> Void)
}

extension Voice: VoiceEngine {}

/// The wheeld calls voice mode makes, set by whoever owns the connection.
public struct VoiceTransport {
    /// `lease_claim` key `voice`; the answer comes back as `claimed` or `refused`.
    public var claim: () -> Void
    /// `lease_release` key `voice`.
    public var release: () -> Void
    /// `agent_voice`: the agent whose turns carry the voice line, or nil to clear it.
    public var name: (String?) -> Void
    /// The person's spoken turn as a message to `agent` (`agent_send`).
    public var send: (_ agent: String, _ text: String) -> Void

    public init(claim: @escaping () -> Void, release: @escaping () -> Void, name: @escaping (String?) -> Void,
                send: @escaping (String, String) -> Void) {
        self.claim = claim
        self.release = release
        self.name = name
        self.send = send
    }
}

/// Voice mode over one agent view (`docs/voice-mode/index.md` §3, §5.9): wheeld's `voice` lease, the agent
/// it names, the turns the person speaks and the replies spoken back. The layer and the pill only draw it.
/// What it decides is here, apart from the audio and the socket, so a test drives it with fakes.
@MainActor
@Observable
public final class VoiceSession {
    public enum Stage: Equatable, Sendable {
        case off
        /// `lease_claim` is out; nothing listens yet.
        case claiming
        case on
    }

    /// The full layer, or the pill that floats over the panes.
    public enum Layout: Equatable, Sendable { case layer, pill }

    /// The lease key of the open call.
    public private(set) var leaseKey = "voice"

    /// A key no other client's call takes, when the server holds one per call (`voice_per_client`).
    public static func key(by ops: Set<String>) -> String {
        ops.contains("voice_per_client") ? "voice.\(UUID().uuidString.lowercased())" : "voice"
    }
    public static let movedAway = "Voice mode moved to another device."

    public private(set) var stage: Stage = .off
    public private(set) var layout: Layout = .layer
    /// The conversation (agent name) voice mode talks to.
    public private(set) var agent: String?
    /// The pane's label and its "space · harness" line, for the header.
    public private(set) var title = ""
    public private(set) var subtitle = ""
    /// Why voice mode closed on its own, or was refused; shown by the composer until the next open.
    public private(set) var notice: String?
    /// No voice agent (it ended, or never started): finished replies are read out in full instead.
    public private(set) var readingFull = false
    /// The card the agent showed since voice opened, as the chip above the orb.
    public private(set) var card: String?

    @ObservationIgnored public var transport: VoiceTransport?
    @ObservationIgnored private let engine: any VoiceEngine
    /// This connection's id from `lease_claimed`; a `lease` event naming another owner means the lease left.
    @ObservationIgnored private var mine: String?
    @ObservationIgnored private var lastHeard = 0
    /// wheeld streams the voice agent's words (`voice_said`); without it the last reply is spoken at turn end.
    @ObservationIgnored private var streamed = false
    /// A spoken turn was sent and its finished reply has not been said.
    @ObservationIgnored private var owed = false
    /// The voiced agent's turn the words below belong to.
    @ObservationIgnored private var saidTurn: UInt64 = 0
    /// Words of `saidTurn` not yet known to end a sentence.
    @ObservationIgnored private var partial = ""
    /// Finished sentences waiting for the one being spoken.
    @ObservationIgnored private var sentences: [String] = []
    @ObservationIgnored private var talking = false
    /// Turns up to this one were cut off: their later words are not spoken.
    @ObservationIgnored private var cutThrough: UInt64 = 0
    /// Bumped on every open and close, so speech that ends after them changes nothing.
    @ObservationIgnored private var speech = 0

    public init(engine: any VoiceEngine) { self.engine = engine }

    public convenience init() { self.init(engine: Voice.shared) }

    public var isOn: Bool { stage != .off }

    /// Whether voice mode may open: wheeld takes the lease and the agent line.
    public static func offered(by ops: Set<String>) -> Bool { ops.contains("lease_claim") && ops.contains("agent_voice") }

    /// Whether wheeld streams the voice agent's words, so they are spoken as they come.
    public static func streams(by ops: Set<String>) -> Bool { ops.contains("voice_said") }

    /// The button on the composer: claim the lease, then listen. `streamed`: the server sends `voice_said`.
    public func open(agent: String, title: String, subtitle: String, heard: Int, streamed: Bool, key: String = "voice") {
        guard stage == .off, transport != nil, !Dictation.shared.holdsMic else { return }
        stage = .claiming
        leaseKey = key
        layout = .layer
        self.agent = agent
        self.title = title
        self.subtitle = subtitle
        notice = nil
        card = nil
        mine = nil
        lastHeard = heard
        self.streamed = streamed
        readingFull = false
        owed = false
        quiet()
        transport?.claim()
    }

    /// `lease_claimed`: this connection holds the lease. Name the agent, then start the microphone.
    public func claimed(owner: String) {
        guard stage != .off, let agent else {
            // Closed while the claim was out: give the lease straight back.
            transport?.release()
            return
        }
        guard stage == .claiming else { return }
        // Dictation started while the claim was out: give the lease back.
        guard !Dictation.shared.holdsMic else { return finish(notice: "Dictation has the microphone.", releasing: true) }
        mine = owner
        stage = .on
        transport?.name(agent)
        engine.start(for: agent)
    }

    /// A refused claim closes voice mode and says why.
    public func refused(_ why: String) {
        guard stage == .claiming else { return }
        finish(notice: why, releasing: false)
    }

    /// `lease` for any key: another owner for ours ends voice mode here at once.
    public func lease(key: String, owner: String?) {
        guard key == leaseKey, stage == .on, let mine, owner != mine else { return }
        finish(notice: Self.movedAway, releasing: false)
    }

    /// X: clear the agent, give the lease back, stop the audio.
    public func close() {
        guard stage != .off else { return }
        // A claim still out is given back when its answer arrives (`claimed`).
        finish(notice: nil, releasing: stage == .on)
    }

    /// The connection, the pane or the app view went away: stop the audio; wheeld frees a lease its connection held.
    public func end(_ notice: String? = nil) {
        guard stage != .off else { return }
        finish(notice: notice, releasing: stage == .on && transport != nil)
    }

    private func finish(notice: String?, releasing: Bool) {
        if stage == .on, let agent { engine.stop(for: agent) }
        if releasing {
            transport?.name(nil)
            transport?.release()
        }
        stage = .off
        layout = .layer
        agent = nil
        mine = nil
        card = nil
        self.notice = notice
        quiet()
    }

    /// Forget every word not yet spoken, and any speech still out.
    private func quiet() {
        speech += 1
        saidTurn = 0
        partial = ""
        sentences = []
        talking = false
        cutThrough = 0
    }

    /// `Voice.said` changed: a new turn of this conversation goes to the agent as the person's message.
    public func heard(_ said: Voice.Said?) {
        guard stage == .on, let said, said.owner == agent, said.id > lastHeard else { return }
        lastHeard = said.id
        owed = true
        transport?.send(said.owner, said.text)
        engine.sent()
    }

    /// An agent's turn ended: its last reply is spoken when voice mode talks to that agent and the
    /// server streams no voice agent's words.
    public func turnEnded(agent name: String, reply: String) {
        guard stage == .on, !streamed, name == agent else { return }
        owed = false
        engine.speak(reply) { _ in }
    }

    /// `voice_gone`: the voice agent ended, so finished replies are read from here, starting with
    /// the one it never got to (`reply`, the agent's last) unless the agent is still `busy`.
    public func voiceGone(agent name: String, reply: String, busy: Bool) {
        guard stage == .on, streamed, name == agent else { return }
        streamed = false
        readingFull = true
        guard owed, !busy else { return }
        owed = false
        quiet()
        engine.speak(reply) { _ in }
    }

    /// The word under the orb, naming the fallback while it listens.
    public func word(_ face: VoiceFace, phase: Voice.Phase) -> String {
        readingFull && face == .listening && phase == .listening ? "Listening · reading full replies" : face.word(phase: phase)
    }

    /// `voice_said`: a chunk of what the voice agent says for `name`'s turn `turn`. Each sentence is
    /// spoken once it is finished, in order; `done` finishes what is left. Words of a newer turn drop
    /// what an older one still had queued.
    public func voiceSaid(agent name: String, turn: UInt64, text: String, done: Bool, reply: Bool = false, busy: Bool = false) {
        guard stage == .on, streamed, name == agent, turn > cutThrough, turn >= saidTurn else { return }
        if turn > saidTurn {
            saidTurn = turn
            partial = ""
            sentences = []
        }
        partial += text
        let (found, rest) = Self.sentences(in: partial, finished: done)
        partial = rest
        sentences += found
        // A reply line that ends while the agent is busy again is not the one owed.
        if done && reply && !busy { owed = false }
        speakNext()
    }

    private func speakNext() {
        guard !talking, !sentences.isEmpty else { return }
        talking = true
        let turn = saidTurn
        let mine = speech
        engine.speak(sentences.removeFirst()) { [weak self] finished in
            guard let self, mine == self.speech else { return }
            self.talking = false
            if finished {
                self.speakNext()
            } else {
                // Cut off: nothing more of this turn is spoken.
                self.cutThrough = max(self.cutThrough, turn)
                if self.saidTurn <= turn {
                    self.partial = ""
                    self.sentences = []
                }
            }
        }
    }

    /// `text` cut into sentences, blank ones left out, and the words after the last one known to be
    /// finished. Unless `finished`, the last sentence is kept back: the next chunk may go on with it.
    static func sentences(in text: String, finished: Bool) -> (sentences: [String], rest: String) {
        let tokenizer = NLTokenizer(unit: .sentence)
        tokenizer.string = text
        var ranges = tokenizer.tokens(for: text.startIndex..<text.endIndex)
        var rest = ""
        if !finished, let last = ranges.popLast() { rest = String(text[last.lowerBound...]) }
        let sentences = ranges.compactMap { range -> String? in
            let sentence = text[range].trimmingCharacters(in: .whitespacesAndNewlines)
            return sentence.isEmpty ? nil : sentence
        }
        return (sentences, rest)
    }

    /// The agent showed a card after voice opened.
    public func cardShown(agent name: String, title: String) {
        guard stage != .off, name == agent else { return }
        card = title
    }

    public func clearCard() { card = nil }

    /// The audio stopped by itself (no microphone, a model that failed): voice mode closes with the reason.
    public func audioStopped(phase: Voice.Phase, problem: String?) {
        guard stage == .on, phase == .off else { return }
        finish(notice: problem ?? "Voice mode stopped.", releasing: true)
    }

    public func shrink() { if stage != .off { layout = .pill } }
    public func restore() { if stage != .off { layout = .layer } }
}

/// How the orb looks for what the audio is doing (`docs/voice-mode/index.md` Orb states).
public enum VoiceFace: Equatable, Sendable {
    case listening, thinking, speaking, muted

    public static func of(phase: Voice.Phase, muted: Bool) -> VoiceFace {
        if muted { return .muted }
        switch phase {
        case .speaking: return .speaking
        case .thinking, .transcribing: return .thinking
        default: return .listening
        }
    }

    /// The word under the orb.
    public func word(phase: Voice.Phase) -> String {
        switch (self, phase) {
        case (.muted, _): return "Muted"
        case (_, .starting), (_, .downloading): return "Starting"
        case (_, .hearing): return "Hearing you"
        case (.listening, _): return "Listening"
        case (.thinking, .transcribing): return "Transcribing"
        case (.thinking, _): return "Thinking"
        case (.speaking, _): return "Speaking"
        }
    }
}

/// One model the first download of voice mode fetches, named before it does (ADR-0013).
public struct VoiceModelNote: Equatable, Sendable {
    public let name: String
    public let size: String
    public let source: String
    public let folder: String

    public init(name: String, size: String, source: String, folder: String) {
        self.name = name
        self.size = size
        self.source = source
        self.folder = folder
    }
}

extension Voice {
    /// The models voice mode still lacks on this device, each with its size, source and folder.
    public var modelsMissing: [VoiceModelNote] {
        var notes: [VoiceModelNote] = []
        if !Dictation.shared.modelOnDisk {
            notes.append(VoiceModelNote(name: Dictation.modelName, size: Dictation.modelSize, source: Dictation.modelSource,
                                        folder: Dictation.modelFolder.path))
        }
        if !vadOnDisk {
            notes.append(VoiceModelNote(name: Self.vadName, size: Self.vadSize, source: Self.vadSource, folder: Self.vadFolder.path))
        }
        return notes
    }
}

#if DEBUG
extension VoiceSession {
    /// A check's stand-in for the lease: voice mode on over `agent` with nothing claimed, so a screenshot
    /// reaches the layer and the pill.
    public func demoOn(agent: String, title: String, subtitle: String, card: String?, pill: Bool) {
        self.agent = agent
        self.title = title
        self.subtitle = subtitle
        self.card = card
        stage = .on
        layout = pill ? .pill : .layer
    }
}
#endif
#endif
