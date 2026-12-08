import Foundation
import Testing
@testable import WheelKit

@Test func aFileAddressEncodesWhatAQueryWouldSplitOn() {
    let daemon = URL(string: "wss://mac.local:7420/ws?token=x")!
    let address = Files.address(daemon: daemon, path: "a b&c+d.png", cwd: "/x")
    #expect(address.absoluteString == "https://mac.local:7420/file?path=a%20b%26c%2Bd.png&cwd=%2Fx")
}

@Test func aFilesPaneAddressNamesThePaneAndItsPath() {
    let daemon = URL(string: "ws://127.0.0.1:7420/ws")!
    let address = Files.address(daemon: daemon, pane: "p1", path: "src/a b.rs")
    #expect(address.absoluteString == "http://127.0.0.1:7420/file?pane=p1&path=src%2Fa%20b.rs")
}

@Test func anFsListReplyCarriesItsEntries() throws {
    let json = #"{"ev":"fs_list","req":3,"pane":"p1","path":"src","entries":[{"name":"lib","kind":"dir","size":0},{"name":"a.rs","kind":"file","size":12,"modified":5}]}"#
    guard case let .fsList(req, pane, path, entries, error) = try JSONDecoder().decode(ServerMsg.self, from: Data(json.utf8)) else {
        Issue.record("not fs_list"); return
    }
    #expect(req == 3 && pane == "p1" && path == "src" && error == nil)
    #expect(entries == [FsEntry(name: "lib", kind: .dir, size: 0), FsEntry(name: "a.rs", kind: .file, size: 12, modified: 5)])
}

@Test func aFilesPaneNamesItsFolderAndItsOneFile() throws {
    let json = #"{"node":"split","id":"x","axis":"horizontal","ratio":0.5,"a":{"node":"pane","id":"p1","kind":"files","root":"/w","file":null},"b":{"node":"pane","id":"p2","kind":"files","root":"/w","file":"/w/a.txt"}}"#
    let panes = try JSONDecoder().decode(Node.self, from: Data(json.utf8)).panes
    #expect(panes[0].kind.files?.root == "/w" && panes[0].kind.files?.file == nil)
    #expect(panes[1].kind.files?.file == "/w/a.txt")
}

@Test func anFsChangesReplyCarriesEachFileAndItsLetter() throws {
    let json = #"{"ev":"fs_changes","req":4,"pane":"p1","repo":true,"branch":"main","files":[{"path":"a.rs","change":"modified"},{"path":"n/b.rs","change":"added"},{"path":"c.rs","change":"copied_later"}]}"#
    guard case let .fsChanges(req, pane, repo, branch, files, error) = try JSONDecoder().decode(ServerMsg.self, from: Data(json.utf8)) else {
        Issue.record("not fs_changes"); return
    }
    #expect(req == 4 && pane == "p1" && repo && branch == "main" && error == nil)
    #expect(files == [FsChangedFile(path: "a.rs", change: .modified), FsChangedFile(path: "n/b.rs", change: .added),
                      FsChangedFile(path: "c.rs", change: .unknown)])
    #expect(files.map(\.change.letter) == ["M", "A", "?"])
}
