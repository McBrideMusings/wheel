import AVFoundation
import Observation
import SwiftUI
import WheelKit

/// What the chat's links know and do: which files and artifacts exist (asked of the daemon, once
/// each), which panes and spaces exist (read from the client's layout), and what a click does. The app makes
/// one, fills in its closures, and hands it to the transcript through the environment.
@MainActor @Observable
public final class ChatLinkResolver {
    /// The resolver of the server with that key, another the app is connected to: a page's Image whose url is
    /// `file://<server>/<path>` reads the file there (docs/plugin-runtime.md, Other servers).
    public static var ofServer: (String) -> ChatLinkResolver? = { _ in nil }
    /// Where an agent's pane is.
    public struct Place: Sendable {
        public var space: String
        public var cwd: String
        public var pane: String

        public init(space: String, cwd: String, pane: String) {
            self.space = space
            self.cwd = cwd
            self.pane = pane
        }
    }

    /// Where the pane of agent `agent` is; nil when the layout does not hold it.
    @ObservationIgnored public var locate: (String) -> Place? = { _ in nil }
    /// What a pane, space or agent id names; nil when the layout holds no such thing.
    @ObservationIgnored public var identity: (String) -> ChatLinkIdentity? = { _ in nil }
    /// Show pane `pane` of the wheeld whose `host.id` is `server`, moving to its server and space; false when no layout holds it.
    @ObservationIgnored public var showPane: (_ server: String, _ pane: String) -> Bool = { _, _ in false }
    /// Send a request; returns its id, or nil while the client is offline.
    @ObservationIgnored public var request: (_ make: (UInt64) -> ClientMsg) -> UInt64? = { _ in nil }
    /// Whether the connected wheeld handles the op named.
    @ObservationIgnored public var offers: (String) -> Bool = { _ in false }
    /// The address the phone's own browser opens a page at; nil when nothing outside Wheel reaches it.
    @ObservationIgnored public var externalPage: (URL) -> URL? = { $0 }
    /// Do what a click on a link asks, for the chat of `agent`.
    @ObservationIgnored public var perform: (_ action: Action, _ agent: String) -> Void = { _, _ in }

    /// What the app is asked to do for a click.
    public enum Action: Equatable, Sendable {
        case focusPane(String)
        case focusSpace(String)
        /// Open `page` in a browser pane beside the chat's pane.
        case openPage(String)
        case openArtifact(String)
        /// Open the file, at `line` when the link names one, in a pane beside the chat's pane.
        case openFile(String, line: Int?)
        case openInSystemBrowser(String)
        /// Run a command in a new terminal pane beside the chat's pane.
        case runCommand(String)
        case copyText(String)
    }

    /// One lookup a reply's links can depend on: a file, a space's artifact names, or the panes of
    /// the layout. A reply reads the signals of what it looked up (`track`), so an answer redraws
    /// the replies that asked about it and no other.
    @MainActor @Observable
    final class Signal {
        var moves = 0
    }
    @ObservationIgnored private var signals: [String: Signal] = [:]
    private static let layoutSignal = "layout"
    private static func artifactsKey(_ space: String) -> String { "artifacts\u{0}\(space)" }

    /// Most signals held at once. Past it every one moves, so each reply redraws and tracks a
    /// signal from the new set, and the old set goes: a chat mentions new paths for as long as it runs.
    private static let signalCap = 4000

    private func signal(_ key: String) -> Signal {
        if let held = signals[key] { return held }
        if signals.count >= Self.signalCap {
            for old in signals.values { old.moves += 1 }
            signals = [:]
        }
        let made = Signal()
        signals[key] = made
        return made
    }

    /// Each file asked about, by `cwd` and the path as the reply wrote it.
    @ObservationIgnored private var files: [String: FileProbe] = [:]
    /// The artifact names each space has, by space id; absent until the daemon answered.
    @ObservationIgnored private var artifacts: [String: Set<String>] = [:]
    @ObservationIgnored private var layout = ""
    /// How often each kind of lookup moved since the last report.
    @ObservationIgnored public private(set) var moves: [String: Int] = [:]

    /// The lookup `key` answered differently: redraw the replies that read it.
    private func moved(_ why: String, key: String) {
        signals[key]?.moves += 1
        moves[why, default: 0] += 1
    }

    /// Redraw the reply whose links were made from `reads` when one of its lookups answers anew.
    /// Call it from the reply's body.
    public func track(_ reads: Reads?) {
        _ = signal(Self.layoutSignal).moves
        for key in reads?.keys ?? [] { _ = signal(key).moves }
    }

    /// The moves counted so far, cleared.
    public func takeMoves() -> [String: Int] {
        defer { moves = [:] }
        return moves
    }

    /// Tell the links the app's layout is now `spaces`; redraws the replies that read it when a
    /// pane chip or an agent's place changed.
    public func layoutChanged(_ spaces: [SpaceInfo]) {
        let key = ChatLinks.layoutKey(spaces)
        if key != layout {
            layout = key
            moved("layout", key: Self.layoutSignal)
        }
    }
    @ObservationIgnored private var asked = Set<String>()
    /// When each space's artifact names were listed, so one made later is found.
    @ObservationIgnored private var listedAt: [String: Date] = [:]
    /// When each missing file was found missing, so one that is made later is asked about again.
    @ObservationIgnored private var missingAt: [String: Date] = [:]
    private static let recheckAfter: TimeInterval = 15
    @ObservationIgnored private var waitingPeek: [UInt64: (key: String, then: (FilePeek) -> Void)] = [:]
    @ObservationIgnored private var waitingArtifacts: [UInt64: String] = [:]
    @ObservationIgnored private var waitingDiagram: [UInt64: CheckedContinuation<DiagramDrawing?, Never>] = [:]
    /// wheeld's answer for each (palette, source, scale) asked, so a redrawn reply asks once; an
    /// SVG picture has no palette.
    @ObservationIgnored private var diagrams: [DiagramKey: DiagramDrawing] = [:]
    private struct DiagramKey: Hashable {
        let palette: DiagramPalette?
        let source: String
        let scale: Double
    }

    /// The connected Mac's files, or nil while not connected.
    @ObservationIgnored public var daemonFiles: () -> Files? = { nil }

    public init() {}

    private static func key(_ path: String, _ cwd: String) -> String { "\(cwd)\u{0}\(path)" }

    /// What one reply's links were made from: each lookup and its answer. The reply needs making
    /// again only when one of these answers changed.
    public struct Reads: Equatable, Sendable {
        var place: String?
        var files: [String: FileProbe] = [:]
        var ids: [String: ChatLinkIdentity?] = [:]
        var artifacts: [String: Bool] = [:]
        /// The signals of the lookups above.
        var keys: Set<String> = []
    }

    /// The Markdown of a reply with the links that exist written into it, asking the daemon
    /// about the paths and artifact names it has not heard of yet.
    public func linked(_ markdown: String, look: ChatAppearance, agent: String, settled: Bool = true) -> String {
        linkedReading(markdown, look: look, agent: agent, settled: settled).markdown
    }

    /// Whether every lookup in `reads` would answer the same now.
    public func stillReads(_ reads: Reads, agent: String) -> Bool {
        let place = locate(agent)
        guard reads.place == place.map({ "\($0.space)\u{0}\($0.cwd)" }) else { return false }
        for (path, was) in reads.files where file(path, place: place) != was { return false }
        for (id, was) in reads.ids where identity(id) != was { return false }
        for (name, was) in reads.artifacts where artifact(name, place: place) != was { return false }
        return true
    }

    private func file(_ path: String, place: Place?) -> FileProbe {
        guard let place else { return .missing }
        return files[Self.key(path, place.cwd)] ?? .unknown
    }

    private func artifact(_ name: String, place: Place?) -> Bool {
        place.map { artifacts[$0.space]?.contains(name) ?? false } ?? false
    }

    /// `linked`, and what it read to make the links.
    public func linkedReading(_ markdown: String, look: ChatAppearance, agent: String, settled: Bool = true) -> (markdown: String, reads: Reads) {
        let settings = look.links
        let place = locate(agent)
        var reads = Reads(place: place.map { "\($0.space)\u{0}\($0.cwd)" })
        let knowledge = ChatLinkKnowledge(
            file: { path in
                let answer = self.file(path, place: place)
                reads.files[path] = answer
                if let place { reads.keys.insert(Self.key(path, place.cwd)) }
                return answer
            },
            identity: { id in
                let found = self.identity(id)
                reads.ids[id] = found
                return found
            },
            artifact: { name in
                let has = self.artifact(name, place: place)
                reads.artifacts[name] = has
                if let place { reads.keys.insert(Self.artifactsKey(place.space)) }
                return has
            })
        if let place {
            // While a reply streams, its last word may be half a path: ask about the whole words.
            var asking = markdown
            if !settled, let space = asking.lastIndex(where: \.isWhitespace) { asking = String(asking[..<space]) }
            for target in ChatLinks.targets(in: asking, settings: settings) {
                switch target {
                case let .file(path, _): probe(path, place: place)
                case .artifact: listArtifacts(space: place.space)
                default: break
                }
            }
        }
        let rewritten = ChatLinks.rewrite(markdown, settings: settings, knowledge: knowledge)
        return (rewritten, reads)
    }

    /// `path` as a reply wrote it, made absolute: the file wheeld found, else `path` under the
    /// chat pane's directory.
    public func absolutePath(_ path: String, agent: String) -> String {
        let place = locate(agent)
        if case let .found(found) = file(path, place: place) { return found }
        guard let cwd = place?.cwd, !cwd.isEmpty, !path.hasPrefix("/"), !path.hasPrefix("~") else { return path }
        return (cwd as NSString).appendingPathComponent(path)
    }

    private func probe(_ path: String, place: Place) {
        let key = Self.key(path, place.cwd)
        if files[key] == .missing, let at = missingAt[key], Date().timeIntervalSince(at) > Self.recheckAfter {
            // Due again: one request goes out, and the redraws until it answers find nothing due.
            asked.remove(key)
            missingAt[key] = nil
        }
        guard files[key] == nil || files[key] == .missing, asked.insert(key).inserted else { return }
        let sent = request { .filePeek(req: $0, path: path, cwd: place.cwd, line: nil, context: 0) }
        guard let sent else {
            asked.remove(key)
            return
        }
        waitingPeek[sent] = (key, { [weak self] peek in
            guard let self else { return }
            let probe: FileProbe = peek.found ? .found(peek.path) : .missing
            if probe == .missing { missingAt[key] = Date() }
            // A file still missing changes nothing a reply draws.
            if files[key] != probe {
                files[key] = probe
                moved("file", key: key)
            }
        })
    }

    private func listArtifacts(space: String) {
        let key = Self.artifactsKey(space)
        if let at = listedAt[space], Date().timeIntervalSince(at) > Self.recheckAfter {
            asked.remove(key)
            listedAt[space] = nil
        }
        guard asked.insert(key).inserted else { return }
        let sent = request { .artifactLs(req: $0, space: space) }
        if let sent { waitingArtifacts[sent] = space } else { asked.remove(key) }
    }

    /// The bytes of the image file `path` on the daemon's machine, read against the directory of
    /// `agent`'s pane. A phone gets a file this way as a Mac does.
    func fetchImage(path: String, agent: String) async -> FileImage {
        guard let files = daemonFiles() else { return FileImage(path: path, found: false, error: "not connected") }
        return await files.image(path: path, cwd: locate(agent)?.cwd)
    }

    /// The video at `source`: a web address, or a file on wheeld's machine read against the
    /// agent's folder. The loader must be kept as long as the asset is used.
    func video(source: String, agent: String) -> (asset: AVAsset, loader: VideoLoader?)? {
        if ChatImages.isRemote(source) {
            return URL(string: source).map { (AVURLAsset(url: $0), nil) }
        }
        guard let files = daemonFiles() else { return nil }
        let loader = VideoLoader(files: files, path: source, cwd: locate(agent)?.cwd)
        return (loader.item().asset, loader)
    }

    /// The Mermaid diagram `source` laid out by wheeld in `palette` and drawn at `scale` pixels per
    /// point; nil when the connected wheeld has no `diagram` op, is offline or does not answer in
    /// 20 seconds, so the block stays code.
    func diagram(_ source: String, palette: DiagramPalette, scale: Double) async -> DiagramDrawing? {
        await picture(DiagramKey(palette: palette, source: source, scale: scale), op: "diagram") {
            .diagram(req: $0, source: source, palette: palette, scale: scale)
        }
    }

    /// A reply's sanitized SVG drawn by wheeld at `scale` pixels per point, for a client that cannot
    /// decode SVG; nil when the connected wheeld has no `svg_image` op, is offline or does not
    /// answer in 20 seconds, so the block shows its source.
    func svgImage(_ svg: String, scale: Double) async -> DiagramDrawing? {
        await picture(DiagramKey(palette: nil, source: svg, scale: scale), op: "svg_image") {
            .svgImage(req: $0, svg: svg, scale: scale)
        }
    }

    private func picture(_ key: DiagramKey, op: String, _ make: @escaping (UInt64) -> ClientMsg) async -> DiagramDrawing? {
        if let known = diagrams[key] { return known }
        guard offers(op) else { return nil }
        let drawing: DiagramDrawing? = await withCheckedContinuation { continuation in
            guard let sent = request(make) else { return continuation.resume(returning: nil) }
            waitingDiagram[sent] = continuation
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(20))
                self?.waitingDiagram.removeValue(forKey: sent)?.resume(returning: nil)
            }
        }
        guard var drawing else { return nil }
        // The reply names the PNG on the daemon's machine; its bytes come over HTTP.
        if let path = drawing.path {
            guard let files = daemonFiles() else { return nil }
            let image = await files.image(path: path, cwd: nil)
            guard image.found, let data = image.data else { return DiagramDrawing(error: image.error ?? "the drawing could not be read") }
            drawing.png = data
        }
        if diagrams.count > 64 { diagrams.removeAll() }
        diagrams[key] = drawing
        return drawing
    }

    /// The image open at full size over a reply: the reply's row and the picture.
    public struct FullImage: Identifiable, Equatable, Sendable {
        public let row: Int
        public let path: String
        /// The picture's bytes; a video's first frame.
        public let data: Data
        /// Where a video is played from; nil for a picture.
        public var video: String?
        public var id: String { "\(row) \(path)" }
    }

    /// The full-size image open in each agent's chat, if any. One at a time per chat.
    public private(set) var fullImages: [String: FullImage] = [:]

    func openImage(agent: String, row: Int, path: String, data: Data, video: String? = nil) {
        fullImages[agent] = FullImage(row: row, path: path, data: data, video: video)
    }

    public func closeImage(agent: String) {
        fullImages[agent] = nil
    }

    /// Take the daemon's answer to a request this resolver made; false for any other message.
    public func received(_ message: ServerMsg) -> Bool {
        switch message {
        case let .diagram(req, drawing):
            guard let waiting = waitingDiagram.removeValue(forKey: req) else { return false }
            waiting.resume(returning: drawing)
            return true
        case let .filePeek(req, peek):
            guard let waiting = waitingPeek.removeValue(forKey: req) else { return false }
            waiting.then(peek)
            return true
        case let .artifacts(req, list):
            guard let req, let space = waitingArtifacts.removeValue(forKey: req) else { return false }
            let names = Set(list.map(\.name))
            listedAt[space] = Date()
            if artifacts[space] != names {
                artifacts[space] = names
                moved("artifacts", key: Self.artifactsKey(space))
            }
            return true
        case let .error(req, _, _):
            // The daemon refused: ask again at the next redraw rather than never.
            guard let req, let space = waitingArtifacts.removeValue(forKey: req) else { return false }
            asked.remove(Self.artifactsKey(space))
            return false
        default:
            return false
        }
    }

    /// Forget what was learned: files are created and removed while a chat stays open.
    public func forget() {
        files = [:]
        artifacts = [:]
        asked = []
        missingAt = [:]
        listedAt = [:]
        for signal in signals.values { signal.moves += 1 }
    }

    /// What a click on a link in reply row `row` of the chat of `agent` does.
    public func click(_ action: ChatLinkAction, look: ChatAppearance, agent: String, row: Int) {
        switch action {
        case let .file(path, line):
            if look.links.files == .pane { perform(.openFile(path, line: line), agent) }
        case let .pane(id):
            perform(.focusPane(id), agent)
        case let .space(id):
            perform(.focusSpace(id), agent)
        case let .artifact(name):
            perform(.openArtifact(name), agent)
        case let .run(command):
            perform(.runCommand(command), agent)
        case let .copy(text):
            perform(.copyText(text), agent)
        case let .loadImage(url):
            ChatImageRegistry.shared.loadRemote(url, agent: agent, row: row)
        case let .web(url):
            perform(look.links.open == .os ? .openInSystemBrowser(url) : .openPage(url), agent)
        }
    }
}

private struct ChatLinksKey: EnvironmentKey {
    static let defaultValue: ChatLinkResolver? = nil
}

extension EnvironmentValues {
    /// What the chat under this view links to; nil leaves a reply's text as it is.
    public var chatLinks: ChatLinkResolver? {
        get { self[ChatLinksKey.self] }
        set { self[ChatLinksKey.self] = newValue }
    }
}
