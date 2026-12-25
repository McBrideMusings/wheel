import Foundation
import WheelChat

/// What the footer under an agent's composer holds, decided by `wheel-chat` so both apps show the
/// same (ADR-0067).
extension AgentFooter {
    /// The footer's items: a plugin's while it gave any, else the built-in ones for an agent
    /// running `harness`, in `items` order. A plugin named that has given nothing draws nothing.
    public func items(_ items: [String], harness: String, plugin: String) -> [Item] {
        if let pluginItems { return parseItems(json: pluginItems) }
        if !plugin.isEmpty { return [] }
        let shells = tasks.filter { $0.kind == .shell }.count
        return footerItems(facts: FooterFacts(
            items: items, harness: harness, directory: directory, userHome: userHome, branch: branch,
            added: added, removed: removed, shells: UInt32(shells), agents: UInt32(tasks.count - shells),
            profile: profile, billing: billing
        ))
    }
}
