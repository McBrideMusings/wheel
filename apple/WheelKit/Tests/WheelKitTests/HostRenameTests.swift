import Testing
@testable import WheelKit

struct HostRenameTests {
    private func list(name: String, color: String = "teal") -> [SettingInfo] {
        [SettingInfo(key: "server.name", value: name, origin: .machine, default: "", help: ""),
         SettingInfo(key: "server.color", value: color, origin: .machine, default: "", help: "")]
    }

    /// The first list only records; a renamed one takes the name, and one cleared leaves nil.
    @Test func aChangedServerNameRenamesTheHost() {
        let host = HostAccess(exe: "", id: "s1", name: "studio-mac", color: "teal", folders: [])
        let first = host.renamed(by: list(name: "studio-mac"), seen: nil)
        #expect(first.host == host)
        let renamed = host.renamed(by: list(name: "Studio"), seen: first.seen)
        #expect(renamed.host.name == "Studio")
        #expect(renamed.host.color == "teal")
        let cleared = renamed.host.renamed(by: list(name: ""), seen: renamed.seen)
        #expect(cleared.host.name == nil)
        #expect(host.renamed(by: [], seen: first.seen).host == host)
    }

    /// A changed `server.icon` takes the icon, and one cleared leaves nil, the platform's own glyph.
    @Test func aChangedServerIconChangesTheHostsIcon() {
        func icons(_ value: String) -> [SettingInfo] {
            list(name: "studio-mac") + [SettingInfo(key: "server.icon", value: value, origin: .machine, default: "", help: "")]
        }
        let host = HostAccess(exe: "", id: "s1", name: "studio-mac", color: "teal", folders: [])
        let first = host.renamed(by: icons(""), seen: nil)
        let set = host.renamed(by: icons("rack"), seen: first.seen)
        #expect(set.host.icon == "rack")
        #expect(set.host.renamed(by: icons(""), seen: set.seen).host.icon == nil)
    }
}
