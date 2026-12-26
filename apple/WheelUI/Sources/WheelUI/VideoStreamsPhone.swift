#if os(iOS)
import AVFoundation
import SwiftUI
import UIKit
import WheelKit

/// The video streams plugin pages show (`VideoStream{stream}`, ADR-0053) on the iPhone. The backend's unix socket is not
/// reachable from a phone, so each stream is read through wheeld's `/stream` relay (one binary WebSocket per stream, the
/// socket's bytes both ways), on the pinned, authenticated connection `DaemonClient.socket(at:)` makes. Decoding, audio and
/// controllers are the Mac's (`StreamPipe`, `StreamAudio`, `StreamControllers`); touches become pointer events.
@MainActor
public final class PhoneVideoStreams {
    private let socket: (String) async -> (any DaemonSocket)?

    /// `socket` opens a WebSocket (not yet resumed) at a path and query on the connected wheeld, or nil while not connected.
    public init(socket: @escaping (String) async -> (any DaemonSocket)?) {
        self.socket = socket
    }

    /// The view of stream `stream` inside plugin pane `pane`'s page; `input` sends the person's input on it to the backend.
    public func view(pane: String, stream: String, input: Bool) -> AnyView {
        AnyView(PhoneStreamHost(streams: self, pane: pane, stream: stream, input: input).id("\(pane)/\(stream)"))
    }

    fileprivate func open(_ session: PhoneStreamSession) async {
        guard let socket = await socket(StreamGeometry.relayTarget(pane: session.pane, stream: session.stream)) else {
            session.ended(nil, "Not connected")
            return
        }
        session.connect(socket)
    }
}

/// One stream shown in a page: its view, and the connection to the relay while one is open.
@MainActor @Observable
final class PhoneStreamSession: ControllerTarget {
    let pane: String
    let stream: String
    let input: Bool
    /// Why the stream shows no picture: connecting, refused, ended. Nil once frames show.
    private(set) var note: String?
    @ObservationIgnored let view = PhoneStreamView(frame: .zero)
    @ObservationIgnored let stats = StreamStats()
    @ObservationIgnored private var link: PhoneStreamLink?
    @ObservationIgnored private var wait: Duration = .seconds(1)
    @ObservationIgnored private var retrying: Task<Void, Never>?
    @ObservationIgnored var reopen: (() -> Void)?
    /// The audio's gain, 0 to 1 (`VideoStream{volume, muted}`); kept across reconnects.
    @ObservationIgnored var gain: Float = 1 {
        didSet { link?.gain = gain }
    }

    init(pane: String, stream: String, input: Bool) {
        self.pane = pane
        self.stream = stream
        self.input = input
        note = "Connecting to \(stream)"
        view.takesInput = input
        view.send = { [weak self] kind, event in self?.send(kind, event) }
        if input { StreamControllers.shared.add(self) }
    }

    isolated deinit {
        link?.close()
        retrying?.cancel()
    }

    func connect(_ socket: any DaemonSocket) {
        link?.close()
        let link = PhoneStreamLink(socket: socket, renderer: view.display.sampleBufferRenderer, stats: stats)
        link.onFirstFrame = { [weak self] in Task { @MainActor in self?.shown() } }
        link.onEnd = { [weak self, weak link] why in Task { @MainActor in if let link { self?.ended(link, why) } } }
        view.videoSize = { [weak link] in link?.videoSize }
        link.gain = gain
        self.link = link
        link.start()
    }

    func close() {
        retrying?.cancel()
        link?.close()
        link = nil
    }

    private func shown() {
        note = nil
        wait = .seconds(1)
    }

    /// The connection ended (or never opened): say why, and ask the relay again after a wait that doubles to 30 s, since a
    /// restarted backend serves the stream again.
    func ended(_ ended: PhoneStreamLink?, _ why: String) {
        if let ended { guard ended === link else { return } }
        link = nil
        note = why
        let wait = self.wait
        self.wait = min(wait * 2, .seconds(30))
        retrying?.cancel()
        retrying = Task { @MainActor [weak self] in
            try? await Task.sleep(for: wait)
            guard !Task.isCancelled else { return }
            self?.reopen?()
        }
    }

    func send(_ kind: StreamFrame.Input, _ event: [String: Any]) {
        guard input, let link else { return }
        link.write(StreamFrame.input(kind, event))
        stats.add("inputs")
    }

    /// Controller events go to a stream that takes input while its page is on screen.
    var wantsControllers: Bool { input && link != nil && view.window != nil }
}

/// One open relay connection: each binary message is the next bytes of the stream socket.
final class PhoneStreamLink: @unchecked Sendable {
    private let socket: any DaemonSocket
    private let pipe: StreamPipe
    private let lock = NSLock()
    private var closed = false
    var onEnd: (@Sendable (String) -> Void)?

    init(socket: any DaemonSocket, renderer: AVSampleBufferVideoRenderer, stats: StreamStats) {
        self.socket = socket
        pipe = StreamPipe(renderer: renderer, stats: stats)
    }

    var gain: Float {
        get { pipe.gain }
        set { pipe.gain = newValue }
    }
    var onFirstFrame: (@Sendable () -> Void)? {
        get { pipe.onFirstFrame }
        set { pipe.onFirstFrame = newValue }
    }
    var videoSize: CGSize? { pipe.videoSize }

    func start() {
        socket.resume()
        receive()
    }

    func close() {
        finish(report: nil)
    }

    func write(_ data: Data) {
        socket.send(.data(data)) { _ in }
    }

    private func receive() {
        socket.receive { [weak self] result in
            guard let self else { return }
            switch result {
            case let .success(.data(data)):
                if let why = pipe.push(data) { finish(report: why) } else { receive() }
            case .success:
                receive()
            case let .failure(error):
                finish(report: "The stream ended: \(error.localizedDescription)")
            }
        }
    }

    /// Ends the connection once; `report` is said to `onEnd` unless the connection was closed on purpose.
    private func finish(report: String?) {
        let first = lock.withLock { () -> Bool in
            defer { closed = true }
            return !closed
        }
        guard first else { return }
        socket.cancel(with: .normalClosure, reason: nil)
        pipe.stop()
        if let report { onEnd?(report) }
    }
}

/// The view a stream draws in: the display layer, fitted to the view with the video's aspect (or filling it, cropped, when
/// `fills`), and touches on it sent as pointer events in the video's pixels from its top left: one finger moves the pointer
/// and holds the left button while it is down, two fingers scroll, a two-finger tap is a right click.
final class PhoneStreamView: UIView {
    let display = AVSampleBufferDisplayLayer()
    var takesInput = true {
        didSet { isUserInteractionEnabled = takesInput }
    }
    var send: ((StreamFrame.Input, [String: Any]) -> Void)?
    var videoSize: () -> CGSize? = { nil }
    var fills = false {
        didSet { display.videoGravity = fills ? .resizeAspectFill : .resizeAspect }
    }

    override init(frame: CGRect) {
        super.init(frame: frame)
        backgroundColor = .black
        isMultipleTouchEnabled = true
        display.videoGravity = .resizeAspect
        layer.addSublayer(display)
        let scroll = UIPanGestureRecognizer(target: self, action: #selector(scrolled(_:)))
        scroll.minimumNumberOfTouches = 2
        addGestureRecognizer(scroll)
        let right = UITapGestureRecognizer(target: self, action: #selector(rightTapped(_:)))
        right.numberOfTouchesRequired = 2
        addGestureRecognizer(right)
        // Off with the rest while the stream takes no input.
        addGestureRecognizer(PageSwipeHold())
    }

    required init?(coder: NSCoder) { fatalError("init(coder:) is not used") }

    override func layoutSubviews() {
        super.layoutSubviews()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        display.frame = bounds
        CATransaction.commit()
    }

    private func pointer(_ kind: String, at point: CGPoint, button: Int? = nil) {
        guard takesInput, let at = StreamGeometry.videoPoint(point, in: bounds, size: videoSize(), fills: fills) else { return }
        var o: [String: Any] = ["kind": kind, "x": Int(at.x), "y": Int(at.y)]
        if let button { o["button"] = button }
        send?(.pointer, o)
    }

    /// Whether the touches in progress are one finger's: a second finger turns the gesture into a scroll or a tap.
    private func single(_ event: UIEvent?) -> Bool { (event?.allTouches?.count ?? 1) == 1 }

    override func touchesBegan(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard takesInput, single(event), let t = touches.first else { return }
        pointer("move", at: t.location(in: self))
        pointer("down", at: t.location(in: self), button: 0)
    }

    override func touchesMoved(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard takesInput, single(event), let t = touches.first else { return }
        pointer("move", at: t.location(in: self))
    }

    override func touchesEnded(_ touches: Set<UITouch>, with event: UIEvent?) {
        guard takesInput, let t = touches.first else { return }
        pointer("up", at: t.location(in: self), button: 0)
    }

    override func touchesCancelled(_ touches: Set<UITouch>, with event: UIEvent?) {
        touchesEnded(touches, with: event)
    }

    @objc private func scrolled(_ pan: UIPanGestureRecognizer) {
        guard takesInput else { return }
        let t = pan.translation(in: self)
        pan.setTranslation(.zero, in: self)
        send?(.pointer, ["kind": "scroll", "dx": Double(t.x), "dy": Double(t.y), "precise": true])
    }

    @objc private func rightTapped(_ tap: UITapGestureRecognizer) {
        guard takesInput else { return }
        let at = tap.location(in: self)
        pointer("down", at: at, button: 1)
        pointer("up", at: at, button: 1)
    }
}

private struct PhoneStreamHost: View {
    let streams: PhoneVideoStreams
    @Environment(\.paneVideoStreamFills) private var fills
    @Environment(\.paneVideoStreamGain) private var gain
    @State private var session: PhoneStreamSession

    init(streams: PhoneVideoStreams, pane: String, stream: String, input: Bool) {
        self.streams = streams
        _session = State(initialValue: PhoneStreamSession(pane: pane, stream: stream, input: input))
    }

    var body: some View {
        PhoneStreamViewHost(view: session.view, fills: fills)
            .overlay {
                if let note = session.note {
                    Text(note)
                        .font(.footnote)
                        .foregroundStyle(.white.opacity(0.8))
                        .multilineTextAlignment(.center)
                        .padding(8)
                }
            }
            .onAppear {
                session.gain = gain
                session.reopen = { [weak session] in
                    guard let session else { return }
                    Task { await streams.open(session) }
                }
                Task { await streams.open(session) }
            }
            .onChange(of: gain) { session.gain = gain }
            .onDisappear { session.close() }
    }
}

private struct PhoneStreamViewHost: UIViewRepresentable {
    let view: PhoneStreamView
    let fills: Bool
    func makeUIView(context: Context) -> PhoneStreamView {
        view.fills = fills
        return view
    }
    func updateUIView(_ view: PhoneStreamView, context: Context) {
        if view.fills != fills { view.fills = fills }
    }
}
#endif
