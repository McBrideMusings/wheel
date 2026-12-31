import Foundation
import Observation
import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// Every wheeld this phone is paired with, a `PhoneModel` and its connection each, and which one the
/// phone shows. No wheeld knows another: the phone merges what each reports (ADR-0057).
@MainActor @Observable
final class ServerList {
    static let shared = ServerList()

    /// One per Keychain pairing, in the Keychain list's order: paired order until the gear's machine list reorders it.
    private(set) var servers: [PhoneModel] = []
    /// The server whose session the phone shows.
    private(set) var shown: PhoneModel?
    /// The model a pairing code for a new server is tried on (Add Remote Host); once a code
    /// connects it joins `servers` and a fresh one takes its place.
    private(set) var adding: PhoneModel!

    /// The phone shows home (every server, its sessions and their spaces); false: the shown server's space.
    private(set) var home = true

    /// Debug: further pairing codes from `WHEEL_PAIR_JSON`, held while they connect.
    @ObservationIgnored private var trials: [PhoneModel] = []

    /// Apple's push token, given to every server: each wheeld sends its own pushes (ADR-0024).
    private var apnsToken: String?

    init() { adding = make() }

    /// More than one server: only then is a server's mark drawn (ADR-0057).
    var several: Bool { servers.count > 1 }

    func start() {
        ChatLinkResolver.ofServer = { key in ServerList.shared.servers.first { $0.serverId == key }?.links }
        #if DEBUG
        let env = ProcessInfo.processInfo.environment
        if let marks = env["WHEEL_LOG_MARKS"] { Log.writeMarks(marks) }
        // A UI test starts from no paired server: the simulator's Keychain outlives an uninstall.
        if env["WHEEL_FORGET_SERVERS"] != nil {
            for host in PairingStore.all() { PairingStore.remove(host) }
            Log.info("servers: forgot every pairing (WHEEL_FORGET_SERVERS)")
        }
        #endif
        #if DEBUG
        // A check's dead address: every kept host lists it first, as the one that answered last, so
        // the launch must pass over it to the next (ADR-0062).
        if let dead = env["WHEEL_DEAD_ADDRESS"].flatMap({ URL(string: $0) }) {
            for var host in PairingStore.all() where !host.addresses.contains(where: { $0.url == dead }) {
                guard let live = host.addresses.first(where: { $0.route == .https }) else { continue }
                host.addresses.insert(HostAddress(route: .https, url: dead, token: live.token, certSha256: live.certSha256), at: 0)
                host.answered = dead
                PairingStore.keep(host)
            }
            Log.info("servers: \(dead.absoluteString) listed first on every host (WHEEL_DEAD_ADDRESS)")
        }
        #endif
        for host in PairingStore.all() where !servers.contains(where: { $0.saved?.isSame(as: host) == true }) {
            let model = make()
            servers.append(model)
            model.resume(host)
        }
        let saved = UserDefaults.standard.string(forKey: Self.shownKey)
        show(servers.first { $0.saved?.key == saved } ?? servers.first)
        Log.info("servers: \(servers.count) paired, showing \(shown?.saved?.label ?? "none"), order \(servers.map { $0.saved?.key ?? "?" }.joined(separator: " "))")
        #if DEBUG
        // `WHEEL_PAIR_JSON` is pasted pairing codes: one code's JSON, or a JSON array of them, each
        // added as Add Remote Host adds it.
        if let json = env["WHEEL_PAIR_JSON"] {
            Log.info("pairing from WHEEL_PAIR_JSON")
            for code in Self.codes(in: json) {
                let model = trials.isEmpty && !adding.isTrying ? adding! : make()
                if model !== adding { trials.append(model) }
                model.pair(json: code)
            }
        }
        #endif
    }

    /// The servers as a plugin pane's `wheel.servers` lists them, in this list's order: `{server, name, up, here}`,
    /// `here` true for the server of the pane that reads it.
    func serversValue(here: PhoneModel?) -> JSONValue {
        .array(servers.compactMap { model in
            guard let id = model.serverId else { return nil }
            return .object(["server": .string(id), "name": .string(model.serverName), "up": .bool(model.isConnected), "here": .bool(model === here)])
        })
    }

    /// A server came, went, connected, dropped or was renamed: every plugin pane reading `wheel.servers` hears it.
    func serversChanged() {
        for model in servers {
            for link in model.pluginPanes.values { link.serversChanged() }
            for link in model.viewLinks.values { link.serversChanged() }
        }
    }

    /// Add Remote Host closed: a code still being tried stops.
    func cancelAdding() {
        if adding.isTrying { adding.unpair() }
    }

    /// Forget `model`'s server: its pairing leaves the Keychain and the phone shows another server.
    func remove(_ model: PhoneModel) {
        Log.info("forget server \(model.serverName)")
        model.unpair()
        model.remoteRelay.cut("\(model.serverName) was taken off this iPhone's servers")
        servers.removeAll { $0 === model }
        if shown === model { show(servers.first) }
        serversChanged()
    }

    /// The gear's machine list dragged servers to a new place: home lists them so, and the Keychain keeps it.
    func move(fromOffsets source: IndexSet, toOffset destination: Int) {
        servers.move(fromOffsets: source, toOffset: destination)
        serversChanged()
        let status = PairingStore.order(servers.compactMap(\.saved))
        Log.info("servers reordered: \(servers.map(\.serverName).joined(separator: ", ")) (keychain \(status))")
    }

    /// Show `session` of `model`'s server; the server shown before stops streaming.
    func show(session: String, of model: PhoneModel) {
        show(model)
        model.selectSession(session)
    }

    /// A tapped notification's pane, shown on the server that sent it. A server whose id is not known
    /// yet (a pairing from before server ids, not yet connected) may be it, so the tap waits for the
    /// next layout; a server this phone is not paired with opens nothing.
    func focus(_ target: PushTarget) {
        switch PushRoute.route(server: target.server, among: servers.map(\.serverId)) {
        case .open(let i):
            pendingFocus = nil
            show(servers[i])
            servers[i].focus(space: target.space, pane: target.pane)
            leaveHome("notification")
        case .wait:
            Log.info("notification from server \(target.server): not every server has said its id; waiting for a layout")
            pendingFocus = target
        case .none:
            Log.info("notification from server \(target.server): not paired with this phone; opening nothing")
            pendingFocus = nil
        }
    }

    /// A plugin pane's `wheel.show`: show `pane` of the server whose id is `server`. Nil once shown, else why not.
    func reveal(server: String, pane: String) -> String? {
        guard let model = servers.first(where: { $0.serverId == server }) else { return "this iPhone is not connected to a server \(server)" }
        guard model.isConnected else { return "\(model.serverName) is not connected now" }
        guard let space = model.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }) else { return "\(model.serverName) has no pane \(pane)" }
        show(model)
        model.focus(space: space.id, pane: pane)
        leaveHome("\(PluginPaneLink.showPane) \(pane) on \(model.serverName)")
        return nil
    }

    /// A tapped notification whose server had not said its id yet.
    @ObservationIgnored private var pendingFocus: PushTarget?

    /// A layout came with the server's `status.host`: a waiting tap opens, waits on or drops again.
    private func layoutArrived(on model: PhoneModel) {
        if let pending = pendingFocus { focus(pending) }
    }

    func pushToken(_ token: String) {
        apnsToken = token
        for model in servers { model.pushToken(token) }
    }

    /// The Live Activity push-to-start token, given to every server: each starts its own sessions'.
    private var activityStart: String?

    func activityStartToken(_ token: String) {
        activityStart = token
        for model in servers { model.activityToken(token, session: nil) }
    }

    /// A running activity's token goes to the wheeld that started it; a server not paired any more
    /// gets nothing.
    func activityToken(_ token: String, server: String, session: String) {
        guard let model = servers.first(where: { $0.serverId == server }) else {
            Log.info("live activity token for server \(server): not paired with this phone")
            return
        }
        model.activityToken(token, session: session)
    }

    func activityEnded(token: String, server: String, session: String) {
        servers.first(where: { $0.serverId == server })?.forgetActivityToken(token, session: session)
    }

    /// The island's Deny or Allow, sent to the wheeld the request is waiting on.
    func answer(server: String, request: String, allow: Bool) async {
        guard let model = servers.first(where: { $0.serverId == server }) else {
            Log.info("island answer for server \(server): not paired with this phone")
            return
        }
        await model.answer(fromIsland: request, allow: allow)
    }

    /// Open `space` of `model`'s server from home.
    func open(space: String, of model: PhoneModel) {
        show(model)
        model.select(space: space)
        leaveHome("space \(space) on \(model.serverName)")
    }

    /// What home runs once a space or session it asked `model` for is on screen: leave for it, unless
    /// the person has since switched servers, or left home and come back.
    func opening(_ what: String, of model: PhoneModel) -> () -> Void {
        let visit = homeVisit
        return { [weak self, weak model] in
            guard let self, let model, shown === model, homeVisit == visit else { return }
            leaveHome("\(what) on \(model.serverName)")
        }
    }

    /// How many times the person has come back home.
    @ObservationIgnored private var homeVisit = 0

    /// Back to home from a space's pages.
    func goHome() {
        guard !home else { return }
        home = true
        homeVisit += 1
        Log.info("home: shown")
    }

    /// Leave home for the shown server's space; `why` names what opened it, for phone.log.
    func leaveHome(_ why: String) {
        guard home else { return }
        home = false
        Log.info("home: left for \(why)")
    }

    /// Show `model`'s server; every other server stops streaming and drops its view.
    func show(_ model: PhoneModel?) {
        for other in servers where other !== model { other.setOnScreen(false) }
        model?.setOnScreen(true)
        guard shown !== model else { return }
        shown = model
        UserDefaults.standard.set(model?.saved?.key, forKey: Self.shownKey)
        if let model { Log.info("showing server \(model.serverName)") }
    }

    private func make() -> PhoneModel {
        let model = PhoneModel()
        model.setOnScreen(false)
        if let apnsToken { model.pushToken(apnsToken) }
        if let activityStart { model.activityToken(activityStart, session: nil) }
        model.onPaired = { [weak self] model in self?.paired(model) }
        model.onLayout = { [weak self, weak model] in if let model { self?.layoutArrived(on: model) } }
        return model
    }

    /// A pairing code connected and was kept: the server joins the list in place of any entry for
    /// the same wheeld, and is shown.
    private func paired(_ model: PhoneModel) {
        if adding === model { adding = make() }
        trials.removeAll { $0 === model }
        let same: (PhoneModel) -> Bool = { other in
            guard other !== model, let mine = model.saved, let theirs = other.saved else { return false }
            return mine.isSame(as: theirs)
        }
        if let i = servers.firstIndex(where: same) {
            // Paired again: the new model takes the old one's place, as its Keychain entry does.
            Log.info("server \(servers[i].serverName) paired again; the new pairing replaces it")
            servers[i].disconnect()
            servers[i] = model
            servers.removeAll { $0 !== model && same($0) }
        } else if !servers.contains(where: { $0 === model }) {
            servers.append(model)
        }
        show(model)
    }

    /// The pairing codes in `text`: one JSON object, or an array of them.
    static func codes(in text: String) -> [String] {
        guard let data = text.data(using: .utf8),
              let array = try? JSONSerialization.jsonObject(with: data) as? [Any] else { return [text] }
        return array.compactMap { item in
            (try? JSONSerialization.data(withJSONObject: item)).flatMap { String(data: $0, encoding: .utf8) }
        }
    }

    private static let shownKey = "shownServer"

    /// Every pane of every connected server, as the composer's `@` list offers them: by server, then
    /// in sidebar order.
    func paneEntries() -> [PaneEntry] {
        servers.filter(\.isConnected).enumerated().flatMap { n, model -> [PaneEntry] in
            guard let id = model.serverId else { return [] }
            let sidebar = model.sessions.flatMap(\.spaces)
            return model.spaces.flatMap { space in
                space.allPanes.map { pane in
                    let agent: String?
                    let program: String
                    switch pane.kind {
                    case let .agent(name, harness, _): (agent, program) = (name, harness)
                    case let .terminal(_, running): (agent, program) = (nil, space.panePrograms[pane.id] ?? running?.name ?? "")
                    default: (agent, program) = (nil, "")
                    }
                    let at = sidebar.firstIndex(of: space.id).map(UInt64.init) ?? .max
                    return PaneEntry(serverKey: id, serverId: id, serverName: model.serverName, spaceId: space.id, spaceName: space.name,
                                     sessionName: model.sessions.session(of: space.id)?.name ?? "", order: mentionOrder(server: UInt64(n), at: at),
                                     pane: pane.id, name: space.paneNames[pane.id].map(LinkPreviews.shared.named)
                                         ?? Self.label(pane.kind, folder: space.dir(of: pane.id))
                                         ?? model.pageName(pane.id, in: space), kind: pane.kind.name, agent: agent,
                                     program: program, folder: space.dir(of: pane.id))
                }
            }
        }
    }

    /// What an unnamed pane is listed and found by, as the Mac labels it (`layout::Leaf::label`);
    /// nil where the phone's own name for the kind reads better.
    private static func label(_ kind: PaneKind, folder: String) -> String? {
        if let plugin = kind.plugin { return "\(plugin.plugin)/\(plugin.pane)" }
        if let files = kind.files { return files.file ?? files.root }
        switch kind {
        case .terminal: return folder.isEmpty ? nil : folder
        case let .web(artifact): return artifact.name
        case let .browser(url): return url.isEmpty ? nil : url
        default: return nil
        }
    }

    /// The `@` list for the composer of `pane` on `model`.
    func mentions(on model: PhoneModel, pane: String) -> PaneMentions {
        PaneMentions(
            panes: { self.paneEntries() },
            server: model.serverId ?? "",
            space: model.spaces.first { $0.allPanes.contains { $0.id == pane } }?.id ?? "",
            tile: { entry, side in
                let owner = self.servers.first { $0.serverId == entry.serverId }
                let kind = owner?.spaces.lazy.flatMap(\.allPanes).first { $0.id == entry.pane }?.kind ?? .empty
                return AnyView(PaneTile(kind).image(size: side).accessibilityHidden(true))
            },
            mark: several ? { entry in
                AnyView(Group {
                    if let owner = self.servers.first(where: { $0.serverId == entry.serverId }) {
                        ServerMark(model: owner, named: false).font(.caption)
                    }
                })
            } : nil)
    }
}

/// A server is its model: home keys it by the model's identity.
extension PhoneModel: Identifiable {}

/// A server's mark: its system colour on a server glyph (a Mac's `laptopcomputer`, a Linux
/// server's `server.rack`), beside its name when `named` (ADR-0057). Drawn only with several servers.
struct ServerMark: View {
    let model: PhoneModel
    var named = true

    var body: some View {
        HStack(spacing: 4) {
            Image(systemName: Self.symbol(host: model.host))
                .foregroundStyle(Self.color(model.host?.color))
            if named { Text(model.serverName).lineLimit(1) }
        }
        .accessibilityElement(children: .combine)
        .accessibilityLabel("Server \(model.serverName)")
    }

    /// The glyph `server.icon` names, else the platform's: a Mac's `laptopcomputer`, a Linux server's `server.rack`.
    static func symbol(host: HostAccess?) -> String {
        switch host?.icon {
        case "laptop": "laptopcomputer"
        case "rack": "server.rack"
        case "desktop": "desktopcomputer"
        case "tower": "pc"
        case "cloud", "globe", "house", "bolt": host?.icon ?? ""
        default: host?.platform?.hasPrefix("linux") == true ? "server.rack" : "laptopcomputer"
        }
    }

    /// The `server.icon` choices, in the order a picker lists them: the value and its glyph.
    static let icons = ["laptop", "rack", "desktop", "tower", "cloud", "globe", "house", "bolt"]

    /// The system colour `server.color` names; the secondary colour for none or one this app does not know.
    static func color(_ name: String?) -> Color {
        switch name {
        case "red": .red
        case "orange": .orange
        case "yellow": .yellow
        case "green": .green
        case "mint": .mint
        case "teal": .teal
        case "cyan": .cyan
        case "blue": .blue
        case "indigo": .indigo
        case "purple": .purple
        case "pink": .pink
        case "brown": .brown
        case "gray": .gray
        default: .secondary
        }
    }
}
