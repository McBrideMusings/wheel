import Foundation

/// The wheeld wire protocol (proto/src/lib.rs): one JSON object per WebSocket text frame.
/// Client messages are tagged by `op`, daemon messages by `ev`.

public enum ClientMsg: Sendable, Equatable {
    case status(req: UInt64?)
    case termOpen(req: UInt64?, cwd: String?, cols: Int, rows: Int)
    /// This connection no longer shows the terminal: the size it asked for is let go. Its stream
    /// (`TermStream`) closes on its own.
    case termDetach(id: String)
    /// End a terminal from `termOpen`; the daemon refuses a pane's terminal.
    case termClose(req: UInt64?, id: String)
    case termResize(req: UInt64?, id: String, cols: Int, rows: Int)
    /// `agent` is the name an agent pane carries, or the pane's id.
    case agentAttach(req: UInt64?, agent: String)
    case agentDetach(agent: String)
    case agentSend(req: UInt64?, agent: String, text: String)
    case agentCancel(req: UInt64?, agent: String)
    /// Take back the message of `turn` while the agent has not answered it; the daemon refuses once it has.
    case agentUnsend(req: UInt64?, agent: String, turn: UInt64)
    /// Take back every message still waiting in the queue.
    case agentSendNow(req: UInt64?, agent: String, turn: UInt64)
    case agentClearQueue(req: UInt64?, agent: String)
    /// Take the lease `key` (`voice`: the one client talking to an agent); the daemon answers `leaseClaimed`.
    case leaseClaim(req: UInt64?, key: String)
    /// Give up the lease `key`.
    case leaseRelease(req: UInt64?, key: String)
    /// Name the agent voice mode talks to, or none to clear it; refused unless this connection holds `voice`.
    case agentVoice(req: UInt64?, agent: String?)
    case permAnswer(req: UInt64?, id: String, choice: String)
    /// `session` names the session the space joins (id or name); with none, wheeld picks it.
    case spaceCreate(req: UInt64?, cwd: String?, focus: Bool, session: String? = nil)
    /// Set the folder of an empty pane (an absolute path to a folder that exists); wheeld refuses a pane that is not empty.
    case paneSetDir(req: UInt64?, pane: String, dir: String)
    /// `ifEmpty`: only while the space holds one empty pane; wheeld refuses it otherwise.
    case spaceClose(req: UInt64?, id: String, ifEmpty: Bool = false)
    /// Name a space; the daemon saves the name and tells every client. An empty name is refused.
    case spaceRename(req: UInt64?, space: String, name: String)
    /// Make a session named `name` (ADR-0021); the daemon answers `created` with its id. With `dir` it starts with one
    /// space at that folder holding one empty pane, else with none.
    case sessionNew(req: UInt64?, name: String, dir: String? = nil)
    /// Name a session, by id or current name. An empty name is refused.
    case sessionRename(req: UInt64?, session: String, name: String)
    /// Close a session, by id or name: closes every space in it and every pane in those.
    case sessionClose(req: UInt64?, session: String)
    case sessionReorder(req: UInt64?, session: String, index: Int)
    /// Move `space` into `session`, to `index` among its spaces (the end when nil); nothing in it stops.
    case sessionMove(req: UInt64?, space: String, session: String, index: Int? = nil)
    /// This connection owns the Mac windows, so the daemon may send it `windowRequest`.
    case windowOffer
    /// The answer to `windowRequest` `id`: `data`, a JSON document, when it worked; `error` when not.
    case windowAnswer(id: UInt64, data: String?, error: String?)
    /// The directories spaces were made for, newest first; the daemon answers `dirRecent`.
    case dirRecent(req: UInt64?)
    /// The immediate subfolders of `path` on the daemon's machine (`~` starts at its user's home);
    /// the daemon answers `dirList`.
    case dirList(req: UInt64?, path: String)
    /// The entries of `path`, a folder under Files pane `pane`'s folder (`""` for that folder);
    /// the daemon answers `fsList` (ADR-0068).
    case fsList(req: UInt64?, pane: String, path: String)
    /// Watch Files pane `pane`'s folder: the daemon sends `fsChanged` while this connection lasts.
    case fsWatch(req: UInt64?, pane: String)
    /// Make Files pane `pane` show the folder `path` (absolute, `~`, or read against the folder it
    /// shows now, `..` being up one); the daemon answers `ok`, or `error` when the path is not a
    /// folder or the pane holds unsaved edits it knows of.
    case fsSetRoot(req: UInt64?, pane: String, path: String)
    /// A few lines of a file on the daemon's machine around `line`; the daemon answers `filePeek`.
    case filePeek(req: UInt64?, path: String, cwd: String?, line: Int?, context: Int?)
    /// A Mermaid diagram laid out in `palette` on the daemon's machine, whose fonts the layout
    /// measures with, and drawn as PNG at `scale` pixels per point; the daemon answers `diagram`.
    case diagram(req: UInt64?, source: String, palette: DiagramPalette, scale: Double)
    /// A reply's SVG picture drawn as PNG at `scale` pixels per point on the daemon's machine, for
    /// a client with no SVG decoder; the daemon answers `diagram`.
    case svgImage(req: UInt64?, svg: String, scale: Double)
    /// Split `pane` and show a page in a browser pane, or an artifact in a web pane, on its `dir`
    /// side; the daemon answers `created` with the new pane's id.
    case paneOpen(req: UInt64?, pane: String, dir: Dir, url: String?, artifact: String?, focus: Bool)
    /// A clicked file link: show `path` (read from `pane`'s folder) in the Files pane right of
    /// `pane`, reusing the one there; the daemon answers `created` with the id of the pane showing it.
    case paneOpenFile(req: UInt64?, pane: String, path: String)
    /// The Files panes holding unsaved edits on this connection, which wheeld never reuses or closes.
    case panesDirty(req: UInt64?, panes: [String])
    /// Which of `panes` would stop a running process if closed; the daemon answers `panesRunning`.
    case paneRunning(req: UInt64?, panes: [String])
    /// Start `pane` again on what it is on (ADR-0065).
    case paneReload(req: UInt64?, pane: String, set: [String: String] = [:])
    /// Move `pane` to the folder `dir`; `force` ends what it runs, after the person's yes.
    case paneChangeDir(req: UInt64?, pane: String, dir: String, force: Bool = false)
    /// Run `command` in a new terminal pane split right of `pane`; the daemon answers `created` with the new pane's id.
    case paneRun(req: UInt64?, pane: String, command: String, focus: Bool)
    /// The folders a person starts browsing for a space from (`spaces.roots`); the daemon answers `dirRoots`.
    case dirRoots(req: UInt64?)
    /// The folders `agent` ("claude", "codex" or "pi") could run with as its home, and with `path`
    /// what that one folder holds (empty asks about the agent's default); the daemon answers `agentHomes`.
    case agentHomes(req: UInt64?, agent: String, path: String?)
    /// The title-row buttons of `space` (ADR-0037); the daemon answers `titleButtons`.
    case titleButtonLs(req: UInt64?, space: String)
    /// Press title-row button `id` of `space`: the daemon runs its command in the space's directory.
    case titleButtonPress(req: UInt64?, space: String, id: String)
    /// Ask every client to show a space or a pane (`space_focused`). The daemon keeps no view of its
    /// own: a client shows what it likes and reports it with `view`.
    case focus(req: UInt64?, space: String?, pane: String?)
    /// What one of this client's windows shows. The daemon lists it in `client_ls` and never sends it
    /// to another client; with no space and no pane the window is gone.
    case view(req: UInt64?, window: String, space: String?, pane: String?, session: String? = nil)
    /// Every attached client and what each of its windows shows. Replies `clients`.
    case clientLs(req: UInt64?)
    /// Split `pane`; with no `dir` the daemon places the new pane by `panes.placement`. It answers `created`.
    case paneSplit(req: UInt64?, pane: String, dir: Dir?, focus: Bool)
    /// Swap the places of two panes in one space.
    case paneSwap(req: UInt64?, pane: String, with: String)
    /// Put `pane` in the grid, in a popped tree of its own, or in the tray; it keeps its id and process.
    case paneSetSite(req: UInt64?, pane: String, site: PaneSite)
    /// Move a pane, keeping its id and process: beside a pane in any space, to the end of a space,
    /// or into a new space.
    case paneMove(req: UInt64?, pane: String, to: PaneMoveTarget)
    case paneClose(req: UInt64?, pane: String, force: Bool = false)
    /// `artifact` names the artifact a `web` pane shows and `scope` pins which root it is under;
    /// the daemon refuses both for any other kind, and with no `scope` resolves project, then
    /// machine.
    /// `url` is the page a `browser` pane opens, refused for any other kind; with none, the daemon
    /// opens the `browser.homepage` setting as it resolves for that pane's space.
    case paneSetKind(req: UInt64?, pane: String, kind: NewPaneKind, artifact: String? = nil, scope: ArtifactScope? = nil, url: String? = nil, plugin: PluginPaneRef? = nil)
    /// Start a terminal or an agent in a pane, whatever it showed going. `message` is an agent's
    /// first message. The daemon answers once the agent is ready or has given up, and with an
    /// error when it could not start.
    case paneStart(req: UInt64?, pane: String, kind: StartKind, message: String? = nil, agent: String? = nil)
    /// Show a pane's Claude Code conversation the other way: `agent` turns a terminal running
    /// Claude Code into an agent pane on it, `terminal` an agent pane into a terminal running
    /// `claude --resume` on it. The daemon stops the other view's program first and refuses while
    /// a turn runs; with no `to` it only answers which view the pane is in.
    case paneView(req: UInt64?, pane: String, to: ConversationView? = nil)
    /// What `pane` is — a pane id or an agent pane's agent name: its kind and the fields a
    /// person copies. Replies `paneInfo`.
    case paneInfo(req: UInt64?, pane: String)
    /// Every process the space's panes started. Replies `procs`.
    case spaceProcs(req: UInt64?, space: String)
    /// Ask one of those processes to quit (SIGKILL with `force`). Replies `ok`.
    case procStop(req: UInt64?, space: String, pid: UInt32, force: Bool)
    /// Read what the person typed into a browser pane's address field. The daemon reads the
    /// text — a URL, `example.com`, a path — and replies `opened` with the page, or refuses it
    /// saying why; it moves no browser. With `on` (`mac` or `phone`) it also asks that browser to
    /// go there (`inspectPane` action `open`) and replies once it has.
    case paneBrowserOpen(req: UInt64?, pane: String, text: String, on: String? = nil)
    /// Read or set a browser pane's home, the page its Mac and phone browsers open at. With no
    /// `url` the daemon replies `paneHome` with the home. With one it sets the home (a page a pane
    /// may not open is refused), saves it with the layout, logs which client set it and moves no
    /// browser; the reply is `paneHome` with the new home.
    case paneHome(req: UInt64?, pane: String, url: String? = nil)
    /// What a browser pane's page wrote to its console. `reset` says the page just loaded, so the
    /// daemon drops what it kept for the pane before it appends `entries`.
    case paneConsole(req: UInt64?, pane: String, reset: Bool, entries: [ConsoleEntry])
    case splitRatio(req: UInt64?, split: String, ratio: Double)
    /// Change one of an agent's config options — its model, permission mode or effort level.
    /// `value` is a choice's `value`, or `true`/`false` for a boolean.
    case agentConfigSet(req: UInt64?, agent: String, config: String, value: String)
    /// Take down the notice shown over `agent`; every client sees it go.
    case agentNoticeDismiss(req: UInt64?, agent: String)
    /// The coding agents' usage: read now (`dueOnly` false), or only when the last read is older
    /// than the reading interval. Replies `usage`.
    case usage(req: UInt64?, dueOnly: Bool)
    /// How remote clients reach this daemon. Replies `remote`.
    /// Read a running background task's recent output; replies `taskOutput`.
    case taskOutput(req: UInt64?, agent: String, task: String)
    /// Stop a running background task, as the agent's own stop does; replies `ok`.
    case taskStop(req: UInt64?, agent: String, task: String)
    case remoteInfo(req: UInt64?)
    /// Make a one-time pairing token; the daemon answers `pairing`. Local clients only.
    case pairingIssue(req: UInt64?)
    /// Drop one unused pairing token; the daemon answers `ok`. Local clients only.
    case pairingCancel(req: UInt64?, token: String)
    /// The paired devices; the daemon answers `devices`. Local clients only.
    case deviceList(req: UInt64?)
    /// Forget a paired device and close its connections. Local clients only.
    case deviceRevoke(req: UInt64?, id: String)
    /// The phone's Apple push token (hex), for the notifications the daemon sends. Paired devices
    /// only; the daemon answers `ok`. Needs a server speaking protocol 8.
    case pushRegister(req: UInt64?, token: String)
    /// A Live Activity push token (hex): with no `session`, the push-to-start token wheeld starts a
    /// session's activity with; with one, that session's running activity's own token. Paired
    /// devices only; the daemon answers `ok`.
    case activityRegister(req: UInt64?, token: String, session: String?)
    /// The artifacts of `space` (the machine's only, with none), project first then machine: what a
    /// pane picker offers. Replies `artifacts`.
    case artifactLs(req: UInt64?, space: String?, pane: String? = nil)
    /// Every plugin package `space` can use; replies `plugins`.
    case pluginLs(req: UInt64?, space: String?, pane: String? = nil)
    /// The `[[bookmarks]]` `pane`'s `wheel.toml` files give it; replies `bookmarks`.
    case bookmarkLs(req: UInt64?, pane: String)
    /// The script plugin pane `pane` shows, read off disk now; replies `pluginSource`.
    case pluginSource(req: UInt64?, pane: String)
    /// Plugin pane `pane` reads `feed` with `params`; replies `feedUpdate` with the current value, then
    /// sends a `feedUpdate` on this connection for each change until `feedUnsubscribe`.
    case feedSubscribe(req: UInt64?, pane: String, feed: String, params: JSONValue)
    /// Stop the `feedUpdate`s of that subscription; replies `ok`.
    case feedUnsubscribe(req: UInt64?, pane: String, feed: String, params: JSONValue)
    /// Have the values pushed into web pane `pane`'s page sent on this connection as `pageData`, the latest first, until
    /// `pageUnwatch`; the page reads them in place of its own `.wheel/events` stream. Replies `ok`.
    case pageWatch(req: UInt64?, pane: String)
    /// Stop the `pageData` of `pane`; replies `ok`.
    case pageUnwatch(req: UInt64?, pane: String)
    /// Plugin pane `pane`'s script invokes `action` with `args`; replies `pluginAction` or `error`.
    case pluginAction(req: UInt64?, pane: String, action: String, args: JSONValue)
    /// Plugin pane `pane` shows artifact `artifact` inside its page (`WebView{artifact}`); replies `pluginEmbed` with the page id
    /// to load, or `error`.
    case pluginEmbed(req: UInt64?, pane: String, artifact: String)
    /// Plugin pane `pane` shows video stream `stream` (`VideoStream{stream}`, ADR-0053); replies `pluginStream` with the unix
    /// socket the plugin's backend serves it on, or `error`.
    case pluginStream(req: UInt64?, pane: String, stream: String)
    /// Every built-in artifact wheeld carries; replies `builtins`.
    case builtinLs(req: UInt64?)
    /// Install a built-in at machine scope; replies `builtins`.
    case builtinInstall(req: UInt64?, name: String)
    /// Write the carried version over the installed one; replies `builtins`, or `builtinEdited`
    /// with nothing changed when `onEdited` is `ask` and a person edited a file.
    case builtinUpdate(req: UInt64?, name: String, onEdited: OnEdited)
    /// Remove an installed built-in; replies `builtins`.
    case builtinRemove(req: UInt64?, name: String)
    /// Every one of wheel's own settings, resolved for `space` — the space being shown with none.
    /// Replies `settings`.
    case settingsLs(req: UInt64?, space: String?)
    /// Write one setting: into this machine's `wheel.toml` with `machine`, else into `space`'s.
    /// Replies `settings` and tells every connection; refused with the daemon's reason as `error`.
    case settingSet(req: UInt64?, key: String, value: String, space: String?, machine: Bool)
    /// Create the `wheel.toml` about to be opened for editing when it is absent: this machine's with
    /// `machine`, else `space`'s. The server makes it; the client holds no files. Replies `ok`.
    case settingsFileEnsure(req: UInt64?, space: String?, machine: Bool)
    /// The fixed brief and the person's guidance files, each with its path and text. Replies `guidance`.
    case guidanceLs(req: UInt64?, agent: String?)
    /// The path of the guidance file for every agent (`agent` nil) or one agent, made empty when
    /// absent so it can be opened for editing. Replies `guidancePath`.
    case guidancePath(req: UInt64?, agent: String?)
    /// Remove one setting from this machine's `wheel.toml` with `machine`, else from `space`'s, so
    /// the layer below is in force. Replies and tells every connection as `settingSet` does.
    case settingUnset(req: UInt64?, key: String, space: String?, machine: Bool)
    /// List, save, use or remove this machine's presets; replies `presets`. `area` and `name` are
    /// absent for `ls`.
    case preset(req: UInt64?, action: PresetAction, area: PresetArea? = nil, name: String? = nil)
    /// List the conversations the agent's program holds for its directory; replies `conversations`.
    case agentConversationLs(req: UInt64?, agent: String, limit: UInt32? = nil, before: String? = nil, beforeId: String? = nil)
    /// Put the agent in a fresh conversation; replies `conversation`, and every attached client
    /// is sent the new, empty transcript. Refused while a turn runs.
    case agentConversationNew(req: UInt64?, agent: String)
    /// Put the agent back in the past conversation `id`; replies `conversation`, and every
    /// attached client is sent its replayed transcript.
    case agentConversationResume(req: UInt64?, agent: String, id: String)
    /// Read past conversation `id` of the agent's store without loading it, to draw it above the
    /// one the agent is in; replies `conversationHistory`. Claude Code's store only.
    case agentConversationHistory(req: UInt64?, agent: String, id: String)
    /// Fork the agent's conversation through its first `turns` turns into a new agent pane beside
    /// its own. Replies `started` with the new pane and agent. Needs protocol 28; Pi cannot.
    case agentFork(req: UInt64?, agent: String, turns: UInt32)
    /// This connection draws any pane it shows as a PNG, so the daemon may send it `renderPane`.
    /// Sent once per connection, as `kind` `phone`. The picture (or a recording's movie) answering one goes over
    /// HTTP (`Renders`), never in a frame.
    case renderOffer
    /// The answer to `inspectPane` `id` for `eval` and `dom`: the text the page produced.
    case inspected(id: UInt64, text: String)
    /// The answer to `renderPane` `id` when this client cannot draw the pane. `RenderRefusal.notShown`
    /// says the client does not show it; anything else is read as a failure to draw.
    case renderRefused(id: UInt64, message: String)
    /// This connection can send a live feed of a browser pane it shows (ADR-0083).
    case feedOfferPhone
    /// Feed `id` is over: it cannot be sent, or the person stopped it.
    case feedEnded(id: UInt64, message: String)

    /// The frame's JSON text.
    public func json() throws -> String {
        try Self.text(fields())
    }

    /// The frame's text from its `fields`.
    static func text(_ o: [String: Any]) throws -> String {
        let data = try JSONSerialization.data(withJSONObject: o, options: [.sortedKeys])
        return String(decoding: data, as: UTF8.self)
    }

    /// The frame as the object `json` writes, `op` included.
    func fields() throws -> [String: Any] {
        var o: [String: Any]
        func put(_ req: UInt64?) { if let req { o["req"] = req } }
        switch self {
        case let .status(req):
            o = ["op": "status"]; put(req)
        case let .termOpen(req, cwd, cols, rows):
            o = ["op": "term_open", "cols": cols, "rows": rows]; put(req)
            if let cwd { o["cwd"] = cwd }
        case let .termDetach(id):
            o = ["op": "term_detach", "id": id]
        case let .termClose(req, id):
            o = ["op": "term_close", "id": id]; put(req)
        case let .termResize(req, id, cols, rows):
            o = ["op": "term_resize", "id": id, "cols": cols, "rows": rows]; put(req)
        case let .agentAttach(req, agent):
            o = ["op": "agent_attach", "agent": agent]; put(req)
        case let .agentDetach(agent):
            o = ["op": "agent_detach", "agent": agent]
        case let .agentSend(req, agent, text):
            o = ["op": "agent_send", "agent": agent, "text": text]; put(req)
        case let .agentCancel(req, agent):
            o = ["op": "agent_cancel", "agent": agent]; put(req)
        case let .agentUnsend(req, agent, turn):
            o = ["op": "agent_unsend", "agent": agent, "turn": turn]; put(req)
        case let .agentSendNow(req, agent, turn):
            o = ["op": "agent_send_now", "agent": agent, "turn": turn]; put(req)
        case let .leaseClaim(req, key):
            o = ["op": "lease_claim", "key": key]; put(req)
        case let .leaseRelease(req, key):
            o = ["op": "lease_release", "key": key]; put(req)
        case let .agentVoice(req, agent):
            o = ["op": "agent_voice"]; put(req)
            if let agent { o["agent"] = agent }
        case let .agentClearQueue(req, agent):
            o = ["op": "agent_clear_queue", "agent": agent]; put(req)
        case let .permAnswer(req, id, choice):
            o = ["op": "perm_answer", "id": id, "choice": choice]; put(req)
        case let .spaceCreate(req, cwd, focus, session):
            o = ["op": "space_create"]; put(req)
            if let cwd { o["cwd"] = cwd }
            if focus { o["focus"] = true }
            if let session { o["session"] = session }
        case let .paneSetDir(req, pane, dir):
            o = ["op": "pane_set_dir", "pane": pane, "dir": dir]; put(req)
        case let .dirRecent(req):
            o = ["op": "dir_recent"]; put(req)
        case let .dirList(req, path):
            o = ["op": "dir_list", "path": path]; put(req)
        case let .fsList(req, pane, path):
            o = ["op": "fs_list", "pane": pane, "path": path]; put(req)
        case let .fsWatch(req, pane):
            o = ["op": "fs_watch", "pane": pane]; put(req)
        case let .fsSetRoot(req, pane, path):
            o = ["op": "fs_set_root", "pane": pane, "path": path]; put(req)
        case let .filePeek(req, path, cwd, line, context):
            o = ["op": "file_peek", "path": path]; put(req)
            if let cwd { o["cwd"] = cwd }
            if let line { o["line"] = line }
            if let context { o["context"] = context }
        case let .diagram(req, source, palette, scale):
            o = ["op": "diagram", "source": source, "palette": palette.json, "scale": scale]; put(req)
        case let .svgImage(req, svg, scale):
            o = ["op": "svg_image", "svg": svg, "scale": scale]; put(req)
        case let .paneOpen(req, pane, dir, url, artifact, focus):
            o = ["op": "pane_open", "pane": pane, "dir": dir.rawValue]; put(req)
            if let url { o["url"] = url }
            if let artifact { o["artifact"] = artifact }
            if focus { o["focus"] = true }
        case let .paneOpenFile(req, pane, path):
            o = ["op": "pane_open", "pane": pane, "dir": Dir.right.rawValue, "files": ["file": path], "reuse": true]; put(req)
        case let .panesDirty(req, panes):
            o = ["op": "panes_dirty", "panes": panes]; put(req)
        case let .paneChangeDir(req, pane, dir, force):
            o = ["op": "pane_change_dir", "pane": pane, "dir": dir]; put(req)
            if force { o["force"] = true }
        case let .paneReload(req, pane, set):
            o = ["op": "pane_reload", "pane": pane]; put(req)
            if !set.isEmpty { o["set"] = set }
        case let .paneRunning(req, panes):
            o = ["op": "pane_running", "panes": panes]; put(req)
        case let .paneRun(req, pane, command, focus):
            o = ["op": "pane_run", "pane": pane, "command": command]; put(req)
            if focus { o["focus"] = true }
        case let .dirRoots(req):
            o = ["op": "dir_roots"]; put(req)
        case let .agentHomes(req, agent, path):
            o = ["op": "agent_homes", "agent": agent]; put(req)
            if let path { o["path"] = path }
        case let .titleButtonLs(req, space):
            o = ["op": "title_button_ls", "space": space]; put(req)
        case let .titleButtonPress(req, space, id):
            o = ["op": "title_button_press", "space": space, "id": id]; put(req)
        case let .spaceClose(req, id, ifEmpty):
            o = ["op": "space_close", "id": id]; put(req)
            if ifEmpty { o["if_empty"] = true }
        case let .view(req, window, space, pane, session):
            o = ["op": "view", "window": window]; put(req)
            if let session { o["session"] = session }
            if let space { o["space"] = space }
            if let pane { o["pane"] = pane }
        case let .clientLs(req):
            o = ["op": "client_ls"]; put(req)
        case let .focus(req, space, pane):
            o = ["op": "focus"]; put(req)
            if let space { o["space"] = space }
            if let pane { o["pane"] = pane }
        case let .paneSplit(req, pane, dir, focus):
            o = ["op": "pane_split", "pane": pane]; put(req)
            if let dir { o["dir"] = dir.rawValue }
            if focus { o["focus"] = true }
        case let .paneSwap(req, pane, with):
            o = ["op": "pane_swap", "pane": pane, "with": with]; put(req)
        case let .paneSetSite(req, pane, site):
            o = ["op": "pane_set_site", "pane": pane, "site": site.rawValue]; put(req)
        case let .paneMove(req, pane, to):
            o = ["op": "pane_move", "pane": pane, "to": to.object]; put(req)
        case let .paneClose(req, pane, force):
            o = ["op": "pane_close", "pane": pane]; put(req)
            if force { o["force"] = true }
        case let .paneSetKind(req, pane, kind, artifact, scope, url, plugin):
            o = ["op": "pane_set_kind", "pane": pane, "kind": kind.rawValue]; put(req)
            if let artifact { o["artifact"] = artifact }
            if let scope { o["scope"] = scope.rawValue }
            if let url { o["url"] = url }
            if let plugin { o["plugin"] = ["plugin": plugin.plugin, "pane": plugin.pane] }
        case let .paneInfo(req, pane):
            o = ["op": "pane_info", "pane": pane]; put(req)
        case let .spaceProcs(req, space):
            o = ["op": "space_procs", "space": space]; put(req)
        case let .procStop(req, space, pid, force):
            o = ["op": "proc_stop", "space": space, "pid": pid]; put(req)
            if force { o["force"] = true }
        case let .paneView(req, pane, to):
            o = ["op": "pane_view", "pane": pane]; put(req)
            if let to { o["to"] = to.rawValue }
        case let .paneStart(req, pane, kind, message, agent):
            o = ["op": "pane_start", "pane": pane, "kind": kind.rawValue]; put(req)
            if let message { o["message"] = message }
            if let agent { o["agent"] = agent }
        case let .paneBrowserOpen(req, pane, text, on):
            o = ["op": "pane_browser_open", "pane": pane, "text": text]; put(req)
            if let on { o["on"] = on }
        case let .paneHome(req, pane, url):
            o = ["op": "pane_home", "pane": pane]; put(req)
            if let url { o["url"] = url }
        case let .paneConsole(req, pane, reset, entries):
            o = ["op": "pane_console", "pane": pane, "reset": reset, "entries": entries.map(\.json)]; put(req)
        case let .splitRatio(req, split, ratio):
            o = ["op": "split_ratio", "split": split, "ratio": ratio]; put(req)
        case let .agentConfigSet(req, agent, config, value):
            o = ["op": "agent_config_set", "agent": agent, "config": config, "value": value]; put(req)
        case let .agentNoticeDismiss(req, agent):
            o = ["op": "agent_notice_dismiss", "agent": agent]; put(req)
        case let .usage(req, dueOnly):
            o = ["op": "usage"]; put(req)
            if dueOnly { o["due_only"] = true }
        case let .taskOutput(req, agent, task):
            o = ["op": "task_output", "agent": agent, "task": task]; put(req)
        case let .taskStop(req, agent, task):
            o = ["op": "task_stop", "agent": agent, "task": task]; put(req)
        case let .remoteInfo(req):
            o = ["op": "remote_info"]; put(req)
        case let .pairingIssue(req):
            o = ["op": "pairing_issue"]; put(req)
        case let .pairingCancel(req, token):
            o = ["op": "pairing_cancel", "token": token]; put(req)
        case let .deviceList(req):
            o = ["op": "device_list"]; put(req)
        case let .deviceRevoke(req, id):
            o = ["op": "device_revoke", "id": id]; put(req)
        case let .pushRegister(req, token):
            o = ["op": "push_register", "token": token]; put(req)
        case let .activityRegister(req, token, session):
            o = ["op": "activity_register", "token": token]; put(req)
            if let session { o["session"] = session }
        case let .artifactLs(req, space, pane):
            o = ["op": "artifact_ls"]; put(req)
            if let space { o["space"] = space }
            if let pane { o["pane"] = pane }
        case let .pluginLs(req, space, pane):
            o = ["op": "plugin_ls"]; put(req)
            if let space { o["space"] = space }
            if let pane { o["pane"] = pane }
        case let .bookmarkLs(req, pane):
            o = ["op": "bookmark_ls", "pane": pane]; put(req)
        case let .pluginSource(req, pane):
            o = ["op": "plugin_source", "pane": pane]; put(req)
        case let .feedSubscribe(req, pane, feed, params):
            o = ["op": "feed_subscribe", "pane": pane, "feed": feed, "params": params.foundation]; put(req)
        case let .pageWatch(req, pane):
            o = ["op": "page_watch", "pane": pane]; put(req)
        case let .pageUnwatch(req, pane):
            o = ["op": "page_unwatch", "pane": pane]; put(req)
        case let .feedUnsubscribe(req, pane, feed, params):
            o = ["op": "feed_unsubscribe", "pane": pane, "feed": feed, "params": params.foundation]; put(req)
        case let .pluginAction(req, pane, action, args):
            o = ["op": "plugin_action", "pane": pane, "action": action, "args": args.foundation]; put(req)
        case let .pluginEmbed(req, pane, artifact):
            o = ["op": "plugin_embed", "pane": pane, "artifact": artifact]; put(req)
        case let .pluginStream(req, pane, stream):
            o = ["op": "plugin_stream", "pane": pane, "stream": stream]; put(req)
        case let .builtinLs(req):
            o = ["op": "builtin_ls"]; put(req)
        case let .builtinInstall(req, name):
            o = ["op": "builtin_install", "name": name]; put(req)
        case let .builtinUpdate(req, name, onEdited):
            o = ["op": "builtin_update", "name": name, "on_edited": onEdited.rawValue]; put(req)
        case let .builtinRemove(req, name):
            o = ["op": "builtin_remove", "name": name]; put(req)
        case let .settingsLs(req, space):
            o = ["op": "settings_ls"]; put(req)
            if let space { o["space"] = space }
        case let .settingSet(req, key, value, space, machine):
            o = ["op": "setting_set", "key": key, "value": value]; put(req)
            if let space { o["space"] = space }
            if machine { o["machine"] = true }
        case let .settingsFileEnsure(req, space, machine):
            o = ["op": "settings_file_ensure"]; put(req)
            if let space { o["space"] = space }
            if machine { o["machine"] = true }
        case let .guidanceLs(req, agent):
            o = ["op": "guidance_ls"]; put(req)
            if let agent { o["agent"] = agent }
        case let .guidancePath(req, agent):
            o = ["op": "guidance_path"]; put(req)
            if let agent { o["agent"] = agent }
        case let .settingUnset(req, key, space, machine):
            o = ["op": "setting_unset", "key": key]; put(req)
            if let space { o["space"] = space }
            if machine { o["machine"] = true }
        case let .preset(req, action, area, name):
            o = ["op": "preset", "action": action.rawValue]; put(req)
            if let area { o["area"] = area.rawValue }
            if let name { o["name"] = name }
        case let .agentConversationLs(req, agent, limit, before, beforeId):
            o = ["op": "agent_conversation_ls", "agent": agent]; put(req)
            if let limit { o["limit"] = limit }
            if let before { o["before"] = before }
            if let beforeId { o["before_id"] = beforeId }
        case let .agentConversationNew(req, agent):
            o = ["op": "agent_conversation_new", "agent": agent]; put(req)
        case let .agentConversationResume(req, agent, id):
            o = ["op": "agent_conversation_resume", "agent": agent, "id": id]; put(req)
        case let .agentConversationHistory(req, agent, id):
            o = ["op": "agent_conversation_history", "agent": agent, "id": id]; put(req)
        case let .agentFork(req, agent, turns):
            o = ["op": "agent_fork", "agent": agent, "turns": turns]; put(req)
        case let .spaceRename(req, space, name):
            o = ["op": "space_rename", "space": space, "name": name]; put(req)
        case let .sessionNew(req, name, dir):
            o = ["op": "session_new", "name": name]; put(req)
            if let dir { o["dir"] = dir }
        case let .sessionRename(req, session, name):
            o = ["op": "session_rename", "session": session, "name": name]; put(req)
        case let .sessionClose(req, session):
            o = ["op": "session_close", "session": session]; put(req)
        case let .sessionReorder(req, session, index):
            o = ["op": "session_reorder", "session": session, "index": index]; put(req)
        case let .sessionMove(req, space, session, index):
            o = ["op": "session_move", "space": space, "session": session]
            if let index { o["index"] = index }
            put(req)
        case .windowOffer:
            o = ["op": "window_offer"]
        case let .windowAnswer(id, data, error):
            o = ["op": "window_answer", "id": id]
            if let data, let value = try? JSONSerialization.jsonObject(with: Data(data.utf8), options: [.fragmentsAllowed]) { o["data"] = value }
            if let error { o["error"] = error }
        case .renderOffer:
            // This package's only render offer comes from the iPhone app.
            o = ["op": "render_offer", "kind": "phone"]
        case let .inspected(id, text):
            o = ["op": "inspected", "id": id, "text": text]
        case let .renderRefused(id, message):
            o = ["op": "render_refused", "id": id, "message": message]
        case .feedOfferPhone:
            o = ["op": "feed_offer_phone"]
        case let .feedEnded(id, message):
            o = ["op": "feed_ended", "id": id, "message": message]
        }
        return o
    }
}

public struct TermInfo: Codable, Sendable, Equatable {
    public let id: String
    public let pid: UInt32?
    public let cwd: String
    public let cols: Int
    public let rows: Int
    public let alive: Bool

    private enum CodingKeys: String, CodingKey {
        case id, pid, cwd, cols, rows, alive
    }
}

public enum AgentState: Sendable, Equatable {
    case starting, ready, switching
    case busy(queued: Int)
    case failed(message: String)
    case gaveUp(tries: Int, message: String)
    case unknown(String)

    public var label: String {
        switch self {
        case .starting: "Starting"
        case .ready: "Ready"
        case .switching: "Switching to the terminal"
        case let .busy(queued): queued > 0 ? "Working · \(queued) queued" : "Working"
        case let .failed(message): "Stopped: \(message)"
        case let .gaveUp(tries, message): "Gave up after \(tries) tries: \(message)"
        case let .unknown(phase): phase
        }
    }
}

extension AgentState: Decodable {
    private enum K: String, CodingKey { case phase, queued, message, tries }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .phase) {
        case "starting": self = .starting
        case "ready": self = .ready
        case "switching": self = .switching
        case "busy": self = .busy(queued: try c.decodeIfPresent(Int.self, forKey: .queued) ?? 0)
        case "failed": self = .failed(message: try c.decodeIfPresent(String.self, forKey: .message) ?? "")
        case "gave_up":
            self = .gaveUp(tries: try c.decodeIfPresent(Int.self, forKey: .tries) ?? 0,
                           message: try c.decodeIfPresent(String.self, forKey: .message) ?? "")
        case let other: self = .unknown(other)
        }
    }
}

public struct PermOption: Codable, Sendable, Equatable {
    public let id: String
    public let name: String
    public let kind: String
    /// For an option that answers a question: what choosing it means, one line.
    public let description: String?
}

/// One line a browser pane's page wrote to its console, or an error it raised.
public struct ConsoleEntry: Sendable, Equatable {
    /// Unix milliseconds, stamped by the page.
    public let time: UInt64
    public let level: String
    public let text: String
    public let url: String?
    public let line: UInt32?

    public init(time: UInt64, level: String, text: String, url: String? = nil, line: UInt32? = nil) {
        self.time = time; self.level = level; self.text = text; self.url = url; self.line = line
    }

    var json: [String: Any] {
        var o: [String: Any] = ["time": time, "level": level, "text": text]
        if let url { o["url"] = url }
        if let line { o["line"] = line }
        return o
    }
}

public struct PermInfo: Codable, Sendable, Equatable, Identifiable {
    public let id: String
    public let agent: String
    public let title: String
    public let options: [PermOption]
    /// The agent's id for the tool call this request gates; nil for the daemon's own tools.
    public let toolCall: String?
    /// The agent's one-line reason for the call.
    public let reason: String?
    /// Why the agent had to ask, in its words.
    public let decisionReason: String?
    /// The path that triggered the request.
    public let blockedPath: String?
    /// The rule an Always allow answer adds, such as `Bash(ls:*)`.
    public let alwaysRule: String?
    /// What made the harness ask (`hook`, `rule`, `mode`, `workingDir`, ...), and for a hook its event and source.
    public let trigger: String?
    public let hookEvent: String?
    public let hookSource: String?
    /// The subagent that asked, when it was not the pane's own agent.
    public let subagent: String?
    /// For a file edit or write: the file and the text it replaces and puts in.
    public let edit: PermEdit?
    /// For an MCP tool: the server, the tool and its arguments.
    public let mcp: PermMcp?

    private enum CodingKeys: String, CodingKey {
        case id, agent, title, options, reason, trigger, subagent, edit, mcp
        case hookEvent = "hook_event"
        case hookSource = "hook_source"
        case toolCall = "tool_call"
        case decisionReason = "decision_reason"
        case blockedPath = "blocked_path"
        case alwaysRule = "always_rule"
    }
}

/// One file change a request asks for; `old` is empty for a new file.
public struct PermEdit: Codable, Sendable, Equatable {
    public let path: String
    public let old: String
    public let new: String
}

public struct PlanEntry: Codable, Sendable, Equatable {
    public let content: String
    public let status: String

    public init(content: String, status: String) {
        self.content = content
        self.status = status
    }
}

/// What a tool call produced or proposes, as the agent reported it.
public enum ToolContent: Sendable, Equatable {
    case text(String)
    /// A file change; `oldText` is nil for a new file.
    case diff(path: String, oldText: String?, newText: String)
    /// A content type this client does not know yet.
    case other(String)
}

extension ToolContent: Decodable {
    private enum K: String, CodingKey { case type, text, path, old_text, new_text }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .type) {
        case "text": self = .text(try c.decode(String.self, forKey: .text))
        case "diff":
            self = .diff(path: try c.decode(String.self, forKey: .path), oldText: try c.decodeIfPresent(String.self, forKey: .old_text),
                         newText: try c.decode(String.self, forKey: .new_text))
        case let other: self = .other(other)
        }
    }
}

public enum AgentEvent: Sendable, Equatable {
    case user(turn: UInt64, text: String)
    case turnStart(turn: UInt64)
    case text(String)
    case thought(String)
    /// A line the agent's host wrote about the conversation: a background command ended.
    case notice(String)
    /// The finished reply block reads `text`, not the `streamed` chunks the reply text ends with:
    /// put `text` in their place.
    case textRevised(streamed: String, text: String)
    /// The same for a thought, whose text ends with `streamed`.
    case thoughtRevised(streamed: String, text: String)
    case toolCall(id: String, title: String, kind: String, status: String, content: [ToolContent], detail: String? = nil)
    /// `content`, when present, replaces the call's whole content.
    case toolUpdate(id: String, title: String?, status: String?, content: [ToolContent]?, exitCode: Int? = nil)
    case plan([PlanEntry])
    /// The agent changed its own mode (`mode` is the new mode's id) and offers no `mode` option to show it in.
    case mode(String)
    case turnEnd(turn: UInt64, stopReason: String)
    /// The agent put a card in its transcript (`wheel agent card`).
    case card(CardRef)
    /// The message of `turn` was taken back before the agent answered it.
    case retract(turn: UInt64)
    /// A reload of the pane's agent waiting in its queue as `turn`; `text` says what it sets.
    case reload(turn: UInt64, text: String)
    case error(turn: UInt64?, message: String)
    case other(String)
}

/// What a `card` transcript item shows (`CardRef` in `proto/src/lib.rs`): a pane by id, in any space, or an artifact's
/// page, which opens under `/artifacts/<id>/` as a web pane's does. `space` is the space whose project holds a
/// `project` artifact.
public enum CardRef: Equatable, Sendable {
    case pane(String)
    case artifact(id: String, artifact: ArtifactRef, space: String?)
    /// A card type, or an artifact scope, this build does not know; a newer daemon may send one.
    case unknown

    /// The card's name in a line: what voice mode's chip and a copy say.
    public var title: String {
        switch self {
        case let .pane(pane): "Pane \(pane)"
        case let .artifact(_, artifact, _): artifact.name
        case .unknown: "Card"
        }
    }
}

extension CardRef: Decodable {
    private enum K: String, CodingKey { case type, pane, id, name, scope, space }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .type) {
        case "pane": self = .pane(try c.decode(String.self, forKey: .pane))
        case "artifact":
            guard let scope = ArtifactScope(rawValue: try c.decode(String.self, forKey: .scope)) else {
                self = .unknown
                return
            }
            self = .artifact(id: try c.decode(String.self, forKey: .id),
                             artifact: ArtifactRef(scope: scope, name: try c.decode(String.self, forKey: .name)),
                             space: try c.decodeIfPresent(String.self, forKey: .space))
        default: self = .unknown
        }
    }
}

extension AgentEvent: Decodable {
    private enum K: String, CodingKey { case kind, turn, text, mode, id, title, tool_kind, status, content, entries, stop_reason, message, detail, streamed, card, exit_code }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        switch try c.decode(String.self, forKey: .kind) {
        case "user": self = .user(turn: try c.decode(UInt64.self, forKey: .turn), text: try c.decode(String.self, forKey: .text))
        case "turn_start": self = .turnStart(turn: try c.decode(UInt64.self, forKey: .turn))
        case "text": self = .text(try c.decode(String.self, forKey: .text))
        case "thought": self = .thought(try c.decode(String.self, forKey: .text))
        case "notice": self = .notice(try c.decode(String.self, forKey: .text))
        case "text_revised": self = .textRevised(streamed: try c.decode(String.self, forKey: .streamed), text: try c.decode(String.self, forKey: .text))
        case "thought_revised": self = .thoughtRevised(streamed: try c.decode(String.self, forKey: .streamed), text: try c.decode(String.self, forKey: .text))
        case "tool_call":
            self = .toolCall(id: try c.decode(String.self, forKey: .id), title: try c.decode(String.self, forKey: .title),
                             kind: try c.decode(String.self, forKey: .tool_kind), status: try c.decode(String.self, forKey: .status),
                             content: try c.decodeIfPresent([ToolContent].self, forKey: .content) ?? [],
                             detail: try c.decodeIfPresent(String.self, forKey: .detail))
        case "tool_update":
            self = .toolUpdate(id: try c.decode(String.self, forKey: .id), title: try c.decodeIfPresent(String.self, forKey: .title),
                               status: try c.decodeIfPresent(String.self, forKey: .status),
                               content: try c.decodeIfPresent([ToolContent].self, forKey: .content),
                               exitCode: try c.decodeIfPresent(Int.self, forKey: .exit_code))
        case "plan": self = .plan(try c.decode([PlanEntry].self, forKey: .entries))
        case "mode": self = .mode(try c.decode(String.self, forKey: .mode))
        case "turn_end": self = .turnEnd(turn: try c.decode(UInt64.self, forKey: .turn), stopReason: try c.decode(String.self, forKey: .stop_reason))
        case "card":
            self = .card(try c.decode(CardRef.self, forKey: .card))
        case "retract": self = .retract(turn: try c.decode(UInt64.self, forKey: .turn))
        case "reload": self = .reload(turn: try c.decode(UInt64.self, forKey: .turn), text: try c.decode(String.self, forKey: .text))
        case "error": self = .error(turn: try c.decodeIfPresent(UInt64.self, forKey: .turn), message: try c.decode(String.self, forKey: .message))
        case let other: self = .other(other)
        }
    }
}

/// An agent event with the moment the daemon recorded it. `at` is nil for history an agent
/// replayed when it loaded a past conversation, which carries no times.
public struct StampedEvent: Sendable, Equatable, Decodable {
    public let at: Date?
    public let event: AgentEvent

    public init(_ event: AgentEvent, at: Date? = nil) {
        self.event = event
        self.at = at
    }

    private enum K: String, CodingKey { case at }
    public init(from decoder: Decoder) throws {
        // The stamp sits beside the event's own fields, in milliseconds since the epoch.
        let ms = try decoder.container(keyedBy: K.self).decodeIfPresent(UInt64.self, forKey: .at)
        at = ms.map { Date(timeIntervalSince1970: Double($0) / 1000) }
        event = try AgentEvent(from: decoder)
    }
}

/// One control an agent offers over its own agent: which model it runs, how much it thinks,
/// whether it asks before editing. The agent names the whole set, so a client draws whatever
/// arrives rather than knowing any option by name.
public struct ConfigOption: Sendable, Equatable, Identifiable, Decodable {
    public let id: String
    /// What to label the control.
    public let name: String
    public let description: String?
    /// What the option is for: `mode`, `model`, `thought_level`, `model_config`, or anything else
    /// an agent names. Nil when the agent gave no category.
    public let category: String?
    /// The agent takes a new value only when a turn starts, so the server refuses a change while
    /// one runs. False from an older server.
    public let nextTurn: Bool
    public let kind: Kind

    public enum Kind: Sendable, Equatable {
        /// One value out of `choices`; `current` is one of their `value`s.
        case select(current: String, choices: [ConfigChoice])
        case boolean(current: Bool)
        /// A kind of control this wheel cannot draw. Shown, never set.
        case unknown
    }

    private enum K: String, CodingKey {
        case id, name, description, category, type, current, choices
        case nextTurn = "next_turn"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        id = try c.decode(String.self, forKey: .id)
        name = try c.decode(String.self, forKey: .name)
        description = try c.decodeIfPresent(String.self, forKey: .description)
        category = try c.decodeIfPresent(String.self, forKey: .category)
        nextTurn = (try? c.decodeIfPresent(Bool.self, forKey: .nextTurn)) ?? false
        // A control whose payload does not parse becomes `.unknown` rather than throwing: this
        // type is decoded inside `agent_attached`, so one malformed option would otherwise drop
        // the whole frame — the transcript and the agent's state with it.
        switch try? c.decode(String.self, forKey: .type) {
        case "select":
            if let current = try? c.decode(String.self, forKey: .current) {
                let choices = (try? c.decodeIfPresent([ConfigChoice].self, forKey: .choices)) ?? nil
                kind = .select(current: current, choices: choices ?? [])
            } else {
                kind = .unknown
            }
        case "boolean":
            if let current = try? c.decode(Bool.self, forKey: .current) {
                kind = .boolean(current: current)
            } else {
                kind = .unknown
            }
        default:
            kind = .unknown
        }
    }

    /// What the control shows as its value; nil for a kind this wheel cannot draw.
    public var currentLabel: String? {
        switch kind {
        case let .select(current, choices):
            return choices.first { $0.value == current }?.name ?? current
        case let .boolean(current):
            return current ? "On" : "Off"
        case .unknown:
            return nil
        }
    }
}

/// One value a `select` option can take.
public struct ConfigChoice: Sendable, Equatable, Identifiable, Decodable {
    public var id: String { value }
    public let value: String
    public let name: String
    public let description: String?
    /// True on the choice the agent's own configuration gives a new agent; absent elsewhere.
    public var isDefault: Bool? = nil

    private enum CodingKeys: String, CodingKey {
        case value, name, description
        case isDefault = "is_default"
    }
}

public enum PresetAction: String, Sendable { case ls, save, use, rm }

/// Which settings a preset holds: the terminal's look, or the chat's.
public enum PresetArea: String, Sendable, Decodable { case terminal, chat, interface }

public struct PresetInfo: Sendable, Equatable, Identifiable, Decodable {
    public var id: String { "\(area.rawValue)/\(name)" }
    public let area: PresetArea
    public let name: String
    /// The values in force on this machine are the preset's.
    public let current: Bool
}

/// One of wheel's own settings as the daemon resolved it for one space: the value in force, which
/// `wheel.toml` it came from, and what the key is for. The daemon names every key, so a client
/// draws whatever arrives rather than knowing any key by name.
public struct SettingInfo: Sendable, Equatable, Identifiable, Decodable {
    public var id: String { key }
    /// Dotted: `browser.homepage`.
    public let key: String
    public let value: String
    public let origin: SettingOrigin
    /// What the value falls back to when neither file sets it.
    public let `default`: String
    /// One line to show beside the key.
    public let help: String
    /// What this machine's `wheel.toml` sets, when it sets a value the key takes — present even
    /// where the project's value wins over it.
    public let machine: String?
    /// What the `wheel.toml` of the space this list was resolved for sets, likewise.
    public let project: String?
    /// The key belongs to this machine alone: a project's `wheel.toml` cannot set it, so a
    /// project's page leaves it out.
    public let machineOnly: Bool
    /// Why a layer this key could have come from sets nothing: a file wheel cannot read, or a
    /// value in it the key does not take. Shown verbatim, since it is why the value is not the
    /// one a person wrote.
    public let problem: String?
    /// What the key takes, so the right control can be drawn for it.
    public let kind: SettingKind
    /// The words a `choice` key takes, in the order to list them.
    public let choices: [String]
    /// What to call each of `choices`, where the value is not what a person reads.
    public let choiceNames: [String]
    /// The bounds of an `int` or `float` key.
    public let min: Double?
    public let max: Double?
    /// The step of a numeric key drawn as a slider between `min` and `max`, and what its number
    /// counts; both nil for a key typed.
    public let step: Double?
    public let unit: String?
    /// The absolute path of this machine's `wheel.toml`, whether or not it exists yet.
    public let machineFile: String
    /// The absolute path of the `wheel.toml` of the space this list was resolved for; nil with no space.
    public let projectFile: String?

    private enum CodingKeys: String, CodingKey {
        case key, value, origin, `default`, help, machine, project, problem, kind, choices, min, max, step, unit
        case machineOnly = "machine_only"
        case choiceNames = "choice_names"
        case machineFile = "machine_file"
        case projectFile = "project_file"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        key = try c.decode(String.self, forKey: .key)
        value = try c.decode(String.self, forKey: .value)
        origin = try c.decode(SettingOrigin.self, forKey: .origin)
        `default` = try c.decode(String.self, forKey: .default)
        help = try c.decode(String.self, forKey: .help)
        machine = try c.decodeIfPresent(String.self, forKey: .machine)
        project = try c.decodeIfPresent(String.self, forKey: .project)
        machineOnly = try c.decodeIfPresent(Bool.self, forKey: .machineOnly) ?? false
        problem = try c.decodeIfPresent(String.self, forKey: .problem)
        kind = try c.decodeIfPresent(SettingKind.self, forKey: .kind) ?? .text
        choices = try c.decodeIfPresent([String].self, forKey: .choices) ?? []
        choiceNames = try c.decodeIfPresent([String].self, forKey: .choiceNames) ?? []
        min = try c.decodeIfPresent(Double.self, forKey: .min)
        max = try c.decodeIfPresent(Double.self, forKey: .max)
        step = try c.decodeIfPresent(Double.self, forKey: .step)
        unit = try c.decodeIfPresent(String.self, forKey: .unit)
        machineFile = try c.decodeIfPresent(String.self, forKey: .machineFile) ?? ""
        projectFile = try c.decodeIfPresent(String.self, forKey: .projectFile)
    }

    public init(key: String, value: String, origin: SettingOrigin, default: String, help: String,
                machine: String? = nil, project: String? = nil, machineOnly: Bool = false,
                problem: String? = nil, kind: SettingKind = .text, choices: [String] = [],
                choiceNames: [String] = [], min: Double? = nil, max: Double? = nil,
                step: Double? = nil, unit: String? = nil,
                machineFile: String = "", projectFile: String? = nil) {
        self.machineFile = machineFile
        self.projectFile = projectFile
        self.kind = kind
        self.choices = choices
        self.choiceNames = choiceNames
        self.min = min
        self.max = max
        self.step = step
        self.unit = unit
        self.key = key
        self.value = value
        self.origin = origin
        self.default = `default`
        self.help = help
        self.machine = machine
        self.project = project
        self.machineOnly = machineOnly
        self.problem = problem
    }

    /// What a project that sets nothing gets: this machine's value, else wheel's default.
    public var global: String { machine ?? `default` }
}

/// What a setting's value is: free text, one of a set of words, a number, a switch, or some of a
/// set of words in the person's order (`ordered`, with the words in `choices`).
public enum SettingKind: String, Sendable, Equatable, Decodable {
    case text, choice, int, float, bool, ordered
}

/// How a toast reads: green news, an orange warning, a red error (wheeld's `NoticeLevel`). A level
/// outside the three fails the toast's decoding rather than reading as news.
public enum NoticeLevel: String, Sendable, Equatable, Decodable {
    case notice, warning, error
}

/// Which layer a setting's value came from: this project's `wheel.toml` wins over this machine's,
/// key by key, and the built-in default is what neither sets.
public enum SettingOrigin: String, Sendable, Equatable, Decodable {
    case `default`, machine, project
}

/// One of the person's guidance files: the one for every agent (`agent` nil) or for one agent.
/// `heading` is the line the brief puts before its text, `text` what the file holds now.
public struct GuidanceFile: Sendable, Equatable, Decodable, Identifiable {
    public let agent: String?
    public let heading: String
    public let path: String
    public let text: String
    public var id: String { agent ?? "" }

    public init(agent: String?, heading: String, path: String, text: String) {
        self.agent = agent
        self.heading = heading
        self.path = path
        self.text = text
    }
}

/// Which end of the title row a `[[title.button]]` sits at.
public enum TitleSide: String, Sendable, Equatable, Decodable {
    case left, right
}

/// One title-row button after the machine's and the project's `[[title.button]]` entries are merged
/// by id (ADR-0037). `hidden` removes the built-in button of that id; `icon`, `tip`, `tint`, `badge`
/// and `enabled` are what the entry set, over which its `state` command's last output.
/// One plugin `[[view]]` a space offers (ADR-0064): a full-window page run as a pane script. `address` stands in for a
/// pane id in `plugin_source`, `feed_subscribe` and `plugin_action`.
public struct ViewInfo: Sendable, Equatable, Decodable, Identifiable {
    public let plugin: String
    public let id: String
    public let title: String
    public let icon: String
    public let badge: String?
    public let address: String
}

public struct TitleButtonInfo: Sendable, Equatable, Decodable, Identifiable {
    public let id: String
    public let side: TitleSide
    public let hidden: Bool
    public let icon: String
    public let tip: String
    public let tint: String?
    public let badge: String?
    public let enabled: Bool
    public let hasCommand: Bool
    public let origin: SettingOrigin

    enum CodingKeys: String, CodingKey {
        case id, side, hidden, icon, tip, tint, badge, enabled, origin
        case hasCommand = "has_command"
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        side = try c.decode(TitleSide.self, forKey: .side)
        hidden = try c.decodeIfPresent(Bool.self, forKey: .hidden) ?? false
        icon = try c.decodeIfPresent(String.self, forKey: .icon) ?? ""
        tip = try c.decodeIfPresent(String.self, forKey: .tip) ?? ""
        tint = try c.decodeIfPresent(String.self, forKey: .tint)
        badge = try c.decodeIfPresent(String.self, forKey: .badge)
        enabled = try c.decode(Bool.self, forKey: .enabled)
        hasCommand = try c.decode(Bool.self, forKey: .hasCommand)
        origin = try c.decode(SettingOrigin.self, forKey: .origin)
    }
}

/// One conversation an agent holds for a directory, as `agent/list` reports it. The agent's
/// store belongs to the directory, so this can be one a terminal Claude Code agent started.
public struct ConversationInfo: Sendable, Equatable, Identifiable, Decodable {
    /// The agent's own id for it, which `agentConversationResume` takes.
    public let id: String
    public let cwd: String
    public let title: String?
    /// ISO 8601, as the agent sent it.
    public let updatedAt: String?
    /// Whether the agent is in this conversation now.
    public let current: Bool
    /// The last thing the agent said in it, cut short; nil when the agent's store gives none.
    public let lastReply: String?

    private enum CodingKeys: String, CodingKey {
        case id, cwd, title, current
        case updatedAt = "updated_at"
        case lastReply = "last_reply"
    }

    public init(id: String, cwd: String, title: String?, updatedAt: String?, current: Bool, lastReply: String? = nil) {
        self.id = id
        self.cwd = cwd
        self.title = title
        self.updatedAt = updatedAt
        self.current = current
        self.lastReply = lastReply
    }

    // Formatters are built once: a listing holds thousands of rows and each one asks for its date.
    private nonisolated(unsafe) static let fractionalDates: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return f
    }()
    private nonisolated(unsafe) static let wholeDates = ISO8601DateFormatter()
    private nonisolated(unsafe) static let relativeDates: RelativeDateTimeFormatter = {
        let f = RelativeDateTimeFormatter()
        f.unitsStyle = .short
        f.locale = Locale(identifier: "en_US_POSIX")
        return f
    }()

    /// `updatedAt` as a date, with or without fractional seconds; nil when absent or unreadable.
    public var updated: Date? {
        guard let updatedAt else { return nil }
        return Self.fractionalDates.date(from: updatedAt) ?? Self.wholeDates.date(from: updatedAt)
    }

    /// How long ago it was last worked in, as a menu row shows it: `5 min. ago`; nil with no date.
    public func age(now: Date = Date()) -> String? {
        guard let updated else { return nil }
        // Under a minute reads "now" rather than counting seconds that are stale by the time the
        // menu opens.
        if now.timeIntervalSince(updated) < 60 { return "just now" }
        return Self.relativeDates.localizedString(for: updated, relativeTo: now)
    }
}

/// What a client says in `renderRefused` (the daemon matches the text).
public enum RenderRefusal {
    /// The client does not show the pane it was asked to draw.
    public static let notShown = "not shown"
}

/// Whether the daemon can list one folder macOS guards.
public struct FolderAccess: Sendable, Equatable, Decodable {
    public var path: String
    public var allowed: Bool
    /// macOS has not answered yet: a permission prompt for the folder is open.
    public var waiting: Bool
    public var error: String?

    public init(path: String, allowed: Bool, waiting: Bool = false, error: String? = nil) {
        self.path = path
        self.allowed = allowed
        self.waiting = waiting
        self.error = error
    }

    private enum CodingKeys: String, CodingKey { case path, allowed, waiting, error }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        path = try c.decode(String.self, forKey: .path)
        allowed = try c.decode(Bool.self, forKey: .allowed)
        waiting = try c.decodeIfPresent(Bool.self, forKey: .waiting) ?? false
        error = try c.decodeIfPresent(String.self, forKey: .error)
    }
}

/// The program the daemon runs from and the guarded folders it can open.
public struct HostAccess: Sendable, Equatable, Decodable {
    public var exe: String
    /// The hash of the source the server was built from; nil from a server that predates it.
    public var source: String?
    /// The server's id (`server-id`, ADR-0057), its name for people, its mark's system colour and
    /// `<os>_<arch>`; each nil from a server that predates it.
    public var id: String?
    public var name: String?
    public var color: String?
    /// The icon of the host's mark (`laptop`, `rack`, ...); nil for the platform's own glyph.
    public var icon: String?
    public var platform: String?
    /// The largest file it takes as an upload, in MB; nil from a server that predates it.
    public var uploadLimitMB: Int?
    public var folders: [FolderAccess]

    private enum CodingKeys: String, CodingKey {
        case exe, source, id, name, color, icon, platform, folders
        case uploadLimitMB = "upload_limit_mb"
    }

    public init(exe: String, source: String? = nil, id: String? = nil, name: String? = nil, color: String? = nil,
                icon: String? = nil, platform: String? = nil, uploadLimitMB: Int? = nil, folders: [FolderAccess]) {
        self.exe = exe
        self.source = source
        self.id = id
        self.name = name
        self.color = color
        self.icon = icon
        self.platform = platform
        self.uploadLimitMB = uploadLimitMB
        self.folders = folders
    }

    /// This host as a settings list from its wheeld names it. The first list only records
    /// `server.name` and `server.color`; a later one that changes either takes its value, and one
    /// cleared to empty leaves nil, the client's fallback, until the next status says the hostname.
    public func renamed(by list: [SettingInfo], seen: [String: String]?) -> (host: HostAccess, seen: [String: String]) {
        var now = seen ?? [:]
        var host = self
        for key in ["server.name", "server.color", "server.icon"] {
            guard let value = list.first(where: { $0.key == key })?.value else { continue }
            now[key] = value
            guard let before = seen?[key], before != value else { continue }
            let taken: String? = value.isEmpty ? nil : value
            switch key {
            case "server.name": host.name = taken
            case "server.color": host.color = taken
            default: host.icon = taken
            }
        }
        return (host, now)
    }
}

/// The PATH wheeld runs with and hands every terminal and agent it starts.
public struct LoginPath: Sendable, Equatable, Decodable {
    public var path: String
    /// Where it came from, as a sentence: the login shell, or the environment wheeld started in.
    public var how: String
    /// Why the login shell gave no PATH when wheeld asked it for one; nil when it gave one or
    /// wheeld did not ask.
    public var problem: String?

    public init(path: String, how: String, problem: String? = nil) {
        self.path = path
        self.how = how
        self.problem = problem
    }
}

/// Whether wheeld's log lines reach the log store at `logs.push_url`.
public struct LogShipping: Sendable, Equatable, Decodable {
    /// The push URL in force; empty when shipping is off.
    public var url: String
    /// `off` (no URL), `waiting` (a URL, and no push to it yet), `ok` (the last push was accepted)
    /// or `failing` (the last push failed or was refused; `error` says why).
    public var state: String
    /// When a push was last accepted, in milliseconds since the Unix epoch.
    public var lastOkMs: UInt64?
    /// Bytes written on the daemon's machine that the store does not have yet.
    public var waitingBytes: UInt64
    /// Why the last push failed; nil once one succeeds.
    public var error: String?

    enum CodingKeys: String, CodingKey {
        case url, state, error
        case lastOkMs = "last_ok_ms"
        case waitingBytes = "waiting_bytes"
    }

    public init(url: String, state: String, lastOkMs: UInt64? = nil, waitingBytes: UInt64 = 0, error: String? = nil) {
        self.url = url
        self.state = state
        self.lastOkMs = lastOkMs
        self.waitingBytes = waitingBytes
        self.error = error
    }
}

/// An agent as `status` lists it: its `agent.<name>.command` and `agent.<name>.home` settings and where that program is.
public struct AgentInfo: Sendable, Equatable, Decodable {
    public var name: String
    /// The command as the setting holds it: a program, with any arguments of its own.
    public var command: String
    /// The `agent.<name>.home` setting: the configuration directory the agent's panes run with.
    /// Nil when it is unset and the agent uses its own default.
    public var home: String?
    /// The program's absolute path, when it was found.
    public var path: String?
    public var found: Bool
    /// Why the program was not found.
    public var why: String?
    /// The skills in the agent's home, which a composer offers after the agent's skill prefix.
    public var skills: [SkillInfo]

    public init(name: String, command: String, home: String? = nil, path: String? = nil, found: Bool, why: String? = nil, skills: [SkillInfo] = []) {
        self.name = name
        self.command = command
        self.home = home
        self.path = path
        self.found = found
        self.why = why
        self.skills = skills
    }

    private enum CodingKeys: String, CodingKey { case name, command, home, path, found, why, skills }

    /// The daemon leaves `skills` out when an agent has none.
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        self.init(
            name: try c.decode(String.self, forKey: .name),
            command: try c.decode(String.self, forKey: .command),
            home: try c.decodeIfPresent(String.self, forKey: .home),
            path: try c.decodeIfPresent(String.self, forKey: .path),
            found: try c.decode(Bool.self, forKey: .found),
            why: try c.decodeIfPresent(String.self, forKey: .why),
            skills: try c.decodeIfPresent([SkillInfo].self, forKey: .skills) ?? []
        )
    }
}

/// One skill an agent can run.
public struct SkillInfo: Sendable, Equatable, Decodable {
    public var name: String
    public var description: String

    public init(name: String, description: String = "") {
        self.name = name
        self.description = description
    }
}

/// A `wheel window` command the daemon forwards to the Mac app, which owns the windows.
public enum WindowCommand: Sendable, Equatable {
    case ls
    case new(name: String?, space: String?)
    case rename(window: String, name: String)
    case close(window: String)
    case spaceMove(space: String, to: String)
}

/// A device that paired with the daemon.
public struct DeviceInfo: Decodable, Sendable, Equatable, Identifiable {
    public let id: String
    public let name: String
    public let pairedMs: UInt64
    /// When it last connected or disconnected; while connected, now.
    public let lastSeenMs: UInt64
    /// Connections it has open now.
    public let connected: Int

    public init(id: String, name: String, pairedMs: UInt64, lastSeenMs: UInt64, connected: Int) {
        self.id = id
        self.name = name
        self.pairedMs = pairedMs
        self.lastSeenMs = lastSeenMs
        self.connected = connected
    }

    private enum CodingKeys: String, CodingKey {
        case id, name, connected
        case pairedMs = "paired_ms"
        case lastSeenMs = "last_seen_ms"
    }
}

/// What an agent's home folder holds, as `agentHomes` reads it.
public enum HomeState: String, Decodable, Sendable, Equatable {
    /// The folder holds data this agent keeps there: a login, settings or conversations.
    case valid
    /// The folder exists and holds none: the agent starts a new login in it.
    case empty
    /// Nothing is at the path; the agent creates the folder on first start.
    case missing
    /// The path is a file.
    case notFolder = "not_folder"
}

/// One candidate home folder and what is in it.
public struct AgentHome: Decodable, Sendable, Equatable {
    public let path: String
    public let state: HomeState

    public init(path: String, state: HomeState) {
        self.path = path
        self.state = state
    }
}

/// One subfolder in a `dirList` reply.
public struct DirEntry: Decodable, Sendable, Equatable {
    public let name: String
    public let path: String

    public init(name: String, path: String) {
        self.name = name
        self.path = path
    }
}

/// One entry of a Files pane's folder in an `fsList` reply. A symlink reads as what it points at;
/// `modified` is milliseconds since the Unix epoch.
public struct FsEntry: Decodable, Sendable, Equatable {
    public enum Kind: String, Decodable, Sendable { case file, dir, other }
    public let name: String
    public let kind: Kind
    public let size: UInt64
    public let modified: UInt64?

    public init(name: String, kind: Kind, size: UInt64, modified: UInt64? = nil) {
        self.name = name
        self.kind = kind
        self.size = size
        self.modified = modified
    }
}

/// A directory a space was made for, and when (unix ms).
public struct RecentDir: Decodable, Sendable, Equatable {
    public let dir: String
    public let openedMs: UInt64

    public init(dir: String, openedMs: UInt64) {
        self.dir = dir
        self.openedMs = openedMs
    }

    private enum CodingKeys: String, CodingKey { case dir, openedMs = "opened_ms" }
}

public enum ServerMsg: Sendable {
    case status(req: UInt64?, version: String, logPath: String, uptimeSecs: UInt64, terms: [TermInfo], perms: [PermInfo],
                spaces: [SpaceInfo], agents: [AgentInfo], shellIntegration: String?, loginPath: LoginPath?,
                logs: LogShipping?, host: HostAccess?, offer: ServerOffer, sessions: [SessionInfo], views: [String: [ViewInfo]], reloads: [String: UInt64])
    case termOpened(req: UInt64?, id: String, pid: UInt32?)
    case agentQueued(req: UInt64, agent: String, turn: UInt64)
    /// `agent_send` to a terminal pane's agent was pasted into its composer and submitted.
    case agentTyped(req: UInt64, agent: String)
    case agentAttached(req: UInt64?, agent: String, state: AgentState, events: [StampedEvent], config: [ConfigOption], context: ContextUse?, now: Date)
    case agent(agent: String, event: StampedEvent)
    case agentStateChanged(agent: String, state: AgentState)
    /// A pane's status, or its space's, changed; `pane` is nil when only the space's did.
    case statusChanged(space: String, pane: String?, status: PaneStatus?, spaceStatus: PaneStatus?)
    /// The agent's config options changed — a set took, or the agent moved one itself.
    /// Replaces the whole list for that agent.
    case agentConfig(agent: String, options: [ConfigOption])
    /// How full `agent`'s context window is, as the agent last reported it; nil once the agent
    /// moves to another conversation. A client attaching is told the current figure in `agentAttached`.
    case agentContext(agent: String, context: ContextUse?)
    /// The slash commands `agent`'s agent accepts, by name, once it has listed them; replaces the
    /// whole list. A composer offers only the commands in it.
    case agentCommands(agent: String, commands: [String])
    /// What the status line under `agent`'s composer shows besides the context and controls: its
    /// directory, branch, changes and the background tasks it has running. A client attaching is
    /// told the current value right after `agentAttached`.
    case agentFooter(agent: String, footer: AgentFooter)
    /// A status for the person over `agent` — a conversation that would not reopen — that is up
    /// (`notice` set) or has come down (nil). The daemon keeps it in memory only: it is never a
    /// transcript line, and a client attaching while it is up is sent it again.
    case agentNotice(agent: String, notice: String?)
    /// A toast every attached client shows (`wheel notify`); `pane` names the pane it is about,
    /// when one. The daemon keeps nothing of it.
    case toast(id: String, level: NoticeLevel, text: String, pane: String?)
    /// The toast `id` is taken down.
    case toastClear(id: String)
    /// wheeld received SIGTERM or SIGINT and is about to close this connection; it did not crash.
    case stopping
    /// What `agent`'s conversation is called — its first
    /// message cut to one line — or nil once it has none. The daemon holds it, and a client
    /// attaching while one is set is sent it again.
    case agentTitle(agent: String, title: String?)
    /// What `paneInfo` found: the pane's id, its kind (`agent`, `terminal`, `web`, `browser`,
    /// `empty`) and its labelled fields in display order.
    case paneInfo(req: UInt64, pane: String, kind: String, fields: [InfoField], login: PaneLogin?)
    /// The processes `spaceProcs` found, in pane order.
    case procs(req: UInt64, space: String, procs: [ProcInfo])
    case panesRunning(req: UInt64, running: [RunningPane])
    /// The conversations an agent's program holds for its directory, newest first.
    case conversations(req: UInt64, agent: String, conversations: [ConversationInfo], more: Bool)
    /// The conversation an agent is in after a new or a resume: the agent's id for it.
    case conversation(req: UInt64, agent: String, id: String)
    /// Past conversation `id` of an agent, for `agentConversationHistory`: its events, none
    /// stamped. `found` is false, with no events, when the agent's store does not hold it.
    case conversationHistory(req: UInt64, agent: String, id: String, found: Bool, events: [StampedEvent])
    case permRequested(PermInfo)
    case permResolved(id: String, choice: String)
    /// The usage board, in reply to `usage`.
    case usage(req: UInt64, board: UsageBoard)
    /// The usage board changed: a reading was taken or the agents, meters or labels settings were written;
    /// sent to every connection.
    case usageChanged(board: UsageBoard)
    /// A background task's recent output, in reply to `taskOutput`: its last 256 KB, and whether earlier output was left out.
    case taskOutput(req: UInt64, text: String, truncated: Bool)
    /// How remote clients reach the daemon, in reply to `remoteInfo`.
    case remote(req: UInt64, info: RemoteInfo)
    /// A one-time pairing token, in reply to `pairingIssue`; it stops working at `expiresMs`.
    case pairing(req: UInt64, token: String, expiresMs: UInt64)
    /// The paired devices, in reply to `deviceList`.
    case devices(req: UInt64, devices: [DeviceInfo])
    /// The paired devices changed; sent to every connection.
    case devicesChanged(devices: [DeviceInfo])
    /// The first frame of a connection that paired: the credential this device uses from now on.
    case paired(device: String, credential: String, server: String?)
    /// A remote client connected, whether it paired just now or presented its credential.
    case deviceConnected(device: String, name: String, address: String, paired: Bool)
    /// The whole layout, after any change to spaces, panes or sessions.
    case spaces(spaces: [SpaceInfo], sessions: [SessionInfo])
    /// Someone asked every client to show `space` (or `pane` in it): `wheel space focus`, `wheel pane
    /// focus`, or `focus` on an op that makes one. A request, not a view: a client decides what to do
    /// and the daemon never sends one client's view to another.
    case spaceFocused(space: String, pane: String?)
    /// The answer to `client_ls`.
    case clients(req: UInt64, clients: [ClientInfo])
    /// A file in web pane `pane`'s folder changed: reload it.
    /// `mark` is the page's mark from now on, as `status` lists it in `reloads`; 0 from a wheeld that keeps none.
    case paneReload(pane: String, mark: UInt64)
    /// A value pushed into web pane `pane`'s page, to a connection that watches it (`pageWatch`); `data` is the value as
    /// JSON text, the `data:` line of the page's `.wheel/events` stream.
    case pageData(pane: String, data: String)
    /// Artifact `name` has no entry any more: its page's browser storage can go. `cwd` is the
    /// space directory of a `project` artifact, nil for a `machine` one.
    case artifactGone(scope: ArtifactScope, name: String, cwd: String?)
    /// Wheel's settings resolved for `space` (nil: no space, the machine-wide view), in reply to
    /// `settingsLs` or `settingSet`, and to every connection after a write. A client showing
    /// another space's settings asks again for that space rather than taking this list for it.
    case settings(req: UInt64?, space: String?, settings: [SettingInfo])
    /// The reply to `preset`: every preset this machine holds.
    case presets(req: UInt64?, presets: [PresetInfo])
    /// Every artifact `artifactLs` asked for.
    case artifacts(req: UInt64?, artifacts: [ArtifactInfo])
    /// Every plugin package `pluginLs` asked for.
    case plugins(req: UInt64?, plugins: [PluginInfo])
    /// The bookmarks `bookmarkLs` asked for.
    case bookmarks(req: UInt64?, bookmarks: [BookmarkInfo])
    /// A plugin pane's script and its package's other `.luau` files by path: the reply to `pluginSource`
    /// (with its `req`), and sent unasked to every connection when the script or a module changes on disk.
    /// `chunk` names the script in error messages (`<plugin>/<script>`).
    /// `plugin` and `pluginPane` are the package and pane the script belongs to, so a script sent for what the pane ran
    /// before is not taken for what it runs now.
    case pluginSource(req: UInt64?, pane: String, plugin: String, pluginPane: String, chunk: String, source: String, modules: [String: String])
    /// A change to a feed a plugin pane reads: the whole `value`, or `patch`, an RFC 6902 JSON Patch to the
    /// value the pane holds. `stale` says the backend publishing it is down and `value` is its last one.
    case feedUpdate(req: UInt64?, pane: String, feed: String, params: JSONValue, value: JSONValue?, patch: JSONValue?, stale: Bool)
    /// The backend's answer to `pluginAction`.
    case pluginAction(req: UInt64, pane: String, action: String, result: JSONValue)
    /// The page a plugin pane embeds, in reply to `pluginEmbed`: load `/artifacts/<id>/`; `scope` is where the name resolved.
    case pluginEmbed(req: UInt64, pane: String, artifact: String, scope: ArtifactScope, id: String)
    /// Where a plugin pane's video stream is served, in reply to `pluginStream`: the unix socket path `socket`.
    case pluginStream(req: UInt64, pane: String, stream: String, socket: String)
    /// Every built-in as it now stands, in reply to any built-in request.
    case builtins(req: UInt64, builtins: [BuiltinInfo])
    /// `builtinUpdate` with `ask` found files a person edited and changed nothing.
    case builtinEdited(req: UInt64, name: String, edited: [EditedFile])
    case created(req: UInt64, id: String, file: String?)
    /// The directories spaces were made for, newest first, in reply to `dirRecent`.
    case dirRecent(req: UInt64, dirs: [RecentDir])
    /// The subfolders of `path` (expanded, absolute), in reply to `dirList`; `error` says why there are none.
    case dirList(req: UInt64, path: String, dirs: [DirEntry], error: String?)
    /// The entries of `path` under Files pane `pane`'s folder, in reply to `fsList`.
    case fsList(req: UInt64, pane: String, path: String, entries: [FsEntry], error: String?)
    /// Something under Files pane `pane`'s folder changed: `paths` relative to it, `""` for the folder.
    case fsChanged(pane: String, paths: [String])
    /// The browsing roots as absolute paths, in reply to `dirRoots`.
    case dirRoots(req: UInt64, roots: [String])
    /// A file's lines, in reply to `filePeek`: `found` is false when there is no such file.
    case filePeek(req: UInt64, peek: FilePeek)
    /// A picture with its natural size, or why it did not lay out or draw, in reply to `diagram` or
    /// `svgImage`: `drawing.path` names the PNG on the daemon's machine, read with `Files`.
    case diagram(req: UInt64, drawing: DiagramDrawing)
    /// The homes found for an agent and the reading of the path asked about, in reply to `agentHomes`.
    case agentHomes(req: UInt64, homes: [AgentHome], checked: AgentHome?, error: String?)
    /// A space's title-row buttons, in reply to `titleButtonLs`.
    case titleButtons(req: UInt64, space: String, buttons: [TitleButtonInfo])
    /// A space's title-row buttons changed: its files did, or a state command printed something new.
    case titleButtonsChanged(space: String, buttons: [TitleButtonInfo])
    /// The plugin views `space` offers changed (ADR-0064).
    case viewsChanged(space: String, views: [ViewInfo])
    /// The fixed brief and the guidance files, the one for every agent first, in reply to `guidanceLs`.
    case guidance(req: UInt64, brief: String, given: String, files: [GuidanceFile])
    /// The path `guidancePath` made.
    case guidancePath(req: UInt64, path: String)
    /// `paneStart` finished: the pane, and for an agent its id.
    case started(req: UInt64, pane: String, agent: String?)
    /// What `paneView` left the pane showing: its view (nil for a pane that is neither) and the
    /// Claude Code conversation it shows.
    case paneView(req: UInt64, pane: String, view: ConversationView?, conversation: String?)
    /// `pane_browser_open` read its text as `url`: the client that asked goes there itself, or,
    /// with `on`, the browser it named went there.
    case opened(req: UInt64, pane: String, url: String)
    /// `paneHome` read or set browser pane `pane`'s home: `url` is the home it holds now.
    case paneHome(req: UInt64, pane: String, url: String)
    /// Draw `pane` as a PNG and answer with its bytes through `Renders`, or `renderRefused`, naming
    /// `id`. Sent only to a connection that sent `renderOffer`.
    case renderPane(id: UInt64, pane: String, full: Bool)
    /// Someone watches `pane`: send its pictures as feed `id`. Sent only after `feedOfferPhone`.
    case feedStart(id: UInt64, pane: String)
    /// Nobody watches feed `id` any more.
    case feedStop(id: UInt64)
    /// Run `op` (`eval`, `dom`, `shot`, `record` or `open`) on browser pane `pane` with `arg` and answer with
    /// `inspected` (`eval`, `dom`, and `open` with no text), the PNG (`shot`) or movie (`record`) through `Renders`, or `renderRefused`, naming `id`.
    /// `by` names who ran it when the request said (an agent pane's agent, else the pane's id).
    case inspectPane(id: UInt64, pane: String, op: String, arg: String?)
    /// Run `command` on the windows this client owns and answer with `windowAnswer` naming `id`.
    /// Sent only to a connection that sent `windowOffer`.
    case windowRequest(id: UInt64, command: WindowCommand)
    /// The reply to `leaseClaim`: `owner` is this connection's id, as `lease` names a holder.
    case leaseClaimed(req: UInt64, key: String, owner: String)
    /// The lease `key` changed hands: its holder's connection id, or nil once released or closed.
    case lease(key: String, owner: String?)
    /// What the voice agent says for the voiced agent `agent` (ADR-0059), to the holder of the `voice` lease:
    /// `text` is a chunk to append for its turn `turn`; `done` (with no text) ends one feed of that turn, and `reply` says that feed is the finished reply.
    case voiceSaid(agent: String, turn: UInt64, text: String, done: Bool, reply: Bool)
    /// The voice agent speaking for `agent` ended on its own: nothing more of it is coming.
    case voiceGone(agent: String)
    case ok(req: UInt64)
    /// A request failed; `term` names the terminal when it was a terminal op.
    case error(req: UInt64?, term: String?, message: String)
    /// A message this client does not know yet.
    case unknown(String)

    public static func decode(_ text: String) throws -> ServerMsg {
        try JSONDecoder().decode(ServerMsg.self, from: Data(text.utf8))
    }
}

extension ServerMsg: Decodable {
    private enum K: String, CodingKey {
        case ev, mark, reloads, buttons, file, req, stream, socket, notice, title, fields, kind, version, log_path, uptime_secs, `protocol`, compat, ops, quiet_ops, terms, perms, id, pid, replay_bytes, data, mime, code, turn, state, events, entries, paths, event, agent, perm, choice, message, spaces, clients, pane, term, config, options, url, space, settings, now, board, conversations, more, commands, artifacts, context, footer, view, conversation, agents, shell_integration, login_path, logs, host, dirs, listen, addresses, port, fingerprint, problem, token, expires_ms, devices, device, credential, tools, result, contents, name, address, paired, command, window, to, status, space_status, sessions, path, error, roots, scope, cwd, builtins, edited, homes, checked, found, start, lines, action, arg, procs, login, full, level, text, brief, given, files, truncated, chunk, source, modules, feed, params, value, patch, stale, plugin, plugin_pane, origin, session, artifact, width, height, tasks, key, owner, server, done, reply, plugins, bookmarks, views, presets, running
    }
    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: K.self)
        let req = try c.decodeIfPresent(UInt64.self, forKey: .req)
        switch try c.decode(String.self, forKey: .ev) {
        case "status":
            self = .status(req: req, version: try c.decode(String.self, forKey: .version), logPath: try c.decode(String.self, forKey: .log_path),
                           uptimeSecs: try c.decode(UInt64.self, forKey: .uptime_secs),
                           terms: try c.decode([TermInfo].self, forKey: .terms),
                           perms: try c.decodeIfPresent([PermInfo].self, forKey: .perms) ?? [],
                           spaces: try c.decodeIfPresent([SpaceInfo].self, forKey: .spaces) ?? [],
                           agents: try c.decode([AgentInfo].self, forKey: .agents),
                           shellIntegration: try c.decodeIfPresent(String.self, forKey: .shell_integration),
                           loginPath: try c.decodeIfPresent(LoginPath.self, forKey: .login_path),
                           logs: try c.decodeIfPresent(LogShipping.self, forKey: .logs),
                           host: try c.decodeIfPresent(HostAccess.self, forKey: .host),
                           offer: ServerOffer(compat: try c.decodeIfPresent(UInt32.self, forKey: .compat) ?? 0,
                                              protocolVersion: try c.decodeIfPresent(UInt32.self, forKey: .`protocol`) ?? 1,
                                              ops: Set(try c.decodeIfPresent([String].self, forKey: .ops) ?? []),
                                              quietOps: Set(try c.decodeIfPresent([String].self, forKey: .quiet_ops) ?? [])),
                           sessions: try c.decodeIfPresent([SessionInfo].self, forKey: .sessions) ?? [],
                           views: try c.decodeIfPresent([String: [ViewInfo]].self, forKey: .views) ?? [:],
                           reloads: try c.decodeIfPresent([String: UInt64].self, forKey: .reloads) ?? [:])
        case "term_opened": self = .termOpened(req: req, id: try c.decode(String.self, forKey: .id), pid: try c.decodeIfPresent(UInt32.self, forKey: .pid))
        case "agent_queued":
            self = .agentQueued(req: try c.decode(UInt64.self, forKey: .req), agent: try c.decode(String.self, forKey: .agent),
                                  turn: try c.decode(UInt64.self, forKey: .turn))
        case "agent_typed":
            self = .agentTyped(req: try c.decode(UInt64.self, forKey: .req), agent: try c.decode(String.self, forKey: .agent))
        case "agent_attached":
            self = .agentAttached(req: req, agent: try c.decode(String.self, forKey: .agent), state: try c.decode(AgentState.self, forKey: .state),
                                    events: try c.decode([StampedEvent].self, forKey: .events),
                                    config: try c.decodeIfPresent([ConfigOption].self, forKey: .config) ?? [],
                                    context: try c.decodeIfPresent(ContextUse.self, forKey: .context),
                                    now: Date(timeIntervalSince1970: Double(try c.decode(UInt64.self, forKey: .now)) / 1000))
        case "agent": self = .agent(agent: try c.decode(String.self, forKey: .agent), event: try c.decode(StampedEvent.self, forKey: .event))
        case "agent_state_changed":
            self = .agentStateChanged(agent: try c.decode(String.self, forKey: .agent), state: try c.decode(AgentState.self, forKey: .state))
        case "status_changed":
            self = .statusChanged(space: try c.decode(String.self, forKey: .space), pane: try c.decodeIfPresent(String.self, forKey: .pane),
                                  status: try? c.decodeIfPresent(PaneStatus.self, forKey: .status),
                                  spaceStatus: try? c.decodeIfPresent(PaneStatus.self, forKey: .space_status))
        case "agent_config":
            self = .agentConfig(agent: try c.decode(String.self, forKey: .agent),
                                  options: try c.decodeIfPresent([ConfigOption].self, forKey: .options) ?? [])
        case "agent_context":
            self = .agentContext(agent: try c.decode(String.self, forKey: .agent), context: try c.decodeIfPresent(ContextUse.self, forKey: .context))
        case "agent_commands":
            self = .agentCommands(agent: try c.decode(String.self, forKey: .agent), commands: try c.decode([String].self, forKey: .commands))
        case "agent_footer":
            self = .agentFooter(agent: try c.decode(String.self, forKey: .agent), footer: try c.decode(AgentFooter.self, forKey: .footer))
        case "agent_notice":
            self = .agentNotice(agent: try c.decode(String.self, forKey: .agent), notice: try c.decodeIfPresent(String.self, forKey: .notice))
        case "toast":
            self = .toast(id: try c.decode(String.self, forKey: .id), level: try c.decode(NoticeLevel.self, forKey: .level),
                          text: try c.decode(String.self, forKey: .text), pane: try c.decodeIfPresent(String.self, forKey: .pane))
        case "toast_clear":
            self = .toastClear(id: try c.decode(String.self, forKey: .id))
        case "lease_claimed":
            self = .leaseClaimed(req: try c.decode(UInt64.self, forKey: .req), key: try c.decode(String.self, forKey: .key), owner: try c.decode(String.self, forKey: .owner))
        case "lease":
            self = .lease(key: try c.decode(String.self, forKey: .key), owner: try c.decodeIfPresent(String.self, forKey: .owner))
        case "voice_gone":
            self = .voiceGone(agent: try c.decode(String.self, forKey: .agent))
        case "voice_said":
            let text = try c.decodeIfPresent(String.self, forKey: .text) ?? ""
            let done = try c.decodeIfPresent(Bool.self, forKey: .done) ?? false
            let reply = try c.decodeIfPresent(Bool.self, forKey: .reply) ?? false
            self = .voiceSaid(agent: try c.decode(String.self, forKey: .agent), turn: try c.decode(UInt64.self, forKey: .turn),
                              text: text, done: done, reply: reply)
        case "stopping":
            self = .stopping
        case "agent_title":
            self = .agentTitle(agent: try c.decode(String.self, forKey: .agent), title: try c.decodeIfPresent(String.self, forKey: .title))
        case "procs":
            self = .procs(req: try c.decode(UInt64.self, forKey: .req), space: try c.decode(String.self, forKey: .space),
                          procs: try c.decode([ProcInfo].self, forKey: .procs))
        case "panes_running":
            self = .panesRunning(req: try c.decode(UInt64.self, forKey: .req), running: try c.decode([RunningPane].self, forKey: .running))
        case "pane_info":
            self = .paneInfo(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                             kind: try c.decode(String.self, forKey: .kind), fields: try c.decode([InfoField].self, forKey: .fields),
                             login: try c.decodeIfPresent(PaneLogin.self, forKey: .login))
        case "conversations":
            self = .conversations(req: try c.decode(UInt64.self, forKey: .req), agent: try c.decode(String.self, forKey: .agent),
                                  conversations: try c.decode([ConversationInfo].self, forKey: .conversations),
                                  more: try c.decodeIfPresent(Bool.self, forKey: .more) ?? false)
        case "conversation":
            self = .conversation(req: try c.decode(UInt64.self, forKey: .req), agent: try c.decode(String.self, forKey: .agent),
                                 id: try c.decode(String.self, forKey: .id))
        case "conversation_history":
            self = .conversationHistory(req: try c.decode(UInt64.self, forKey: .req), agent: try c.decode(String.self, forKey: .agent),
                                        id: try c.decode(String.self, forKey: .id), found: try c.decode(Bool.self, forKey: .found),
                                        events: try c.decodeIfPresent([StampedEvent].self, forKey: .events) ?? [])
        case "usage": self = .usage(req: try c.decode(UInt64.self, forKey: .req), board: try c.decode(UsageBoard.self, forKey: .board))
        case "title_buttons": self = .titleButtons(req: try c.decode(UInt64.self, forKey: .req), space: try c.decode(String.self, forKey: .space), buttons: try c.decode([TitleButtonInfo].self, forKey: .buttons))
        case "views_changed": self = .viewsChanged(space: try c.decode(String.self, forKey: .space), views: try c.decode([ViewInfo].self, forKey: .views))
        case "title_buttons_changed": self = .titleButtonsChanged(space: try c.decode(String.self, forKey: .space), buttons: try c.decode([TitleButtonInfo].self, forKey: .buttons))
        case "usage_changed": self = .usageChanged(board: try c.decode(UsageBoard.self, forKey: .board))
        case "task_output": self = .taskOutput(req: try c.decode(UInt64.self, forKey: .req), text: try c.decode(String.self, forKey: .text), truncated: try c.decodeIfPresent(Bool.self, forKey: .truncated) ?? false)
        case "remote":
            self = .remote(req: try c.decode(UInt64.self, forKey: .req), info: RemoteInfo(
                listen: try c.decodeIfPresent(String.self, forKey: .listen),
                addresses: try c.decodeIfPresent([String].self, forKey: .addresses) ?? [],
                port: try c.decodeIfPresent(UInt16.self, forKey: .port) ?? 0,
                fingerprint: try c.decodeIfPresent(String.self, forKey: .fingerprint) ?? "",
                problem: try c.decodeIfPresent(String.self, forKey: .problem)))
        case "perm_requested": self = .permRequested(try c.decode(PermInfo.self, forKey: .perm))
        case "perm_resolved": self = .permResolved(id: try c.decode(String.self, forKey: .id), choice: try c.decode(String.self, forKey: .choice))
        case "pairing":
            self = .pairing(req: try c.decode(UInt64.self, forKey: .req), token: try c.decode(String.self, forKey: .token),
                            expiresMs: try c.decode(UInt64.self, forKey: .expires_ms))
        case "devices": self = .devices(req: try c.decode(UInt64.self, forKey: .req), devices: try c.decode([DeviceInfo].self, forKey: .devices))
        case "devices_changed": self = .devicesChanged(devices: try c.decode([DeviceInfo].self, forKey: .devices))
        case "paired": self = .paired(device: try c.decode(String.self, forKey: .device), credential: try c.decode(String.self, forKey: .credential),
                                       server: try c.decodeIfPresent(String.self, forKey: .server).flatMap { $0.isEmpty ? nil : $0 })
        case "device_connected":
            self = .deviceConnected(device: try c.decode(String.self, forKey: .device), name: try c.decode(String.self, forKey: .name),
                                    address: try c.decode(String.self, forKey: .address), paired: try c.decode(Bool.self, forKey: .paired))
        case "spaces": self = .spaces(spaces: try c.decode([SpaceInfo].self, forKey: .spaces), sessions: try c.decodeIfPresent([SessionInfo].self, forKey: .sessions) ?? [])
        case "space_focused": self = .spaceFocused(space: try c.decode(String.self, forKey: .space), pane: try c.decodeIfPresent(String.self, forKey: .pane))
        case "clients": self = .clients(req: try c.decode(UInt64.self, forKey: .req), clients: try c.decode([ClientInfo].self, forKey: .clients))
        case "pane_reload": self = .paneReload(pane: try c.decode(String.self, forKey: .pane), mark: try c.decodeIfPresent(UInt64.self, forKey: .mark) ?? 0)
        case "page_data": self = .pageData(pane: try c.decode(String.self, forKey: .pane), data: try c.decode(String.self, forKey: .data))
        case "artifact_gone":
            self = .artifactGone(scope: try c.decode(ArtifactScope.self, forKey: .scope), name: try c.decode(String.self, forKey: .name),
                                 cwd: try c.decodeIfPresent(String.self, forKey: .cwd))
        case "settings":
            self = .settings(req: req, space: try c.decodeIfPresent(String.self, forKey: .space),
                             settings: try c.decode([SettingInfo].self, forKey: .settings))
        case "presets": self = .presets(req: req, presets: try c.decode([PresetInfo].self, forKey: .presets))
        case "artifacts": self = .artifacts(req: req, artifacts: try c.decode([ArtifactInfo].self, forKey: .artifacts))
        case "plugins": self = .plugins(req: req, plugins: try c.decode([PluginInfo].self, forKey: .plugins))
        case "bookmarks": self = .bookmarks(req: req, bookmarks: try c.decode([BookmarkInfo].self, forKey: .bookmarks))
        case "plugin_source":
            self = .pluginSource(req: req, pane: try c.decode(String.self, forKey: .pane), plugin: try c.decode(String.self, forKey: .plugin),
                                 pluginPane: try c.decode(String.self, forKey: .plugin_pane), chunk: try c.decodeIfPresent(String.self, forKey: .chunk) ?? "pane",
                                 source: try c.decode(String.self, forKey: .source),
                                 modules: try c.decodeIfPresent([String: String].self, forKey: .modules) ?? [:])
        case "feed_update":
            // A `value` of null is a value (the backend has sent none yet), so it decodes as `.null`, not as absent.
            self = .feedUpdate(req: req, pane: try c.decode(String.self, forKey: .pane), feed: try c.decode(String.self, forKey: .feed),
                               params: try c.decodeIfPresent(JSONValue.self, forKey: .params) ?? .null,
                               value: c.contains(.value) ? try c.decode(JSONValue.self, forKey: .value) : nil,
                               patch: try c.decodeIfPresent(JSONValue.self, forKey: .patch),
                               stale: try c.decodeIfPresent(Bool.self, forKey: .stale) ?? false)
        case "plugin_embed":
            self = .pluginEmbed(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                                artifact: try c.decode(String.self, forKey: .artifact), scope: try c.decode(ArtifactScope.self, forKey: .scope),
                                id: try c.decode(String.self, forKey: .id))
        case "plugin_stream":
            self = .pluginStream(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                                 stream: try c.decode(String.self, forKey: .stream), socket: try c.decode(String.self, forKey: .socket))
        case "plugin_action":
            self = .pluginAction(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                                 action: try c.decode(String.self, forKey: .action), result: try c.decodeIfPresent(JSONValue.self, forKey: .result) ?? .null)
        case "builtins": self = .builtins(req: try c.decode(UInt64.self, forKey: .req), builtins: try c.decode([BuiltinInfo].self, forKey: .builtins))
        case "builtin_edited":
            self = .builtinEdited(req: try c.decode(UInt64.self, forKey: .req), name: try c.decode(String.self, forKey: .name),
                                  edited: try c.decode([EditedFile].self, forKey: .edited))
        case "created": self = .created(req: try c.decode(UInt64.self, forKey: .req), id: try c.decode(String.self, forKey: .id), file: try c.decodeIfPresent(String.self, forKey: .file))
        case "dir_recent": self = .dirRecent(req: try c.decode(UInt64.self, forKey: .req), dirs: try c.decode([RecentDir].self, forKey: .dirs))
        case "dir_list":
            self = .dirList(req: try c.decode(UInt64.self, forKey: .req), path: try c.decode(String.self, forKey: .path),
                            dirs: try c.decode([DirEntry].self, forKey: .dirs), error: try c.decodeIfPresent(String.self, forKey: .error))
        case "fs_list":
            self = .fsList(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                           path: try c.decode(String.self, forKey: .path), entries: try c.decode([FsEntry].self, forKey: .entries),
                           error: try c.decodeIfPresent(String.self, forKey: .error))
        case "fs_changed":
            self = .fsChanged(pane: try c.decode(String.self, forKey: .pane), paths: try c.decode([String].self, forKey: .paths))
        case "agent_homes":
            self = .agentHomes(req: try c.decode(UInt64.self, forKey: .req), homes: try c.decode([AgentHome].self, forKey: .homes),
                               checked: try c.decodeIfPresent(AgentHome.self, forKey: .checked), error: try c.decodeIfPresent(String.self, forKey: .error))
        case "file_peek":
            self = .filePeek(req: try c.decode(UInt64.self, forKey: .req), peek: FilePeek(
                path: try c.decode(String.self, forKey: .path), found: try c.decode(Bool.self, forKey: .found),
                start: try c.decode(Int.self, forKey: .start), lines: try c.decode([String].self, forKey: .lines),
                error: try c.decodeIfPresent(String.self, forKey: .error)))
        case "diagram":
            self = .diagram(req: try c.decode(UInt64.self, forKey: .req), drawing: DiagramDrawing(
                path: try c.decodeIfPresent(String.self, forKey: .path),
                width: try c.decodeIfPresent(Double.self, forKey: .width) ?? 0,
                height: try c.decodeIfPresent(Double.self, forKey: .height) ?? 0,
                error: try c.decodeIfPresent(String.self, forKey: .error)))
        case "dir_roots": self = .dirRoots(req: try c.decode(UInt64.self, forKey: .req), roots: try c.decode([String].self, forKey: .roots))
        case "guidance": self = .guidance(req: try c.decode(UInt64.self, forKey: .req), brief: try c.decode(String.self, forKey: .brief), given: try c.decode(String.self, forKey: .given), files: try c.decode([GuidanceFile].self, forKey: .files))
        case "guidance_path": self = .guidancePath(req: try c.decode(UInt64.self, forKey: .req), path: try c.decode(String.self, forKey: .path))
        case "started": self = .started(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane), agent: try c.decodeIfPresent(String.self, forKey: .agent))
        case "pane_view":
            self = .paneView(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane),
                             view: try c.decodeIfPresent(String.self, forKey: .view).flatMap(ConversationView.init(rawValue:)),
                             conversation: try c.decodeIfPresent(String.self, forKey: .conversation))
        case "pane_home": self = .paneHome(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane), url: try c.decode(String.self, forKey: .url))
        case "opened": self = .opened(req: try c.decode(UInt64.self, forKey: .req), pane: try c.decode(String.self, forKey: .pane), url: try c.decode(String.self, forKey: .url))
        case "window_request":
            let command = try c.decode(String.self, forKey: .command)
            func text(_ key: K) throws -> String { try c.decode(String.self, forKey: key) }
            switch command {
            case "ls": self = .windowRequest(id: try c.decode(UInt64.self, forKey: .id), command: .ls)
            case "new": self = .windowRequest(id: try c.decode(UInt64.self, forKey: .id), command: .new(name: try c.decodeIfPresent(String.self, forKey: .name), space: try c.decodeIfPresent(String.self, forKey: .space)))
            case "rename": self = .windowRequest(id: try c.decode(UInt64.self, forKey: .id), command: .rename(window: try text(.window), name: try text(.name)))
            case "close": self = .windowRequest(id: try c.decode(UInt64.self, forKey: .id), command: .close(window: try text(.window)))
            case "space_move": self = .windowRequest(id: try c.decode(UInt64.self, forKey: .id), command: .spaceMove(space: try text(.space), to: try text(.to)))
            default: self = .unknown("window_request \(command)")
            }
        case "feed_start": self = .feedStart(id: try c.decode(UInt64.self, forKey: .id), pane: try c.decode(String.self, forKey: .pane))
        case "feed_stop": self = .feedStop(id: try c.decode(UInt64.self, forKey: .id))
        case "inspect_pane": self = .inspectPane(id: try c.decode(UInt64.self, forKey: .id), pane: try c.decode(String.self, forKey: .pane), op: try c.decode(String.self, forKey: .action), arg: try c.decodeIfPresent(String.self, forKey: .arg))
        case "render_pane": self = .renderPane(id: try c.decode(UInt64.self, forKey: .id), pane: try c.decode(String.self, forKey: .pane), full: try c.decodeIfPresent(Bool.self, forKey: .full) ?? false)
        case "ok": self = .ok(req: try c.decode(UInt64.self, forKey: .req))
        case "error": self = .error(req: req, term: try c.decodeIfPresent(String.self, forKey: .term), message: try c.decode(String.self, forKey: .message))
        case let other: self = .unknown(other)
        }
    }
}


/// Where `pane_move` puts a pane.
public enum PaneMoveTarget: Sendable, Equatable {
    /// On the `dir` side of `pane`, which may be in any space.
    case beside(pane: String, dir: Dir)
    /// At the end of `space`, as a new split of the whole space.
    case end(space: String)
    /// In a new space made after the pane's own. With `focus` every client is asked to show it.
    case newSpace(name: String? = nil, focus: Bool = false)

    var object: [String: Any] {
        switch self {
        case let .beside(pane, dir): ["kind": "beside", "pane": pane, "dir": dir.rawValue]
        case let .end(space): ["kind": "end", "space": space]
        case let .newSpace(name, focus):
            ["kind": "new_space"]
                .merging(name.map { ["name": $0] } ?? [:]) { a, _ in a }
                .merging(focus ? ["focus": true] : [:]) { a, _ in a }
        }
    }
}

/// A pane that closing would stop something in.
public struct RunningPane: Codable, Equatable, Sendable {
    public let pane: String
    /// The agent's harness when `agent`, else the program's file name.
    public let name: String
    public let agent: Bool?
    public let working: Bool?

    public init(pane: String, name: String, agent: Bool? = nil, working: Bool? = nil) {
        self.pane = pane
        self.name = name
        self.agent = agent
        self.working = working
    }

    /// "Claude Code is still working", as the Mac's close question words it.
    public var line: String {
        let shown = agent == true ? (name == "claude" ? "Claude Code" : name.prefix(1).uppercased() + name.dropFirst()) : name
        return "\(shown) is still \(working == true ? "working" : "running")"
    }
}

/// One process a pane started, as a process list row shows it.
public struct ProcInfo: Codable, Equatable, Sendable, Identifiable {
    public let pid: UInt32
    public let ppid: UInt32
    /// None for a detached process whose pane is unknown or has closed.
    public let pane: String?
    public let agent: String?
    /// The command as run (for a Claude Code Bash-tool shell, the command inside it).
    public let name: String
    public let command: String
    public let cpu: Double
    public let memKb: UInt64
    public let ageSecs: UInt64
    public let cwd: String?
    /// How it came to run: "typed in the terminal", "Bash tool", "LSP", "started by claude".
    public let how: String?
    /// For a process no pane holds any more, what ties it to the space.
    public let detached: String?
    public var id: UInt32 { pid }

    enum CodingKeys: String, CodingKey {
        case pid, ppid, pane, agent, name, command, cpu, cwd, how, detached
        case memKb = "mem_kb", ageSecs = "age_secs"
    }

    public init(pid: UInt32, ppid: UInt32, pane: String?, agent: String? = nil, name: String, command: String,
                cpu: Double, memKb: UInt64, ageSecs: UInt64, cwd: String? = nil, how: String? = nil,
                detached: String? = nil) {
        self.pid = pid; self.ppid = ppid; self.pane = pane; self.agent = agent; self.name = name
        self.command = command; self.cpu = cpu; self.memKb = memKb; self.ageSecs = ageSecs; self.cwd = cwd
        self.how = how; self.detached = detached
    }
}

/// One labelled value in a pane's info, with a line under it saying what it is.
public struct InfoField: Codable, Equatable, Sendable, Identifiable {
    public let label: String
    public let value: String
    public let hint: String?
    public var id: String { label }

    public init(label: String, value: String, hint: String? = nil) {
        self.label = label
        self.value = value
        self.hint = hint
    }
}

/// What one window of a client shows, as that client reported it.
public struct WindowView: Decodable, Sendable, Equatable {
    public let window: String
    public let session: String?
    public let space: String?
    public let pane: String?
}

/// One attached client and its windows (`wheel client ls`).
public struct ClientInfo: Decodable, Sendable, Equatable {
    public let client: String
    public let connection: String
    public let windows: [WindowView]
}
