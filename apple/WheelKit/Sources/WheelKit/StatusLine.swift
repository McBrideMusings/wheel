import Foundation
import WheelChat

/// What the footer under an agent's composer and the usage strip hold, decided by `wheel-chat` so
/// both apps show the same (ADR-0067).
extension UsageBoard {
    /// The board as the shared library reads it.
    public var chatBoard: Board {
        Board(
            agents: agents.map { agent in
                BoardAgent(
                    id: agent.id, name: agent.name, shown: agent.shown, why: agent.why,
                    accounts: agent.accounts.map { account in
                        BoardAccount(
                            id: account.id, name: account.name,
                            fresh: account.usage.kind == .fresh, stale: account.usage.kind == .stale, why: account.usage.why,
                            reading: account.usage.reading.map { reading in
                                BoardReading(
                                    billing: reading.billing, email: reading.email, readAtMs: reading.readAt,
                                    windows: reading.windows.map { BoardWindow(id: $0.id, pct: $0.pct, resetsAt: $0.resetsAt, lengthSecs: $0.lengthSecs) }
                                )
                            }
                        )
                    }
                )
            },
            meters: meters.map { BoardMeter(agent: $0.agent, window: $0.window) },
            labels: labels,
            reading: reading
        )
    }

    public func strip(now: Date = Date()) -> Strip {
        usageStrip(board: chatBoard, now: Int64(now.timeIntervalSince1970))
    }
}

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
