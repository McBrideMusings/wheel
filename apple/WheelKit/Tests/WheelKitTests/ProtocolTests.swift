import Foundation
import Testing
@testable import WheelKit

/// The shapes below are copied from what wheeld sends (proto/src/lib.rs, serde snake_case).
struct ProtocolTests {
    @Test func knownOpsAreTheOpsTheEncoderSends() throws {
        let source = try String(contentsOf: URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/WheelKit/Protocol.swift"), encoding: .utf8)
        let sent = Set(source.matches(of: /"op": "([a-z_]+)"/).map { String($0.1) })
        #expect(sent.count > 50)
        #expect(ServerOffer.known == sent)
    }

    @Test func lacksNamesTheKnownOpsAServerDidNotList() {
        #expect(ServerOffer.none.lacks.isEmpty)
        let all = ServerOffer(compat: ServerOffer.clientCompat, protocolVersion: 54, ops: ServerOffer.known.union(["newer_op"]))
        #expect(all.lacks.isEmpty)
        let older = ServerOffer(compat: ServerOffer.clientCompat, protocolVersion: 53, ops: ServerOffer.known.subtracting(["agent_send", "agent_fork"]))
        #expect(older.lacks == ["agent_fork", "agent_send"])
    }

    @Test func decodesAndEncodesThePaneFeed() throws {
        #expect(try ClientMsg.feedOfferPhone.json() == #"{"op":"feed_offer_phone"}"#)
        #expect(try ClientMsg.feedEnded(id: 4, message: "not shown").json() == #"{"id":4,"message":"not shown","op":"feed_ended"}"#)
        let start = try JSONDecoder().decode(ServerMsg.self, from: Data(#"{"ev":"feed_start","id":4,"pane":"p1"}"#.utf8))
        guard case .feedStart(4, "p1") = start else { Issue.record("\(start)"); return }
        let stop = try JSONDecoder().decode(ServerMsg.self, from: Data(#"{"ev":"feed_stop","id":4}"#.utf8))
        guard case .feedStop(4) = stop else { Issue.record("\(stop)"); return }
    }

    @Test func encodesClientMessagesWithOpTags() throws {
        #expect(try ClientMsg.termOpen(req: 3, cwd: nil, cols: 80, rows: 24).json() == #"{"cols":80,"op":"term_open","req":3,"rows":24}"#)
        #expect(try ClientMsg.permAnswer(req: 9, id: "p1", choice: "allow").json() == #"{"choice":"allow","id":"p1","op":"perm_answer","req":9}"#)
        #expect(try ClientMsg.termClose(req: 4, id: "t1").json() == #"{"id":"t1","op":"term_close","req":4}"#)
        #expect(try ClientMsg.agentAttach(req: 5, agent: "w1").json() == #"{"agent":"w1","op":"agent_attach","req":5}"#)
        #expect(try ClientMsg.agentSend(req: nil, agent: "w5", text: "hi").json() == #"{"agent":"w5","op":"agent_send","text":"hi"}"#)
        #expect(try ClientMsg.agentCancel(req: 6, agent: "w5").json() == #"{"agent":"w5","op":"agent_cancel","req":6}"#)
        #expect(try ClientMsg.taskStop(req: 7, agent: "w5", task: "bash-1").json() == #"{"agent":"w5","op":"task_stop","req":7,"task":"bash-1"}"#)
        #expect(try ClientMsg.agentUnsend(req: 7, agent: "w5", turn: 3).json() == #"{"agent":"w5","op":"agent_unsend","req":7,"turn":3}"#)
        #expect(try ClientMsg.agentSendNow(req: 9, agent: "w5", turn: 4).json() == #"{"agent":"w5","op":"agent_send_now","req":9,"turn":4}"#)
        #expect(try ClientMsg.agentClearQueue(req: 8, agent: "w5").json() == #"{"agent":"w5","op":"agent_clear_queue","req":8}"#)
        #expect(try ClientMsg.agentDetach(agent: "w5").json() == #"{"agent":"w5","op":"agent_detach"}"#)
        #expect(try ClientMsg.sessionReorder(req: 10, session: "e2", index: 0).json() == #"{"index":0,"op":"session_reorder","req":10,"session":"e2"}"#)
    }

    @Test func voiceLeaseOpsEncodeAndTheirAnswersDecode() throws {
        #expect(try ClientMsg.leaseClaim(req: 1, key: "voice").json() == #"{"key":"voice","op":"lease_claim","req":1}"#)
        #expect(try ClientMsg.leaseRelease(req: 2, key: "voice").json() == #"{"key":"voice","op":"lease_release","req":2}"#)
        #expect(try ClientMsg.agentVoice(req: 3, agent: "w5").json() == #"{"agent":"w5","op":"agent_voice","req":3}"#)
        #expect(try ClientMsg.agentVoice(req: 4, agent: nil).json() == #"{"op":"agent_voice","req":4}"#)
        guard case let .leaseClaimed(req, key, owner) = try ServerMsg.decode(#"{"ev":"lease_claimed","req":1,"key":"voice","owner":"c7"}"#) else { Issue.record("not lease_claimed"); return }
        #expect(req == 1 && key == "voice" && owner == "c7")
        guard case let .lease(held, by) = try ServerMsg.decode(#"{"ev":"lease","key":"voice","owner":null}"#) else { Issue.record("not lease"); return }
        #expect(held == "voice" && by == nil)
        guard case let .voiceSaid(agent, turn, text, done, reply) = try ServerMsg.decode(#"{"ev":"voice_said","agent":"w5","turn":3,"text":"On it.","ms":420}"#) else { Issue.record("not voice_said"); return }
        #expect(agent == "w5" && turn == 3 && text == "On it." && !done && !reply)
        guard case let .voiceSaid(_, _, ended, last, final) = try ServerMsg.decode(#"{"ev":"voice_said","agent":"w5","turn":3,"ms":900,"done":true,"reply":true}"#) else { Issue.record("not voice_said done"); return }
        #expect(ended.isEmpty && last && final)
        guard case let .voiceGone(gone) = try ServerMsg.decode(#"{"ev":"voice_gone","agent":"w5"}"#) else { Issue.record("not voice_gone"); return }
        #expect(gone == "w5")
        let card = try ServerMsg.decode(#"{"ev":"agent","agent":"w5","event":{"kind":"card","card":{"type":"artifact","id":"a1","name":"Diff","scope":"project"}}}"#)
        guard case let .agent(_, stamped) = card else { Issue.record("not agent"); return }
        #expect(stamped.event == .card(.artifact(id: "a1", artifact: ArtifactRef(scope: .project, name: "Diff"), space: nil)))
        let pane = try ServerMsg.decode(#"{"ev":"agent","agent":"w5","event":{"kind":"card","card":{"type":"pane","pane":"p9"}}}"#)
        guard case let .agent(_, paneCard) = pane else { Issue.record("not agent"); return }
        #expect(paneCard.event == .card(.pane("p9")))
        // A card type or an artifact scope this build does not know still decodes, as a card it cannot draw.
        let later = try ServerMsg.decode(#"{"ev":"agent","agent":"w5","event":{"kind":"card","card":{"type":"chart","id":"c1"}}}"#)
        guard case let .agent(_, laterCard) = later else { Issue.record("not agent"); return }
        #expect(laterCard.event == .card(.unknown))
        let scope = try ServerMsg.decode(#"{"ev":"agent","agent":"w5","event":{"kind":"card","card":{"type":"artifact","id":"a2","name":"X","scope":"team"}}}"#)
        guard case let .agent(_, scopeCard) = scope else { Issue.record("not agent"); return }
        #expect(scopeCard.event == .card(.unknown))
    }

    /// The guidance messages as wheeld's serde writes and reads them.
    @Test func guidanceMessagesMatchTheDaemonsSpelling() throws {
        #expect(try ClientMsg.guidanceLs(req: 2, agent: nil).json() == #"{"op":"guidance_ls","req":2}"#)
        #expect(try ClientMsg.guidanceLs(req: 2, agent: "pi").json() == #"{"agent":"pi","op":"guidance_ls","req":2}"#)
        #expect(try ClientMsg.guidancePath(req: 3, agent: nil).json() == #"{"op":"guidance_path","req":3}"#)
        #expect(try ClientMsg.guidancePath(req: 3, agent: "codex").json() == #"{"agent":"codex","op":"guidance_path","req":3}"#)
        let listed = try ServerMsg.decode(#"{"ev":"guidance","req":2,"brief":"B","given":"BG","files":[{"heading":"H","path":"/m/guidance.md","text":""},{"agent":"pi","heading":"P","path":"/m/guidance/pi.md","text":"x"}]}"#)
        guard case let .guidance(req, brief, given, files) = listed else { Issue.record("wrong case"); return }
        #expect(req == 2 && brief == "B" && given == "BG")
        #expect(files.map(\.agent) == [nil, "pi"])
        #expect(files[1] == GuidanceFile(agent: "pi", heading: "P", path: "/m/guidance/pi.md", text: "x"))
        guard case let .guidancePath(_, path) = try ServerMsg.decode(#"{"ev":"guidance_path","req":3,"path":"/m/guidance.md"}"#) else { Issue.record("wrong case"); return }
        #expect(path == "/m/guidance.md")
    }

    /// The built-in messages as wheeld's serde writes and reads them.
    @Test func builtinMessagesMatchTheDaemonsSpelling() throws {
        let update = try JSONSerialization.jsonObject(with: Data(ClientMsg.builtinUpdate(req: 4, name: "sample", onEdited: .keep).json().utf8)) as? [String: Any]
        #expect(update?["op"] as? String == "builtin_update")
        #expect(update?["on_edited"] as? String == "keep")
        let listed = try ServerMsg.decode(#"{"ev":"builtins","req":4,"builtins":[{"name":"sample","shipped_version":2,"installed_version":1,"edited_files":["index.html"]},{"name":"diff","shipped_version":1,"edited_files":[]}]}"#)
        guard case let .builtins(_, builtins) = listed else { Issue.record("not builtins: \(listed)"); return }
        #expect(builtins.map(\.action) == [.update, .install])
        #expect(builtins[0].editedFiles == ["index.html"])
        let edited = try ServerMsg.decode(#"{"ev":"builtin_edited","req":5,"name":"sample","edited":[{"path":"index.html","diff":"-a\n+b\n"}]}"#)
        guard case let .builtinEdited(_, name, files) = edited else { Issue.record("not builtin_edited: \(edited)"); return }
        #expect(name == "sample")
        #expect(files == [EditedFile(path: "index.html", diff: "-a\n+b\n")])
    }

    @Test func aTerminalStreamNamesItsTerminalAndPositionAndReadsWhatItSays() throws {
        #expect(TermStream.target(id: "t1", from: nil) == "/term/t1")
        #expect(TermStream.target(id: "t1", from: TermPosition(epoch: "9f00", offset: 1234)) == "/term/t1?from=9f00.1234")
        let text = #"{"type":"attached","replay_bytes":5,"resumed":true,"at":{"epoch":"a","offset":7},"cols":80,"rows":24}"#
        #expect(try JSONDecoder().decode(TermStreamMsg.self, from: Data(text.utf8)) == .attached(replayBytes: 5, resumed: true, at: TermPosition(epoch: "a", offset: 7), cols: 80, rows: 24))
        #expect(try JSONDecoder().decode(TermStreamMsg.self, from: Data(#"{"type":"exited","code":3}"#.utf8)) == .exited(code: 3))
        #expect(try JSONDecoder().decode(TermStreamMsg.self, from: Data(#"{"type":"exited","code":null}"#.utf8)) == .exited(code: nil))
    }

    @Test func decodesStatusWithPerms() throws {
        let text = #"{"ev":"status","req":1,"version":"0.1.0","uptime_secs":3,"log_path":"/l","agents":[],"terms":[{"id":"t1","pid":5,"cwd":"/tmp","cols":80,"rows":24,"alive":true}],"perms":[{"id":"p1","agent":"w1","title":"rm -rf build","options":[{"id":"a","name":"Allow","kind":"allow_once"}]}]}"#
        guard case let .status(req, _, _, _, terms, perms, spaces, _, _, _, _, _, _, _, _, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == 1)
        #expect(terms.first?.id == "t1")
        #expect(perms.first?.title == "rm -rf build")
        #expect(perms.first?.toolCall == nil)
        #expect(spaces.isEmpty)
    }

    @Test func statusListsTheAgentsAndWhetherTheirProgramsWereFound() throws {
        let base = #"{"ev":"status","req":1,"version":"0.1.0","uptime_secs":3,"log_path":"/l","terms":[],"perms":[],"spaces":[]"#
        let text = base + #","agents":[{"name":"claude","command":"claude","path":"/usr/local/bin/claude","found":true},{"name":"codex","command":"codex","found":false,"why":"codex is not on PATH"}]}"#
        guard case let .status(_, _, _, _, _, _, _, agents, _, _, _, _, _, _, _, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(agents == [
            AgentInfo(name: "claude", command: "claude", path: "/usr/local/bin/claude", found: true),
            AgentInfo(name: "codex", command: "codex", found: false, why: "codex is not on PATH"),
        ])
    }

    @Test func statusCarriesTheShellIntegrationProblem() throws {
        let base = #"{"ev":"status","req":1,"version":"0.1.0","uptime_secs":3,"log_path":"/l","agents":[],"terms":[],"perms":[],"spaces":[]"#
        guard case let .status(_, _, _, _, _, _, _, _, problem, _, _, _, _, _, _, _) = try ServerMsg.decode(base + #","shell_integration":"no wheel"}"#) else { Issue.record("wrong case"); return }
        #expect(problem == "no wheel")
        guard case let .status(_, _, _, _, _, _, _, _, none, _, _, _, _, _, _, _) = try ServerMsg.decode(base + "}") else { Issue.record("wrong case"); return }
        #expect(none == nil)
        guard case let .status(_, _, _, _, _, _, _, _, _, login, _, _, _, _, _, _) = try ServerMsg.decode(base + #","login_path":{"path":"/usr/bin","how":"started with","problem":"zsh hung"}}"#) else { Issue.record("wrong case"); return }
        #expect(login == LoginPath(path: "/usr/bin", how: "started with", problem: "zsh hung"))
        guard case let .status(_, _, _, _, _, _, _, _, _, _, logs, _, _, _, _, _) = try ServerMsg.decode(base + #","logs":{"url":"http://l/push","state":"failing","last_ok_ms":7,"waiting_bytes":512,"error":"refused"}}"#) else { Issue.record("wrong case"); return }
        #expect(logs == LogShipping(url: "http://l/push", state: "failing", lastOkMs: 7, waitingBytes: 512, error: "refused"))
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, host, _, _, _, _) = try ServerMsg.decode(base + #","host":{"exe":"/Users/p/Library/Application Support/Wheel/Server/Current/Wheel Server.app/Contents/MacOS/wheeld","folders":[{"path":"/Users/p/Downloads","allowed":false,"error":"Operation not permitted (os error 1)"},{"path":"/Users/p/Desktop","allowed":true},{"path":"/Users/p/Documents","allowed":false,"waiting":true}]}}"#) else { Issue.record("wrong case"); return }
        #expect(host == HostAccess(exe: "/Users/p/Library/Application Support/Wheel/Server/Current/Wheel Server.app/Contents/MacOS/wheeld", folders: [FolderAccess(path: "/Users/p/Downloads", allowed: false, error: "Operation not permitted (os error 1)"), FolderAccess(path: "/Users/p/Desktop", allowed: true), FolderAccess(path: "/Users/p/Documents", allowed: false, waiting: true)]))
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, named, _, _, _, _) = try ServerMsg.decode(base + #","host":{"exe":"/w","id":"8c1f","name":"dev","color":"teal","platform":"linux_amd64","folders":[]}}"#) else { Issue.record("wrong case"); return }
        #expect(named == HostAccess(exe: "/w", id: "8c1f", name: "dev", color: "teal", platform: "linux_amd64", folders: []))
    }

    /// A server that predates levels reports none: level 0, protocol 1, no ops, and a mismatch.
    @Test func statusCarriesTheOffer() throws {
        let base = #"{"ev":"status","req":1,"version":"0.1.0","uptime_secs":3,"log_path":"/l","agents":[],"terms":[],"perms":[],"spaces":[]"#
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, _, _, _, _, reloads) = try ServerMsg.decode(base + #","reloads":{"p1":7}}"#) else { Issue.record("wrong case"); return }
        #expect(reloads == ["p1": 7])
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, _, old, _, _, _) = try ServerMsg.decode(base + "}") else { Issue.record("wrong case"); return }
        #expect(old == ServerOffer(compat: 0, protocolVersion: 1, ops: []))
        #expect(old.mismatch?.hasPrefix("This Wheel needs a newer wheeld") == true)
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, _, now, _, _, _) = try ServerMsg.decode(base + #","protocol":52,"compat":\#(ServerOffer.clientCompat),"ops":["status","agent_fork"]}"#) else { Issue.record("wrong case"); return }
        #expect(now.mismatch == nil)
        #expect(now.protocolVersion == 52)
        #expect(now.has("agent_fork") && !now.has("pane_reload"))
        #expect(now.quietOps.isEmpty && old.quietOps.isEmpty)
        guard case let .status(_, _, _, _, _, _, _, _, _, _, _, _, quiet, _, _, _) = try ServerMsg.decode(base + #","protocol":52,"compat":\#(ServerOffer.clientCompat),"ops":["file_watch"],"quiet_ops":["file_watch"]}"#) else { Issue.record("wrong case"); return }
        #expect(quiet.quietOps == ["file_watch"])
        #expect(ServerOffer(compat: ServerOffer.clientCompat + 1, protocolVersion: 99, ops: []).mismatch?.hasPrefix("This wheeld is newer than this Wheel") == true)
    }

    /// `watches` is for the CLI and tests; the client decodes the rest of the status past it.
    @Test func decodesStatusCarryingWebPaneWatches() throws {
        let text = #"{"ev":"status","req":2,"version":"0.1.0","uptime_secs":3,"log_path":"/l","agents":[],"terms":[],"perms":[],"spaces":[],"watches":[{"pane":"p2","scope":"project","name":"site","dir":"/tmp/p/.wheel/artifacts/site","watching":"/private/tmp/p","waiting":true}]}"#
        guard case let .status(req, _, logPath, _, _, _, _, _, _, _, _, _, _, _, _, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == 2)
        #expect(logPath == "/l")
    }

    @Test func decodesAPermissionRequestWithItsToolCall() throws {
        guard case let .permRequested(perm) = try ServerMsg.decode(
            #"{"ev":"perm_requested","perm":{"id":"p2","agent":"w1","title":"rm -rf build","options":[],"tool_call":"call-1"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(perm.toolCall == "call-1")
    }

    @Test func decodesAModeTheAgentChangedItself() throws {
        guard case let .agent(_, mode) = try ServerMsg.decode(#"{"ev":"agent","agent":"w1","event":{"kind":"mode","mode":"plan"}}"#)
        else { Issue.record("wrong case"); return }
        #expect(mode.event == .mode("plan"))
        var t = Transcript()
        t.apply(mode)
        #expect(t.rows.map(\.kind) == [.mode("plan")])
    }

    @Test func decodesThoughts() throws {
        guard case let .agent(_, thought) = try ServerMsg.decode(#"{"ev":"agent","agent":"w1","event":{"kind":"thought","text":"hmm"}}"#)
        else { Issue.record("wrong case"); return }
        #expect(thought.event == .thought("hmm"))
    }

    @Test func decodesToolContentAndItsReplacement() throws {
        guard case let .agent(_, call) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"kind":"tool_call","id":"call-2","title":"Edit src/a.rs","tool_kind":"edit","status":"pending","content":[{"type":"text","text":"editing a.rs"},{"type":"diff","path":"src/a.rs","old_text":"one\n","new_text":"two\n"}]}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(call.event == .toolCall(id: "call-2", title: "Edit src/a.rs", kind: "edit", status: "pending",
                                  content: [.text("editing a.rs"), .diff(path: "src/a.rs", oldText: "one\n", newText: "two\n")]))
        guard case let .agent(_, update) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"kind":"tool_update","id":"call-2","status":"completed","content":[{"type":"diff","path":"new.rs","new_text":"x"},{"type":"hologram"}]}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(update.event == .toolUpdate(id: "call-2", title: nil, status: "completed",
                                      content: [.diff(path: "new.rs", oldText: nil, newText: "x"), .other("hologram")]))
        // Without content, a call has none and an update leaves the row's content alone.
        guard case let .agent(_, bare) = try ServerMsg.decode(#"{"ev":"agent","agent":"w1","event":{"kind":"tool_update","id":"c1","status":"failed"}}"#) else {
            Issue.record("wrong case"); return
        }
        #expect(bare.event == .toolUpdate(id: "c1", title: nil, status: "failed", content: nil))
        guard case let .agent(_, exited) = try ServerMsg.decode(#"{"ev":"agent","agent":"w1","event":{"kind":"tool_update","id":"c1","status":"failed","exit_code":2}}"#) else {
            Issue.record("wrong case"); return
        }
        #expect(exited.event == .toolUpdate(id: "c1", title: nil, status: "failed", content: nil, exitCode: 2))
        guard case let .agent(_, plain) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"kind":"tool_call","id":"c1","title":"ls","tool_kind":"execute","status":"pending"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(plain.event == .toolCall(id: "c1", title: "ls", kind: "execute", status: "pending", content: []))
        guard case let .agent(_, described) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"kind":"tool_call","id":"c2","title":"Run the tests","tool_kind":"execute","status":"pending","detail":"cargo test"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(described.event == .toolCall(id: "c2", title: "Run the tests", kind: "execute", status: "pending", content: [], detail: "cargo test"))
    }

    @Test func encodesSpaceOps() throws {
        #expect(try ClientMsg.spaceCreate(req: 1, cwd: "/tmp", focus: false).json() == #"{"cwd":"\/tmp","op":"space_create","req":1}"#)
        #expect(try ClientMsg.spaceCreate(req: 1, cwd: nil, focus: false).json() == #"{"op":"space_create","req":1}"#)
        #expect(try ClientMsg.paneSetDir(req: 2, pane: "p3", dir: "/tmp").json() == #"{"dir":"\/tmp","op":"pane_set_dir","pane":"p3","req":2}"#)
        #expect(try ClientMsg.spaceCreate(req: 1, cwd: "/tmp", focus: true).json() == #"{"cwd":"\/tmp","focus":true,"op":"space_create","req":1}"#)
        #expect(try ClientMsg.dirRecent(req: 2).json() == #"{"op":"dir_recent","req":2}"#)
        let recent = try ServerMsg.decode(#"{"ev":"dir_recent","req":2,"dirs":[{"dir":"/tmp/b","opened_ms":9},{"dir":"/tmp/a","opened_ms":4}]}"#)
        guard case let .dirRecent(2, dirs) = recent else { Issue.record("not dir_recent: \(recent)"); return }
        #expect(dirs == [RecentDir(dir: "/tmp/b", openedMs: 9), RecentDir(dir: "/tmp/a", openedMs: 4)])
        #expect(try ClientMsg.focus(req: nil, space: nil, pane: "p2").json() == #"{"op":"focus","pane":"p2"}"#)
        #expect(try ClientMsg.view(req: nil, window: "phone", space: "s1", pane: "p2").json() == #"{"op":"view","pane":"p2","space":"s1","window":"phone"}"#)
        #expect(try ClientMsg.view(req: 4, window: "w1", space: nil, pane: nil).json() == #"{"op":"view","req":4,"window":"w1"}"#)
        #expect(try ClientMsg.clientLs(req: 5).json() == #"{"op":"client_ls","req":5}"#)
        #expect(try ClientMsg.paneSwap(req: 3, pane: "p1", with: "p2").json() == #"{"op":"pane_swap","pane":"p1","req":3,"with":"p2"}"#)
        #expect(try ClientMsg.paneMove(req: 4, pane: "p1", to: .beside(pane: "p2", dir: .up)).json() == #"{"op":"pane_move","pane":"p1","req":4,"to":{"dir":"up","kind":"beside","pane":"p2"}}"#)
        #expect(try ClientMsg.paneMove(req: 5, pane: "p1", to: .end(space: "s2")).json() == #"{"op":"pane_move","pane":"p1","req":5,"to":{"kind":"end","space":"s2"}}"#)
        #expect(try ClientMsg.paneMove(req: 6, pane: "p1", to: .newSpace()).json() == #"{"op":"pane_move","pane":"p1","req":6,"to":{"kind":"new_space"}}"#)
        #expect(try ClientMsg.paneMove(req: 7, pane: "p1", to: .newSpace(name: "x", focus: true)).json() == #"{"op":"pane_move","pane":"p1","req":7,"to":{"focus":true,"kind":"new_space","name":"x"}}"#)
        #expect(try ClientMsg.paneSplit(req: 2, pane: "p2", dir: .right, focus: false).json() == #"{"dir":"right","op":"pane_split","pane":"p2","req":2}"#)
        #expect(try ClientMsg.paneSplit(req: 2, pane: "p2", dir: nil, focus: false).json() == #"{"op":"pane_split","pane":"p2","req":2}"#)
        #expect(try ClientMsg.paneSplit(req: 2, pane: "p2", dir: .right, focus: true).json() == #"{"dir":"right","focus":true,"op":"pane_split","pane":"p2","req":2}"#)
        #expect(try ClientMsg.paneSetKind(req: nil, pane: "p2", kind: .terminal).json() == #"{"kind":"terminal","op":"pane_set_kind","pane":"p2"}"#)
        #expect(try ClientMsg.splitRatio(req: nil, split: "x3", ratio: 0.25).json() == #"{"op":"split_ratio","ratio":0.25,"split":"x3"}"#)
    }

    /// A pane kind this build lacks (wheel-0py) decodes as unknown with every field kept.
    @Test func decodesSpacesWithASplitAndAnUnknownPane() throws {
        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","focus":"p2","root":{"node":"split","id":"x3","axis":"horizontal","ratio":0.3,"a":{"node":"pane","id":"p2","kind":"terminal","term":"t1"},"b":{"node":"pane","id":"p9","kind":"hologram","depth":3}}}]}"#
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(spaces.first?.focus == "p2", "the daemon sends no focus; a client starts at the first pane")
        #expect(spaces.first?.root == .split(id: "x3", axis: .horizontal, ratio: 0.3,
                                            a: .pane(id: "p2", kind: .terminal(term: "t1")),
                                            b: .pane(id: "p9", kind: .unknown(kind: "hologram", raw: ["kind": .string("hologram"), "depth": .number(3)]))))
        // A known kind missing its fields is unsupported too, not a reason to drop the frame.
        let broken = try JSONDecoder().decode(Node.self, from: Data(#"{"node":"pane","id":"p4","kind":"terminal"}"#.utf8))
        #expect(broken == .pane(id: "p4", kind: .unknown(kind: "terminal", raw: ["kind": .string("terminal")])))
    }

    /// A browser pane carries the page it is on; one with no `url` is a pane this build cannot
    /// draw rather than a browser on nothing.
    @Test func decodesABrowserPane() throws {
        let one = try JSONDecoder().decode(Node.self, from: Data(#"{"node":"pane","id":"p3","kind":"browser","url":"https://example.com/x"}"#.utf8))
        #expect(one == .pane(id: "p3", kind: .browser(url: "https://example.com/x")))
        guard case let .pane(_, kind) = one else { Issue.record("wrong case"); return }
        #expect(kind.name == "browser")
        let bare = try JSONDecoder().decode(Node.self, from: Data(#"{"node":"pane","id":"p4","kind":"browser"}"#.utf8))
        #expect(bare == .pane(id: "p4", kind: .unknown(kind: "browser", raw: ["kind": .string("browser")])))
    }


    /// Pairing: the token the daemon issues, the devices it lists, and the credential a phone is
    /// handed as its connection's first frame.
    @Test func decodesThePairingFrames() throws {
        let pairing = try ServerMsg.decode(#"{"ev":"pairing","req":4,"token":"abc","expires_ms":1700000300000}"#)
        guard case let .pairing(req, token, expires) = pairing else { Issue.record("wrong case"); return }
        #expect((req, token, expires) == (4, "abc", 1_700_000_300_000))
        let devices = try ServerMsg.decode(#"{"ev":"devices_changed","devices":[{"id":"d1","name":"iPhone","paired_ms":5,"last_seen_ms":9,"connected":1}]}"#)
        guard case let .devicesChanged(list) = devices else { Issue.record("wrong case"); return }
        #expect(list == [DeviceInfo(id: "d1", name: "iPhone", pairedMs: 5, lastSeenMs: 9, connected: 1)])
        let paired = try ServerMsg.decode(#"{"ev":"paired","device":"d1","credential":"secret","server":"8c1f"}"#)
        guard case let .paired(device, credential, server) = paired else { Issue.record("wrong case"); return }
        #expect((device, credential, server) == ("d1", "secret", "8c1f"))
        // An older wheeld names no server.
        guard case let .paired(_, _, none) = try ServerMsg.decode(#"{"ev":"paired","device":"d1","credential":"secret"}"#) else { Issue.record("wrong case"); return }
        #expect(none == nil)
    }

    @Test func registersThePushToken() throws {
        #expect(try ClientMsg.pushRegister(req: 3, token: "ab12").json() == #"{"op":"push_register","req":3,"token":"ab12"}"#)
    }

    @Test func registersLiveActivityTokens() throws {
        let start = try JSONSerialization.jsonObject(with: Data(ClientMsg.activityRegister(req: 4, token: "cd34", session: nil).json().utf8)) as? [String: AnyHashable]
        #expect(start == ["op": "activity_register", "req": 4, "token": "cd34"])
        let running = try JSONSerialization.jsonObject(with: Data(ClientMsg.activityRegister(req: nil, token: "ef56", session: "n1").json().utf8)) as? [String: AnyHashable]
        #expect(running == ["op": "activity_register", "token": "ef56", "session": "n1"])
    }

    /// The daemon asks for a pane drawn with `render_pane`; the picture goes to `PUT /render/<id>`,
    /// a refusal on the socket, each with the same id.
    @Test func rendersAPaneOnRequest() throws {
        guard case let .renderPane(id, pane, full) = try ServerMsg.decode(#"{"ev":"render_pane","id":4,"pane":"p6","full":true}"#)
        else { Issue.record("wrong case"); return }
        #expect(id == 4 && pane == "p6" && full)
        #expect(try ClientMsg.renderOffer.json() == #"{"kind":"phone","op":"render_offer"}"#)
        let daemon = try #require(URL(string: "wss://mac.example:7421/ws?token=x"))
        #expect(Renders.address(daemon: daemon, id: 4, film: nil).absoluteString == "https://mac.example:7421/render/4")
        #expect(Renders.address(daemon: daemon, id: 7, film: (31, 2004)).absoluteString == "https://mac.example:7421/render/7?frames=31&millis=2004")
        #expect(try ClientMsg.renderRefused(id: 4, message: RenderRefusal.notShown).json()
                == #"{"id":4,"message":"not shown","op":"render_refused"}"#)
    }

    /// A drawn diagram's reply names its PNG on the daemon's machine; the bytes are read over HTTP.
    @Test func aDiagramReplyNamesItsPicture() throws {
        guard case let .diagram(req, drawing) = try ServerMsg.decode(#"{"ev":"diagram","req":3,"path":"/w/drawings/ab.png","width":20,"height":10}"#)
        else { Issue.record("wrong case"); return }
        #expect(req == 3 && drawing == DiagramDrawing(path: "/w/drawings/ab.png", width: 20, height: 10))
    }

    /// `inspect_pane` asks for eval, dom or a selector shot; text answers carry the request's id.
    @Test func inspectsABrowserPaneOnRequest() throws {
        guard case let .inspectPane(id, pane, op, arg) = try ServerMsg.decode(#"{"ev":"inspect_pane","id":5,"pane":"p6","action":"dom","arg":"h1"}"#)
        else { Issue.record("wrong case"); return }
        #expect(id == 5 && pane == "p6" && op == "dom" && arg == "h1")
        #expect(try ClientMsg.paneBrowserOpen(req: 7, pane: "p6", text: "example.com", on: "phone").json()
                == #"{"on":"phone","op":"pane_browser_open","pane":"p6","req":7,"text":"example.com"}"#)
        #expect(try ClientMsg.paneHome(req: 9, pane: "p6", url: "example.com").json()
                == #"{"op":"pane_home","pane":"p6","req":9,"url":"example.com"}"#)
        #expect(try ClientMsg.paneHome(req: 10, pane: "p6").json() == #"{"op":"pane_home","pane":"p6","req":10}"#)
        guard case let .paneHome(req, pane, home) = try ServerMsg.decode(#"{"ev":"pane_home","req":9,"pane":"p6","url":"https://example.com/h"}"#)
        else { Issue.record("wrong case"); return }
        #expect(req == 9 && pane == "p6" && home == "https://example.com/h")
        #expect(try ClientMsg.paneBrowserOpen(req: 8, pane: "p6", text: "example.com").json()
                == #"{"op":"pane_browser_open","pane":"p6","req":8,"text":"example.com"}"#)
        #expect(try ClientMsg.inspected(id: 5, text: "2").json() == #"{"id":5,"op":"inspected","text":"2"}"#)
    }

    @Test func decodesAgentEvents() throws {
        guard case let .agentAttached(_, agent, state, events, _, _, _) = try ServerMsg.decode(
            #"{"ev":"agent_attached","agent":"w5","state":{"phase":"ready"},"events":[{"kind":"user","turn":1,"text":"hi"},{"kind":"turn_start","turn":1},{"kind":"text","text":"hello"},{"kind":"turn_end","turn":1,"stop_reason":"end_turn"},{"kind":"error","message":"agent exited"}],"now":1000}"#
        ) else { Issue.record("wrong case"); return }
        #expect(agent == "w5")
        #expect(state == .ready)
        guard case let .agentQueued(req, queued, turn) = try ServerMsg.decode(#"{"ev":"agent_queued","req":3,"agent":"w5","turn":2}"#),
              case let .agentStateChanged(changed, busy) = try ServerMsg.decode(
                  #"{"ev":"agent_state_changed","agent":"w1","state":{"phase":"busy","queued":1}}"#)
        else { Issue.record("wrong case"); return }
        #expect(req == 3 && queued == "w5" && turn == 2)
        guard case let .agentTyped(typedReq, typed) = try ServerMsg.decode(#"{"ev":"agent_typed","req":4,"pane":"p2","agent":"codex","queued":false}"#)
        else { Issue.record("wrong case"); return }
        #expect(typedReq == 4 && typed == "codex")
        #expect(changed == "w1" && busy == .busy(queued: 1))
        guard case let .agentStateChanged(_, gaveUp) = try ServerMsg.decode(
            #"{"ev":"agent_state_changed","agent":"w5","state":{"phase":"gave_up","tries":5,"message":"x is not a directory"}}"#)
        else { Issue.record("wrong case"); return }
        #expect(gaveUp == .gaveUp(tries: 5, message: "x is not a directory"))
        #expect(gaveUp.label == "Gave up after 5 tries: x is not a directory")
        guard case let .agentStateChanged(_, switching) = try ServerMsg.decode(
            #"{"ev":"agent_state_changed","agent":"w5","state":{"phase":"switching"}}"#)
        else { Issue.record("wrong case"); return }
        #expect(switching == .switching && switching.label == "Switching to the terminal")
        #expect(events.map(\.event) == [.user(turn: 1, text: "hi"), .turnStart(turn: 1), .text("hello"), .turnEnd(turn: 1, stopReason: "end_turn"), .error(turn: nil, message: "agent exited")])
    }

    @Test func decodesANoticeEvent() throws {
        guard case let .agent(_, stamped) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"kind":"notice","text":"Background command \"build\" completed (exit code 0)"}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(stamped.event == .notice("Background command \"build\" completed (exit code 0)"))
    }

    /// The daemon's stamp sits beside the event's fields; replayed history has none.
    @Test func decodesWhenTheDaemonRecordedAnEvent() throws {
        guard case let .agent(_, stamped) = try ServerMsg.decode(
            #"{"ev":"agent","agent":"w1","event":{"at":1760000000500,"kind":"turn_start","turn":2}}"#
        ) else { Issue.record("wrong case"); return }
        #expect(stamped.event == .turnStart(turn: 2))
        #expect(stamped.at == Date(timeIntervalSince1970: 1_760_000_000.5))
        guard case let .agent(_, replayed) = try ServerMsg.decode(#"{"ev":"agent","agent":"w1","event":{"kind":"text","text":"hi"}}"#)
        else { Issue.record("wrong case"); return }
        #expect(replayed.at == nil)
    }

    @Test func decodesErrorsWithAndWithoutATerminal() throws {
        guard case let .error(req, term, message) = try ServerMsg.decode(#"{"ev":"error","term":"t-missing","message":"no terminal t-missing"}"#) else { Issue.record("wrong case"); return }
        #expect(req == nil && term == "t-missing" && message == "no terminal t-missing")
        guard case let .error(req, term, _) = try ServerMsg.decode(#"{"ev":"error","req":4,"message":"no space s9"}"#) else { Issue.record("wrong case"); return }
        #expect(req == 4 && term == nil)
    }

    @Test func unknownEventsDoNotFail() throws {
        guard case let .unknown(ev) = try ServerMsg.decode(#"{"ev":"something_new","x":1}"#) else { Issue.record("wrong case"); return }
        #expect(ev == "something_new")
    }

    @Test func decodesTheConfigOptionsAnAgentOffers() throws {
        let json = #"""
        {"ev":"agent_config","agent":"w1","options":[
          {"id":"model","name":"Model","category":"model","description":"Which model","type":"select","current":"sonnet",
           "choices":[{"value":"sonnet","name":"Sonnet"},{"value":"haiku","name":"Haiku","description":"Fastest"}]},
          {"id":"fast","name":"Fast mode","category":"model_config","type":"boolean","current":true,"next_turn":true},
          {"id":"dial","name":"Dial","type":"something_new"}]}
        """#
        guard case let .agentConfig(agent, options) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(agent == "w1")
        #expect(options.map(\.id) == ["model", "fast", "dial"])

        guard case let .select(current, choices) = options[0].kind else { Issue.record("model is not a select"); return }
        #expect(current == "sonnet")
        #expect(choices.map(\.value) == ["sonnet", "haiku"])
        #expect(choices[1].description == "Fastest")
        // The control shows the choice's name, not the raw value the agent matches on.
        #expect(options[0].currentLabel == "Sonnet")

        #expect(options[1].kind == .boolean(current: true))
        #expect(options[1].currentLabel == "On")
        // Only an option the agent takes at a turn's start says so; one that omits the field does not.
        #expect(options[1].nextTurn)
        #expect(!options[0].nextTurn)

        // A control kind this version does not know still arrives, so the card can show that the
        // agent has one rather than silently dropping it.
        #expect(options[2].kind == .unknown)
        #expect(options[2].currentLabel == nil)
    }

    /// An agent that offers no controls, and one too old to send the field at all, both decode.
    @Test func anAttachWithoutConfigOptionsDecodes() throws {
        let json = #"{"ev":"agent_attached","agent":"w1","state":{"phase":"ready"},"events":[],"now":1000}"#
        guard case let .agentAttached(_, _, _, _, config, _, _) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(config.isEmpty)
    }

    /// `now` is the daemon's clock in milliseconds, read as a date.
    @Test func anAttachCarriesTheDaemonsClock() throws {
        let json = #"{"ev":"agent_attached","agent":"w1","state":{"phase":"ready"},"events":[],"now":1700000000500}"#
        guard case let .agentAttached(_, _, _, _, _, _, now) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(now == Date(timeIntervalSince1970: 1_700_000_000.5))
    }

    /// A malformed option must not take the frame down with it: config options ride inside
    /// `agent_attached`, so throwing here would drop the transcript and the agent's state.
    @Test func aMalformedConfigOptionDoesNotDropTheWholeMessage() throws {
        let json = #"""
        {"ev":"agent_attached","agent":"w1","state":{"phase":"ready"},"now":1000,
         "events":[{"kind":"text","text":"still here"}],
         "config":[
           {"id":"a","name":"A select with no current","type":"select","choices":[{"value":"x","name":"X"}]},
           {"id":"b","name":"A boolean that is not one","type":"boolean","current":"yes"},
           {"id":"c","name":"Fine","type":"select","current":"x","choices":[{"value":"x","name":"X"}]}]}
        """#
        guard case let .agentAttached(_, _, state, events, config, _, _) = try ServerMsg.decode(json) else {
            Issue.record("wrong case"); return
        }
        #expect(state == .ready)
        #expect(events.count == 1)
        #expect(config.map(\.id) == ["a", "b", "c"])
        #expect(config[0].kind == .unknown)
        #expect(config[1].kind == .unknown)
        #expect(config[2].kind == .select(current: "x", choices: [ConfigChoice(value: "x", name: "X", description: nil)]))
    }

    @Test func encodesAConfigSet() throws {
        let json = try ClientMsg.agentConfigSet(req: 7, agent: "w1", config: "model", value: "haiku").json()
        #expect(json == #"{"agent":"w1","config":"model","op":"agent_config_set","req":7,"value":"haiku"}"#)
    }

    @Test func paneInfoCarriesTheLoginAndItsAccount() throws {
        let json = #"{"ev":"pane_info","req":4,"pane":"p2","kind":"agent","fields":[{"label":"Directory","value":"/w"}],"login":{"dir":"/h/.claude-work","account":{"id":"ab12cd34","name":".claude-work","dirs":["/h/.claude-work"],"usage":{"kind":"fresh","reading":{"windows":[{"id":"weekly","label":"Weekly","pct":71,"length_secs":604800}],"read_at":5},"source":"s"}}}}"#
        guard case let .paneInfo(_, _, _, _, login) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(login?.dir == "/h/.claude-work")
        #expect(login?.account?.usage.reading?.window("weekly")?.pct == 71)
        guard case let .paneInfo(_, _, _, _, none) = try ServerMsg.decode(#"{"ev":"pane_info","req":4,"pane":"p2","kind":"web","fields":[]}"#) else { Issue.record("wrong case"); return }
        #expect(none == nil)
    }

    @Test func decodesATitleAndAPaneInfo() throws {
        guard case let .agentTitle(agent, title) = try ServerMsg.decode(#"{"ev":"agent_title","agent":"w1","title":"Run an improve critique"}"#) else { Issue.record("wrong case"); return }
        #expect(agent == "w1")
        #expect(title == "Run an improve critique")
        let info = #"{"ev":"pane_info","req":3,"pane":"p2","kind":"agent","fields":[{"label":"Agent","value":"w1","hint":"Wheel's name"},{"label":"Pane","value":"p2"}]}"#
        guard case let .paneInfo(req, pane, kind, fields, _) = try ServerMsg.decode(info) else { Issue.record("wrong case"); return }
        #expect(req == 3)
        #expect(pane == "p2")
        #expect(kind == "agent")
        #expect(fields == [InfoField(label: "Agent", value: "w1", hint: "Wheel's name"), InfoField(label: "Pane", value: "p2")])
        #expect(try ClientMsg.paneInfo(req: 3, pane: "p2").json() == #"{"op":"pane_info","pane":"p2","req":3}"#)
    }

    @Test func asksWhatIsRunningAndReadsTheAnswer() throws {
        #expect(try ClientMsg.paneChangeDir(req: 6, pane: "p1", dir: "/w", force: true).json() == #"{"dir":"\/w","force":true,"op":"pane_change_dir","pane":"p1","req":6}"#)
        #expect(try ClientMsg.paneRunning(req: 5, panes: ["p1"]).json() == #"{"op":"pane_running","panes":["p1"],"req":5}"#)
        #expect(try ClientMsg.paneReload(req: 6, pane: "p1").json() == #"{"op":"pane_reload","pane":"p1","req":6}"#)
        #expect(try ClientMsg.paneReload(req: 7, pane: "p1", set: ["CODEX_HOME": ""]).json() == #"{"op":"pane_reload","pane":"p1","req":7,"set":{"CODEX_HOME":""}}"#)
        for kind in ["plugin", "files", "settings"] { #expect(PaneKind.unknown(kind: kind, raw: [:]).offersReload) }
        #expect(!PaneKind.unknown(kind: "later", raw: [:]).offersReload)
        #expect(!PaneKind.empty.offersReload && !PaneKind.browser(url: "").offersReload)
        let reply = #"{"ev":"panes_running","req":5,"running":[{"pane":"p1","name":"claude","agent":true,"working":true},{"pane":"p2","name":"vim"}]}"#
        guard case let .panesRunning(req, running) = try ServerMsg.decode(reply) else { Issue.record("wrong case"); return }
        #expect(req == 5)
        #expect(running.map(\.line) == ["Claude Code is still working", "vim is still running"])
    }

    @Test func decodesAProcessListAndEncodesItsRequests() throws {
        let list = #"{"ev":"procs","req":4,"space":"s1","procs":[{"pid":812,"ppid":800,"pane":"p2","agent":"claude","name":"sleep","command":"sleep 30","cpu":1.5,"mem_kb":2048,"age_secs":9,"cwd":"/tmp"}]}"#
        guard case let .procs(req, space, procs) = try ServerMsg.decode(list) else { Issue.record("wrong case"); return }
        #expect(req == 4)
        #expect(space == "s1")
        #expect(procs == [ProcInfo(pid: 812, ppid: 800, pane: "p2", agent: "claude", name: "sleep", command: "sleep 30", cpu: 1.5, memKb: 2048, ageSecs: 9, cwd: "/tmp")])
        #expect(try ClientMsg.spaceProcs(req: 4, space: "s1").json() == #"{"op":"space_procs","req":4,"space":"s1"}"#)
        #expect(try ClientMsg.procStop(req: 5, space: "s1", pid: 812, force: true).json() == #"{"force":true,"op":"proc_stop","pid":812,"req":5,"space":"s1"}"#)
    }

    @Test func decodesANoticeGoingUpAndComingDown() throws {
        let up = #"{"ev":"agent_notice","agent":"w1","notice":"agent ended: could not reopen that conversation, so this is a new one"}"#
        guard case let .agentNotice(agent, notice) = try ServerMsg.decode(up) else { Issue.record("wrong case"); return }
        #expect(agent == "w1")
        #expect(notice == "agent ended: could not reopen that conversation, so this is a new one")
        guard case let .agentNotice(_, down) = try ServerMsg.decode(#"{"ev":"agent_notice","agent":"w1"}"#) else { Issue.record("wrong case"); return }
        #expect(down == nil)
    }

    @Test func decodesAToastAndItsClearing() throws {
        guard case let .toast(id, level, text, pane) = try ServerMsg.decode(#"{"ev":"toast","id":"n1","level":"error","text":"it broke","pane":"p4"}"#) else { Issue.record("wrong case"); return }
        #expect(id == "n1" && level == .error && text == "it broke" && pane == "p4")
        guard case let .toast(_, news, _, bare) = try ServerMsg.decode(#"{"ev":"toast","id":"n2","level":"notice","text":"hi"}"#) else { Issue.record("wrong case"); return }
        #expect(news == .notice && bare == nil)
        #expect(throws: DecodingError.self) { try ServerMsg.decode(#"{"ev":"toast","id":"n3","level":"loud","text":"hi"}"#) }
        guard case let .toastClear(gone) = try ServerMsg.decode(#"{"ev":"toast_clear","id":"n1"}"#) else { Issue.record("wrong case"); return }
        #expect(gone == "n1")
    }

    @Test func stoppingDecodes() throws {
        guard case .stopping = try ServerMsg.decode(#"{"ev":"stopping"}"#) else { Issue.record("wrong case"); return }
    }

    @Test func aTerminalPanesAgentCarriesItsContextUse() throws {
        let with = #"{"node":"pane","id":"p2","kind":"terminal","term":"t1","agent":{"name":"claude","conversation":"s","context":{"used":74100,"size":200000}}}"#
        guard case let .pane(_, .terminal(_, agent)) = try JSONDecoder().decode(Node.self, from: Data(with.utf8)) else { Issue.record("wrong case"); return }
        #expect(agent?.context == ContextUse(used: 74_100, size: 200_000))
        let without = #"{"node":"pane","id":"p2","kind":"terminal","term":"t1","agent":{"name":"claude","conversation":"s"}}"#
        guard case let .pane(_, .terminal(_, bare)) = try JSONDecoder().decode(Node.self, from: Data(without.utf8)) else { Issue.record("wrong case"); return }
        #expect(bare?.context == nil)
    }

    @Test func decodesTheContextUseGoingUpAndBeingCleared() throws {
        let up = #"{"ev":"agent_context","agent":"w3","context":{"used":53000,"size":200000}}"#
        guard case let .agentContext(agent, context) = try ServerMsg.decode(up) else { Issue.record("wrong case"); return }
        #expect(agent == "w3")
        #expect(context == ContextUse(used: 53_000, size: 200_000))
        #expect(context?.percent == 27)
        #expect(context?.shortText == "27%")
        #expect(context?.rawText == "53K / 200K")
        #expect(context?.text(raw: true) == "53K / 200K")
        #expect(context?.text(raw: false) == "27%")
        #expect(ContextUse(used: 420_110, size: 1_000_000).rawText == "420K / 1M")
        #expect(ContextUse(used: 135_935, size: 1_000_000).rawText == "136K / 1M")
        #expect(ContextUse(used: 135_935, size: 1_000_000).shortText == "14%")
        #expect(ContextUse(used: 950, size: 200_000).rawText == "950 / 200K")
        #expect(context?.helpText == "Context window: 53,000 of 200,000 tokens used (27%)")
        guard case let .agentContext(_, cleared) = try ServerMsg.decode(#"{"ev":"agent_context","agent":"w3"}"#) else { Issue.record("wrong case"); return }
        #expect(cleared == nil)
    }

    @Test func decodesFinishedTasksWithHowEachEnded() throws {
        let json = #"{"ev":"agent_footer","agent":"w3","footer":{"directory":"/p","finished":[{"id":"bash-1","kind":"shell","name":"Build","started_ms":1000,"end":{"status":"failed","exit_code":2,"ended_ms":39000}},{"id":"a1","kind":"agent","name":"find","started_ms":1000,"end":{"status":"completed","ended_ms":5000}},{"id":"b2","kind":"shell","name":"x","started_ms":1000,"end":{"status":"later_word","ended_ms":2000}}]}}"#
        guard case let .agentFooter(_, footer) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(footer.tasks.isEmpty && footer.finished.count == 3)
        #expect(!footer.stopsTasks)
        guard case let .agentFooter(_, stopping) = try ServerMsg.decode(#"{"ev":"agent_footer","agent":"w3","footer":{"directory":"/p","stops_tasks":true}}"#) else { Issue.record("wrong case"); return }
        #expect(stopping.stopsTasks)
        #expect(footer.finished[0].end == RunningTask.End(status: .failed, exitCode: 2, endedMs: 39000))
        #expect(footer.finished[0].end?.label == "Failed · exit 2")
        #expect(footer.finished[1].end?.label == "Completed")
        // A status this build does not know reads as Ended rather than failing the footer.
        #expect(footer.finished[2].end?.status == .ended)
        #expect(RunningTask.End(status: .completed, exitCode: 0, endedMs: 1).label == "Completed")
        #expect(RunningTask.End(status: .stopped, endedMs: 1).label == "Stopped")
    }

    @Test func decodesTheFooterAndItsRunningTasks() throws {
        let json = #"{"ev":"agent_footer","agent":"w3","footer":{"directory":"/p","branch":"main","added":3,"removed":1,"tasks":[{"id":"bash-1","kind":"shell","name":"Build","command":"make","call":"c1","started_ms":1000,"output_path":"/t/b.output","tail":["a","b"],"output_bytes":4,"last_output_ms":2000,"percent":42},{"id":"a1","kind":"agent","name":"Explore: find","started_ms":1000,"tool_uses":2,"last_tool":"Bash","tokens":26666},{"id":"a2","kind":"agent","name":"review","started_ms":1000}]}}"#
        guard case let .agentFooter(agent, footer) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(agent == "w3")
        let shell = footer.tasks[0]
        #expect(shell.call == "c1" && shell.tail == ["a", "b"] && shell.latest == "b")
        #expect(footer.tasks[1].latest == "2 tool calls · last: Bash · 26.7k tokens")
        #expect(footer.tasks[2].latest == "started")
        // Elapsed from the start; quiet only for a shell, only after five minutes without output.
        let now = Date(timeIntervalSince1970: 2 + 299)
        #expect(shell.elapsed(at: now) == 300)
        #expect(shell.quiet(at: now) == nil)
        #expect(shell.quiet(at: Date(timeIntervalSince1970: 2 + 420)) == 420)
        #expect(footer.tasks[1].quiet(at: Date(timeIntervalSince1970: 99_999)) == nil)
        let decoded = try JSONDecoder().decode([RunningTask].self, from: Data(#"[{"id":"t","percent":42},{"id":"u"}]"#.utf8))
        #expect(decoded.map(\.percent) == [42, nil])
        // A workflow is known by its phases before its first agent, and is never listed as a subagent.
        let agents = try JSONDecoder().decode([RunningTask].self, from: Data(#"[{"id":"a","kind":"agent"},{"id":"b","kind":"agent","phases":["Assess"]},{"id":"c","kind":"agent","steps":[]}]"#.utf8))
        #expect(agents.map(\.isSubagent) == [true, false, false])
        #expect(RunningTask.clock(2412) == "40:12" && RunningTask.clock(3725) == "1:02:05")
        guard case let .agentFooter(_, bare) = try ServerMsg.decode(#"{"ev":"agent_footer","agent":"w3","footer":{"directory":"/p"}}"#) else { Issue.record("wrong case"); return }
        #expect(bare.tasks.isEmpty && bare.home == nil)
        // The home the agent runs with arrives on the footer, and the directory is shown against it.
        let mine = NSHomeDirectory()
        guard case let .agentFooter(_, homed) = try ServerMsg.decode(#"{"ev":"agent_footer","agent":"w3","footer":{"directory":"/p","home":"\#(mine)/.claude-work"}}"#) else { Issue.record("wrong case"); return }
        #expect(homed.home == mine + "/.claude-work")
        #expect(AgentInfo.shownHome(own: homed.home, of: "claude", in: [AgentInfo(name: "claude", command: "claude", home: "~/.claude", found: true)]) == "~/.claude-work")
        guard case let .taskOutput(req, text, truncated) = try ServerMsg.decode(#"{"ev":"task_output","req":4,"text":"line 1\n","truncated":true}"#) else { Issue.record("wrong case"); return }
        #expect(req == 4 && text == "line 1\n" && truncated)
    }

    @Test func decodesTheSlashCommandsAnAgentAccepts() throws {
        let json = #"{"ev":"agent_commands","agent":"w3","commands":["clear","compact","review"]}"#
        guard case let .agentCommands(agent, commands) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(agent == "w3")
        #expect(commands == ["clear", "compact", "review"])
    }

    @Test func encodesANoticeDismissal() throws {
        let json = try ClientMsg.agentNoticeDismiss(req: 4, agent: "w1").json()
        #expect(json == #"{"agent":"w1","op":"agent_notice_dismiss","req":4}"#)
    }

    @Test func encodesSettingsOpsAndDecodesTheirReply() throws {
        #expect(try ClientMsg.settingsLs(req: 1, space: nil).json() == #"{"op":"settings_ls","req":1}"#)
        #expect(try ClientMsg.settingSet(req: 2, key: "browser.homepage", value: "about:blank", space: "s1", machine: false).json()
            == #"{"key":"browser.homepage","op":"setting_set","req":2,"space":"s1","value":"about:blank"}"#)
        #expect(try ClientMsg.settingSet(req: 3, key: "browser.homepage", value: "about:blank", space: nil, machine: true).json()
            == #"{"key":"browser.homepage","machine":true,"op":"setting_set","req":3,"value":"about:blank"}"#)
        #expect(try ClientMsg.settingUnset(req: 4, key: "browser.homepage", space: "s1", machine: false).json()
            == #"{"key":"browser.homepage","op":"setting_unset","req":4,"space":"s1"}"#)
        #expect(try ClientMsg.preset(req: 5, action: .use, area: .chat, name: "Reading").json()
            == #"{"action":"use","area":"chat","name":"Reading","op":"preset","req":5}"#)
        guard case let .presets(_, presets) = try ServerMsg.decode(#"{"ev":"presets","req":5,"presets":[{"area":"chat","name":"Reading","current":true}]}"#) else {
            Issue.record("wrong case"); return
        }
        #expect(presets.map(\.id) == ["chat/Reading"] && presets[0].current)
        let text = #"{"ev":"settings","space":"s1","settings":[{"key":"browser.homepage","value":"https://docs.rs","origin":"machine","default":"about:blank","help":"The page.","machine":"https://docs.rs","machine_only":true,"problem":"/p/wheel.toml: bad"}]}"#
        guard case let .settings(req, space, settings) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == nil)
        #expect(space == "s1")
        #expect(settings == [SettingInfo(key: "browser.homepage", value: "https://docs.rs", origin: .machine, default: "about:blank",
                                         help: "The page.", machine: "https://docs.rs", project: nil, machineOnly: true, problem: "/p/wheel.toml: bad")])
    }

    @Test func listsNewsAndResumesConversations() throws {
        #expect(try ClientMsg.agentConversationLs(req: 1, agent: "w1").json() == #"{"agent":"w1","op":"agent_conversation_ls","req":1}"#)
        #expect(try ClientMsg.agentConversationLs(req: 1, agent: "w1", limit: 20, before: "2026-10-13T21:56:25.120000Z").json()
            == #"{"agent":"w1","before":"2026-10-13T21:56:25.120000Z","limit":20,"op":"agent_conversation_ls","req":1}"#)
        #expect(try ClientMsg.agentConversationNew(req: 2, agent: "w1").json() == #"{"agent":"w1","op":"agent_conversation_new","req":2}"#)
        #expect(try ClientMsg.agentConversationResume(req: 3, agent: "w1", id: "c1").json() == #"{"agent":"w1","id":"c1","op":"agent_conversation_resume","req":3}"#)
        guard case let .conversations(req, _, list, more) = try ServerMsg.decode(
            #"{"ev":"conversations","req":1,"agent":"w1","more":true,"conversations":[{"id":"c2","cwd":"/tmp","title":"hello","updated_at":"2026-10-13T21:56:25.120Z","current":true,"last_reply":"Done."},{"id":"c1","cwd":"/tmp","current":false}]}"#
        ) else { Issue.record("wrong case"); return }
        #expect(req == 1)
        #expect(more)
        #expect(list == [ConversationInfo(id: "c2", cwd: "/tmp", title: "hello", updatedAt: "2026-10-13T21:56:25.120Z", current: true, lastReply: "Done."),
                         ConversationInfo(id: "c1", cwd: "/tmp", title: nil, updatedAt: nil, current: false)])
        guard case let .conversation(_, _, id) = try ServerMsg.decode(#"{"ev":"conversation","req":3,"agent":"w1","id":"c1"}"#) else {
            Issue.record("wrong case"); return
        }
        #expect(id == "c1")
        #expect(try ClientMsg.agentConversationHistory(req: 4, agent: "w1", id: "c0").json() == #"{"agent":"w1","id":"c0","op":"agent_conversation_history","req":4}"#)
        guard case let .conversationHistory(hreq, _, hid, found, events) = try ServerMsg.decode(
            #"{"ev":"conversation_history","req":4,"agent":"w1","id":"c0","found":true,"events":[{"kind":"user","text":"hi","turn":1},{"kind":"text","text":"hello","turn":1}]}"#
        ) else { Issue.record("wrong case"); return }
        #expect(hreq == 4 && hid == "c0" && found && events.count == 2)
        guard case let .conversationHistory(_, _, _, gone, none) = try ServerMsg.decode(#"{"ev":"conversation_history","req":5,"agent":"w1","id":"cx","found":false}"#) else {
            Issue.record("wrong case"); return
        }
        #expect(!gone && none.isEmpty)
    }

    /// A row says how long ago its conversation was worked in, whether the agent's timestamp has
    /// fractional seconds or not.
    @Test func aConversationsAgeReadsAsTimeAgo() {
        let now = ISO8601DateFormatter().date(from: "2026-10-13T22:00:00Z")!
        let row = { (at: String?) in ConversationInfo(id: "c", cwd: "/", title: nil, updatedAt: at, current: false).age(now: now) }
        #expect(row("2026-10-13T21:59:30.5Z") == "just now")
        #expect(row("2026-10-13T21:55:00Z") == "5 min. ago")
        #expect(row("2026-10-11T22:00:00Z") == "2 days ago")
        #expect(row(nil) == nil)
        #expect(row("yesterday") == nil)
    }

    /// wheeld sends no active space and no focus: a show request names a space and maybe a pane, and
    /// `client_ls` lists each client's windows as they reported them.
    @Test func decodesShowRequestsAndTheClientList() throws {
        guard case let .spaceFocused(space, pane) = try ServerMsg.decode(#"{"ev":"space_focused","space":"s2","pane":"p5"}"#) else { Issue.record("wrong case"); return }
        #expect((space, pane) == ("s2", "p5"))
        guard case let .spaceFocused(_, none) = try ServerMsg.decode(#"{"ev":"space_focused","space":"s2"}"#) else { Issue.record("wrong case"); return }
        #expect(none == nil)
        let text = #"{"ev":"clients","req":3,"clients":[{"client":"mac","connection":"127.0.0.1:5000","windows":[{"window":"w1","session":"n1","space":"s1","pane":"p2"}]},{"client":"phone","connection":"10.0.0.2:6000","windows":[{"window":"phone","space":"s2"}]}]}"#
        guard case let .clients(req, clients) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == 3)
        #expect(clients.map(\.client) == ["mac", "phone"])
        #expect(clients[0].windows == [WindowView(window: "w1", session: "n1", space: "s1", pane: "p2")])
        #expect(clients[1].windows.first?.pane == nil)
    }

    /// ADR-0037: a space's merged title-row buttons, as the daemon sends them.
    @Test func pluginViewsDecodeWithTheirAddress() throws {
        let json = #"{"ev":"views_changed","space":"s1","views":[{"plugin":"board","id":"main","title":"Board","icon":"square.grid.2x2","scope":"machine","address":"view:s1/board/main"}]}"#
        guard case let .viewsChanged(space, views) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(space == "s1")
        #expect(views.first?.address == "view:s1/board/main")
        #expect(views.first?.badge == nil)
    }

    @Test func titleButtonsDecodeWithTheirState() throws {
        let json = #"{"ev":"title_buttons_changed","space":"s1","buttons":[{"id":"vpn","side":"right","icon":"lock.fill","tip":"VPN on","tint":"green","badge":"2","enabled":true,"has_command":true,"origin":"project"},{"id":"pin","side":"left","hidden":true,"enabled":true,"has_command":false,"origin":"machine"}]}"#
        guard case let .titleButtonsChanged(space, buttons) = try ServerMsg.decode(json) else { Issue.record("wrong case"); return }
        #expect(space == "s1")
        #expect(buttons.map(\.id) == ["vpn", "pin"])
        #expect(buttons[0].side == .right && buttons[0].tint == "green" && buttons[0].badge == "2" && buttons[0].hasCommand)
        #expect(buttons[1].hidden && buttons[1].icon == "")
    }
}
