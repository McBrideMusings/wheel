#if os(iOS)
import AVFoundation
import Foundation
import Observation
internal import FluidAudio

/// Speech to text for the composer, on this device: the microphone records while the person
/// holds the turn, the Parakeet TDT 0.6b chosen in Settings › Speech (v3 or v2, FluidAudio,
/// `docs/voice-mode/stt-engines.md`) turns the
/// recording into text, and the text goes into the draft of the conversation that asked. No audio
/// leaves the device and nothing here talks to wheeld; the person sends the draft as typed text.
/// One recorder for the app: starting in one conversation while another records stops nothing,
/// it is refused until that one ends.
@MainActor
@Observable
public final class Dictation {
    public static let shared = Dictation()

    public enum Phase: Equatable, Sendable {
        case idle
        /// The model is not on this device: the composer names what the download fetches and asks.
        case asking
        /// The model is downloading, `0...1`.
        case downloading(Double)
        case recording
        case transcribing
    }

    /// What one recording turned into, for the conversation that recorded it. `id` grows with each
    /// one, so the same words twice still reach the draft twice.
    public struct Heard: Equatable, Sendable {
        public let owner: String
        public let text: String
        public let id: Int
    }

    /// What the download fetches, named before it starts (ADR-0013).
    public nonisolated static var modelName: String { SpeechModels.chosenModel.name }
    public nonisolated static var modelSize: String { SpeechModels.chosenModel.size }
    public nonisolated static var modelSource: String { SpeechModels.chosenModel.source }
    /// The chosen model's FluidAudio version.
    nonisolated static var version: AsrModelVersion { SpeechModels.version(of: SpeechModels.chosenModel) }

    public private(set) var phase: Phase = .idle
    /// The conversation recording, asked or downloading for; nil while idle.
    public private(set) var owner: String?
    /// Why the last attempt failed, and whose it was, until the next one starts.
    public private(set) var problem: String?
    public private(set) var problemOwner: String?
    public private(set) var heard: Heard?
    /// What the running download fetches, by name.
    public private(set) var fetching = ""
    /// The recording so far, while recording or transcribing.
    public private(set) var live = LiveWords()

    /// Where the model lives: FluidAudio's own cache (`~/Library/Application Support/FluidAudio/Models`
    /// on the Mac, the app container's on the phone), or `WHEEL_DICTATION_MODELS` for a check that
    /// must start without it.
    public nonisolated static var modelFolder: URL { modelFolder(for: version) }

    nonisolated static func modelFolder(for version: AsrModelVersion) -> URL {
        let standard = AsrModels.defaultCacheDirectory(for: version)
        guard let models = ProcessInfo.processInfo.environment["WHEEL_DICTATION_MODELS"], !models.isEmpty else { return standard }
        return URL(fileURLWithPath: models).appendingPathComponent(standard.lastPathComponent)
    }

    public var modelOnDisk: Bool { AsrModels.modelsExist(at: Self.modelFolder, version: Self.version) }

    /// What the download still has to fetch: the speech-to-text model and the pause detector that
    /// lets the words show as they are said, each named with its size and source.
    var missing: [String] {
        var missing: [String] = []
        if !modelOnDisk { missing.append("\(Self.modelName) (\(Self.modelSize), from \(Self.modelSource))") }
        if !Voice.shared.vadOnDisk { missing.append("\(Voice.vadName) (\(Voice.vadSize), from \(Voice.vadSource))") }
        return missing
    }

    @ObservationIgnored private var loading: Task<AsrManager, any Error>?
    @ObservationIgnored private var recorder: Recorder?
    @ObservationIgnored private var heardCount = 0
    /// Turns the recording's audio into words as it comes; `feed` hands it the chunks in order.
    @ObservationIgnored private var feed: AsyncStream<[Float]>.Continuation?
    @ObservationIgnored private var transcriber: Task<String, any Error>?
    @ObservationIgnored private var take = 0

    private init() {}

    /// The composer's microphone for conversation `owner`: start recording, or stop and transcribe
    /// when `owner` is the one recording. With no model on the device it asks first.
    /// Whether the microphone is open for dictation, which voice mode waits out.
    public var holdsMic: Bool { phase == .recording }

    public func toggle(for owner: String) {
        // Voice mode has the microphone: the two never hold it together.
        guard holdsMic || Voice.shared.owner == nil else { return }
        switch phase {
        case .recording where self.owner == owner:
            finish()
        case .idle, .asking:
            guard missing.isEmpty else {
                self.owner = owner
                phase = .asking
                problem = nil
                UILog.info("dictation: \(Self.modelName) is not on this device; asking to download it")
                return
            }
            start(for: owner)
        default:
            UILog.info("dictation: \(owner) asked while \(self.owner ?? "nobody") is \(phase)")
        }
    }

    /// Fetch the model the prompt named, then go back to idle: the person taps the microphone
    /// again once it is here.
    public func download() {
        guard phase == .asking else { return }
        phase = .downloading(0)
        fetching = [modelOnDisk ? nil : Self.modelName, Voice.shared.vadOnDisk ? nil : Voice.vadName].compactMap { $0 }.joined(separator: " and ")
        UILog.info("dictation: downloading \(missing.joined(separator: " and ")) into \(Self.modelFolder.deletingLastPathComponent().path)")
        Task {
            do {
                if !modelOnDisk {
                    _ = try await AsrModels.download(to: Self.modelFolder, version: Self.version) { progress in
                        Task { @MainActor in
                            if case .downloading = Dictation.shared.phase { Dictation.shared.phase = .downloading(progress.fractionCompleted) }
                        }
                    }
                }
                if !Voice.shared.vadOnDisk { _ = try await VadManager(modelDirectory: Voice.vadBase) }
                UILog.info("dictation: \(Self.modelName) downloaded")
                phase = .idle
                owner = nil
                prepare()
            } catch {
                fail("The download stopped: \(error.localizedDescription)")
            }
        }
    }

    /// Close the prompt or throw away the recording.
    public func cancel() {
        if phase == .asking || phase == .recording {
            dropRecording()
            phase = .idle
            owner = nil
        }
    }

    /// Load the model ahead of the first tap when it is on the device: loading takes from a fraction
    /// of a second to half a minute while Core ML compiles it.
    public func prepare() {
        guard loading == nil, modelOnDisk else { return }
        loading = Task.detached(priority: .utility) {
            let started = Date()
            let models = try await AsrModels.load(from: Dictation.modelFolder, version: Dictation.version)
            let asr = AsrManager(config: .default)
            try await asr.loadModels(models)
            await UILog.info("dictation: model loaded in \(String(format: "%.1f", Date().timeIntervalSince(started))) s")
            return asr
        }
    }

    /// Let go of the loaded model (another was chosen, or its folder goes): the next use loads the chosen one.
    func forgetModel() {
        loading?.cancel()
        loading = nil
    }

    /// The loaded model, for voice mode, which transcribes each turn with the same one.
    func loadedModel() async throws -> AsrManager {
        prepare()
        guard let loading else { throw DictationError("\(Self.modelName) is not on this device.") }
        do {
            return try await loading.value
        } catch {
            self.loading = nil
            throw error
        }
    }

    private func start(for owner: String) {
        // A recording on disk standing in for the microphone, for a check that has no one to speak.
        let file = ProcessInfo.processInfo.environment["WHEEL_DICTATION_FILE"].flatMap { $0.isEmpty ? nil : URL(fileURLWithPath: $0) }
        problem = nil
        self.owner = owner
        phase = .recording
        prepare()
        listen()
        let take = take
        let feed = feed
        Task {
            do {
                let recorder = file.map(Recorder.init(file:)) ?? Recorder()
                do {
                    try await recorder.start { [weak self] chunk, level, seconds in
                        feed?.yield(chunk)
                        Task { @MainActor in
                            guard let self, self.take == take, self.phase == .recording else { return }
                            self.live.heard(level: level, seconds: seconds)
                        }
                    }
                } catch {
                    // A tap installed or a session activated before the failure is undone here.
                    recorder.stop()
                    throw error
                }
                // Stopped or cancelled while the microphone was being granted.
                guard phase == .recording, self.take == take else { recorder.stop(); return }
                self.recorder = recorder
                UILog.info("dictation: recording for \(owner)\(file.map { " from \($0.lastPathComponent)" } ?? "")")
            } catch {
                fail(error.localizedDescription)
            }
        }
    }

    /// Start turning this recording's audio into words: each phrase settles at the pause after it,
    /// and the phrase being said is looked at again as it grows.
    private func listen() {
        take += 1
        live = LiveWords()
        let take = take
        let (chunks, feed) = AsyncStream<[Float]>.makeStream()
        self.feed = feed
        let loading = loading
        transcriber = Task { [weak self] in
            guard let loading else { throw DictationError("The speech model is not loaded.") }
            let asr = try await loading.value
            let vad: VadManager?
            do {
                vad = try await VadManager(modelDirectory: Voice.vadBase)
            } catch {
                // No pauses heard: the whole recording is transcribed at its end.
                UILog.info("dictation: no live words: \(error.localizedDescription)")
                vad = nil
            }
            let transcriber = LiveTranscriber(asr: asr, vad: vad) { settled, open in
                guard let self, self.take == take, self.phase != .idle else { return }
                self.live.settled = settled
                self.live.open = open
            }
            for await chunk in chunks {
                try Task.checkCancellation()
                try await transcriber.add(chunk)
            }
            try Task.checkCancellation()
            return try await transcriber.finish()
        }
    }

    private func dropRecording() {
        recorder?.stop()
        recorder = nil
        feed?.finish()
        feed = nil
        transcriber?.cancel()
        transcriber = nil
        take += 1
        live = LiveWords()
    }

    private func finish() {
        guard let recorder, let owner, let transcriber else { return }
        self.recorder = nil
        recorder.stop()
        let feed = feed
        self.feed = nil
        phase = .transcribing
        Task {
            await recorder.drained()
            feed?.finish()
            do {
                let text = try await transcriber.value
                UILog.info("dictation: \(text.count) character(s) from \(String(format: "%.1f", live.seconds)) s")
                phase = .idle
                self.owner = nil
                self.transcriber = nil
                live = LiveWords()
                if text.isEmpty {
                    problem = "Heard nothing."
                    problemOwner = owner
                } else {
                    heardCount += 1
                    heard = Heard(owner: owner, text: text, id: heardCount)
                }
            } catch {
                // A model that failed to load is loaded again on the next tap.
                self.loading = nil
                fail("Could not transcribe: \(error.localizedDescription)")
            }
        }
    }

    private func fail(_ why: String) {
        UILog.info("dictation: \(why)")
        dropRecording()
        problem = why
        problemOwner = owner
        phase = .idle
        owner = nil
    }
}

/// One recording's audio in, words out. Phrases are cut where the pause detector hears the speech
/// end; a settled phrase is never transcribed again.
@MainActor
final class LiveTranscriber {
    /// New speech between one look at the open phrase and the next.
    private static let look = PhraseAudio.rate * 7 / 10

    private let asr: AsrManager
    private let vad: VadManager?
    /// What the detector calls a pause: voice mode settles words sooner than it ends a turn.
    private let pauses: VadSegmentationConfig
    private let changed: (_ settled: String, _ open: String) -> Void
    private var audio = PhraseAudio()
    /// Samples short of a detector chunk.
    private var partial: [Float] = []
    private var stream: VadStreamState = .initial()
    private var speaking = false
    private var settled = ""
    private var open = ""
    private var unseen = 0
    private var wait = LiveTranscriber.look

    init(asr: AsrManager, vad: VadManager?, pause: TimeInterval? = nil, changed: @escaping (_ settled: String, _ open: String) -> Void) {
        self.asr = asr
        self.vad = vad
        var pauses = VadSegmentationConfig.default
        if let pause { pauses.minSilenceDuration = pause }
        self.pauses = pauses
        self.changed = changed
    }

    func add(_ samples: [Float]) async throws {
        guard let vad else { audio.append(samples); return }
        partial += samples
        while partial.count >= VadManager.chunkSize {
            let chunk = Array(partial.prefix(VadManager.chunkSize))
            partial.removeFirst(VadManager.chunkSize)
            audio.append(chunk)
            let result = try await vad.processStreamingChunk(chunk, state: stream, config: pauses)
            stream = result.state
            if result.event?.isStart == true { speaking = true }
            if speaking { unseen += chunk.count }
            if result.event?.isEnd == true {
                speaking = false
                try await settle(audio.cut())
            } else if !speaking, audio.samples.count > PhraseAudio.silentCut {
                try await settle(audio.cut(keeping: PhraseAudio.preroll))
            }
        }
        if speaking, unseen >= wait {
            unseen = 0
            let started = Date()
            open = try await text(of: audio.samples)
            // A model behind the speech looks less often, never not at all.
            wait = max(Self.look, Int(Date().timeIntervalSince(started) * 2 * Double(PhraseAudio.rate)))
            changed(settled, open)
        }
    }

    /// The whole recording's words: the settled ones as they were, then what follows them.
    func finish() async throws -> String {
        audio.append(partial)
        partial = []
        try await settle(audio.cut())
        return settled
    }

    private func settle(_ phrase: [Float]) async throws {
        guard !phrase.isEmpty else { return }
        let started = Date()
        let words = try await text(of: phrase)
        UILog.info("dictation: phrase of \(String(format: "%.1f", Double(phrase.count) / Double(PhraseAudio.rate))) s settled, \(words.count) character(s) in \(Int(Date().timeIntervalSince(started) * 1000)) ms")
        if !words.isEmpty { settled = LiveWords.joined(settled, words) }
        open = ""
        unseen = 0
        changed(settled, open)
    }

    private func text(of samples: [Float]) async throws -> String {
        // Parakeet refuses less than a second of audio; silence after the words changes nothing.
        let padded = samples.count < PhraseAudio.rate ? samples + [Float](repeating: 0, count: PhraseAudio.rate - samples.count) : samples
        var state = TdtDecoderState.make(decoderLayers: await asr.decoderLayerCount)
        return try await asr.transcribe(padded, decoderState: &state).text.trimmingCharacters(in: .whitespacesAndNewlines)
    }
}

struct DictationError: LocalizedError {
    let errorDescription: String?
    init(_ text: String) { errorDescription = text }
}

/// The microphone, or a file standing in for it, as 16 kHz mono samples.
/// Made and stopped on the main actor; only `Samples` is touched from the audio thread.
private final class Recorder: @unchecked Sendable {
    private let engine = AVAudioEngine()
    private let file: URL?
    private let count = Samples()
    private var feeding: Task<Void, Never>?

    /// A chunk of 16 kHz audio, how loud it is (RMS), and how far into the recording it ends.
    typealias Sink = @Sendable (_ chunk: [Float], _ level: Float, _ seconds: Double) -> Void

    init() { file = nil }
    init(file: URL) { self.file = file }

    func start(_ sink: @escaping Sink) async throws {
        let count = count
        let send: @Sendable ([Float]) -> Void = { chunk in
            let level = chunk.isEmpty ? 0 : (chunk.reduce(0) { $0 + $1 * $1 } / Float(chunk.count)).squareRoot()
            sink(chunk, level, Double(count.add(chunk.count)) / 16_000)
        }
        if let file {
            let samples = try AudioConverter(sampleRate: 16_000).resampleAudioFile(file)
            // Fed at speaking pace; stopped early, the rest goes at once.
            feeding = Task.detached {
                for start in stride(from: 0, to: samples.count, by: 1600) {
                    send(Array(samples[start..<min(start + 1600, samples.count)]))
                    if !Task.isCancelled { try? await Task.sleep(for: .milliseconds(100)) }
                }
            }
            return
        }
        guard await AVAudioApplication.requestRecordPermission() else {
            throw DictationError("Wheel may not use the microphone. Allow it in System Settings › Privacy & Security › Microphone.")
        }
        #if os(iOS)
        let session = AVAudioSession.sharedInstance()
        try session.setCategory(.record, mode: .measurement)
        try session.setActive(true)
        #endif
        let input = engine.inputNode
        let format = input.outputFormat(forBus: 0)
        guard format.sampleRate > 0 else { throw DictationError("No microphone is available.") }
        let converter = AudioConverter(sampleRate: 16_000)
        input.installTap(onBus: 0, bufferSize: 4096, format: format) { buffer, _ in
            if let converted = try? converter.resampleBuffer(buffer) { send(converted) }
        }
        engine.prepare()
        try engine.start()
    }

    /// Stop the microphone; a stand-in file hands on what it had not yet.
    func stop() {
        feeding?.cancel()
        if file == nil {
            // Also after a start that failed part way: the tap and the session may be set up with the engine stopped.
            engine.inputNode.removeTap(onBus: 0)
            if engine.isRunning { engine.stop() }
            #if os(iOS)
            try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
            #endif
        }
    }

    /// Returns once a stand-in file has handed everything on.
    func drained() async { await feeding?.value }
}

/// The samples heard so far, counted on the audio thread.
private final class Samples: @unchecked Sendable {
    private let lock = NSLock()
    private var count = 0
    func add(_ more: Int) -> Int { lock.withLock { count += more; return count } }
}

#if DEBUG
extension Dictation {
    /// A check's stand-in for the microphone: show that `owner` is recording, so a screenshot reaches the state.
    public func demoRecording(for owner: String) {
        self.owner = owner
        phase = .recording
        live.settled = "Can you check why the build failed"
        live.open = "on the phone"
        for i in 0..<80 { live.heard(level: i % 20 < 6 ? 0.001 : 0.02 + 0.1 * Float(abs(sin(Double(i) * 0.9))), seconds: 4) }
    }
}
#endif
#endif
