import AVFoundation
import CoreMedia
import Foundation
import GameController
import os

/// What a stream's reader counts, read on the main actor for the note and the debug state.
final class StreamStats: @unchecked Sendable {
    private let lock = NSLock()
    private var values: [String: Int] = [:]
    func add(_ key: String, _ n: Int = 1) { lock.withLock { values[key, default: 0] += n } }
    subscript(_ key: String) -> Int { lock.withLock { values[key] ?? 0 } }
}

/// A stream's audio: interleaved s16 PCM converted to float into a ring the engine's render thread pulls from through an
/// `AVAudioSourceNode`. Nothing here calls a player's `play()`, which raises an Objective-C exception Swift cannot catch when
/// the engine has not run an I/O cycle yet. The ring holds at most `backlogSeconds`; past it the oldest samples go, so sound
/// never lags the picture. `play` runs on the read thread.
final class StreamAudio {
    private let engine = AVAudioEngine()
    private var source: AVAudioSourceNode?
    private var rate = 0.0
    private var channels = 0
    private var running = false
    private let ring = StreamAudioRing()
    static let backlogSeconds = 0.25
    /// A hidden check (`WHEEL_MUTE=1`) plays through the engine at volume 0: the audio path runs, nobody hears it.
    private let muted = ProcessInfo.processInfo.environment["WHEEL_MUTE"] == "1"
    /// The mixer's output gain, 0 to 1.
    var gain: Float = 1 {
        didSet { if gain != oldValue { engine.mainMixerNode.outputVolume = muted ? 0 : gain } }
    }

    /// Queues one chunk; false when no audio device took the stream.
    func play(rate: Double, channels: Int, pcm: Data) -> Bool {
        if rate != self.rate || channels != self.channels { start(rate: rate, channels: channels) }
        guard running else { return false }
        let frames = pcm.count / (2 * channels)
        var samples = [Float](repeating: 0, count: frames * channels)
        pcm.withUnsafeBytes { raw in
            for i in 0..<(frames * channels) {
                samples[i] = Float(Int16(littleEndian: raw.loadUnaligned(fromByteOffset: i * 2, as: Int16.self))) / 32768
            }
        }
        ring.push(samples, keep: Int(rate * Self.backlogSeconds) * channels)
        return true
    }

    private func start(rate: Double, channels: Int) {
        stop()
        self.rate = rate
        self.channels = channels
        guard let format = AVAudioFormat(commonFormat: .pcmFormatFloat32, sampleRate: rate, channels: AVAudioChannelCount(channels),
                                         interleaved: false) else { return }
        let ring = self.ring
        let node = AVAudioSourceNode(format: format) { _, _, frameCount, buffers -> OSStatus in
            ring.pull(into: UnsafeMutableAudioBufferListPointer(buffers), frames: Int(frameCount), channels: channels)
            return noErr
        }
        engine.attach(node)
        engine.connect(node, to: engine.mainMixerNode, format: format)
        engine.mainMixerNode.outputVolume = muted ? 0 : gain
        source = node
        do {
#if os(iOS)
            // A phone plays nothing until the app's audio session says it plays sound, and then it plays even with the ring switch on silent.
            try AVAudioSession.sharedInstance().setCategory(.playback, mode: .default)
            try AVAudioSession.sharedInstance().setActive(true)
#endif
            try engine.start()
            running = true
        } catch {
            running = false
        }
    }

    func stop() {
        engine.stop()
        if let source { engine.detach(source) }
        source = nil
        running = false
        ring.clear()
    }
}

/// Interleaved samples waiting to play, shared by the read thread and the render thread.
final class StreamAudioRing: Sendable {
    private struct Queue {
        var samples: [Float] = []
        var head = 0
    }
    private let queue = OSAllocatedUnfairLock(initialState: Queue())

    func push(_ more: [Float], keep: Int) {
        queue.withLock { q in
            q.samples.removeFirst(q.head)
            q.head = 0
            q.samples += more
            if q.samples.count > keep { q.samples.removeFirst(q.samples.count - keep) }
        }
    }

    /// Fills each channel's buffer with the next `frames` frames, silence where none wait.
    func pull(into buffers: UnsafeMutableAudioBufferListPointer, frames: Int, channels: Int) {
        // Unchecked: the buffers are the render thread's own and never leave this call.
        queue.withLockUnchecked { q in
            let have = min(frames, (q.samples.count - q.head) / max(channels, 1))
            for (ch, buffer) in buffers.enumerated() {
                guard let out = buffer.mData?.assumingMemoryBound(to: Float.self) else { continue }
                for i in 0..<frames { out[i] = i < have && ch < channels ? q.samples[q.head + i * channels + ch] : 0 }
            }
            q.head += have * channels
        }
    }

    func clear() {
        queue.withLock { $0 = Queue() }
    }
}

/// What one open stream connection does with the bytes it receives, on either platform: frames out of the byte stream,
/// video to the decoder and on to the display layer's renderer, audio to the engine. `push` runs on one thread at a time
/// (the unix socket's read thread, or the WebSocket's receive callbacks, which arrive one after another).
final class StreamPipe: @unchecked Sendable {
    private let renderer: AVSampleBufferVideoRenderer
    private let stats: StreamStats
    private let lock = NSLock()
    private let audio = StreamAudio()
    private var decoder: StreamDecoder?
    private var reader = StreamFrameReader()
    private var size: CGSize?
    /// Whether this connection has shown a frame yet; each new connection reports its first.
    private var showing = false
    /// The audio's gain, 0 (silent) to 1, as the pane set it; read before each chunk plays.
    private var gainValue: Float = 1
    var onFirstFrame: (@Sendable () -> Void)?

    init(renderer: AVSampleBufferVideoRenderer, stats: StreamStats) {
        self.renderer = renderer
        self.stats = stats
        decoder = StreamDecoder { [weak self] sample in self?.show(sample) }
    }

    var gain: Float {
        get { lock.withLock { gainValue } }
        set { lock.withLock { gainValue = newValue } }
    }

    /// The video's size in pixels, once parameter sets came.
    var videoSize: CGSize? { lock.withLock { size } }

    /// Takes the next bytes of the stream; returns why the stream cannot go on, or nil.
    func push(_ data: Data) -> String? {
        stats.add("bytes", data.count)
        let frames: [StreamFrame]
        do { frames = try reader.push(data) } catch { return "The stream broke: \(error)" }
        guard let decoder else { return "closed" }
        for frame in frames {
            switch frame {
            case let .parameterSets(codec, units):
                if !decoder.parameterSets(codec: codec, units: units) { return decoder.lastError ?? "bad parameter sets" }
                if let d = decoder.dimensions { lock.withLock { size = CGSize(width: Int(d.width), height: Int(d.height)) } }
            case let .video(time, units):
                decoder.decode(time: time, units: units)
            case let .audio(rate, channels, pcm):
                audio.gain = gain
                if audio.play(rate: Double(rate), channels: Int(channels), pcm: pcm) { stats.add("audio") }
            case .unknown:
                break
            }
        }
        return nil
    }

    /// Ends the connection's playback: audio stops and the layer is cleared of what it held.
    func stop() {
        audio.stop()
        renderer.flush(removingDisplayedImage: false, completionHandler: nil)
    }

    /// A decoded frame, on VideoToolbox's thread: onto the layer at once.
    private func show(_ sample: CMSampleBuffer) {
        if renderer.status == .failed { renderer.flush() }
        renderer.enqueue(sample)
        stats.add("frames")
        let first = lock.withLock { () -> Bool in
            defer { showing = true }
            return !showing
        }
        if first { onFirstFrame?() }
    }
}

/// A stream that takes game controller events: the controller reader sends to each one that wants them.
@MainActor
protocol ControllerTarget: AnyObject {
    /// Whether controller events go here: the stream takes input and is the one in front.
    var wantsControllers: Bool { get }
    func send(_ kind: StreamFrame.Input, _ event: [String: Any])
}

enum StreamGeometry {
    /// The path and query of wheeld's relay for stream `stream` of plugin pane `pane`.
    static func relayTarget(pane: String, stream: String) -> String {
        var components = URLComponents()
        components.path = "/stream"
        components.queryItems = [URLQueryItem(name: "pane", value: pane), URLQueryItem(name: "stream", value: stream)]
        return components.string ?? "/stream"
    }

    /// Where a picture of `size` draws in `bounds`: fitted inside, or filling it with the overflow past its edges.
    static func videoRect(_ size: CGSize, in bounds: CGRect, fills: Bool) -> CGRect {
        guard fills else { return AVMakeRect(aspectRatio: size, insideRect: bounds) }
        let scale = max(bounds.width / size.width, bounds.height / size.height)
        let w = size.width * scale, h = size.height * scale
        return CGRect(x: bounds.midX - w / 2, y: bounds.midY - h / 2, width: w, height: h)
    }

    /// Where the point `p` of a view (origin at its top left) falls in the video, in its pixels from the top left; nil
    /// before the video's size is known.
    static func videoPoint(_ p: CGPoint, in bounds: CGRect, size: CGSize?, fills: Bool) -> CGPoint? {
        guard let size, size.width > 0, size.height > 0 else { return nil }
        let rect = videoRect(size, in: bounds, fills: fills)
        let x = min(max((p.x - rect.minX) / rect.width, 0), 1) * size.width
        let y = min(max((p.y - rect.minY) / rect.height, 0), 1) * size.height
        return CGPoint(x: x.rounded(), y: y.rounded())
    }
}

/// Game controllers, read with GameController and sent to every stream that takes input in the key window.
@MainActor
final class StreamControllers {
    static let shared = StreamControllers()
    private var sessions: [WeakSession] = []
    private var watching = false

    private struct WeakSession { weak var session: (any ControllerTarget)? }

    func add(_ session: any ControllerTarget) {
        sessions = sessions.filter { $0.session != nil } + [WeakSession(session: session)]
        guard !watching else { return }
        watching = true
        GCController.controllers().forEach(watch)
        NotificationCenter.default.addObserver(forName: .GCControllerDidConnect, object: nil, queue: .main) { _ in
            MainActor.assumeIsolated { GCController.controllers().forEach(StreamControllers.shared.watch) }
        }
        NotificationCenter.default.addObserver(forName: .GCControllerDidDisconnect, object: nil, queue: .main) { note in
            guard let pad = note.object as? GCController else { return }
            let index = pad.playerIndex.rawValue
            MainActor.assumeIsolated { StreamControllers.shared.broadcast(["kind": "disconnected", "controller": index]) }
        }
    }

    private func watch(_ pad: GCController) {
        if pad.playerIndex == .indexUnset {
            let used = Set(GCController.controllers().map(\.playerIndex.rawValue))
            if let free = (0..<4).first(where: { !used.contains($0) }) { pad.playerIndex = GCControllerPlayerIndex(rawValue: free) ?? .indexUnset }
        }
        pad.handlerQueue = .main
        pad.extendedGamepad?.valueChangedHandler = { gamepad, _ in
            let event = StreamControllers.event(gamepad, index: pad.playerIndex.rawValue)
            MainActor.assumeIsolated { StreamControllers.shared.broadcast(event) }
        }
    }

    private func broadcast(_ event: [String: Any]) {
        for s in sessions.compactMap(\.session) where s.wantsControllers { s.send(.controller, event) }
    }

    /// A controller's whole state: every button pressed or not, and each stick and trigger from -1 to 1 (triggers 0 to 1).
    nonisolated static func event(_ g: GCExtendedGamepad, index: Int) -> [String: Any] {
        let buttons: [String: Bool] = [
            "a": g.buttonA.isPressed, "b": g.buttonB.isPressed, "x": g.buttonX.isPressed, "y": g.buttonY.isPressed,
            "lb": g.leftShoulder.isPressed, "rb": g.rightShoulder.isPressed,
            "l3": g.leftThumbstickButton?.isPressed ?? false, "r3": g.rightThumbstickButton?.isPressed ?? false,
            "menu": g.buttonMenu.isPressed, "options": g.buttonOptions?.isPressed ?? false, "home": g.buttonHome?.isPressed ?? false,
            "up": g.dpad.up.isPressed, "down": g.dpad.down.isPressed, "left": g.dpad.left.isPressed, "right": g.dpad.right.isPressed,
        ]
        let axes: [String: Double] = [
            "lx": Double(g.leftThumbstick.xAxis.value), "ly": Double(g.leftThumbstick.yAxis.value),
            "rx": Double(g.rightThumbstick.xAxis.value), "ry": Double(g.rightThumbstick.yAxis.value),
            "lt": Double(g.leftTrigger.value), "rt": Double(g.rightTrigger.value),
        ]
        return ["kind": "state", "controller": index, "buttons": buttons, "axes": axes]
    }
}

