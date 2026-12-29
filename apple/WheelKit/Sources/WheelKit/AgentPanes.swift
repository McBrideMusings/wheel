import Foundation

/// Unsent composer text filed under its pane, so it stays when the pane's agent is replaced (an
/// account switch, a view switch, a resumed conversation).
public struct PaneDrafts {
    /// The pane each agent is or was in. Agent names are never reused.
    private var panes: [String: String] = [:]
    private var drafts: [String: String] = [:]

    public init() {}

    /// Note a layout's agent panes (`AgentPanes.agents`).
    public mutating func learn(_ agents: [String: String]) {
        for (pane, agent) in agents { panes[agent] = pane }
    }

    /// `agent`'s chat is going away holding `draft`.
    public mutating func keep(_ draft: String, of agent: String) {
        if let pane = panes[agent] { drafts[pane] = draft }
    }

    /// The draft kept for `agent`'s pane, handed over once.
    public mutating func take(for agent: String) -> String? {
        panes[agent].flatMap { drafts.removeValue(forKey: $0) }
    }
}

/// Agent panes: each one owns an agent the daemon names, and a client attaches to that
/// agent to draw its conversation.
public enum AgentPanes {
    /// Every agent pane in the layout: pane id to the agent it shows.
    public static func agents(_ spaces: [SpaceInfo]) -> [String: String] {
        var out: [String: String] = [:]
        for space in spaces {
            for pane in space.allPanes {
                switch pane.kind {
                case let .agent(agent, _, _): out[pane.id] = agent
                default: break
                }
            }
        }
        return out
    }

    /// The conversation each agent pane is on; a pane that has not saved one has no entry.
    public static func conversations(_ spaces: [SpaceInfo]) -> [String: String] {
        var out: [String: String] = [:]
        for space in spaces {
            for pane in space.allPanes {
                if case let .agent(_, _, visited) = pane.kind { out[pane.id] = visited.last }
            }
        }
        return out
    }

    /// The harness (`claude`, `codex`, `pi`) of the pane running `agent`; nil when no pane runs it.
    public static func harness(ofAgent agent: String, in spaces: [SpaceInfo]) -> String? {
        for space in spaces {
            for pane in space.ownedPanes {
                if case let .agent(name, harness, _) = pane.kind, name == agent { return harness }
            }
        }
        return nil
    }

    /// Whether the harness can fork a conversation at a turn (`agent_fork`): Claude Code and
    /// Codex can, Pi cannot.
    public static func canFork(harness: String?) -> Bool {
        harness == "claude" || harness == "codex"
    }

    /// Whether `/clear` starts the harness's conversation over: Claude Code resets on it; Codex and Pi take it as
    /// an ordinary message.
    public static func canClear(harness: String?) -> Bool {
        harness == "claude"
    }

    /// Permission requests waiting in each space, by space id: a request belongs to the space
    /// whose agent pane runs the agent that asked, or whose web pane's refresh command asked
    /// (its agent is the pane id).
    public static func waiting(_ perms: [PermInfo], in spaces: [SpaceInfo]) -> [String: Int] {
        var out: [String: Int] = [:]
        for space in spaces {
            var agents = Set(agents([space]).values)
            for pane in space.allPanes {
                if case .web = pane.kind { agents.insert(pane.id) }
            }
            let count = perms.filter { agents.contains($0.agent) }.count
            if count > 0 { out[space.id] = count }
        }
        return out
    }
}
