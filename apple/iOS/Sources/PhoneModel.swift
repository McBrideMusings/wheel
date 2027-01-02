import Foundation
import GhosttyTerminal
import Observation
import Security
import SwiftUI
import WebKit
import UIKit
import WheelChat
import WheelKit
import WheelUI

/// What the phone knows: the pairing, the daemon connection and the latest layout the daemon sent.
/// The daemon owns the layout (ADR-0001); this model renders it and changes it only by sending ops.
@MainActor @Observable
final class PhoneModel {
    /// The `task_output` requests in flight: which agent's task each reply belongs to.
    @ObservationIgnored private var taskOutputAsks: [UInt64: (agent: String, task: String)] = [:]

    /// Read a running background task's recent output for the full view.
    func readTaskOutput(_ chat: AgentChat, task: String) {
        guard let client else { return }
        let req = client.req()
        taskOutputAsks[req] = (chat.name, task)
        client.send(.taskOutput(req: req, agent: chat.name, task: task))
    }
    /// The `task_stop` requests in flight: which task each reply belongs to.
    @ObservationIgnored private var taskStopAsks: [UInt64: String] = [:]
    /// Why the Mac refused to stop a task, by task id, shown under its row.
    private(set) var taskStopRefusals: [String: String] = [:]

    /// Ask the agent to stop one of its running background tasks.
    func stopTask(_ chat: AgentChat, task: String) {
        guard let client else { return }
        let req = client.req()
        taskStopAsks[req] = task
        taskStopRefusals[task] = nil
        Log.info("task stop \(chat.name)/\(task): asked")
        client.send(.taskStop(req: req, agent: chat.name, task: task))
    }
    /// The host this model reaches, as the Keychain keeps it: a label and its addresses (ADR-0062).
    private(set) var saved: SavedHost?
    /// The address being dialled or connected, as what the connection pins and presents.
    private(set) var pairing: Pairing?
    /// The address being dialled has answered since it was picked; one that never did makes way for the next.
    @ObservationIgnored private var addressAnswered = false
    private(set) var connection: DaemonClient.Connection = .connecting
    /// The server said it is stopping and has not answered again: home reads it as restarting,
    /// not unreachable, for `restartGrace`, the 30 s a staged version gets before it is rolled back
    /// and a few more.
    private(set) var restarting = false
    private static let restartGrace: Duration = .seconds(45)
    /// Set when the Mac presented a certificate other than the one the pairing pins.
    private(set) var certificateMismatch = false
    /// Set when the Mac refused the saved credential (the device was revoked there); the phone
    /// asks to pair again instead of retrying.
    private(set) var credentialRefused = false
    /// This saved host refused the phone; stays set while a new code is tried, until one is kept.
    private(set) var refusedHost = false
    private(set) var spaces: [SpaceInfo] = [] {
        didSet {
            links.layoutChanged(spaces)
            onLayout?()
        }
    }
    /// Called after every change to `spaces`: the server list resolves a notification tap waiting for its space.
    @ObservationIgnored var onLayout: (() -> Void)?
    /// The sessions wheeld holds, in order, each naming its spaces (ADR-0021).
    private(set) var sessions: [SessionInfo] = []
    /// Each space's plugin views by space id (ADR-0064), and the running page of each view by its address.
    private(set) var views: [String: [ViewInfo]] = [:]
    private(set) var viewLinks: [String: PluginPaneLink] = [:]
    /// The session and space this phone shows. The daemon keeps no view (ADR-0022): switching here
    /// draws from the layout already held, moves no other client, and the phone reports it with `view`.
    private(set) var view = SessionView()
    /// The name a page of `space` goes by: a mirror's title, the name the pane was given, else its kind's.
    func pageName(_ pane: String, in space: SpaceInfo) -> String {
        let kind = space.allPanes.first { $0.id == pane }?.kind
        return mirror(pane)?.title ?? space.paneNames[pane].map(LinkPreviews.shared.named) ?? kind.flatMap { PhoneCommands.paneName($0, status: nil) } ?? kind?.name ?? pane
    }

    /// The space this phone shows; nil while the shown session holds none.
    var active: String? { view.space }
    private var reportedView: String?
    /// Set until the first layout of a launch arrives: that layout restores the view saved last time.
    private var restorePending = true
    /// A space or pane to show whose layout has not arrived yet (the answer to the op that made it can
    /// come ahead of the `spaces` broadcast).
    private var pendingShow: (space: String?, pane: String?) = (nil, nil)
    /// A session made here, to show once a layout names it.
    private var pendingSession: String?
    /// A pane made here, to show once a layout holds it.
    private var pendingPane: String?
    /// What to show once the daemon's answer names the space, pane or session an op made.
    private enum ShowWhenMade { case space, pane, session }
    private var showWhenMade: [UInt64: ShowWhenMade] = [:]
    /// Home's closure per request, and the made one's until the layout holding it is on screen.
    private var openWhenMade: [UInt64: () -> Void] = [:]
    /// The space each dropped-on-new-session request moves into the session it makes.
    private var moveWhenMade: [UInt64: String] = [:]
    private var openOnceShown: (id: String, open: () -> Void)?
    /// What each `pane_split` request puts in its new pane once it is made, by request id.
    private var startWhenMade: [UInt64: (String) -> Void] = [:]
    /// A clicked link's line for a Files pane the layout does not hold yet, by pane id.
    @ObservationIgnored private var pendingJumps: [String: FilesPaneModel.Jump] = [:]
    /// The line a clicked file link names, by the request that opens its pane.
    @ObservationIgnored private var linkLines: [UInt64: Int] = [:]
    /// The Files panes with unsaved edits as this connection last reported them (`panes_dirty`).
    @ObservationIgnored private var dirtySent: [String] = []
    /// The page of each web pane in the layout, kept across swipes and layout changes.
    private(set) var webPanes: [String: WebPane] = [:]
    /// The page of each artifact card a chat shows now, by the card's page id (`CardRef.artifact`).
    private var cardPages: [String: WebPane] = [:]
    /// Which pages wheeld told to reload, so one it told while this phone could not hear loads again.
    @ObservationIgnored private var pageMarks = PageMarks()
    /// The phone's own browser of each browser pane in the layout.
    private(set) var browsers: [String: PhoneBrowser] = [:]
    /// The feed being sent of each watched browser pane, and the task sending it (`PaneFeed.swift`).
    var fed: [String: UInt64] = [:]
    @ObservationIgnored var feedTasks: [String: Task<Void, Never>] = [:]
    /// The script, state and feeds of each plugin pane in the layout (ADR-0041), kept across swipes and layout changes.
    private(set) var pluginPanes: [String: PluginPaneLink] = [:]
    /// What plugin panes on this phone's other servers read of this one (docs/plugin-runtime.md, Other servers).
    @ObservationIgnored private(set) lazy var remoteRelay = PluginRemoteRelay(
        name: { [weak self] in self?.serverName ?? "the server" },
        send: { [weak self] in self?.client?.send($0) },
        nextReq: { [weak self] in self?.client?.req() ?? 0 })
    /// Each Files pane in the layout: its listings and open file (ADR-0068).
    private(set) var filesPanes: [String: FilesPaneModel] = [:]
    /// What `phone.log` last said about each plugin pane, so a line is written only when it changes.
    private var pluginLogged: [String: String] = [:]
    /// The video streams plugin pages show, read through wheeld's `/stream` relay on this connection.
    /// What plugin panes keep with `wheel.local`: on this phone only.
    @ObservationIgnored private let pluginLocalStore = PluginLocalStore.standard()
    @ObservationIgnored lazy var videoStreams = PhoneVideoStreams { [weak self] target in await self?.client?.socket(at: target) }
    private let pageDaemon = PageDaemon()
    /// The values pushed into the web panes' pages, carried on this app's connection (`page_watch`).
    @ObservationIgnored private lazy var pageFeed = PageFeed(send: { [weak self] in self?.client?.send($0) })
    /// The artifacts plugin pages embed (`WebView{artifact}`, ADR-0047), made with the first one.
    @ObservationIgnored private var artifactEmbeds: ArtifactEmbeds?
    /// One conversation per agent pane in the layout, keyed by agent name.
    private(set) var chats: [String: AgentChat] = [:]
    /// Voice mode over one agent pane (`docs/voice-mode/index.md`); the lease and agent calls it makes go through `voiceTransport`.
    let voice = VoiceSession()
    @ObservationIgnored private var voiceClaimReq: UInt64?
    @ObservationIgnored private var voiceNameReq: UInt64?
    /// The pane voice mode was opened in, where the pill's orb returns to.
    private(set) var voicePane: String?
    /// The files each agent pane's composer holds for its next message, keyed by pane id.
    private(set) var trays: [String: AttachmentTray] = [:]
    @ObservationIgnored private var paneDrafts = PaneDrafts()
    /// Each agent pane's earlier conversations, drawn dimmed above its transcript, keyed by pane
    /// id, with the agent they belong to: a pane that shows another agent starts a new store.
    private var earlier: [String: (agent: String, store: EarlierConversations)] = [:]
    /// The pane and conversation each `agent_conversation_history` sent reads.
    private var historyReqs: [UInt64: (pane: String, id: String)] = [:]
    /// What the connected server offers, from its last status; `.none` until one arrives, so
    /// nothing whose op the server may lack shows before the server has said (ADR-0050).
    private(set) var serverOffer: ServerOffer = .none
    /// Permission requests waiting on a person, from every agent.
    private(set) var perms: [PermInfo] = []
    /// The agents the Mac can start, from `status`.
    private(set) var agents: [AgentInfo] = []
    /// The daemon's refusal of the last pane-menu op, shown as an alert until dismissed.
    var menuError: String?
    /// What a space's pane picker lists, as wheeld last answered.
    struct PickerListing: Equatable {
        /// Nil until the first `artifact_ls` answers.
        var artifacts: [ArtifactInfo]?
        var plugins: [PluginInfo] = []
        /// wheeld's refusal of the last `artifact_ls`.
        var error: String?
    }

    private(set) var pickers: [String: PickerListing] = [:]
    /// The pane each unanswered listing is for, by request.
    private var artifactReqs: [UInt64: String] = [:]
    private var pluginReqs: [UInt64: String] = [:]
    /// The bookmarks each pane's `wheel.toml` files gave it when its browser panel or picker last asked.
    private(set) var bookmarks: [String: [BookmarkInfo]] = [:]
    private var bookmarkReqs: [UInt64: String] = [:]
    /// Why each pane's last `bookmark_ls` was refused, for its panel or picker to say.
    private(set) var bookmarkFailures: [String: String] = [:]
    private var pickerAsked: [String: Date] = [:]
    private var pickerLater: Task<Void, Never>?
    /// Pane-menu ops sent and not yet answered, so only their refusals reach `menuError`.
    private var menuReqs: Set<UInt64> = []
    /// One report of a browser pane's page console: `reset` when the page just loaded, `req` once sent.
    private struct ConsoleReport {
        var req: UInt64?
        var reset: Bool
        var entries: [ConsoleEntry]
    }
    /// What each browser pane's page wrote to its console that wheeld has not answered, in write
    /// order. A report stays until wheeld's `ok`; the first status of each connection sends every
    /// one again, so a line is delivered at least once (a report wheeld applied whose `ok` was lost
    /// arrives twice). A page load clears what was written before it.
    private var consoleOutbox: [String: [ConsoleReport]] = [:]
    /// The pane of each sent console report on this connection, so a refusal names it.
    private var consoleReqs: [UInt64: String] = [:]
    private static let consoleOutboxLimit = 500
    private var agentReqs: [UInt64: String] = [:]
    /// The text of each message sent to an agent and not yet queued, by request, to put back in the box if it is lost.
    private var unqueued: [UInt64: String] = [:]
    /// The Settings screen: every setting resolved for `settingsSpace`, each carrying this machine's
    /// value and that project's, as the Mac's window reads them.
    private(set) var settings: [SettingInfo] = []
    private(set) var settingsSpace: String?
    private(set) var settingsLoaded = false
    /// The ranks `status.dots` lists: the statuses that draw a dot. Every rank until the daemon says.
    private(set) var statusDots = Set(StatusRank.allCases)
    /// The shown server's `interface.font.*`, put on the app's root.
    private(set) var interfaceType = InterfaceType()
    /// The settings list asked at connect for `status.dots`, so the dots follow the setting with
    /// the Settings sheet closed.
    private var statusDotsReq: UInt64?
    /// How each space's chats draw, from its `chat.*` settings; a chat reads its own space's entry.
    private(set) var appearances = ChatAppearances()
    /// The outstanding settings lists asked for `appearances`, by request.
    private var appearanceReqs: [UInt64: String] = [:]
    /// The daemon's reason for refusing a key's last change, by layer and key.
    private(set) var settingRefusals: [SettingField: String] = [:]
    private var settingListReq: UInt64?
    /// This machine's presets, listed while an Appearance page asks for them.
    private(set) var presets: [PresetInfo] = []
    private(set) var presetRefusal: String?
    private var presetReqs: Set<UInt64> = []
    private var presetsWanted = false
    private var settingChangeReqs: [UInt64: SettingField] = [:]
    /// The New Space sheet's folders: the directories spaces were made for, the browsing roots and
    /// what `dir_list` answered for each folder asked about.
    private(set) var recentDirs: [RecentDir] = []
    private(set) var folderRoots: [String] = []
    private(set) var folderListings: [String: CommandPalette.Listing] = [:]
    private var recentReq: UInt64?
    private var rootsReq: UInt64?
    private var dirReqs: [UInt64: String] = [:]
    /// A pairing being tried; it is saved to the Keychain only once the daemon answers.
    private var trying: Pairing?
    var client: DaemonClient?
    /// Bumped for each connection, so a late callback from a replaced one is ignored.
    private var generation = 0
    /// Why the last pairing was not kept.
    private(set) var pairProblem: String?
    /// One Ghostty surface per terminal pane the phone has shown, keyed by the term id the tree names.
    private(set) var terminals: [String: PhoneTerminal] = [:]
    /// The terminal the visible page shows. With the terms `embeds` the shown plugin page draws, the only ones attached,
    /// so the phone's grid size is the size the shell has while the page is up.
    private var shownTerm: String?
    /// The surfaces plugin pages draw for `Terminal{pane}` (ADR-0042) and mirror pages draw for their source terminal, one
    /// per embed view while it is on screen, in the order they came up; each is its own Ghostty surface, never the terminal
    /// page's, since one surface draws in one view.
    /// The carousel's paged TabView holds extra copies of a page for a moment while the space's tree changes, so one
    /// embed can be here more than once; the newest of a term sizes the shell.
    private var embeds: [PhoneTerminal] = []
    /// The terms this connection streams: `shownTerm` and the shown plugin page's embedded terms.
    private var attachedTerms: Set<String> = []
    /// The pane the visible page shows. Every layout looks its terminal up again: a pane can turn
    /// into a terminal while it is on screen (a runner splits an empty pane, then starts its shell).
    private var shownPane: String?
    /// One Ghostty controller per space, so a space's `terminal.*` settings restyle its terminals
    /// and no other space's; a terminal keeps the controller of the space it was made in.
    @ObservationIgnored private var terminalControllers: [String: TerminalController] = [:]
    /// How each space's terminals draw, from its `terminal.*` settings.
    @ObservationIgnored private(set) var terminalLooks: [String: TerminalAppearance] = [:]

    var isTrying: Bool { trying != nil }

    var isPaired: Bool { pairing != nil }
    var isConnected: Bool {
        if case .connected = connection { return true }
        return false
    }
    var activeSpace: SpaceInfo? { spaces.first { $0.id == active } }
    /// The session this phone shows.
    var shownSession: SessionInfo? { sessions.first { $0.id == view.session } }
    /// Agents waiting on the person, across every space of every session: the count beside the space name.
    var needsYouCount: Int { Self.needsYou(in: spaces) }

    /// Agents waiting on the person in `spaces`.
    static func needsYou(in spaces: [SpaceInfo]) -> Int {
        spaces.reduce(0) { n, space in
            n + space.paneStatuses.values.filter { if case .needsYou = $0 { true } else { false } }.count
        }
    }
    /// Whether the composer offers attachments: an upload is an HTTP request every connected
    /// server takes, and the message that names the files is `agent_send`.
    var canAttach: Bool { isConnected && serverOffer.has("agent_send") }

    /// The ops this app sends that the connected wheeld lacks: it is older than this app, and what
    /// needs them stays hidden until it restarts (ADR-0050).
    var serverLacks: [String] { isConnected ? serverOffer.lacks : [] }

    /// The notice that wheeld is older than this app shows until closed; it comes back when what
    /// wheeld lacks changes, as the Mac's does for a new server.
    var showsServerBehind: Bool { !serverLacks.isEmpty && closedLacks != serverLacks.joined(separator: " ") }

    /// Close the notice for what wheeld lacks now.
    func closeServerBehind() {
        closedLacks = serverLacks.joined(separator: " ")
        Log.info("server notice closed: wheeld lacks \(serverLacks.joined(separator: ", "))")
    }

    /// What wheeld lacked when the notice was last closed, kept per server; cleared once wheeld lacks
    /// nothing, so the same lack later shows the notice again.
    private var closedLacks: String? {
        get { access(keyPath: \.closedLacks); return UserDefaults.standard.string(forKey: serverBehindKey) }
        set { withMutation(keyPath: \.closedLacks) { UserDefaults.standard.set(newValue, forKey: serverBehindKey) } }
    }
    private var serverBehindKey: String { "serverBehind.\(saved?.key ?? "")" }


    /// The largest file this server takes as an upload.
    private var uploadMaxBytes: Int { host?.uploadLimitMB.map { $0 << 20 } ?? Uploads.defaultMaxBytes }

    /// The upload client for the connected Mac, with this device's current credential.
    private func uploads() -> Uploads? {
        daemonHTTP().map { Uploads(client: $0.client, daemon: $0.url, token: $0.token, maxBytes: uploadMaxBytes) }
    }

    /// Sends the file at `url` (one the document picker handed over) to this Mac as `pane`'s upload and returns the path it was stored at.
    func uploadPaneFile(_ url: URL, pane: String) async throws -> String {
        guard let uploads = uploads() else { throw UploadFailed("not connected to the Mac") }
        let scoped = url.startAccessingSecurityScopedResource()
        defer { if scoped { url.stopAccessingSecurityScopedResource() } }
        // Mapped, so a file at the limit is not all in memory.
        let data = try Data(contentsOf: url, options: .mappedIfSafe)
        return try await uploads.upload(data, name: url.lastPathComponent, pane: pane).path
    }

    /// The client that answers the daemon's renders with their bytes, with this device's current credential.
    func renders() -> Renders? {
        daemonHTTP().map { Renders(client: $0.client, daemon: $0.url, token: $0.token) }
    }

    /// Answer render `id` with `data` (a PNG, or with `film` a movie) over HTTP; when it cannot be
    /// sent, the daemon hears why on the socket.
    private func answerRender(id: UInt64, data: Data, film: (frames: UInt64, millis: UInt64)? = nil) async {
        guard let renders = renders() else { return }
        do {
            try await renders.answer(id: id, data: data, film: film)
        } catch {
            Log.info("render \(id): the picture did not reach the daemon: \(error.localizedDescription)")
            client?.send(.renderRefused(id: id, message: "the picture did not reach wheeld: \(error.localizedDescription)"))
        }
    }

    /// An HTTP connection to the connected Mac, pinned to its certificate, with this device's
    /// current credential.
    private func daemonHTTP() -> (client: PinnedHTTP, url: URL, token: String)? {
        guard isConnected, let pairing = pageDaemon.pairing, let token = pageDaemon.token else { return nil }
        let client = PinnedHTTP(pairing: pairing) {
            Task { @MainActor in Log.info("request refused: certificate does not match the pinned fingerprint") }
        }
        return (client, pairing.url, token)
    }

    /// Where the phone's own browser opens `page` (`BrowserPanes.externalPage`).
    func externalPage(_ page: URL) -> URL? {
        pageDaemon.externalPage(page)
    }

    /// Apple's push token for this install, once it has given one.
    private var apnsToken: String?

    /// Keep `token` and give it to the daemon now, and again at every connection.
    func pushToken(_ token: String) {
        apnsToken = token
        registerPush()
    }

    /// Tell the daemon the push token, once connected to a server that takes it.
    private func registerPush() {
        guard let token = apnsToken, let client, serverOffer.has("push_register") else { return }
        client.send(.pushRegister(req: client.req(), token: token))
    }

    /// The Live Activity push-to-start token, and each running activity's token by session.
    @ObservationIgnored private var activityStart: String?
    @ObservationIgnored private var activityTokens: [String: String] = [:]

    /// Keep a Live Activity token and give it to the daemon now, and again at every connection.
    func activityToken(_ token: String, session: String?) {
        if let session { activityTokens[session] = token } else { activityStart = token }
        if let client, serverOffer.has("activity_register") {
            client.send(.activityRegister(req: client.req(), token: token, session: session))
        }
    }

    /// An activity ended: its token is not sent again, unless another activity of the session
    /// already replaced it.
    func forgetActivityToken(_ token: String, session: String) {
        if activityTokens[session] == token { activityTokens[session] = nil }
    }

    private func registerActivities() {
        guard let client, serverOffer.has("activity_register") else { return }
        if let activityStart { client.send(.activityRegister(req: client.req(), token: activityStart, session: nil)) }
        for (session, token) in activityTokens {
            client.send(.activityRegister(req: client.req(), token: token, session: session))
        }
    }

    /// Answers from the island that wait for a connection, by request id.
    @ObservationIgnored private var islandAnswers: [String: String] = [:]
    /// The island's answers waiting for wheeld to say the request is resolved.
    @ObservationIgnored private var islandWaits: [String: CheckedContinuation<Void, Never>] = [:]

    /// The island's Deny or Allow: sent now, or once connected, and finished when wheeld says the
    /// request is resolved or 10 seconds pass, so the app is not suspended before it is sent.
    func answer(fromIsland id: String, allow: Bool) async {
        let choice = allow ? "allow" : "deny"
        Log.info("island answering \(id): \(choice)")
        if isConnected, let client {
            client.send(.permAnswer(req: client.req(), id: id, choice: choice))
        } else {
            islandAnswers[id] = choice
        }
        await withCheckedContinuation { (wait: CheckedContinuation<Void, Never>) in
            islandWaits[id] = wait
            Task { [weak self] in
                try? await Task.sleep(for: .seconds(10))
                self?.islandWaits.removeValue(forKey: id)?.resume()
            }
        }
    }

    private func sendIslandAnswers() {
        guard let client else { return }
        for (id, choice) in islandAnswers {
            client.send(.permAnswer(req: client.req(), id: id, choice: choice))
        }
        islandAnswers = [:]
    }

    #if DEBUG
    @ObservationIgnored private var watchingPresses = false
    #endif

    /// Connect to a host the Keychain kept, at the address that answered last.
    func resume(_ kept: SavedHost) {
        #if DEBUG
        watchToolbarPresses()
        #endif
        guard client == nil else { return }
        saved = kept
        // A server that is down at launch still shows the name and mark it last reported.
        if let last = UserDefaults.standard.dictionary(forKey: Self.hostKey(kept)) as? [String: String] {
            host = HostAccess(exe: "", id: last["id"], name: last["name"], color: last["color"], platform: last["platform"], folders: [])
        }
        guard let first = kept.next(after: nil)?.pairing(server: kept.server) else {
            Log.info("server \(kept.label): no address this phone can dial yet")
            connection = .unreachable("No address this iPhone can reach yet.")
            return
        }
        pairing = first
        open(first)
    }

    /// Called once a pairing code this model tried is kept: the server list takes the model in.
    @ObservationIgnored var onPaired: ((PhoneModel) -> Void)?

    /// Who this wheeld says it is (`status.host`): its id, name, colour and platform (ADR-0057).
    private(set) var host: HostAccess?
    /// The `server.name` and `server.color` the last settings list held, so a later one that
    /// changes them renames this server without a new status.
    @ObservationIgnored private var identitySeen: [String: String]?

    /// The wheeld's id: the one kept when it paired, else what it said in `status.host`; nil until
    /// a pairing from before server ids connects.
    var serverId: String? { SavedHost.serverId(saved: saved, pairing: pairing, reported: host?.id) }

    /// The logos of MCP servers already fetched, by their path on wheeld.
    @ObservationIgnored private var logos: [String: UIImage] = [:]

    /// The logo wheeld serves at `path`, fetched over HTTP; nil for a server with none.
    func mcpLogo(_ path: String) async -> UIImage? {
        if let logo = logos[path] { return logo }
        guard let http = daemonHTTP() else { return nil }
        let reply = try? await Files(client: http.client, daemon: http.url, token: http.token).get(target: path)
        guard let reply, reply.status == 200, let logo = UIImage(data: reply.body) else { return nil }
        logos[path] = logo
        return logo
    }

    /// The server's name for people: its `server.name`, else the host its pairing reaches.
    var serverName: String {
        if let name = host?.name, !name.isEmpty { return name }
        return saved?.label ?? trying?.url.host() ?? "Server"
    }

    /// Whether the phone shows this server now. A server not shown streams no terminal and holds
    /// no view on its wheeld (`client_ls` lists the phone only on the server it shows).
    private(set) var onScreen = true

    func setOnScreen(_ shown: Bool) {
        guard shown != onScreen else { return }
        onScreen = shown
        Log.info("server \(serverName) \(shown ? "shown" : "hidden")")
        reportedView = nil
        if shown {
            reportView()
        } else {
            client?.send(.view(req: nil, window: "phone", space: nil, pane: nil, session: nil))
            voice.end()
        }
        syncAttachments()
    }

    /// Tries `json` (a pairing code's text), at `address` when the person typed one. Returns why it
    /// is not a code; otherwise connects and, on the daemon's first answer, keeps it.
    @discardableResult
    func pair(json: String, at address: URL? = nil) -> String? {
        #if DEBUG
        watchToolbarPresses()
        #endif
        var parsed: Pairing
        do { parsed = try Pairing.parse(json) } catch {
            Log.info("pairing refused: \(error.localizedDescription)")
            return error.localizedDescription
        }
        if let address { parsed = parsed.dialing(address) }
        attempt(parsed)
        return nil
    }

    /// Pairs with the tailnet node at `address` (`https://<node>.<tailnet>.ts.net`), which names this
    /// phone by its Tailscale login and needs no code; on the daemon's first answer, keeps it.
    func pair(tailnet address: URL) {
        #if DEBUG
        watchToolbarPresses()
        #endif
        guard let pairing = Pairing.tailnet(address) else { return }
        Log.info("pairing with tailnet node \(pairing.url.absoluteString)")
        attempt(pairing)
    }

    private func attempt(_ pairing: Pairing) {
        close()
        // On a refused server's screen the code may name another server, whose pages must not reach
        // it. What was typed stays until the new pairing says which server it is.
        closePages()
        certificateMismatch = false
        credentialRefused = false
        pairProblem = nil
        trying = pairing
        connection = .connecting
        open(pairing)
    }

    func unpair() {
        close()
        if let saved {
            PairingStore.remove(saved)
            UserDefaults.standard.removeObject(forKey: Self.hostKey(saved))
        }
        saved = nil
        pairing = nil
        refusedHost = false
        trying = nil
        pageDaemon.url = nil
        pageDaemon.token = nil
        pageDaemon.pairing = nil
        forget()
        Log.info("unpaired")
    }

    /// Drop everything read from the wheeld this model held, its pages included.
    private func forget() {
        host = nil
        identitySeen = nil
        spaces = []
        sessions = []
        view = SessionView()
        restorePending = true
        pendingShow = (nil, nil)
        pendingSession = nil
        pendingPane = nil
        openWhenMade = [:]
        moveWhenMade = [:]
        openOnceShown = nil
        reportedView = nil
        for terminal in Array(terminals.values) + embeds { closeStream(terminal) }
        terminals = [:]
        embeds = []
        attachedTerms = []
        terminalControllers = [:]
        terminalLooks = [:]
        shownTerm = nil
        shownPane = nil
        closePages()
        pageMarks = PageMarks()
        views = [:]
        syncBrowsers()
        syncFilesPanes()
        chats = [:]
        trays = [:]
        paneDrafts = PaneDrafts()
        islandAnswers = [:]
        perms = []
        agents = []
        pickers = [:]
        forgetListingRequests()
        menuReqs = []
        closeWaits = [:]
        earlier = [:]
        historyReqs = [:]
        consoleOutbox = [:]
        consoleReqs = [:]
        agentReqs = [:]
        unqueued = [:]
        logins = [:]
        settings = []
        settingsLoaded = false
        settingRefusals = [:]
    }

    /// Close every page this model drew. Each fetches from whatever `pageDaemon` names at the time of
    /// a request, so none may outlive its server's connection; the next layout makes them again.
    private func closePages() {
        for web in Array(webPanes.values) + Array(cardPages.values) { web.close() }
        webPanes = [:]
        cardPages = [:]
        for browser in browsers.values { browser.close() }
        browsers = [:]
        for link in Array(pluginPanes.values) + Array(viewLinks.values) { link.close() }
        pluginPanes = [:]
        viewLinks = [:]
        pluginLogged = [:]
        artifactEmbeds = nil
    }

    /// Drop the connection and keep the pairing: another model holds this server now.
    func disconnect() { close() }

    private func close() {
        stopFeeds()
        generation += 1
        client?.stop()
        client = nil
    }

    private func open(_ p: Pairing) {
        generation += 1
        addressAnswered = false
        let mine = generation
        consoleReqs = [:]
        pageDaemon.url = p.url
        pageDaemon.token = p.token
        pageDaemon.pairing = p
        keyStores(p)
        // A pairing code's token is good once: the daemon spends it and answers with this device's
        // own credential (`.paired`), which every later connection presents.
        let endpoint = DaemonEndpoint(url: p.url, token: DaemonEndpoint.token(p.token), pairingAs: trying == nil ? nil : UIDevice.current.name)
        // Each dial pins the address being dialled, which moves on when one never answers.
        let client = DaemonClient(endpoint: endpoint) { [weak self] url in
            // A code being tried pins its own certificate, not the one the host was saved with.
            PinnedWebSocket(url: url, pairing: self?.trying ?? self?.pairing ?? p) {
                Task { @MainActor in
                    if let self, self.generation == mine { self.pinFailed() }
                }
            }
        }
        client.log = { Log.ship($0) }
        client.quietLog = { Log.info($0) }
        client.onConnection = { [weak self] state in
            guard let self else { return }
            let wasConnected = connection == .connected
            // A retry of a server that stopped answering reads as unreachable until it answers.
            if case .unreachable = connection, case .connecting = state {} else { connection = state }
            if state != .connected {
                // wheeld ends a feed with its connection, and may hand the same id out again.
                stopFeeds()
                for terminal in terminals.values { terminal.attached = false }
                // A read in flight is lost with the connection; the next layout makes the stores
                // again, and each divider asks once more.
                if !historyReqs.isEmpty {
                    historyReqs = [:]
                    earlier = [:]
                }
            }
            if wasConnected, state != .connected {
                for link in pluginPanes.values { link.dropped() }
                for link in viewLinks.values { link.dropped() }
                remoteRelay.dropped()
            }
            if wasConnected != (state == .connected) { ServerList.shared.serversChanged() }
            if state != .connected {
                links.forget()
                forgetListingRequests()
                consoleReqs = [:]
                voiceClaimReq = nil
                voice.end("Voice mode ended: the connection to the Mac dropped.")
            }
            if case .connected = state {
                restarting = false
                settingListReq = nil
                settingChangeReqs = [:]
                // A code being tried may name another server: its trays wait until that is known.
                if trying == nil { for tray in trays.values { tray.connected() } }
            }
            // A refused credential is the host's answer at every address it shares, so it never moves on.
            if case .unreachable = state, trying == nil, !addressAnswered, self.client?.refusals == 0 { nextAddress() }
            // A connection that dropped gets one more try at its address before the next one.
            if wasConnected, state != .connected { addressAnswered = false }
            if case .connected = state, trying == nil { markAnswered() }
            if case .connected = state, let trying {
                self.trying = nil
                addressAnswered = true
                let (status, kept) = PairingStore.keep(trying)
                if status == errSecSuccess, let kept {
                    // Another server than the one this model held: all it read goes, before the
                    // new one's first status is drawn.
                    if let saved, !saved.isSame(as: kept) {
                        Log.info("server \(kept.key) is not \(saved.key): dropping what was read from \(saved.key)")
                        forget()
                    }
                    for tray in trays.values { tray.connected() }
                    saved = kept
                    pairing = trying
                    keyStores(trying)
                    refusedHost = false
                    Task { [client = self.client] in await client?.presentCredential() }
                    Log.info("paired with \(trying.url.absoluteString) (server \(trying.server ?? "unnamed"))")
                    onPaired?(self)
                } else {
                    Log.info("keychain refused the pairing: status \(status)")
                    pairProblem = "Could not keep the pairing in the Keychain (status \(status))."
                    close()
                }
            }
        }
        client.onConnect = { [weak self] status in
            // A pairing the Keychain refused is closed by now: nothing of its server is drawn.
            guard let self, generation == mine else { return }
            handle(status, connecting: true)
            registerPush()
            registerActivities()
            sendIslandAnswers()
            askStatusDots()
            appearances.keep(only: spaces, reset: true)
            appearanceReqs = [:]
            askAppearances()
        }
        client.onMessage = { [weak self] msg in self?.handle(msg) }
        client.onRefused = { [weak self] in
            guard let self, generation == mine else { return }
            if let trying, trying.certSha256 == nil {
                Log.info("the tailnet node refused this phone")
                // The handshake's failure carries no status, so both of the node's refusals are named.
                pairProblem = "\(trying.url.host() ?? "The node") refused this iPhone: its Tailscale login is not the node's owner or in server.tailnet.allow, or the iPhone was revoked there (`wheel remote allow` lets it back in)."
            } else if trying != nil {
                Log.info("the Mac refused the pairing code")
                pairProblem = "The pairing code was refused. Make a new one."
            } else {
                Log.info("the Mac refused this phone's credential; asking to pair again")
                credentialRefused = true
                refusedHost = saved != nil
            }
            trying = nil
            close()
        }
        self.client = client
        client.start()
    }

    /// Key the web storage by the wheeld being dialled (`WebPanes.server`). Called again whenever
    /// `trying` or `saved` changes what that is.
    private func keyStores(_ dialing: Pairing) {
        let key = WebPanes.server(trying: trying, saved: saved, dialing: dialing)
        if pageDaemon.server != key { Log.info("web storage keyed by server \(key)") }
        pageDaemon.server = key
    }

    /// Where this wheeld's embedded web pages keep cookies and site data.
    var siteStore: WKWebsiteDataStore { pageDaemon.siteStore }

    /// Keep who the wheeld says it is, and record its id with a host kept before it said one.
    private func named(_ host: HostAccess) {
        if let id = host.id, !id.isEmpty, var held = saved, held.server == nil {
            held.server = id
            if PairingStore.keep(held) == errSecSuccess {
                saved = held
                pairing?.server = id
                if let pairing { keyStores(pairing) }
                Log.info("host \(held.label) is server \(id)")
            }
        }
        if let id = host.id, !id.isEmpty, let held = saved?.server ?? pairing?.server, held != id {
            Log.info("server \(held) reports id \(id) in its status; still routed as \(held)")
        }
        if self.host != host {
            self.host = host
            if let saved {
                let last = ["id": host.id, "name": host.name, "color": host.color, "platform": host.platform].compactMapValues { $0 }
                UserDefaults.standard.set(last, forKey: Self.hostKey(saved))
            }
            Log.info("server \(host.name ?? "unnamed") id \(host.id ?? "none") colour \(host.color ?? "none") platform \(host.platform ?? "none")")
            ServerList.shared.serversChanged()
        }
    }

    /// The address being dialled answered: it is the one the host tries first from now on.
    private func markAnswered() {
        addressAnswered = true
        guard var held = saved, let url = pairing?.url, held.answered != url else { return }
        held.answered = url
        if PairingStore.keep(held) == errSecSuccess {
            saved = held
            Log.info("host \(held.label) answered at \(url.absoluteString)")
        }
    }

    /// The address being dialled never answered: the client's next retry dials the host's next one.
    private func nextAddress() {
        guard let saved, let current = pairing, let next = saved.next(after: current.url), next.url != current.url,
              let dial = next.pairing(server: saved.server) else { return }
        Log.info("host \(saved.label): \(current.url.absoluteString) did not answer; trying \(next.url.absoluteString)")
        pairing = dial
        pageDaemon.url = dial.url
        pageDaemon.token = dial.token
        pageDaemon.pairing = dial
        client?.endpoint = DaemonEndpoint(url: dial.url, token: DaemonEndpoint.token(dial.token))
    }

    private func pinFailed() {
        Log.info("certificate does not match the pinned fingerprint")
        certificateMismatch = true
        refusedHost = saved != nil
        close()
        trying = nil
    }

    private func busy(_ agent: String) -> Bool {
        if case .busy = chats[agent]?.state { true } else { false }
    }

    /// `connecting`: the first status of a new connection.
    private func handle(_ msg: ServerMsg, connecting: Bool = false) {
        // Until a code's pairing is kept, its server's broadcasts are not drawn over what this model
        // holds, which may be another server's; the first status carries the layout.
        if trying != nil { if case .paired = msg {} else { return } }
        if case let .paneReload(page, mark) = msg {
            if pageMarks.told(page, mark: mark) { reloadShown(page) }
            return
        }
        if links.received(msg) { return }
        if remoteRelay.handle(msg) { return }
        if pluginPanes.values.contains(where: { $0.handle(msg) }) { return }
        if viewLinks.values.contains(where: { $0.handle(msg) }) { return }
        if artifactEmbeds?.handle(msg) == true { return }
        if pageFeed.handle(msg) { return }
        switch msg {
        case let .status(_, _, _, _, _, perms, spaces, agents, _, _, _, host, offer, sessions, views, reloads):
            if let host { named(host) }
            var offer = offer
            #if DEBUG
            // `WHEEL_DROP_OPS=a,b` plays a wheeld older than this app: one that does not list those ops.
            if let drop = ProcessInfo.processInfo.environment["WHEEL_DROP_OPS"] {
                offer.ops.subtract(drop.split(separator: ",").map(String.init))
            }
            #endif
            if serverOffer != offer {
                Log.ship("server protocol \(offer.protocolVersion), level \(offer.compat), this app's \(ServerOffer.clientCompat); attachments \(offer.has("agent_send") ? "offered" : "hidden"); lacks \(offer.lacks.isEmpty ? "nothing" : offer.lacks.joined(separator: ", "))")
            }
            serverOffer = offer
            if offer.lacks.isEmpty, closedLacks != nil { closedLacks = nil }
            offerBrowsers()
            self.agents = agents
            // An unsolicited status means this connection missed daemon-wide events.
            self.perms = perms
            let known = Array(chats.values)
            let heldPlugins = Array(pluginPanes.values) + Array(viewLinks.values)
            self.views = views
            syncViewLinks()
            let heldFiles = Array(filesPanes.values)
            // Before the layout makes new pages, which load what is there now.
            // And each page the last connection did not bring whole: its mark was acted on when that load began.
            let cutOff = connecting ? pagesCutOff : []
            let behind = pageMarks.listed(reloads) { mirror($0)?.source }
            behind.forEach(reloadShown)
            cutOff.subtracting(behind).forEach(loadAgain)
            reportedView = nil
            // This connection's reqs start over, and the offer may now hold `plugin_ls`.
            forgetListingRequests()
            layoutArrived(spaces, sessions: sessions)
            // This connection's reqs start over: everything unanswered goes again, in order.
            consoleReqs = [:]
            flushConsole(resend: true)
            // A new connection holds no feeds: each plugin pane kept from the last one asks for its script and feeds again.
            for link in heldPlugins where pluginPanes[link.pane] === link || viewLinks[link.pane] === link { link.start() }
            // And what panes on the phone's other servers read of this one.
            remoteRelay.connectedAgain()
            // And each Files pane watches its folder and lists what it shows again.
            for files in heldFiles where filesPanes[files.pane] === files && !behind.contains(files.pane) { files.connected() }
            // wheeld's list of this phone's unsaved edits ended with the last connection.
            dirtySent = []
            linkLines = [:]
            reportDirty()
            artifactEmbeds?.connected()
            // A wheeld without `page_watch` serves each page's event stream over a connection of its own.
            if offer.has("page_watch") {
                pageDaemon.feed = pageFeed
                pageFeed.connected()
            } else {
                pageDaemon.feed = nil
                pageFeed.end()
            }
            // A fresh connection starts with its first status: attach the page that is showing, and its embeds, again.
            attachedTerms = []
            syncAttachments()
            // The attaches below replace each held transcript with the daemon's current one.
            for chat in known where chats[chat.name] === chat { attach(chat) }
        case let .paired(device, credential, server):
            guard let code = trying else { break }
            let credentialed = Pairing(url: code.url, token: credential, certSha256: code.certSha256, server: server)
            trying = credentialed
            client?.endpoint = DaemonEndpoint(url: code.url, token: DaemonEndpoint.token(credential))
            pageDaemon.token = credential
            pageDaemon.pairing = credentialed
            keyStores(credentialed)
            Log.info("device \(device) paired; holding its credential")
        case let .spaces(spaces, sessions):
            layoutArrived(spaces, sessions: sessions)
        case let .spaceFocused(space, pane):
            Log.info("show requested: space \(space) pane \(pane ?? "-")")
            if let pane { focus(space: space, pane: pane) } else { select(space: space) }
        case let .viewsChanged(space, list):
            views[space] = list
            syncViewLinks()
        case let .statusChanged(space, pane, status, spaceStatus):
            spaces = spaces.map { $0.id == space ? $0.applying(pane: pane, status: status, spaceStatus: spaceStatus) : $0 }
            Log.info("status \(space)/\(pane ?? "-"): pane=\(status.map(\.label) ?? "none") space=\(spaceStatus.map(\.label) ?? "none")")
        case let .agentStateChanged(agent, state):
            chats[agent]?.state = state
        case let .agentAttached(req, agent, state, events, config, context, now):
            if let req { agentReqs[req] = nil }
            guard let chat = chats[agent] else { return }
            chat.state = state
            chat.reset(events, daemonNow: now)
            chat.setConfig(config)
            chat.context = context
            chat.error = nil
            chat.notice = nil
            chat.title = nil
            Log.info("agent \(agent) attached, \(events.count) events")
        case let .agentConfig(agent, options):
            chats[agent]?.setConfig(options)
        case let .agentContext(agent, context):
            chats[agent]?.context = context
        case let .taskOutput(req, text, truncated):
            // A reply for a task that ended meanwhile is not kept.
            if let ask = taskOutputAsks.removeValue(forKey: req), let chat = chats[ask.agent], chat.footer?.tasks.contains(where: { $0.id == ask.task }) == true {
                chat.taskOutputs[ask.task] = (text, truncated)
            }
        case let .agentFooter(agent, footer):
            chats[agent]?.footer = footer
        case let .agentCommands(agent, commands):
            chats[agent]?.commands = Set(commands)
        case let .agentTitle(agent, title):
            chats[agent]?.title = title
        case let .panesRunning(req, running):
            if let pending = closeWaits.removeValue(forKey: req) { finishClose(pending, running: running) }
        case let .paneInfo(_, pane, kind, fields, login):
            paneInfo[pane] = fields
            logins[pane] = PaneHeaderInfo(folder: fields.first { $0.label == "Directory" }?.value, login: login)
            Log.info("pane \(pane) info (\(kind)): \(fields.count) fields")
        case let .toast(id, level, _, _):
            Log.info("toast \(id) (\(level.rawValue)) not shown: the phone has no toast surface")
        case .toastClear:
            break
        case .stopping:
            Log.ship("server is stopping; read as restarting for \(Self.restartGrace)")
            restarting = true
            Task { [weak self] in
                try? await Task.sleep(for: Self.restartGrace)
                guard let self, restarting, !isConnected else { return }
                Log.ship("server did not answer within \(Self.restartGrace) of stopping")
                restarting = false
            }
        case let .agentNotice(agent, notice):
            chats[agent]?.notice = notice
        case let .agent(agent, event):
            chats[agent]?.apply(event)
            switch event.event {
            case let .turnEnd(_, reason) where reason != "cancelled":
                if let chat = chats[agent] { voice.turnEnded(agent: agent, reply: chat.transcript.lastReply) }
            default:
                break
            }
        case let .leaseClaimed(req, key, owner):
            if req == voiceClaimReq, key == voice.leaseKey {
                voiceClaimReq = nil
                voice.claimed(owner: owner)
            }
        case let .lease(key, owner):
            voice.lease(key: key, owner: owner)
        case let .voiceSaid(agent, turn, text, done, reply):
            voice.voiceSaid(agent: agent, turn: turn, text: text, done: done, reply: reply, busy: busy(agent))
        case let .voiceGone(agent):
            Log.info("voice: the voice agent for \(agent) ended")
            voice.voiceGone(agent: agent, reply: chats[agent]?.transcript.lastReply ?? "", busy: busy(agent))
        case let .agentQueued(req, _, _), let .agentTyped(req, _):
            // A busy agent's reload is answered this way too.
            menuReqs.remove(req)
            agentReqs[req] = nil
            unqueued[req] = nil
        case let .permRequested(perm):
            // Sent again under its id when more is known about it.
            if let at = perms.firstIndex(where: { $0.id == perm.id }) { perms[at] = perm } else { perms.append(perm) }
            Log.info("permission \(perm.id) waiting: \(perm.title)")
        case let .permResolved(id, choice):
            perms.removeAll { $0.id == id }
            islandWaits.removeValue(forKey: id)?.resume()
            Log.info("permission \(id) resolved: \(choice)")
        case let .feedStart(id, pane):
            startFeed(id, pane: pane)
        case let .feedStop(id):
            stopFeed(id: id)
        case let .inspectPane(id, pane, op, arg):
            guard let browser = browsers[pane] else {
                client?.send(.renderRefused(id: id, message: RenderRefusal.notShown))
                return
            }
            Task { [weak self] in
                switch await browser.run(op, arg: arg) {
                case let .text(text): self?.client?.send(.inspected(id: id, text: text))
                case let .png(png): await self?.answerRender(id: id, data: png)
                case let .film(film): await self?.answerRender(id: id, data: film.movie, film: (film.frames, film.millis))
                case let .refused(message): self?.client?.send(.renderRefused(id: id, message: message))
                }
            }
        case let .renderPane(id, pane, full):
            guard let browser = browsers[pane] else {
                client?.send(.renderRefused(id: id, message: RenderRefusal.notShown))
                return
            }
            Task { [weak self] in
                switch await browser.shot(full: full) {
                case let .success(png): await self?.answerRender(id: id, data: png)
                case let .failure(refusal): self?.client?.send(.renderRefused(id: id, message: refusal.message))
                }
            }
        case let .usage(_, board):
            receivedUsage(board)
        case let .usageChanged(board):
            receivedUsage(board)
        case let .settings(req, space, list):
            receivedSettings(list, for: space, req: req)
            // A setting changed, here or elsewhere, so which preset is in force may have too.
            if req == nil, presetsWanted { preset(.ls) }
        case let .presets(req, list):
            if let req { presetReqs.remove(req) }
            presets = list
            Log.info("presets: \(list.map { "\($0.id)\($0.current ? "*" : "")" }.joined(separator: ", "))")
        case let .artifacts(req, list):
            if let req, let pane = artifactReqs.removeValue(forKey: req) {
                pickers[pane, default: PickerListing()].artifacts = list
                pickers[pane]?.error = nil
                Log.info("picker listing \(pane): \(list.count) artifacts")
            }
        case let .plugins(req, list):
            if let req, let pane = pluginReqs.removeValue(forKey: req) {
                pickers[pane, default: PickerListing()].plugins = list
                Log.info("picker listing \(pane): \(list.count) plugins")
            }
        case let .bookmarks(req, list):
            if let req, let pane = bookmarkReqs.removeValue(forKey: req) {
                bookmarks[pane] = list
                bookmarkFailures[pane] = nil
                Log.info("pane \(pane): \(list.count) bookmarks")
            }
        case let .ok(req):
            for files in filesPanes.values { files.rootAnswered(req: req, error: nil) }
            if let task = taskStopAsks.removeValue(forKey: req) { Log.info("task stop \(task): taken") }
            if req == voiceNameReq { voiceNameReq = nil }
            consoleAnswered(req)
            menuReqs.remove(req)
            spaceReqs.remove(req)
        case let .conversationHistory(req, agent, id, found, events):
            guard let asked = historyReqs.removeValue(forKey: req), let store = earlier[asked.pane]?.store else { break }
            if found { store.loaded(id, agent: agent, events: events) } else { store.gone(id) }
            Log.info("pane \(asked.pane) earlier \(id): \(found ? "\(events.count) events" : "not in the store")")
        case let .conversation(req, agent, id):
            if menuReqs.remove(req) != nil { Log.info("agent \(agent) resumed \(id)") }
        case let .paneView(req, pane, view, conversation):
            menuReqs.remove(req)
            Log.info("pane \(pane) view \(view?.rawValue ?? "-") conversation \(conversation ?? "-")")
        case let .started(req, pane, agent):
            menuReqs.remove(req)
            Log.info("started \(pane) agent \(agent ?? "-")")
        case let .opened(req, pane, url):
            if menuReqs.remove(req) != nil {
                Log.info("pane \(pane) opened \(url)")
                // The phone's own browser goes there; the Mac's stays where it is.
                browsers[pane]?.open(url)
            }
        case let .created(req, id, file):
            if let line = linkLines.removeValue(forKey: req), let file {
                let jump = FilesPaneModel.Jump(file: file, line: line)
                if let files = filesPanes[id] { files.jump = jump } else { pendingJumps[id] = jump }
            }
            if menuReqs.remove(req) != nil || spaceReqs.remove(req) != nil { Log.info("created \(id)") }
            startWhenMade.removeValue(forKey: req)?(id)
            if let space = moveWhenMade.removeValue(forKey: req) { moveSpace(space, toSession: id) }
            switch showWhenMade.removeValue(forKey: req) {
            case .space?: select(space: id)
            case .session?: selectSession(id)
            case .pane?:
                if let space = spaces.first(where: { $0.allPanes.contains { $0.id == id } }) { focus(space: space.id, pane: id) } else { pendingPane = id }
            case nil: break
            }
            if let open = openWhenMade.removeValue(forKey: req) {
                openOnceShown = (id, open)
                openIfShown()
            }
        case let .error(req, _, message):
            if let req, let pending = closeWaits.removeValue(forKey: req) {
                Log.info("close: wheeld did not say what runs: \(message)")
                finishClose(pending, running: [], blind: true)
            }
            if let req, let pane = bookmarkReqs.removeValue(forKey: req) {
                bookmarks[pane] = []
                bookmarkFailures[pane] = message
                Log.info("pane \(pane): bookmarks refused: \(message)")
            }
            if let req, presetReqs.remove(req) != nil {
                presetRefusal = message
                Log.info("preset refused: \(message)")
            }
            if let req { for files in filesPanes.values { files.rootAnswered(req: req, error: message) } }
            if let req, req == voiceClaimReq {
                voiceClaimReq = nil
                voice.refused(message)
            }
            if let req, req == voiceNameReq, let agent = voice.agent {
                voiceNameReq = nil
                Log.info("voice: no voice agent for \(agent): \(message)")
                voice.voiceGone(agent: agent, reply: chats[agent]?.transcript.lastReply ?? "", busy: busy(agent))
            }
            if let req { taskOutputAsks[req] = nil }
            if let req, let task = taskStopAsks.removeValue(forKey: req) {
                taskStopRefusals[task] = message
                Log.info("task stop \(task) refused: \(message)")
            }
            if let req, let pane = consoleAnswered(req) {
                Log.info("browser pane \(pane) console report refused: \(message)")
            }
            if let req, let field = settingChangeReqs.removeValue(forKey: req) {
                settingRefusals[field] = message
                Log.info("setting \(field.key) refused: \(message)")
            }
            if let req { startWhenMade[req] = nil; showWhenMade[req] = nil; openWhenMade[req] = nil; moveWhenMade[req] = nil }
            if let req, let asked = historyReqs.removeValue(forKey: req) {
                // A refusal (a harness wheeld cannot read without loading) leaves Resume usable.
                Log.info("pane \(asked.pane) earlier \(asked.id) refused: \(message)")
            }
            if let req, menuReqs.remove(req) != nil {
                menuError = message
                Log.info("pane op refused: \(message)")
            }
            if let req, spaceReqs.remove(req) != nil {
                spaceError = message
            }
            if let req, let pane = artifactReqs.removeValue(forKey: req) {
                pickers[pane, default: PickerListing()].error = message
                Log.info("picker listing \(pane): artifacts refused: \(message)")
            }
            if let req, let pane = pluginReqs.removeValue(forKey: req) {
                pickerAsked[pane] = nil
                Log.info("picker listing \(pane): plugins refused: \(message)")
            }
            if let req, let agent = agentReqs.removeValue(forKey: req) {
                chats[agent]?.error = message
                if let text = unqueued.removeValue(forKey: req), chats[agent]?.draft.isEmpty == true {
                    chats[agent]?.draft = text
                }
            }
            Log.info("daemon error: \(message)")
        case let .fsList(req, pane, path, entries, error):
            filesPanes[pane]?.listed(req: req, path: path, entries: entries, error: error)
        case let .fsChanged(pane, paths):
            filesPanes[pane]?.changed(paths)
        case let .dirRecent(req, dirs):
            guard req == recentReq else { break }
            recentReq = nil
            recentDirs = dirs
            Log.info("new space: \(dirs.count) recent directories listed")
        case let .dirRoots(req, roots):
            guard req == rootsReq else { break }
            rootsReq = nil
            folderRoots = roots
            Log.info("new space: roots \(roots)")
            for root in roots { askDirList(root) }
        case let .dirList(req, path, dirs, error):
            guard let parent = dirReqs.removeValue(forKey: req) else { break }
            folderListings[CommandPalette.listingKey(parent)] = .init(dirs: dirs, error: error)
            Log.info("new space: \(parent) -> \(path): \(dirs.count) folders\(error.map { ", error \($0)" } ?? "")")
        default:
            break
        }
    }

    /// Offer page commands to wheeld; sent with every status, since a new connection starts with
    /// no offer.
    private func offerBrowsers() {
        client?.send(.renderOffer)
        if serverOffer.has("feed_offer_phone") { client?.send(.feedOfferPhone) }
    }

    /// Whether pane `pane`'s page makes sound where it is not on screen: on home, or while another pane's page shows.
    func sounds(_ pane: String) -> Bool {
        let source = mirror(pane)?.source ?? pane
        guard browsers[source]?.sounding ?? webPanes[source]?.sounding ?? false else { return false }
        guard onScreen, !ServerList.shared.home, let shownPane else { return true }
        return (mirror(shownPane)?.source ?? shownPane) != source
    }

    /// Keeps one `PhoneBrowser` per browser pane in the layout. Each opens at the pane's home when
    /// it is made and never moves because the layout names another home; it keeps the latest for
    /// `goHome`.
    private func syncBrowsers() {
        let wanted = BrowserPanes.urls(spaces)
        for pane in browsers.keys where wanted[pane] == nil {
            endFeed(pane, why: "the pane closed or changed kind")
            browsers[pane]?.close()
            browsers[pane] = nil
            consoleOutbox[pane] = nil
            Log.info("browser pane \(pane) left the layout")
        }
        for (pane, url) in wanted {
            if let browser = browsers[pane], browser.server == pageDaemon.server {
                browser.homeIs(url)
            } else {
                browsers[pane]?.close()
                browsers[pane] = PhoneBrowser(pane: pane, home: url, daemon: pageDaemon, console: { [weak self] reset, entries in
                    self?.relayConsole(pane, reset: reset, entries: entries)
                })
            }
        }
    }

    /// Queues what pane `pane`'s page wrote behind what is unanswered, then sends it if the
    /// connection is up. A reset drops what was queued before it; past `consoleOutboxLimit` lines the
    /// oldest go, and a dropped reset passes to the report that is now first.
    private func relayConsole(_ pane: String, reset: Bool, entries: [ConsoleEntry]) {
        var queue = consoleOutbox[pane] ?? []
        if reset { queue = [] }
        queue.append(ConsoleReport(req: nil, reset: reset, entries: entries))
        var count = queue.reduce(0) { $0 + $1.entries.count }
        var dropped = 0
        while count > Self.consoleOutboxLimit {
            let over = count - Self.consoleOutboxLimit
            if queue[0].entries.count <= over, queue.count > 1 {
                let head = queue.removeFirst()
                count -= head.entries.count
                dropped += head.entries.count
                if head.reset { queue[0].reset = true }
            } else {
                queue[0].entries.removeFirst(over)
                count -= over
                dropped += over
            }
        }
        if dropped > 0 { Log.info("browser pane \(pane) console: dropped the \(dropped) oldest unanswered lines (limit \(Self.consoleOutboxLimit))") }
        consoleOutbox[pane] = queue
        flushConsole(resend: false)
    }

    /// Sends the console reports not yet sent (every one, when `resend`), in write order, when the
    /// connection is up. Reports for a pane the layout no longer shows as a browser pane go nowhere.
    private func flushConsole(resend: Bool) {
        guard let client, client.connection == .connected else { return }
        for pane in Array(consoleOutbox.keys) {
            guard browsers[pane] != nil else {
                consoleOutbox[pane] = nil
                continue
            }
            for i in consoleOutbox[pane]!.indices where resend || consoleOutbox[pane]![i].req == nil {
                let req = client.req()
                consoleOutbox[pane]![i].req = req
                consoleReqs[req] = pane
                let report = consoleOutbox[pane]![i]
                client.send(.paneConsole(req: req, pane: pane, reset: report.reset, entries: report.entries))
            }
        }
    }

    /// wheeld answered console report `req`: it leaves the outbox. Returns its pane.
    @discardableResult
    private func consoleAnswered(_ req: UInt64) -> String? {
        guard let pane = consoleReqs.removeValue(forKey: req) else { return nil }
        consoleOutbox[pane]?.removeAll { $0.req == req }
        if consoleOutbox[pane]?.isEmpty == true { consoleOutbox[pane] = nil }
        return pane
    }

    /// A press of browser pane `pane`'s `button`; a disabled one does nothing.
    func press(_ button: BrowserButton, in pane: String) {
        guard let browser = browsers[pane], browser.enabled(button) else { return }
        switch button {
        case .back: browser.goBack()
        case .forward: browser.goForward()
        case .home: browser.goHome()
        case .reload: browser.reload()
        }
    }

    /// Return in browser pane `pane`'s URL bar: what it holds goes to wheeld (`browse`).
    func submitURL(in pane: String) {
        guard let browser = browsers[pane] else { return }
        Log.info("browser pane \(pane) URL bar submitted: \(browser.urlText)")
        browse(pane, browser.urlText)
    }

    /// Ask for `pane`'s bookmarks: the files are read on every request.
    func listBookmarks(forPane pane: String) {
        guard let client, client.connection == .connected, serverOffer.has("bookmark_ls") else { return }
        let req = client.req()
        bookmarkReqs[req] = pane
        client.send(.bookmarkLs(req: req, pane: pane))
    }

    /// The agents of the agent panes `chat`'s transcript carries cards for: their requests show above its composer.
    func cardedAgents(in chat: AgentChat) -> Set<String> {
        let panes = Set(chat.transcript.rows.compactMap { row -> String? in
            if case let .card(.pane(pane)) = row.kind { pane } else { nil }
        })
        guard !panes.isEmpty else { return [] }
        return Set(spaces.flatMap(\.allPanes).compactMap { info -> String? in
            guard panes.contains(info.id), case let .agent(agent, _, _) = info.kind else { return nil }
            return agent
        })
    }

    /// The page of artifact card `id`, which wheeld serves as it serves a web pane's: opened and loaded when its card
    /// comes on screen.
    func cardPage(_ id: String, artifact: ArtifactRef, space: String?) -> WebPane? {
        let cwd = spaces.first { $0.id == space }?.dir ?? ""
        let store = WebPanes.store(server: pageDaemon.server, cwd: cwd, artifact: artifact)
        if let web = cardPages[id] {
            if web.store == store { return web }
            web.close()
        }
        guard let url = WebPanes.pageURL(pane: id) else { return nil }
        let web = WebPane(pane: id, artifact: artifact, store: store, daemon: pageDaemon)
        cardPages[id] = web
        web.load(url)
        return web
    }

    /// Artifact card `id` left the screen: its page closes.
    func cardPageHidden(_ id: String) {
        guard let web = cardPages.removeValue(forKey: id) else { return }
        web.close()
    }

    /// Keeps one `WebPane` per pane that shows a page wheeld serves, loading each new one.
    private func syncWebPanes() {
        let wanted = WebPanes.panes(spaces, server: pageDaemon.server)
        for (pane, web) in webPanes where wanted[pane]?.artifact != web.artifact || wanted[pane]?.path != web.path || wanted[pane]?.store != web.store {
            web.close()
            webPanes[pane] = nil
            Log.info("web pane \(pane) left the layout")
        }
        for (pane, shown) in wanted where webPanes[pane] == nil {
            guard let url = WebPanes.pageURL(pane: pane, path: shown.path) else { continue }
            let web = WebPane(pane: pane, artifact: shown.artifact, path: shown.path, store: shown.store, daemon: pageDaemon)
            webPanes[pane] = web
            web.load(url)
        }
    }

    /// Keeps one `PluginPaneLink` per plugin pane in the layout that runs a script. A pane that leaves, or comes to run another plugin pane,
    /// or moves to another space, closes its link; a new one asks wheeld for its script once a connection is up.
    private func syncPluginPanes() {
        var wanted: [String: (plugin: String, pane: String, space: SpaceInfo)] = [:]
        for space in spaces {
            for pane in space.allPanes {
                if let ids = pane.kind.plugin, pane.kind.pluginPage == nil { wanted[pane.id] = (ids.plugin, ids.pane, space) }
            }
        }
        for (pane, link) in pluginPanes {
            guard let want = wanted[pane], link.plugin.context["plugin"] == .string(want.plugin),
                  link.plugin.context["plugin_pane"] == .string(want.pane),
                  link.plugin.context["space"] == .string(want.space.id) else {
                // A pane no space holds any more is closed: its device-local values go with it.
                if wanted[pane] == nil, !spaces.isEmpty, case let .string(plugin)? = link.plugin.context["plugin"] {
                    pluginLocalStore.forget(server: serverId ?? "", plugin: plugin, pane: pane)
                }
                link.close()
                pluginPanes[pane] = nil
                pluginLogged[pane] = nil
                Log.info("plugin pane \(pane) left the layout")
                continue
            }
        }
        guard let client else { return }
        for (pane, want) in wanted where pluginPanes[pane] == nil {
            let context: [String: JSONValue] = [
                "pane": .string(pane), "space": .string(want.space.id),
                "cwd": want.space.dir.isEmpty ? .null : .string(want.space.dir),
                "plugin": .string(want.plugin), "plugin_pane": .string(want.pane),
            ]
            let link = PluginPaneLink(pane: pane, context: context, server: serverId ?? "", local: pluginLocalStore, send: { client.send($0) }, nextReq: { client.req() })
            link.plugin.onUpdate = { [weak self, weak link] in
                guard let self, let link else { return }
                self.logPlugin(link)
            }
            reachOtherServers(link)
            pluginPanes[pane] = link
            Log.info("plugin pane \(pane): \(want.plugin)/\(want.pane) in \(want.space.id)")
            if connection == .connected { link.start() }
        }
    }

    /// The page of one plugin view, made the first time it is shown and kept while wheeld lists the view: its script runs
    /// as a pane script does, with the view's `address` where a pane id would go.
    /// What a plugin pane or view reaches beyond this server: the phone's servers, their relays, and showing a pane.
    private func reachOtherServers(_ link: PluginPaneLink) {
        link.servers = { [weak self] in ServerList.shared.serversValue(here: self) }
        link.relay = { key in ServerList.shared.servers.first { $0.serverId == key }?.remoteRelay }
        link.reveal = { server, pane in ServerList.shared.reveal(server: server, pane: pane) }
    }

    func viewLink(for view: ViewInfo, space: String) -> PluginPaneLink? {
        if let link = viewLinks[view.address] { return link }
        guard let client else { return nil }
        let context: [String: JSONValue] = [
            "pane": .string(view.address), "space": .string(space),
            "cwd": spaces.first { $0.id == space }.flatMap { $0.dir.isEmpty ? nil : .string($0.dir) } ?? .null,
            "plugin": .string(view.plugin), "plugin_pane": .string(view.id),
        ]
        let link = PluginPaneLink(pane: view.address, context: context, server: serverId ?? "", local: pluginLocalStore, send: { client.send($0) }, nextReq: { client.req() })
        reachOtherServers(link)
        viewLinks[view.address] = link
        if connection == .connected { link.start() }
        return link
    }

    /// Closes the page of every view wheeld no longer lists.
    private func syncViewLinks() {
        let listed = Set(views.values.flatMap { $0.map(\.address) })
        for (address, link) in viewLinks where !listed.contains(address) {
            link.close()
            viewLinks[address] = nil
        }
    }

    /// Hold a `FilesPaneModel` for each Files pane in the layout, and let go of the rest.
    private func syncFilesPanes() {
        var wanted: [String: (root: String, file: String?, free: Bool)] = [:]
        for space in spaces {
            for pane in space.allPanes {
                // A mirror shows its source's files, which wheeld knows by the source's id.
                if let files = pane.kind.files { wanted[mirror(pane.id)?.source ?? pane.id] = files }
            }
        }
        for (pane, files) in filesPanes {
            if let want = wanted[pane] { files.moved(root: want.root, file: want.file, free: want.free) } else { filesPanes[pane] = nil }
        }
        for (pane, want) in wanted where filesPanes[pane] == nil {
            let files = FilesPaneModel(pane: pane, root: want.root, file: want.file, free: want.free, client: { [weak self] in
                guard let self, case .connected = self.connection else { return nil }
                return self.client
            }, files: { [weak self] in
                self?.daemonHTTP().map { Files(client: $0.client, daemon: $0.url, token: $0.token) }
            }, canSetRoot: { [weak self] in self?.serverOffer.has("fs_set_root") ?? false })
            files.jump = pendingJumps.removeValue(forKey: pane)
            files.editsChanged = { [weak self] in self?.reportDirty() }
            filesPanes[pane] = files
            Log.info("files pane \(pane): \(want.file ?? want.root)")
            files.connected()
        }
        reportDirty()
    }

    /// wheeld holds no editor text: tell it which panes hold unsaved edits, so no file link or
    /// close from anywhere drops them.
    private func reportDirty() {
        guard serverOffer.has("panes_dirty"), case .connected = connection, let client else { return }
        let edited = filesPanes.values.filter(\.edited).map(\.pane).sorted()
        guard edited != dirtySent else { return }
        client.send(.panesDirty(req: nil, panes: edited))
        dirtySent = edited
    }

    /// One `phone.log` line per change of what a plugin pane shows: which script, how many reloads, the error, the state.
    private func logPlugin(_ link: PluginPaneLink) {
        let plugin = link.plugin
        let state = plugin.stateJSON
        let line = "plugin pane \(link.pane): \(plugin.chunk), reloads \(plugin.reloads), error \(plugin.error ?? "none"), state \(state.count > 300 ? String(state.prefix(300)) + "…" : state)"
        guard pluginLogged[link.pane] != line else { return }
        pluginLogged[link.pane] = line
        Log.info(line)
    }

    private func layoutArrived(_ spaces: [SpaceInfo], sessions listed: [SessionInfo]) {
        let sessions = listed
        // The layout broadcast leaves statuses out; `status_changed` carries them. The daemon keeps no
        // focused pane, so each space keeps the one this phone had, while that pane is there.
        let held = Dictionary(uniqueKeysWithValues: self.spaces.map { ($0.id, $0) })
        // A mirror draws as its source, so its terminal, chat or page attaches to the source's.
        self.spaces = spaces.resolvingMirrors().map { space in
            var space = space.keepingStatuses(of: held[space.id])
            if let was = held[space.id] { space.focus = was.focusKept(in: space) }
            return space
        }
        let old = self.sessions
        self.sessions = sessions
        // A layout with no sessions (a server still loading) restores nothing and saves nothing.
        if restorePending, !listed.isEmpty {
            restorePending = false
            restoreView()
        } else {
            view.layoutChanged(from: old, to: sessions)
        }
        if let space = pendingShow.space, self.spaces.contains(where: { $0.id == space }) {
            let pane = pendingShow.pane
            pendingShow = (nil, nil)
            if let pane { focus(space: space, pane: pane) } else { select(space: space) }
        }
        if let pane = pendingPane, let space = self.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }) {
            pendingPane = nil
            focus(space: space.id, pane: pane)
        }
        if let session = pendingSession, sessions.contains(where: { $0.id == session }) {
            pendingSession = nil
            selectSession(session)
        }
        openIfShown()
        reportView()
        Log.info("layout: \(spaces.count) spaces, active \(active ?? "none"), panes \(activeSpace?.root.readingOrder.map(\.id) ?? []), statuses \(statusText)")
        for space in self.spaces {
            for (pane, shown) in space.mirrors.sorted(by: { $0.key < $1.key }) {
                Log.info("mirror \(pane) in \(space.id) shows \(shown.source) as \(space.allPanes.first { $0.id == pane }?.kind.name ?? "-"): \(shown.title)")
            }
        }
        Log.info("sessions: \(sessions.map { "\($0.id)=\($0.name)[\($0.spaces.joined(separator: ","))]" }.joined(separator: " ")); shown \(view.session ?? "none")")
        appearances.keep(only: self.spaces)
        askAppearances()
        syncWebPanes()
        syncBrowsers()
        syncPluginPanes()
        syncFilesPanes()
        relistPicker()
        dropGoneTerminals()
        showTerm()
        // One tray per agent pane. A new agent on the same conversation (an account switch) keeps
        // it; a pane that stops showing an agent, or shows another conversation, had its uploads
        // deleted on the Mac, so its chips go too.
        let agentPanes = AgentPanes.agents(spaces)
        let conversations = AgentPanes.conversations(spaces)
        for (pane, tray) in trays {
            if let agent = agentPanes[pane], agent == tray.agent || conversations[pane] == tray.conversation {
                tray.agent = agent
                tray.conversation = conversations[pane]
            } else {
                trays[pane] = nil
                Log.info("pane \(pane) no longer shows agent \(tray.agent); its attachments dropped")
            }
        }
        for (pane, agent) in agentPanes where trays[pane] == nil {
            let tray = AttachmentTray(pane: pane, agent: agent)
            tray.conversation = conversations[pane]
            tray.uploads = { [weak self] in self?.uploads() }
            tray.limit = { [weak self] in self?.uploadMaxBytes ?? Uploads.defaultMaxBytes }
            trays[pane] = tray
        }
        guard let client else { return }
        let agents = Set(AgentPanes.agents(spaces).values)
        paneDrafts.learn(agentPanes)
        for name in chats.keys where !agents.contains(name) {
            client.send(.agentDetach(agent: name))
            if let draft = chats[name]?.draft { paneDrafts.keep(draft, of: name) }
            chats[name] = nil
            if voice.agent == name { voice.end("Voice mode ended: its pane closed.") }
            Log.info("agent \(name) left the layout; detached")
        }
        for name in agents where chats[name] == nil {
            let chat = AgentChat(name: name)
            chat.sendUnsend = { [weak self, weak chat] turn in
                if let chat { self?.unsend(chat, turn: turn) }
            }
            chat.sendNow = { [weak self, weak chat] turn in
                if let chat { self?.sendNow(chat, turn: turn) }
            }
            chat.sendClearQueue = { [weak self, weak chat] in
                if let chat { self?.clearQueue(chat) }
            }
            chat.sendFork = { [weak self, weak chat] turns in
                if let chat { self?.fork(chat, turns: turns) }
            }
            chat.canFork = { [weak self, weak chat] in
                guard let self, let chat else { return false }
                return self.serverOffer.has("agent_fork")
                    && AgentPanes.canFork(harness: AgentPanes.harness(ofAgent: chat.name, in: self.spaces))
            }
            if let draft = paneDrafts.take(for: name), !draft.isEmpty {
                chat.draft = draft
                Log.info("agent \(name) took its pane's draft, \(draft.count) char(s)")
            }
            chats[name] = chat
            attach(chat)
        }
    }

    /// The earlier conversations agent pane `pane` draws above its transcript.
    func earlier(for pane: String) -> EarlierConversations {
        earlier[pane]?.store ?? .none
    }

    private func readEarlier(pane: String, agent: String, id: String) {
        guard let client else { return }
        let req = client.req()
        historyReqs[req] = (pane, id)
        Log.info("pane \(pane) reading earlier \(id)")
        client.send(.agentConversationHistory(req: req, agent: agent, id: id))
    }

    private func resumeEarlier(pane: String, agent: String, id: String) {
        guard let client else { return }
        let req = client.req()
        menuReqs.insert(req)
        Log.info("pane \(pane) resume \(id)")
        client.send(.agentConversationResume(req: req, agent: agent, id: id))
    }

    /// Stream an agent's conversation; `agent_attached` resets its transcript.
    private func attach(_ chat: AgentChat) {
        guard let client else { return }
        let req = client.req()
        agentReqs[req] = chat.name
        Log.info("attaching to agent \(chat.name)")
        client.send(.agentAttach(req: req, agent: chat.name))
    }

    // MARK: Agents

    /// Change one of an agent's config options, as the composer's Model menu does. The menu redraws when wheeld
    /// broadcasts the agent's new list, never from the tap, so its check is always on what the agent took.
    func setConfig(_ chat: AgentChat, _ option: ConfigOption, to value: String) {
        guard case .connected = connection, let client else {
            chat.error = "Not connected to the Mac."
            return
        }
        chat.error = nil
        let req = client.req()
        agentReqs[req] = chat.name
        Log.info("set \(chat.name) \(option.id) to \(value)")
        client.send(.agentConfigSet(req: req, agent: chat.name, config: option.id, value: value))
    }

    /// Start the agent's conversation over, as the composer's Clear chat does: `/clear`, which wheeld turns into a
    /// conversation reset.
    func clearChat(_ chat: AgentChat) {
        guard case .connected = connection, let client else {
            chat.error = "Not connected to the Mac."
            return
        }
        chat.error = nil
        let req = client.req()
        agentReqs[req] = chat.name
        Log.info("clear chat \(chat.name)")
        client.send(.agentSend(req: req, agent: chat.name, text: "/clear"))
    }

    /// Send an agent's draft, with the Mac paths of the files in `tray` after it, one per line.
    /// The draft and the tray clear once the message goes out; when it can't go out now (or a file
    /// is still on its way), nothing is sent and both stay.
    func send(_ chat: AgentChat, attachments tray: AttachmentTray? = nil) {
        let typed = chat.draft.trimmingCharacters(in: .whitespacesAndNewlines)
        let paths = tray?.paths ?? []
        if let tray, !tray.ready {
            chat.error = "A file is still uploading or failed; your message is still in the box."
            return
        }
        let expanded = PaneChipDrafts.shared.expanded(typed)
        if expanded != typed { Log.info("send to \(chat.name): pane chips expanded, \(expanded.count - typed.count) chars added") }
        let text = composerMessage(typed: expanded, paths: paths)
        guard !text.isEmpty, deliver(chat, text, attachments: paths.count, unsent: "Not connected to the Mac; your message is still in the box.") else { return }
        chat.draft = ""
        tray?.sent()
    }

    /// Send `reply` (a suggested-reply chip) as the agent's next message, leaving the draft and its files in the box.
    func send(_ chat: AgentChat, reply: String) {
        _ = deliver(chat, reply, attachments: 0, unsent: "Not connected to the Mac; the reply was not sent.")
    }

    /// Send `text` to the agent; false, with the chat's error set to `unsent`, when the Mac is not connected.
    private func deliver(_ chat: AgentChat, _ text: String, attachments: Int, unsent: String) -> Bool {
        guard case .connected = connection, let client else {
            chat.error = unsent
            return false
        }
        chat.error = nil
        voice.dismissNotice()
        chat.pinned = true
        let req = client.req()
        agentReqs[req] = chat.name
        unqueued[req] = text
        Log.info("send to \(chat.name), \(text.count) chars, \(attachments) attachments")
        client.send(.agentSend(req: req, agent: chat.name, text: text))
        return true
    }

    /// Whether the composer offers voice mode: wheeld takes the `voice` lease and `agent_voice`.
    var voiceOffered: Bool { isConnected && VoiceSession.offered(by: serverOffer.ops) }

    /// The composer's round button with an empty field: voice mode over `pane`'s agent.
    func openVoice(_ chat: AgentChat, pane: String) {
        if voice.transport == nil { voice.transport = voiceTransport }
        // Voice needs no keyboard: it closes as the composer turns to listening.
        UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
        voicePane = pane
        voice.open(agent: chat.name,
                   title: paneTitle(pane),
                   heard: Voice.shared.said?.id ?? 0,
                   streamed: VoiceSession.streams(by: serverOffer.ops),
                   key: VoiceSession.key(by: serverOffer.ops))
        Log.info("voice mode: opening for \(chat.name)")
    }

    #if DEBUG
    /// `WHEEL_VOICE_SHOT` and `WHEEL_DICTATE_SHOT`: a state of voice mode or of dictation drawn with no audio.
    func demoVoice(_ chat: AgentChat, pane: String, shot: String) {
        voicePane = pane
        if shot == "dictate" {
            Dictation.shared.demoRecording(for: pane)
            return
        }
        voice.transport = voiceTransport
        voice.demoOn(agent: chat.name, title: AgentInfo.title(of: chat.name))
        let reply = "The tests pass. I changed the parser to read the lease key first, and nothing else needed to move."
        switch shot {
        case "asking": Voice.shared.start(for: chat.name)
        case "hearing": Voice.shared.demo(phase: .hearing, owner: chat.name, level: 0.7)
        case "speaking": Voice.shared.demo(phase: .speaking, owner: chat.name, level: 0.6, caption: reply)
        case "thinking": Voice.shared.demo(phase: .thinking, owner: chat.name)
        case "muted": Voice.shared.demo(phase: .listening, owner: chat.name, muted: true)
        default: Voice.shared.demo(phase: .listening, owner: chat.name, level: 0.4)
        }
    }
    #endif

    /// The pill's orb: back to the voiced agent's pane.
    func restoreVoice() {
        if let pane = voicePane, let space = spaces.first(where: { $0.allPanes.contains { $0.id == pane } }) {
            focus(space: space.id, pane: pane)
        }
    }

    private var voiceTransport: VoiceTransport {
        VoiceTransport(
            claim: { [weak self] in
                guard let self else { return }
                guard case .connected = connection, let client else { voice.refused("Not connected to the Mac."); return }
                let req = client.req()
                voiceClaimReq = req
                client.send(.leaseClaim(req: req, key: voice.leaseKey))
            },
            release: { [weak self] in
                guard let self, let client else { return }
                client.send(.leaseRelease(req: client.req(), key: voice.leaseKey))
            },
            name: { [weak self] agent in
                guard let self, let client else { return }
                let req = client.req()
                // Only a refusal of the latest naming is news; clearing one cannot fail the person's way.
                voiceNameReq = agent == nil ? nil : req
                client.send(.agentVoice(req: req, agent: agent))
            },
            send: { [weak self] agent, text in
                guard let self, let client, let chat = chats[agent] else { return }
                chat.error = nil
                chat.pinned = true
                let req = client.req()
                agentReqs[req] = agent
                Log.info("voice: send to \(agent), \(text.count) chars")
                client.send(.agentSend(req: req, agent: agent, text: text))
            }
        )
    }

    func cancel(_ chat: AgentChat) {
        Log.info("cancel \(chat.name)")
        chat.restoreIfDropped()
        client?.send(.agentCancel(req: client?.req(), agent: chat.name))
    }

    func unsend(_ chat: AgentChat, turn: UInt64) {
        Log.info("unsend \(chat.name) turn \(turn)")
        chat.error = nil
        guard let client else { return }
        let req = client.req()
        agentReqs[req] = chat.name
        client.send(.agentUnsend(req: req, agent: chat.name, turn: turn))
    }

    func sendNow(_ chat: AgentChat, turn: UInt64) {
        Log.info("send now \(chat.name) turn \(turn)")
        chat.restoreIfDropped()
        chat.error = nil
        guard let client else { return }
        let req = client.req()
        agentReqs[req] = chat.name
        client.send(.agentSendNow(req: req, agent: chat.name, turn: turn))
    }

    /// Fork the agent's conversation through `turns` turns into a new pane beside its own.
    func fork(_ chat: AgentChat, turns: Int) {
        Log.info("fork \(chat.name) through \(turns) turn(s)")
        chat.error = nil
        guard let client else { return }
        let req = client.req()
        agentReqs[req] = chat.name
        client.send(.agentFork(req: req, agent: chat.name, turns: UInt32(turns)))
    }

    func clearQueue(_ chat: AgentChat) {
        Log.info("clear queue \(chat.name)")
        chat.error = nil
        guard let client else { return }
        let req = client.req()
        agentReqs[req] = chat.name
        client.send(.agentClearQueue(req: req, agent: chat.name))
    }

    func dismissNotice(_ chat: AgentChat) {
        client?.send(.agentNoticeDismiss(req: nil, agent: chat.name))
    }

    /// Allow or deny a waiting request; the daemon broadcasts the result to every client, and the
    /// card goes when it does.
    func answer(_ perm: PermInfo, _ choice: String) {
        Log.info("answering \(perm.id): \(choice)")
        client?.send(.permAnswer(req: client?.req(), id: perm.id, choice: choice))
    }

    // MARK: Ops. Each one asks the daemon; the layout it broadcasts back is what changes the screen.

    /// Show `pane` of `space` on this phone. Nothing is sent but the `view` report.
    func focus(space: String, pane: String) {
        Log.info("focus pane \(pane) in \(space)")
        guard let i = spaces.firstIndex(where: { $0.id == space && $0.allPanes.contains { $0.id == pane } }) else {
            pendingShow = (space, pane)
            return
        }
        if spaces[i].focus != pane { spaces[i].focus = pane }
        view.show(space: space, in: sessions)
        reportView()
        showTerm()
    }

    /// Show `space` on this phone: no other client moves.
    func select(space: String) {
        Log.info("switch to space \(space)")
        guard spaces.contains(where: { $0.id == space }) else {
            pendingShow = (space, nil)
            return
        }
        view.show(space: space, in: sessions)
        reportView()
        showTerm()
    }

    /// `.created` can arrive before the layout that holds what was made, so home waits for both.
    private func openIfShown() {
        guard let made = openOnceShown, view.space == made.id || view.session == made.id else { return }
        openOnceShown = nil
        made.open()
    }

    /// Show `session`: the space this phone last showed in it, else its first; nothing is sent but `view`.
    func selectSession(_ session: String) {
        guard sessions.contains(where: { $0.id == session }) else {
            pendingSession = session
            return
        }
        view.show(session: session, in: sessions)
        Log.info("switch to session \(session): space \(view.space ?? "none")")
        reportView()
        showTerm()
    }

    /// The view saved at the last launch for this Mac, restored once the first layout is here: the
    /// session, space and pane. A saved pane that is gone falls back to the space's first page.
    private func restoreView() {
        let kept = saved.flatMap { UserDefaults.standard.dictionary(forKey: Self.viewKey($0)) as? [String: String] } ?? [:]
        let (restored, took) = SessionView.restored(session: kept["session"], space: kept["space"], in: sessions)
        view = restored
        if let pane = kept["pane"], let i = spaces.firstIndex(where: { $0.id == restored.space }), spaces[i].allPanes.contains(where: { $0.id == pane }) {
            spaces[i].focus = pane
        }
        Log.info("restored last view session=\(kept["session"] ?? "-") space=\(kept["space"] ?? "-") pane=\(kept["pane"] ?? "-"): took \(took), showing \(view.session ?? "none")/\(view.space ?? "none")/\(activeSpace?.focus ?? "none")")
    }

    /// Save what the phone shows for this Mac: the session, space and pane. Nothing is saved until the launch's first layout has restored the last save.
    private func saveView() {
        guard let saved, !restorePending else { return }
        let shown = spaces.first { $0.id == view.space }
        var shownView: [String: String] = [:]
        shownView["session"] = view.session
        shownView["space"] = shown?.id
        shownView["pane"] = shown?.focus
        UserDefaults.standard.set(shownView, forKey: Self.viewKey(saved))
    }

    /// The name and mark each paired wheeld last reported.
    private static func hostKey(_ host: SavedHost) -> String { "serverHost \(host.key)" }

    /// Each Mac's ids are its own, so the view is saved per paired daemon.
    private static func viewKey(_ host: SavedHost) -> String { "lastView \(host.key)" }

    /// Tell the daemon what this phone shows (`client_ls` lists it); only a change is sent.
    private func reportView() {
        guard onScreen else { return }
        let space = activeSpace
        let key = "\(view.session ?? "-")/\(space?.id ?? "-")/\(space?.focus ?? "-")"
        guard key != reportedView else { return }
        reportedView = key
        saveView()
        client?.send(.view(req: nil, window: "phone", space: space?.id, pane: space?.focus, session: view.session))
    }

    /// A new space in the shown session, starting in the folder of the pane on screen; home on that wheeld when no pane is shown.
    func newSpace(open: @escaping () -> Void) {
        let dir = activeSpace.map { $0.dir(of: $0.focus) }.flatMap { $0.isEmpty ? nil : $0 }
        Log.info("new space at \(dir ?? "home")")
        let session = view.session
        let req = spaceOp(showing: .space) { .spaceCreate(req: $0, cwd: dir, focus: false, session: session) }
        if let req { openWhenMade[req] = open }
    }

    /// The folder empty pane `pane` opens in, as wheeld holds it.
    func dir(ofPane pane: String) -> String {
        spaces.lazy.map { $0.dir(of: pane) }.first { !$0.isEmpty } ?? ""
    }

    /// Set the folder of empty pane `pane`; the next layout carries it and the picker lists that folder's project.
    func setDir(ofPane pane: String, to path: String) {
        let dir = path.trimmingCharacters(in: .whitespaces)
        guard !dir.isEmpty else { return }
        Log.info("pane \(pane) folder \(dir)")
        spaceOp { .paneSetDir(req: $0, pane: pane, dir: dir) }
        pickerAsked[pane] = nil
    }

    func changeDir(ofPane pane: String, to path: String, force: Bool) {
        let dir = path.trimmingCharacters(in: .whitespaces)
        guard !dir.isEmpty else { return }
        Log.info("pane \(pane) moves to \(dir)\(force ? ", ending what it runs" : "")")
        spaceOp { .paneChangeDir(req: $0, pane: pane, dir: dir, force: force) }
        pickerAsked[pane] = nil
    }

    // MARK: Space and session ops, from home. A refusal reaches `spaceError`.

    /// The daemon's refusal of the last space or session op, shown as an alert until dismissed.
    var spaceError: String?
    private var spaceReqs: Set<UInt64> = []

    @discardableResult
    private func spaceOp(showing: ShowWhenMade? = nil, _ make: (UInt64) -> ClientMsg) -> UInt64? {
        guard let client else { return nil }
        spaceError = nil
        let req = client.req()
        spaceReqs.insert(req)
        if let showing { showWhenMade[req] = showing }
        let msg = make(req)
        Log.info("space op: \((try? msg.json()) ?? "?")")
        client.send(msg)
        return req
    }

    func renameSpace(_ space: String, to name: String) {
        spaceOp { .spaceRename(req: $0, space: space, name: name.trimmingCharacters(in: .whitespaces)) }
    }
    func closeSpace(_ space: String) { spaceOp { .spaceClose(req: $0, id: space) } }
    func renameSession(_ session: String, to name: String) {
        spaceOp { .sessionRename(req: $0, session: session, name: name.trimmingCharacters(in: .whitespaces)) }
    }
    func closeSession(_ session: String) { spaceOp { .sessionClose(req: $0, session: session) } }
    /// `index` counts the machine's other sessions.
    func reorderSession(_ session: String, to index: Int) {
        spaceOp { .sessionReorder(req: $0, session: session, index: index) }
    }
    func moveSpace(_ space: String, toSession session: String, index: Int? = nil) {
        spaceOp { .sessionMove(req: $0, space: space, session: session, index: index) }
    }
    /// An empty session named `name`, and `space` moved into it once wheeld names it.
    func moveSpace(_ space: String, toNewSession name: String) {
        let req = spaceOp { .sessionNew(req: $0, name: name.trimmingCharacters(in: .whitespaces)) }
        if let req { moveWhenMade[req] = space }
    }
    /// A new pane beside the space's shown pane, shown once it is made.
    func newPane(in space: String) {
        guard let pane = spaces.first(where: { $0.id == space })?.focus else { return }
        spaceOp(showing: .pane) { .paneSplit(req: $0, pane: pane, dir: .right, focus: false) }
    }
    /// A new session holding one tab with an empty pane, at the shown space's folder (home when none), shown once it is made.
    func newSession(named name: String, open: @escaping () -> Void) {
        let dir = activeSpace.map(\.dir).flatMap { $0.isEmpty ? nil : $0 } ?? "~"
        let req = spaceOp(showing: .session) { .sessionNew(req: $0, name: name.trimmingCharacters(in: .whitespaces), dir: dir) }
        if let req { openWhenMade[req] = open }
    }

    // MARK: New Space folders

    /// Ask for the recent directories and the browsing roots (and, from the roots' answer, each root's subfolders).
    func askFolders() {
        guard let client else { return }
        let recent = client.req()
        recentReq = recent
        client.send(.dirRecent(req: recent))
        let roots = client.req()
        rootsReq = roots
        client.send(.dirRoots(req: roots))
    }

    /// Ask the daemon for the subfolders of `path`; the answer lands in `folderListings`.
    func askDirList(_ path: String) {
        guard let client, !dirReqs.values.contains(path) else { return }
        let req = client.req()
        dirReqs[req] = path
        client.send(.dirList(req: req, path: path))
    }

    /// Forget the open requests when the sheet closes, so a late answer is ignored.
    func stopAskingFolders() {
        recentReq = nil
        rootsReq = nil
        dirReqs = [:]
    }

    // MARK: Terminals

    /// `term`'s own page came up: make its surface the first time.
    func pageAppeared(_ term: String) {
        guard terminals[term] == nil else { return }
        let surface = makeSurface(term)
        if attachedTerms.contains(term) {
            // Already streamed for another surface (a mirror's or an embed's): this one gets a stream of its own.
            Log.info("attaching to \(term) for a new surface")
            openStream(surface)
        }
    }

    private func makeSurface(_ term: String) -> PhoneTerminal {
        let terminal = PhoneTerminal(term: term, controller: terminalController(for: spaceId(ofTerm: term)), model: self)
        terminals[term] = terminal
        return terminal
    }

    /// The controller for `space`, made on first use from the look held for it (the defaults until
    /// its settings arrive, then restyled live).
    private func terminalController(for space: String?) -> TerminalController {
        let key = space ?? ""
        if let held = terminalControllers[key] { return held }
        let look = terminalLooks[key] ?? .standard
        let made = TerminalController(configuration: TerminalStyle.configuration(look), theme: TerminalStyle.theme(look))
        terminalControllers[key] = made
        return made
    }

    private func spaceId(ofTerm term: String) -> String? {
        spaces.first { space in
            space.ownedPanes.contains { if case let .terminal(t, _) = $0.kind { return t == term } else { return false } }
        }?.id
    }

    /// A space's `terminal.*` settings changed: restyle its controller in place, so the shells keep
    /// running and every surface redraws.
    private func restyleTerminals(of space: String, from list: [SettingInfo]) {
        let look = TerminalAppearance(settings: list)
        guard terminalLooks[space] != look else { return }
        terminalLooks[space] = look
        Log.info("terminal appearance for \(space): \(look.fontFamily.isEmpty ? "own font" : look.fontFamily) \(look.fontSize)pt, \(look.theme.rawValue), cursor \(look.cursor.rawValue)\(look.cursorBlink ? " blinking" : "")")
        guard let controller = terminalControllers[space] else { return }
        let a = controller.setTerminalConfiguration(TerminalStyle.configuration(look))
        let b = controller.setTheme(TerminalStyle.theme(look))
        Log.info("terminal controller for \(space) restyled (config \(a), theme \(b))")
    }

    /// The page showing `pane` came up: attach its terminal, when it is one, and detach the one
    /// the previous page showed.
    func show(pane: String?) {
        shownPane = pane
        showTerm()
    }

    private func showTerm() {
        shownTerm = ownTerm(of: shownPane)
        syncAttachments()
    }

    /// The term whose own page surface `pane` draws: a terminal pane's, never a mirror's, which draws an embed of its own.
    private func ownTerm(of pane: String?) -> String? {
        guard let pane, mirror(pane) == nil else { return nil }
        return activeSpace?.allPanes.first { $0.id == pane }.flatMap { entry -> String? in
            if case let .terminal(term, _) = entry.kind { term } else { nil }
        }
    }

    /// Every surface that draws `term`: its page's and each embed's.
    private func surfaces(of term: String) -> [PhoneTerminal] {
        guard !embeds.isEmpty else { return terminals[term].map { [$0] } ?? [] }
        return (terminals[term].map { [$0] } ?? []) + embeds.filter { $0.term == term }
    }

    /// The embed of `term` on the shown plugin page that sizes the shell: the newest one up.
    private func drivingEmbed(of term: String) -> PhoneTerminal? {
        embeds.last { $0.term == term && $0.host == shownPane }
    }

    /// Attach the terms the shown page needs (its own, or the embeds of a plugin page) and detach the rest.
    private func syncAttachments() {
        var wanted = Set<String>()
        if onScreen {
            if let shownTerm { wanted.insert(shownTerm) }
            for embed in embeds where embed.host == shownPane { wanted.insert(embed.term) }
        }
        for old in attachedTerms.subtracting(wanted) {
            client?.send(.termDetach(id: old))
            for terminal in surfaces(of: old) { closeStream(terminal) }
            Log.info("detached from \(old)")
        }
        let added = wanted.subtracting(attachedTerms)
        attachedTerms = wanted
        for term in added { attach(term) }
    }

    /// A plugin page's `Terminal{pane}`, or a mirror page of a terminal, came on screen: a surface of its own for `term`,
    /// streamed while `host` is shown.
    func embedTerminal(host: String, term: String) -> PhoneTerminal {
        PhoneTerminal(term: term, host: host, controller: terminalController(for: spaceId(ofTerm: term)), model: self)
    }

    func embedShown(_ terminal: PhoneTerminal) {
        guard !embeds.contains(where: { $0 === terminal }) else { return }
        embeds.append(terminal)
        terminal.attached = false
        terminal.size = nil
        Log.info("\(embedKind(terminal)) embed terminal \(terminal.host ?? "?") shows \(terminal.term): \(embeds.count) embed surfaces")
        if attachedTerms.contains(terminal.term) {
            // Already streamed (another embed of it): this surface gets a stream of its own.
            Log.info("attaching to \(terminal.term) for a new surface")
            openStream(terminal)
        } else {
            syncAttachments()
        }
    }

    func embedHidden(_ terminal: PhoneTerminal) {
        guard let i = embeds.firstIndex(where: { $0 === terminal }) else { return }
        embeds.remove(at: i)
        closeStream(terminal)
        Log.info("\(embedKind(terminal)) embed terminal \(terminal.host ?? "?") hid \(terminal.term): \(embeds.count) embed surfaces")
        syncAttachments()
        // The next newest embed of the term, if one is left, sizes the shell now.
        if let next = drivingEmbed(of: terminal.term) {
            next.size = nil
            settle(next)
        }
    }

    private func embedKind(_ terminal: PhoneTerminal) -> String {
        return terminal.host.flatMap { mirror($0) } == nil ? "plugin" : "mirror"
    }

    /// Artifact `name` shown inside plugin pane `host`'s page, its page asked of wheeld over this connection.
    func artifactEmbed(host: String, name: String) -> AnyView {
        let embeds = artifactEmbeds ?? ArtifactEmbeds(daemon: pageDaemon, send: { [weak self] in self?.client?.send($0) },
                                                      nextReq: { [weak self] in self?.client?.req() ?? 0 })
        artifactEmbeds = embeds
        let cwd = spaces.first { $0.allPanes.contains { $0.id == host } }?.dir(of: host) ?? ""
        return embeds.view(pane: host, name: name, cwd: cwd)
    }

    /// What mirror pane `pane` shows and is called; nil for any other pane.
    func mirror(_ pane: String) -> MirrorShown? {
        spaces.lazy.compactMap { $0.mirrors[pane] }.first
    }

    /// What pane `pane` shows, in any space; nil when it is gone.
    func kind(ofPane pane: String) -> PaneKind? {
        for space in spaces {
            if let entry = space.allPanes.first(where: { $0.id == pane }) { return entry.kind }
        }
        return nil
    }

    #if DEBUG
    /// A check drives a browser pane's controls by writing `<pane> <word> [<text>]` to `Documents/toolbar-press`:
    /// `back`, `forward`, `home` or `reload` presses that button through the call its tap makes; `type <text>` puts the
    /// URL bar in the person's hands holding `<text>`, as typing does; `submit` is Return in the bar
    /// (the field's `onSubmit` call, then the keyboard let go); `blur` lets go with no Return; `state`
    /// logs `toolbar <pane>: back=on|off/image|noimage forward=… home=… reload=… bars=shown|collapsed covered=<top>,<bottom> typing=true|false field=<what the bar holds>`.
    /// `collapse` and `show` are the swipe up on the header and the tap on the label; `scroll <dy>` is a finger's scroll of `dy` points.
    private func watchToolbarPresses() {
        guard !watchingPresses, let file = FileManager.default.urls(for: .documentDirectory, in: .userDomainMask).first?
            .appendingPathComponent("toolbar-press") else { return }
        watchingPresses = true
        Task { @MainActor [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(for: .milliseconds(250))
                guard let self, onScreen, let text = try? String(contentsOf: file, encoding: .utf8) else { continue }
                try? FileManager.default.removeItem(at: file)
                let words = text.split(separator: " ", maxSplits: 2).map(String.init)
                guard words.count >= 2, let browser = browsers[words[0]] else { continue }
                let pane = words[0]
                Log.info("toolbar \(pane): \(words[1])\(words.count > 2 ? " \(words[2])" : "")")
                switch words[1] {
                case "type" where words.count == 3:
                    browser.typing = true
                    browser.urlText = words[2]
                case "submit":
                    submitURL(in: pane)
                    browser.typing = false
                case "blur":
                    browser.typing = false
                case "collapse":
                    browser.setCollapsed(true, by: "swipe")
                case "show":
                    browser.setCollapsed(false, by: "tap")
                case "scroll" where words.count == 3:
                    browser.beginScroll()
                    browser.view.scrollView.contentOffset.y += Double(words[2]) ?? 0
                    browser.scrolled()
                case "state":
                    let images = BrowserButton.allCases.map {
                        "\($0.rawValue)=\(browser.enabled($0) ? "on" : "off")/\(UIImage(systemName: $0.symbol) == nil ? "noimage" : "image")"
                    }
                    Log.info("toolbar \(pane): \(images.joined(separator: " ")) bars=\(browser.collapsed ? "collapsed" : "shown") covered=\(Int(browser.view.obscuredContentInsets.top)),\(Int(browser.view.obscuredContentInsets.bottom)) typing=\(browser.typing) field=\(browser.urlText)")
                default:
                    if let button = BrowserButton(rawValue: words[1]) { press(button, in: pane) }
                }
            }
        }
    }

    /// The surface checks type into: the shown terminal page's, else the shown plugin page's first terminal embed.
    private var shownSurface: PhoneTerminal? {
        if let shownTerm { return terminals[shownTerm] }
        return embeds.last { $0.host == shownPane }
    }

    /// Checks type through the surface as the keyboard would: `text` as a paste, then Return.
    /// False while no attached surface is shown.
    @discardableResult
    func typeIntoShown(_ text: String) -> Bool {
        guard let terminal = shownSurface, terminal.attached else { return false }
        let pasted = terminal.view.paste(text: text), entered = terminal.view.sendKey(.enter)
        Log.info("typed into \(terminal.term)\(terminal.host.map { " in plugin pane \($0)" } ?? ""): paste \(pasted), return \(entered)")
        return true
    }

    /// Checks read what the shown page's own surface holds: `screen <pane>: <surface> <rows joined by " | ">`, where
    /// `<surface>` is `own` for the terminal page's surface and `embed` for a mirror's or plugin page's.
    func logShownScreen() {
        guard let pane = shownPane, let terminal = shownSurface else { return Log.info("screen \(shownPane ?? "none"): no surface") }
        let rows = (terminal.session.readViewportText() ?? "").split(separator: "\n").map { $0.trimmingCharacters(in: .whitespaces) }
        Log.info("screen \(pane): \(terminal.host == nil ? "own" : "embed") \(rows.filter { !$0.isEmpty }.joined(separator: " | "))")
    }

    /// Checks raise the keyboard in the shown terminal as a tap on it does.
    func focusShown() {
        guard let terminal = shownSurface else { return }
        terminal.view.requestFocus()
        Log.info("keyboard requested in \(terminal.term)")
    }
    #endif

    private func attach(_ term: String) {
        // Made here, before the attach this sends, so it takes this attach's replay.
        if term == shownTerm, terminals[term] == nil { _ = makeSurface(term) }
        Log.info("attaching to \(term)")
        for terminal in surfaces(of: term) {
            terminal.size = nil
            // A surface that drew this term before picks up where it stopped; wheeld redraws it whole when it no
            // longer holds that output.
            openStream(terminal, from: terminal.stream?.position ?? terminal.position)
            settle(terminal)
        }
    }

    /// Give `terminal` a stream of its own, replacing any it had, from `from` or, with none, from a fresh replay.
    private func openStream(_ terminal: PhoneTerminal, from: TermPosition? = nil) {
        closeStream(terminal)
        let gen = terminal.streamGen
        let term = terminal.term
        Task { [weak self, weak terminal] in
            guard let self, let client, let socket = await client.socket(at: TermStream.target(id: term, from: from)) else { return }
            guard let terminal, terminal.streamGen == gen else {
                socket.cancel(with: .normalClosure, reason: nil)
                return
            }
            terminal.stream = TermStream(socket: socket, from: from) { [weak self, weak terminal] event in
                guard let self, let terminal, terminal.streamGen == gen else { return }
                streamEvent(terminal, event)
            }
        }
    }

    /// End `terminal`'s stream; it keeps where it stopped.
    private func closeStream(_ terminal: PhoneTerminal) {
        terminal.streamGen += 1
        if let stream = terminal.stream {
            terminal.position = stream.position ?? terminal.position
            stream.close()
        }
        terminal.stream = nil
        terminal.attached = false
    }

    /// What `terminal`'s own stream said.
    private func streamEvent(_ terminal: PhoneTerminal, _ event: TermStream.Event) {
        switch event {
        case let .said(.attached(replayBytes, resumed, _, _, _)):
            // A fresh replay draws the whole screen on a reset terminal; a resumed one is what this surface missed.
            if !resumed { terminal.session.receive(Data("\u{1b}c".utf8)) }
            terminal.attached = true
            terminal.replayBeforeLayout = !resumed && !fitsPage(terminal)
            settle(terminal)
            Log.info("attached to \(terminal.term), \(resumed ? "resumed" : "replay") \(replayBytes) bytes")
        case let .output(data):
            terminal.session.receive(data)
        case let .said(.exited(code)):
            Log.info("terminal \(terminal.term) exited with \(code.map(String.init) ?? "?")")
            closeStream(terminal)
            terminal.session.receive(Data("\r\n[shell exited — close this pane and split for a new one]\r\n".utf8))
        case let .lost(why):
            Log.info("terminal \(terminal.term)'s stream was lost (\(why))")
            closeStream(terminal)
            // Dial again while the surface is still wanted; a reconnect of the whole connection opens it anyway.
            let gen = terminal.streamGen
            Task { [weak self, weak terminal] in
                try? await Task.sleep(for: .seconds(1))
                guard let self, let terminal, terminal.streamGen == gen, attachedTerms.contains(terminal.term),
                      surfaces(of: terminal.term).contains(where: { $0 === terminal }) else { return }
                openStream(terminal, from: terminal.position)
            }
        }
    }

    private func dropGoneTerminals() {
        let held = Set(spaces.flatMap { $0.allPanes.compactMap { pane -> String? in
            if case let .terminal(term, _) = pane.kind { term } else { nil }
        } })
        for term in terminals.keys where !held.contains(term) {
            if let terminal = terminals[term] { closeStream(terminal) }
            terminals[term] = nil
            if shownTerm == term { shownTerm = nil }
            Log.info("terminal \(term) left the layout")
        }
        attachedTerms.formIntersection(held)
    }

    func typed(_ terminal: PhoneTerminal, _ data: Data) {
        guard terminal.attached else { return }
        terminal.stream?.send(data)
    }

    func resized(_ terminal: PhoneTerminal, _ vp: InMemoryTerminalViewport) {
        guard vp.columns > 0, vp.rows > 0 else { return }
        terminal.reported = vp
        settle(terminal)
    }

    /// The surface's grid fills its laid-out page, give or take its padding and one cell.
    private func fitsPage(_ terminal: PhoneTerminal) -> Bool {
        guard let vp = terminal.reported, let layout = terminal.layout, vp.widthPixels > 0, vp.heightPixels > 0,
              vp.columns > 0, vp.rows > 0 else { return false }
        let slack = PhoneTerminal.paddingPoints * layout.scale
        let dw = layout.size.width * layout.scale - CGFloat(vp.widthPixels)
        let dh = layout.size.height * layout.scale - CGFloat(vp.heightPixels)
        // The surface reports no cell size on iOS (0x0), so the cell is the grid's pixels over its count.
        let cellW = CGFloat(vp.widthPixels) / CGFloat(vp.columns), cellH = CGFloat(vp.heightPixels) / CGFloat(vp.rows)
        return (0...slack + cellW).contains(dw) && (0...slack + cellH).contains(dh)
    }

    /// Send the surface's grid to the daemon once it fits the page's laid-out size, and only for
    /// the terminal the page shows. A new surface first reports a default frame before SwiftUI
    /// lays it out, which would resize the shell to a grid that is not the phone's.
    /// Called when the surface reports, when the page's layout changes and when it is attached,
    /// whichever comes last.
    func settle(_ terminal: PhoneTerminal) {
        // The shown page sizes the shell: the terminal's own page, or the newest embed of it on a plugin page.
        let drives = terminal.host == nil ? terminal.term == shownTerm : drivingEmbed(of: terminal.term) === terminal
        guard drives, terminal.attached || terminal.size == nil, let vp = terminal.reported else { return }
        let cols = Int(vp.columns), rows = Int(vp.rows)
        guard let layout = terminal.layout, vp.widthPixels > 0, vp.heightPixels > 0 else {
            Log.info("surface \(terminal.term) \(cols)x\(rows): held until the page is laid out")
            return
        }
        let fits = fitsPage(terminal)
        Log.info("surface \(terminal.term) \(cols)x\(rows) at \(vp.widthPixels)x\(vp.heightPixels)px in page \(layout.size.width)x\(layout.size.height)pt @\(layout.scale)x: \(fits ? "sent" : "held until laid out")")
        guard fits else { return }
        if let size = terminal.size, size == (cols, rows) { return }
        terminal.size = (cols, rows)
        client?.send(.termResize(req: nil, id: terminal.term, cols: cols, rows: rows))
        if terminal.attached, terminal.replayBeforeLayout {
            // The replay came while the surface still had its frame from before layout: ask again, after the resize, so
            // it draws the screen at this grid. It goes to this surface alone.
            Log.info("surface \(terminal.term) took its replay before layout: attaching again at \(cols)x\(rows)")
            terminal.replayBeforeLayout = false
            openStream(terminal)
        }
    }
    // MARK: Usage and settings

    /// What an agent pane's header and card show beyond the chat: its folder and its login, by
    /// pane id, from the last `paneInfo` reply.
    private(set) var logins: [String: PaneHeaderInfo] = [:]
    /// Ask for a pane's folder and login; with `refresh`, ask the daemon to read the usage first
    /// (it reads at most once per its interval however often this asks).
    func requestHeader(_ pane: String, refresh: Bool = false) {
        guard let client else { return }
        if refresh { client.send(.usage(req: client.req(), dueOnly: true)) }
        client.send(.paneInfo(req: client.req(), pane: pane))
    }

    /// Ask for every setting as it resolves for `space` (nil: the machine-wide view). Each setting
    /// carries this machine's value too, so one list serves the Global and the Project section.
    func askSettings(for space: String?) {
        guard let client else { return }
        let req = client.req()
        settingListReq = req
        if space != settingsSpace { settingsLoaded = false }
        Log.info("settings ls for \(space ?? "no space")")
        client.send(.settingsLs(req: req, space: space))
    }

    var offersPresets: Bool { serverOffer.has("preset") }

    /// List, save, use or remove a preset. The server answers with every preset.
    func preset(_ action: PresetAction, area: PresetArea? = nil, name: String? = nil) {
        guard let client, offersPresets else { return }
        presetsWanted = true
        let req = client.req()
        presetReqs.insert(req)
        if action != .ls {
            presetRefusal = nil
            Log.info("preset \(action.rawValue) \(area?.rawValue ?? "") \(name ?? "")")
        }
        client.send(.preset(req: req, action: action, area: area, name: name))
    }

    /// What the links in a chat reply know and do: the layout is read from this model, requests go
    /// over its client, and a click that opens a pane asks the daemon for it.
    @ObservationIgnored lazy var links: ChatLinkResolver = {
        let resolver = ChatLinkResolver()
        resolver.externalPage = { [unowned self] in externalPage($0) }
        resolver.locate = { [unowned self] agent in
            ChatLinks.place(ofAgent: agent, in: spaces).map { .init(space: $0.space, cwd: $0.cwd, pane: $0.pane) }
        }
        resolver.identity = { [unowned self] id in
            ChatLinks.identity(for: id, in: spaces)
        }
        resolver.showPane = { server, pane in
            let list = ServerList.shared
            let model = list.servers.first { $0.serverId == server } ?? self
            guard let space = model.spaces.first(where: { $0.allPanes.contains { $0.id == pane } }) else { return false }
            list.show(model)
            model.focus(space: space.id, pane: pane)
            list.leaveHome("pane chip \(pane)")
            return true
        }
        resolver.request = { [unowned self] make in
            guard let client, isConnected else { return nil }
            let req = client.req()
            client.send(make(req))
            return req
        }
        resolver.offers = { [unowned self] op in serverOffer.has(op) }
        resolver.daemonFiles = { [unowned self] in daemonHTTP().map { Files(client: $0.client, daemon: $0.url, token: $0.token) } }
        resolver.perform = { [unowned self] action, agent in performChatLink(action, agent: agent) }
        return resolver
    }()

    /// Run `command` in a new terminal pane beside `agent`'s pane; false when wheeld lacks
    /// `pane_run` or the agent's pane is not known.
    @discardableResult
    func runCommand(_ command: String, beside agent: String) -> Bool {
        guard serverOffer.has("pane_run"), let place = links.locate(agent) else {
            Log.info("run command beside \(agent): no pane or no pane_run")
            return false
        }
        menuOp(showing: .pane) { .paneRun(req: $0, pane: place.pane, command: command, focus: false) }
        return true
    }

    private func performChatLink(_ action: ChatLinkResolver.Action, agent: String) {
        Log.info("chat link from \(agent): \(action)")
        func beside(url: String? = nil, artifact: String? = nil) {
            guard let place = links.locate(agent) else { return }
            menuOp(showing: .pane) { .paneOpen(req: $0, pane: place.pane, dir: .right, url: url, artifact: artifact, focus: false) }
        }
        switch action {
        case let .focusPane(id):
            if let space = spaces.first(where: { $0.allPanes.contains { $0.id == id } }) { focus(space: space.id, pane: id) }
        case let .focusSpace(id): select(space: id)
        case let .openPage(url): beside(url: url)
        case let .openArtifact(name): beside(artifact: name)
        case let .openFile(path, line): openFileLink(path, line: line, agent: agent)
        case let .openInSystemBrowser(url):
            if let url = URL(string: url) { UIApplication.shared.open(externalPage(url) ?? url) }
        case let .runCommand(command):
            runCommand(command, beside: agent)
        case let .copyText(text):
            UIPasteboard.general.string = text
        }
    }

    /// Show the file a chat link names in the Files pane beside the chat, at `line` when it names one.
    private func openFileLink(_ path: String, line: Int?, agent: String) {
        guard let place = links.locate(agent) else { return }
        menuOp(showing: .pane) { req in
            if let line { linkLines[req] = line }
            return .paneOpenFile(req: req, pane: place.pane, path: path)
        }
    }

    /// The appearance of the chat showing `agent`, from its space's resolved `chat.*` settings.
    func appearance(forAgent agent: String) -> ChatAppearance {
        appearances.appearance(forAgent: agent, in: spaces)
    }

    /// The chat settings of the space holding `pane`.
    func appearance(forPane pane: String) -> ChatAppearance {
        guard let space = spaces.first(where: { $0.ownedPanes.contains { $0.id == pane } }) else { return .standard }
        return appearances.bySpace[space.id] ?? .standard
    }

    /// Ask for the settings of every space an appearance is not held for.
    private func askAppearances() {
        guard let client else { return }
        for space in appearances.missing(in: spaces) where !appearanceReqs.values.contains(space) {
            let req = client.req()
            appearanceReqs[req] = space
            client.send(.settingsLs(req: req, space: space))
        }
    }

    /// Ask for the settings of every space but `except`: a machine-wide write changed what each
    /// one falls back to, and a space's own write changed that space.
    private func refreshAppearances(except: String?) {
        guard let client else { return }
        for space in spaces.map(\.id) where space != except {
            let req = client.req()
            appearanceReqs[req] = space
            client.send(.settingsLs(req: req, space: space))
        }
    }

    private func storeAppearance(_ list: [SettingInfo], for space: String?) {
        if let space { restyleTerminals(of: space, from: list) }
        var held = appearances
        held.store(list, for: space)
        if held != appearances { appearances = held }
    }

    /// Ask for the settings once at connect, for `status.dots`; a later change arrives as a broadcast.
    private func askStatusDots() {
        guard let client else { return }
        let req = client.req()
        statusDotsReq = req
        client.send(.settingsLs(req: req, space: nil))
    }

    /// Every status held, `<space>=<label>` then `<pane>=<label>`, for the log.
    private var statusText: String {
        spaces.flatMap { space in
            (space.status.map { ["\(space.id)=\($0.label)"] } ?? [])
                + space.paneStatuses.sorted { $0.key < $1.key }.map { "\($0.key)=\($0.value.label)" }
        }.joined(separator: ", ")
    }

    func paneTitle(_ pane: String) -> String {
        spaces.first { $0.allPanes.contains { $0.id == pane } }.map { pageName(pane, in: $0) } ?? pane
    }

    /// The name of the pane `agent` runs in; `agent` itself when it names no agent pane.
    func askerName(_ agent: String) -> String {
        paneTitle(ChatLinks.place(ofAgent: agent, in: spaces)?.pane ?? agent)
    }

    /// The name `pane`'s page header draws, which its Pane info sheet repeats.
    func headerTitle(_ pane: String) -> String {
        switch kind(ofPane: pane) {
        case .browser? where pluginPanes[pane] == nil && webPanes[pane] == nil:
            if let name = mirror(pane)?.title ?? activeSpace?.paneNames[pane] { return name }
            let site = browsers[mirror(pane)?.source ?? pane]?.site ?? ""
            return site.isEmpty ? "Browser" : site
        default:
            return paneTitle(pane)
        }
    }

    func paneStatus(_ pane: String) -> PaneStatus? { spaces.status(ofPane: pane) }

    /// Write a setting into this machine's `wheel.toml` (`.global`) or the chosen project's.
    /// A blank value removes the key from that file, so the layer below is in force.
    func setSetting(_ field: SettingField, to text: String) {
        guard let client else { return }
        let value = text.trimmingCharacters(in: .whitespaces)
        let req = client.req()
        settingChangeReqs[req] = field
        settingRefusals[field] = nil
        let machine = field.layer == .global
        if value.isEmpty {
            Log.info("setting unset \(field.key) in \(machine ? "this machine's" : "\(settingsSpace ?? "?")'s") wheel.toml")
            client.send(.settingUnset(req: req, key: field.key, space: settingsSpace, machine: machine))
        } else {
            Log.info("setting set \(field.key) = \(value) in \(machine ? "this machine's" : "\(settingsSpace ?? "?")'s") wheel.toml")
            client.send(.settingSet(req: req, key: field.key, value: value, space: settingsSpace, machine: machine))
        }
    }

    /// A list of settings: the answer to a list or a change, or another client's change. A
    /// broadcast for a space other than the one shown may still have changed this machine's value,
    /// so the screen asks again for its own.
    private func receivedSettings(_ list: [SettingInfo], for space: String?, req: UInt64?) {
        if let schemes = list.first(where: { $0.key == "links.schemes" }) { pageDaemon.linkSchemes = schemes.value }
        if let mb = list.first(where: { $0.key == "uploads.file_limit" }).flatMap({ Int($0.value) }), host != nil, host?.uploadLimitMB != mb {
            Log.info("uploads.file_limit = \(mb) MB")
            host?.uploadLimitMB = mb
        }
        if let host {
            let (renamed, seen) = host.renamed(by: list, seen: identitySeen)
            identitySeen = seen
            if renamed != host {
                Log.info("server renamed by its settings: name \(renamed.name ?? "none") colour \(renamed.color ?? "none")")
                named(renamed)
            }
        }
        if list.contains(where: { $0.key == "interface.font.size" }) {
            let type = InterfaceType(settings: list)
            if type != interfaceType { Log.info("interface.font: \(type.family) \(type.size)") }
            interfaceType = type
        }
        if let dots = list.first(where: { $0.key == "status.dots" }) {
            let ranks = StatusRank.listed(dots.value)
            if ranks != statusDots { Log.info("status.dots = \(dots.value)") }
            statusDots = ranks
        }
        if let req, appearanceReqs.removeValue(forKey: req) != nil {
            storeAppearance(list, for: space)
            return
        }
        if req == nil {
            storeAppearance(list, for: space)
            refreshAppearances(except: space)
        }
        if let req, req == statusDotsReq {
            statusDotsReq = nil
            return
        }
        Log.info("settings for \(space ?? "no space"): \(list.map { "\($0.key)=\($0.value)(\($0.origin.rawValue))" }.joined(separator: " "))")
        if let req, settingChangeReqs.removeValue(forKey: req) != nil {
            if space == settingsSpace { showSettings(list, for: space) }
        } else if let req, req == settingListReq {
            settingListReq = nil
            showSettings(list, for: space)
        } else if req == nil {
            if space == settingsSpace, settingsLoaded { showSettings(list, for: space) } else if settingsLoaded { askSettings(for: settingsSpace) }
        }
    }

    private func showSettings(_ list: [SettingInfo], for space: String?) {
        settings = list
        settingsSpace = space
        settingsLoaded = true
    }

    // MARK: Pane menu ops. A refusal reaches `menuError`; the layout the daemon broadcasts is what moves the screen.

    /// The usage board, whose logins the model sheet's Account row offers.
    private(set) var usageBoard = UsageBoard()

    private func receivedUsage(_ board: UsageBoard) {
        usageBoard = board
        // A new reading changes the weekly figure of every login a header has asked about.
        if let client { for pane in logins.keys { client.send(.paneInfo(req: client.req(), pane: pane)) } }
    }

    /// The rows of the Account control for `chat`; empty when it has no choice to make.
    func accounts(for chat: AgentChat, harness: String) -> [AccountChoice] {
        guard serverOffer.has("pane_reload") else { return [] }
        let logins = usageBoard.agents.first { $0.id == harness }?.accounts ?? []
        return accountChoices(
            harness: harness,
            logins: logins.map { LoginFact(name: $0.name, dirs: $0.dirs, weeklyPct: $0.usage.reading?.window("weekly")?.pct) },
            profile: chat.footer?.profile,
            userHome: chat.footer?.userHome)
    }

    /// Move the agent in `pane` to the login of `row`. A switch already waiting is taken back first,
    /// since wheeld holds only one.
    func pickAccount(_ row: AccountChoice, chat: AgentChat, pane: String, harness: String) {
        if let turn = chat.transcript.queuedReload { unsend(chat, turn: turn) }
        guard !row.current, let variable = accountVariable(harness: harness) else { return }
        let target = mirror(pane)?.source ?? pane
        Log.info("account switch \(target) to \(row.name)")
        menuOp { .paneReload(req: $0, pane: target, set: [variable: row.value]) }
    }

    private func menuOp(clearsError: Bool = true, showing: ShowWhenMade? = nil, then: ((String) -> Void)? = nil, _ make: (UInt64) -> ClientMsg) {
        guard let client else { return }
        if clearsError { menuError = nil }
        let req = client.req()
        menuReqs.insert(req)
        if let showing { showWhenMade[req] = showing }
        if let then { startWhenMade[req] = then }
        let msg = make(req)
        Log.info("pane op: \((try? msg.json()) ?? "?")")
        client.send(msg)
    }

    /// What the panes list's + makes beside the shown pane.
    enum NewPane: Equatable { case agent(String), terminal, browser, empty }
    /// A new pane right of `pane`, made as `kind` and shown once it is made.
    func newPane(beside pane: String, _ kind: NewPane) {
        Log.info("new pane beside \(pane): \(kind)")
        switch kind {
        case .empty:
            split(pane, .right)
        case let .agent(agent):
            menuOp(showing: .pane, then: { [unowned self] in startPane($0, .agent, agent: agent) }) { .paneSplit(req: $0, pane: pane, dir: .right, focus: false) }
        case .terminal:
            menuOp(showing: .pane, then: { [unowned self] in startPane($0, .terminal) }) { .paneSplit(req: $0, pane: pane, dir: .right, focus: false) }
        case .browser:
            menuOp(showing: .pane, then: { [unowned self] in setKind($0, .browser) }) { .paneSplit(req: $0, pane: pane, dir: .right, focus: false) }
        }
    }
    func split(_ pane: String, _ dir: Dir?) { menuOp(showing: .pane) { .paneSplit(req: $0, pane: pane, dir: dir, focus: false) } }
    /// Send `pane_reload` for `source`: wheeld tells it and its mirrors to reload.
    func reload(_ source: String) {
        menuOp { .paneReload(req: $0, pane: source) }
    }
    /// The artifact pages held, in panes, cards and plugins' embeds, that did not arrive whole.
    private var pagesCutOff: Set<String> {
        let held = [webPanes, cardPages].flatMap { $0.filter { !$0.value.load.whole }.keys }
        return (artifactEmbeds?.cutOff ?? []).union(held)
    }
    private func loadAgain(_ page: String) {
        Log.info("reload: \(page) was cut off by the last connection's end")
        webPanes[page]?.reload()
        cardPages[page]?.reload()
        _ = artifactEmbeds?.reload(page: page)
    }
    /// Load what this phone holds for `page` again: its page, in a pane, a card or a plugin's embed, its plugin script,
    /// its file tree and file (unsaved edits kept), or the settings.
    private func reloadShown(_ page: String) {
        let settings = kind(ofPane: page)?.name == "settings"
        let web = [webPanes[page], cardPages[page]].compactMap { $0 }
        let plugins = [pluginPanes[page], viewLinks[page]].compactMap { $0 }
        let embedded = artifactEmbeds?.reload(page: page) ?? false
        guard settings || embedded || !web.isEmpty || !plugins.isEmpty || browsers[page] != nil || filesPanes[page] != nil else { return }
        Log.info("reload: \(page) shown here")
        web.forEach { $0.reload() }
        browsers[page]?.reload()
        plugins.forEach { $0.reload() }
        filesPanes[page]?.connected()
        if settings { askSettings(for: settingsSpace) }
    }
    /// Closes waiting on `panes_running`, by request.
    private var closeWaits: [UInt64: PendingClose] = [:]
    /// False when there is no connection to ask over.
    func sendPaneRunning(_ panes: [String], for pending: PendingClose) -> Bool {
        guard let client, client.connection == .connected else { return false }
        let req = client.req()
        closeWaits[req] = pending
        Log.info("close: asking what \(panes.joined(separator: " ")) runs (req \(req))")
        client.send(.paneRunning(req: req, panes: panes))
        return true
    }
    func closePane(_ pane: String) {
        // The person confirmed dropping this phone's edits (`holdsEdits`).
        let force = holdsEdits(pane)
        menuOp { .paneClose(req: $0, pane: pane, force: force) }
    }
    /// Whether closing `pane` drops unsaved edits this phone holds; a mirror's edits stay with its source.
    func holdsEdits(_ pane: String) -> Bool { mirror(pane) == nil && filesPanes[pane]?.edited == true }
    func setKind(_ pane: String, _ kind: NewPaneKind, artifact: ArtifactInfo? = nil, url: String? = nil) {
        menuOp { .paneSetKind(req: $0, pane: pane, kind: kind, artifact: artifact?.name, scope: artifact?.scope, url: url) }
    }
    /// A browser pane on whatever `text` names, as typing it into the Mac's address field does: a bare
    /// host becomes https. An empty text opens the homepage setting.
    func openBrowser(_ pane: String, _ text: String) {
        setKind(pane, .browser, url: text.isEmpty ? nil : text)
    }
    /// What the person typed into browser pane `pane`'s URL bar: wheeld reads it and this phone's
    /// own browser goes there (the `opened` reply); the Mac's browser is not asked.
    func browse(_ pane: String, _ text: String) {
        guard client?.connection == .connected else {
            menuError = "Not connected to wheeld"
            Log.info("browser pane \(pane) URL bar: not connected to wheeld")
            return
        }
        menuOp(clearsError: false) { .paneBrowserOpen(req: $0, pane: pane, text: text) }
    }
    func startPane(_ pane: String, _ kind: StartKind, agent: String? = nil) {
        menuOp { .paneStart(req: $0, pane: pane, kind: kind, message: nil, agent: agent) }
    }
    /// The fields of each pane's info as the daemon last listed them, by pane id.
    private(set) var paneInfo: [String: [InfoField]] = [:]
    /// Ask the daemon what `pane` is; the answer lands in `paneInfo`, and the last one is dropped
    /// first so the sheet shows its spinner rather than values from an earlier open.
    func requestPaneInfo(_ pane: String) {
        guard let client else { return }
        paneInfo[pane] = nil
        client.send(.paneInfo(req: client.req(), pane: pane))
    }
    func switchView(_ pane: String, to view: ConversationView) { menuOp { .paneView(req: $0, pane: pane, to: view) } }

    /// What `pane`'s picker lists: the plugin panes and artifacts of the project its folder is in.
    func pickerListing(of pane: String) -> PickerListing {
        pickers[pane] ?? PickerListing()
    }

    /// Ask for what `pane`'s picker lists again.
    func listPicker(forPane pane: String) {
        guard let client, client.connection == .connected else { return }
        pickerAsked[pane] = Date()
        listBookmarks(forPane: pane)
        let req = client.req()
        artifactReqs[req] = pane
        client.send(.artifactLs(req: req, space: nil, pane: pane))
        if serverOffer.has("plugin_ls") {
            let req = client.req()
            pluginReqs[req] = pane
            client.send(.pluginLs(req: req, space: nil, pane: pane))
        } else {
            pickers[pane]?.plugins = []
        }
        Log.info("picker listing \(pane): asked\(serverOffer.has("plugin_ls") ? "" : ", wheeld has no plugin_ls")")
    }

    /// A layout may come with new artifacts or plugins (an agent made one and showed it), so a shown
    /// space with an empty pane lists again, at most once in two seconds.
    private func relistPicker() {
        guard let space = activeSpace else { return }
        let empty = space.allPanes.filter { $0.kind == .empty }.map(\.id)
        guard !empty.isEmpty else { return }
        let wait = 2 - Date().timeIntervalSince(empty.compactMap { pickerAsked[$0] }.max() ?? .distantPast)
        guard wait > 0 else { return empty.forEach(listPicker(forPane:)) }
        pickerLater?.cancel()
        pickerLater = Task { [weak self] in
            try? await Task.sleep(for: .seconds(wait))
            if !Task.isCancelled { empty.forEach { self?.listPicker(forPane: $0) } }
        }
    }

    private func forgetListingRequests() {
        artifactReqs = [:]
        pluginReqs = [:]
        bookmarkReqs = [:]
        bookmarks = [:]
        bookmarkFailures = [:]
        pickerAsked = [:]
        pickerLater?.cancel()
    }

    /// Turns empty pane `pane` into the picked item.
    func open(_ item: PickerItem, in pane: String) {
        switch item.kind {
        case .settings: setKind(pane, .settings)
        case .terminal: setKind(pane, .terminal)
        case .browser: setKind(pane, .browser)
        case .bookmark: openBrowser(pane, item.url ?? "")
        case .agent: startPane(pane, .agent, agent: String(item.id.dropFirst("agent:".count)))
        case .plugin:
            let parts = item.id.dropFirst("plugin:".count).split(separator: "/", maxSplits: 1).map(String.init)
            guard parts.count == 2 else { return }
            menuOp { .paneSetKind(req: $0, pane: pane, kind: .plugin, plugin: PluginPaneRef(plugin: parts[0], pane: parts[1])) }
        case .artifact:
            guard let info = pickerListing(of: pane).artifacts?.first(where: { "artifact:\($0.id)" == item.id }) else { return }
            setKind(pane, .web, artifact: info)
        }
    }

    /// The other way `kind` can show its conversation: a chat for a terminal running Claude Code
    /// or Codex, the agent's own terminal for an agent pane.
    func otherView(_ kind: PaneKind) -> ConversationView? {
        kind.otherView { name in agents.contains { $0.name == name && $0.found } }
    }
}


/// One key in one `wheel.toml`: this machine's, or the chosen project's.
struct SettingField: Hashable {
    enum Layer: String { case global, project }
    let layer: Layer
    let key: String
}

/// An agent pane's folder and the login it runs under, from `paneInfo`.
struct PaneHeaderInfo: Equatable {
    var folder: String?
    var login: PaneLogin?
}
