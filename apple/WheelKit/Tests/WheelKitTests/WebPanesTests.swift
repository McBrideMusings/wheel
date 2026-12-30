import Foundation
import Testing
@testable import WheelKit

struct WebPanesTests {
    @Test func decodesAWebPaneAndListsItsArtifact() throws {
        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"tmp","cwd":"/tmp","focus":"p2","root":{"node":"split","id":"x3","axis":"horizontal","ratio":0.5,"a":{"node":"pane","id":"p2","kind":"web","scope":"project","name":"site"},"b":{"node":"pane","id":"p4","kind":"terminal","term":"t1"}}}]}"#
        let site = ArtifactRef(scope: .project, name: "site")
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(spaces.first?.root.panes.first?.kind == .web(artifact: site))
        #expect(WebPanes.panes(spaces, server: nil).mapValues(\.artifact) == ["p2": site])
        // A web pane missing its name, carrying a scope this build does not know, or naming an
        // artifact the daemon would refuse, is unsupported, not a reason to drop the frame.
        for raw in [#"{"node":"pane","id":"p5","kind":"web"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","name":"site"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"hologram","name":"site"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"repo","name":"site"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":"/etc"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":".."}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":"-rf"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":""}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":"a/b"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":".hidden"}"#,
                    #"{"node":"pane","id":"p5","kind":"web","scope":"project","name":"-́x"}"#] {
            let broken = try JSONDecoder().decode(Node.self, from: Data(raw.utf8))
            guard case let .pane(id, .unknown(kind, _)) = broken else { Issue.record("\(raw) decoded"); return }
            #expect((id, kind) == ("p5", "web"))
        }
    }

    @Test func aPluginPaneWithAPageIsServedAndOneWithAScriptIsNot() throws {
        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"a","focus":"p2","root":{"node":"split","id":"x3","axis":"horizontal","ratio":0.5,"a":{"node":"pane","id":"p2","cwd":"/work/a","kind":"plugin","plugin":"demo","pane":"main","page":"web/index.html"},"b":{"node":"pane","id":"p4","cwd":"/work/a","kind":"plugin","plugin":"demo","pane":"old"}}}]}"#
        guard case let .spaces(spaces, _) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        let served = WebPanes.panes(spaces, server: nil)
        #expect(served.keys.sorted() == ["p2"])
        #expect(served["p2"]?.path == "web/index.html")
        #expect(WebPanes.pageURL(pane: "p2", path: "web/index.html")?.absoluteString == "wheel-page://pages/artifacts/p2/web/index.html")
        #expect(spaces.first?.allPanes.map { $0.kind.pluginPage } == ["web/index.html", nil])
    }

    @Test func keepsOneStoragePerArtifact() {
        let site = ArtifactRef(scope: .project, name: "site")
        let shared = ArtifactRef(scope: .machine, name: "site")
        let here = WebPanes.store(server: nil, cwd: "/work/a", artifact: site)
        // Pinned: a change to how the id is made would open every artifact's storage empty after
        // the update. (SHA-256 of "project\n/work/a\nsite", computed outside Swift.)
        #expect(here.uuidString == "40CDFA28-991D-8A34-BF20-267AE15CA56D")
        #expect(here != WebPanes.store(server: nil, cwd: "/work/b", artifact: site), "another project's site")
        #expect(here != WebPanes.store(server: nil, cwd: "/work/a", artifact: ArtifactRef(scope: .project, name: "docs")))
        #expect(here != WebPanes.store(server: nil, cwd: "/work/a", artifact: shared), "a machine artifact of the same name")
        #expect(WebPanes.store(server: nil, cwd: "/work/a", artifact: shared) == WebPanes.store(server: nil, cwd: "/work/b", artifact: shared))

        let text = #"{"ev":"spaces","spaces":[{"id":"s1","name":"a","focus":"p2","root":{"node":"split","id":"x3","axis":"horizontal","ratio":0.5,"a":{"node":"pane","id":"p2","cwd":"/work/a","kind":"web","scope":"project","name":"site"},"b":{"node":"pane","id":"p4","cwd":"/work/a","kind":"web","scope":"project","name":"site"}}},{"id":"s5","name":"b","focus":"p6","root":{"node":"pane","id":"p6","cwd":"/work/b","kind":"web","scope":"project","name":"site"}}]}"#
        guard case let .spaces(spaces, _) = try? ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        let stores = WebPanes.panes(spaces, server: nil).mapValues(\.store)
        #expect(stores["p2"] == here && stores["p4"] == here, "two panes on one artifact share it")
        #expect(stores["p6"] == WebPanes.store(server: nil, cwd: "/work/b", artifact: site))
    }

    @Test func eachWheeldKeepsItsOwnStorage() {
        // The same vectors as the GPUI client's `artifact_page` tests.
        let site = ArtifactRef(scope: .project, name: "site")
        #expect(WebPanes.siteStore(server: "aaaa").uuidString == "16A76F8A-A9F8-8B2B-8835-C0CF6AF09B8F")
        #expect(WebPanes.store(server: "aaaa", cwd: "/work/a", artifact: site).uuidString == "DF6F4012-57B6-8D59-BBD4-DC73282FD1FB")
        #expect(WebPanes.siteStore(server: "aaaa") != WebPanes.siteStore(server: "bbbb"))
        for artifact in [site, ArtifactRef(scope: .machine, name: "site")] {
            let own = WebPanes.store(server: "aaaa", cwd: "/work/a", artifact: artifact)
            #expect(own != WebPanes.store(server: "bbbb", cwd: "/work/a", artifact: artifact))
            #expect(own != WebPanes.store(server: nil, cwd: "/work/a", artifact: artifact))
        }
    }

    @Test func opensThePageUnderOneOriginWhateverTheDaemonsPort() {
        let page = WebPanes.pageURL(pane: "p2")
        #expect(page?.absoluteString == "wheel-page://pages/artifacts/p2/")
        let sub = URL(string: "wheel-page://pages/artifacts/p2/data/rows.json?a=b%2Bc")!
        #expect(WebPanes.daemonURL(for: page!, daemon: URL(string: "ws://127.0.0.1:7499/ws")!, pane: "p2")?.absoluteString
            == "http://127.0.0.1:7499/artifacts/p2/")
        #expect(WebPanes.daemonURL(for: sub, daemon: URL(string: "ws://127.0.0.1:7500/ws")!, pane: "p2")?.absoluteString
            == "http://127.0.0.1:7500/artifacts/p2/data/rows.json?a=b%2Bc")
        #expect(WebPanes.daemonURL(for: sub, daemon: URL(string: "wss://mac.local:7420/ws")!, pane: "p2")?.absoluteString
            == "https://mac.local:7420/artifacts/p2/data/rows.json?a=b%2Bc")
        #expect(WebPanes.daemonURL(for: URL(string: "http://evil.example/")!, daemon: URL(string: "ws://127.0.0.1:7499/ws")!, pane: "p2") == nil)
        // Another pane's folder and the daemon's own routes are not the page's to read.
        for path in ["wheel-page://pages/artifacts/p3/", "wheel-page://pages/artifacts/p2", "wheel-page://pages/ws", "wheel-page://pages/artifacts/p22/"] {
            #expect(WebPanes.daemonURL(for: URL(string: path)!, daemon: URL(string: "ws://127.0.0.1:7499/ws")!, pane: "p2") == nil, "\(path)")
        }
    }

    @Test func letsAFrameLoadItsInlineDocumentButNothingElse() {
        for inline in ["about:srcdoc", "about:blank"] {
            #expect(WebPanes.allowsInlineFrame(URL(string: inline)!, isMainFrame: false), "\(inline)")
            #expect(!WebPanes.allowsInlineFrame(URL(string: inline)!, isMainFrame: true), "\(inline) in the main frame")
        }
        for other in ["about:config", "http://evil.example/", "wheel-page://pages/artifacts/p2/", "file:///etc/hosts"] {
            #expect(!WebPanes.allowsInlineFrame(URL(string: other)!, isMainFrame: false), "\(other)")
        }
    }

    @Test func encodesAWebKindWithItsArtifactAndDecodesAReload() throws {
        #expect(try ClientMsg.paneSetKind(req: 4, pane: "p2", kind: .web, artifact: "site", scope: .machine).json()
            == #"{"artifact":"site","kind":"web","op":"pane_set_kind","pane":"p2","req":4,"scope":"machine"}"#)
        // No scope: the daemon resolves project, then machine.
        #expect(try ClientMsg.paneSetKind(req: 5, pane: "p2", kind: .web, artifact: "site").json()
            == #"{"artifact":"site","kind":"web","op":"pane_set_kind","pane":"p2","req":5}"#)
        for (text, sent) in [(#"{"ev":"pane_reload","pane":"p2","mark":7}"#, UInt64(7)), (#"{"ev":"pane_reload","pane":"p2"}"#, 0)] {
            guard case let .paneReload(pane, mark) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
            #expect(pane == "p2" && mark == sent)
        }
    }

    @Test func aGoneArtifactsStoreWaitsUntilNoPaneShowsItAndRetriesAFailure() throws {
        guard case let .artifactGone(scope, name, cwd) = try ServerMsg.decode(#"{"ev":"artifact_gone","scope":"project","name":"site","cwd":"/work/a"}"#),
              case let .artifactGone(machineScope, machineName, machineCwd) = try ServerMsg.decode(#"{"ev":"artifact_gone","scope":"machine","name":"viewer"}"#) else {
            Issue.record("wrong case"); return
        }
        #expect((scope, name, cwd) == (.project, "site", "/work/a"))
        #expect((machineScope, machineName, machineCwd) == (.machine, "viewer", nil))

        var reaper = WebStoreReaper()
        let store = reaper.gone(server: nil, scope: scope, name: name, cwd: cwd)
        #expect(store == WebPanes.store(server: nil, cwd: "/work/a", artifact: ArtifactRef(scope: .project, name: "site")))
        #expect(reaper.gone(server: nil, scope: .machine, name: "viewer", cwd: nil) == WebPanes.store(server: nil, cwd: "/anywhere", artifact: ArtifactRef(scope: .machine, name: "viewer")))
        #expect(reaper.start(shown: [store]).contains(store) == false, "a pane still shows it")
        #expect(reaper.start(shown: []).contains(store))
        #expect(reaper.start(shown: []).isEmpty, "already being deleted")
        reaper.finished(store, deleted: false)
        #expect(reaper.start(shown: []) == [store], "a failure is tried again")
        reaper.finished(store, deleted: true)
        #expect(reaper.start(shown: []).isEmpty)
        // A store that keeps refusing is left alone after the fifth failure, and tried afresh once a pane has shown it.
        let held = reaper.gone(server: nil, scope: .project, name: "held", cwd: "/work/a")
        for attempt in 1...5 {
            #expect(reaper.start(shown: []) == [held])
            #expect(reaper.finished(held, deleted: false) == (attempt == 5))
        }
        #expect(reaper.start(shown: []).isEmpty, "given up")
        #expect(reaper.start(shown: [held]).isEmpty)
        #expect(reaper.start(shown: []) == [held], "a pane held it and is gone: tries again")
        reaper.finished(held, deleted: true)
        // An artifact made again under the same name opens a pane on the same store: keep it.
        let again = reaper.gone(server: nil, scope: .project, name: "site", cwd: "/work/a")
        reaper.wanted(again)
        #expect(reaper.start(shown: []).contains(again) == false)
    }

    @Test func aCodeBeingTriedNamesItsOwnServerNeverTheOneThatRefused() {
        func pairing(_ address: String, server: String?) -> Pairing {
            Pairing(url: URL(string: address)!, token: "t", certSha256: "c", server: server)
        }
        func key(trying: Pairing?, saved: SavedHost?, dialing: Pairing) -> String {
            WebPanes.server(trying: trying, saved: saved, dialing: dialing)
        }
        let first = pairing("https://a.example:1", server: "aaaa")
        let other = pairing("https://b.example:1", server: "bbbb")
        let saved = SavedHost(first)
        #expect(key(trying: other, saved: saved, dialing: other) == "bbbb")
        #expect(key(trying: first, saved: saved, dialing: first) == "aaaa", "the same server keeps its store")
        let unnamed = pairing("https://b.example:1", server: nil)
        #expect(key(trying: unnamed, saved: saved, dialing: unnamed) == "https://b.example:1")
        // Once kept, the host's key, whatever address is being dialled.
        let moved = pairing("https://a.lan:1", server: nil)
        #expect(key(trying: nil, saved: saved, dialing: moved) == "aaaa")
        let kept = [saved].keeping(pairing("https://a.example:1", server: nil))
        #expect(kept.map(\.key) == ["aaaa"], "a code without an id, tried at a kept address, is that host once kept")
    }

    @Test func aCodePastedAgainIsTheSameServerAndAnotherServersCodeIsNot() throws {
        // What a wheeld prints: no server id. Its `paired` reply names it, and the host is kept then.
        let pin = String(repeating: "a", count: 64)
        let code = try Pairing.parse(#"{"url":"wss://127.0.0.1:7430/ws","token":"once","cert_sha256":"\#(pin)"}"#)
        #expect(code.server == nil)
        let held = SavedHost(Pairing(url: code.url, token: "old", certSha256: pin, server: "aaaa"))
        func kept(answeredBy server: String) throws -> SavedHost {
            let credentialed = Pairing(url: code.url, token: "new", certSha256: code.certSha256, server: server)
            return try #require([held].keeping(credentialed).first { $0.isSame(as: SavedHost(credentialed)) })
        }
        #expect(held.isSame(as: try kept(answeredBy: "aaaa")), "its edits and drafts stay")
        #expect(!held.isSame(as: try kept(answeredBy: "bbbb")), "what was read from the first goes")
    }
}
