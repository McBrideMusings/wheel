import Foundation
import WheelChat

/// What the footer under an agent's composer holds, decided by `wheel-chat` so both apps show the
/// same (ADR-0067).
extension AgentFooter {
    /// The built-in footer's items for an agent running `harness`, in `items` order.
    public func items(_ items: [String], harness: String) -> [FooterItem] {
        let shells = tasks.filter { $0.kind == .shell }.count
        return footerItems(facts: FooterFacts(
            items: items, harness: harness, directory: directory, userHome: userHome, branch: branch,
            added: added, removed: removed, shells: UInt32(shells), agents: UInt32(tasks.count - shells),
            profile: profile, billing: billing
        ))
    }
}
