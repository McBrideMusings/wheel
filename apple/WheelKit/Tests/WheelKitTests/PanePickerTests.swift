import Foundation
import Testing
@testable import WheelKit

struct PanePickerTests {
    private struct Fixture: Decodable {
        struct Case: Decodable {
            let query: String
            let expect: [String]
        }

        let items: [PickerItem]
        let cases: [Case]
    }

    /// The file the Rust ranker's tests read (`clients/gpui/core/src/pane_picker.rs`).
    @Test func theSharedFixtureRanksAsWritten() throws {
        let repo = URL(fileURLWithPath: #filePath).deletingLastPathComponent().appending(path: "../../../..").standardized
        let fixture = try JSONDecoder().decode(Fixture.self, from: Data(contentsOf: repo.appending(path: "clients/shared/pane-picker-ranker.json")))
        #expect(!fixture.cases.isEmpty)
        for c in fixture.cases {
            #expect(PanePicker.rank(fixture.items, c.query).map(\.id) == c.expect, "query \(c.query)")
        }
    }

    @Test func hitsCarryTheScoresAndOffsetsTheyMatched() {
        let items = [PickerItem(id: "artifact:project/dash", kind: .artifact, name: "dash", title: "Dashboard"),
                     PickerItem(id: "plugin:p/beads", kind: .plugin, name: "Beads")]
        let first = PanePicker.rank(items, "DA")[0]
        #expect(first.nameMatch == [0, 1])
        #expect(first.score == 0)
        let hits = PanePicker.rank(items, "bd")
        #expect(hits.map(\.item.kind) == [.plugin, .artifact])
        #expect(hits.map(\.nameMatch) == [[0, 3], []])
        #expect(hits.map(\.titleMatch) == [[], [4, 8]])
        #expect(hits.map(\.score) == [3.03, 4.04])
        #expect(PanePicker.rank(items, "").isEmpty)
        #expect(PanePicker.scattered(Array("a-b-xab".unicodeScalars), ["a", "b"]) == [5, 6])
    }

    @Test func listsTheButtonsAndRowsAndSaysWhatReturnOpens() {
        var picker = PanePicker(
            agents: [AgentInfo(name: "claude", command: "claude", found: true), AgentInfo(name: "codex", command: "codex", found: false)],
            plugins: [PluginInfo(id: "work", panes: [.init(id: "beads", title: "Beads")]), PluginInfo(id: "work", panes: [.init(id: "old", title: "Old")])],
            artifacts: [ArtifactInfo(scope: .machine, name: "disk"), ArtifactInfo(scope: .machine, name: "a"), ArtifactInfo(scope: .project, name: "a")])
        #expect(picker.buttons.map(\.id) == ["terminal", "agent:claude", "agent:codex", "browser"])
        #expect(picker.buttons.map(\.found) == [true, true, false, true])
        #expect(picker.plugins.map(\.id) == ["plugin:work/beads"])
        #expect(picker.artifacts.map(\.id) == ["artifact:project/a", "artifact:machine/a", "artifact:machine/disk"])
        // The agent that was not found is not searched.
        #expect(picker.placeholder == "Search 8")
        #expect(picker.count == "↩ Terminal")
        #expect(picker.returnOpens == .terminal)
        picker.query = "bead"
        #expect(picker.count == "1 of 8")
        #expect(picker.returnOpens?.id == "plugin:work/beads")
        picker.query = "xqzv"
        #expect(picker.count == "0 of 8")
        #expect(picker.returnOpens == nil)
        #expect(picker.noMatch == "No match for “xqzv”")
    }

    @Test func encodesTheListingRequestsAndDecodesTheirReplies() throws {
        #expect(try ClientMsg.artifactLs(req: 3, space: "s1").json()
            == #"{"op":"artifact_ls","req":3,"space":"s1"}"#)
        // The second record carries the `pane` an older wheeld still sends, which decoding ignores.
        let text = #"{"ev":"artifacts","req":3,"resolves":{"a":"project"},"artifacts":[{"scope":"project","name":"a","entry":"/p/wheel.toml","dir":"/p/a","page":"index.html","title":"A page","problems":[]},{"scope":"machine","name":"b","entry":"/m/wheel.toml","dir":"/m/b","title":"b","pane":true,"problems":["no index.html in /m/b"]}]}"#
        guard case let .artifacts(req, artifacts) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == 3)
        #expect(artifacts.map(\.id) == ["project/a", "machine/b"])
        #expect(artifacts[1].problems == ["no index.html in /m/b"])

        #expect(try ClientMsg.pluginLs(req: 4, space: "s1").json() == #"{"op":"plugin_ls","req":4,"space":"s1"}"#)
        let listed = #"{"ev":"plugins","req":4,"plugins":[{"id":"work","version":"1","scope":"machine","panes":[{"id":"beads","title":"Beads","script":"b.luau"}]},{"id":"broken","version":"","scope":"project","panes":[],"error":"no manifest"}]}"#
        guard case let .plugins(preq, plugins) = try ServerMsg.decode(listed) else { Issue.record("wrong case"); return }
        #expect(preq == 4)
        #expect(plugins == [PluginInfo(id: "work", panes: [.init(id: "beads", title: "Beads")]), PluginInfo(id: "broken", panes: [])])
        #expect(try ClientMsg.paneSetKind(req: 5, pane: "p2", kind: .plugin, plugin: PluginPaneRef(plugin: "work", pane: "beads")).json()
            == #"{"kind":"plugin","op":"pane_set_kind","pane":"p2","plugin":{"pane":"beads","plugin":"work"},"req":5}"#)
    }

    @Test func aBookmarkOpensItsAddressAndIsFoundByTitleOrAddress() {
        let picker = PanePicker(bookmarks: [BookmarkInfo(title: "Portal", url: "https://proto.test/")])
        #expect(picker.bookmarks.map(\.url) == ["https://proto.test/"])
        #expect(["portal", "proto.te", "zzz"].map { PanePicker.rank(picker.bookmarks, $0).count } == [1, 1, 0])
        #expect(picker.items.contains(picker.bookmarks[0]))
    }

    @Test func bookmarksAreAskedForByPaneAndRead() throws {
        #expect(try ClientMsg.bookmarkLs(req: 6, pane: "p2").json() == #"{"op":"bookmark_ls","pane":"p2","req":6}"#)
        let text = #"{"ev":"bookmarks","req":6,"bookmarks":[{"title":"Portal","url":"https://example.com/","origin":"machine"}]}"#
        guard case let .bookmarks(req, list) = try ServerMsg.decode(text) else { Issue.record("wrong case"); return }
        #expect(req == 6)
        #expect(list == [BookmarkInfo(title: "Portal", url: "https://example.com/")])
    }
}
