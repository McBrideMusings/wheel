import Foundation
import WheelChat

/// What the status line under an agent's composer shows besides the context and controls, held by
/// the daemon so every client shows the same. `AgentFooter` in `proto/src/lib.rs` is its twin.
public struct AgentFooter: Decodable, Equatable, Sendable {
    /// The directory the agent works in.
    public let directory: String
    /// The branch checked out there; nil outside a repository or on a detached head.
    public let branch: String?
    /// Lines added and removed against HEAD in the working tree, untracked files not counted.
    public let added: UInt32
    public let removed: UInt32
    /// The background tasks running, oldest first.
    public let tasks: [RunningTask]
    /// The background tasks that ended, newest first, each with its `end`.
    public let finished: [RunningTask]
    /// Whether the agent stops one running task on request (`task_stop`).
    public let stopsTasks: Bool
    /// The config directory the agent runs with (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
    /// `PI_CODING_AGENT_DIR`); nil when it runs with the agent's own default.
    public let home: String?
    /// The home folder on the agent's machine, written `~`.
    public let userHome: String?
    /// The login's account name, sent while the harness has two or more logins.
    public let profile: String?
    /// What pays: the login's billing, or the provider of the model pi runs.
    public let billing: String?
    /// The lines `chat.footer.command` printed, ANSI escapes kept; nil while no command is set.
    public let commandLines: [String]?
    /// How many lines that command's place holds, whatever it printed.
    public let commandReserve: Int
    /// The items document of the plugin pane `chat.footer.artifact` names; nil while none is set
    /// or it has given nothing.
    public private(set) var pluginItems: String?

    public init(directory: String, branch: String? = nil, added: UInt32 = 0, removed: UInt32 = 0, tasks: [RunningTask] = [], finished: [RunningTask] = [], stopsTasks: Bool = false, home: String? = nil, userHome: String? = nil, profile: String? = nil, billing: String? = nil, commandLines: [String]? = nil, commandReserve: Int = 0) {
        self.profile = profile
        self.billing = billing
        self.commandReserve = commandReserve
        self.userHome = userHome
        self.commandLines = commandLines
        self.directory = directory
        self.branch = branch
        self.added = added
        self.removed = removed
        self.tasks = tasks
        self.finished = finished
        self.stopsTasks = stopsTasks
        self.home = home
    }

    private enum CodingKeys: String, CodingKey { case directory, branch, added, removed, tasks, finished, home
        case stopsTasks = "stops_tasks"
        case userHome = "user_home"
        case profile, billing
        case footerZone = "footer_zone"
        case pluginItems = "items" }

    private struct Zone: Decodable { let lines: [String]; let reserve: Int }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        directory = try c.decode(String.self, forKey: .directory)
        branch = try c.decodeIfPresent(String.self, forKey: .branch)
        added = try c.decodeIfPresent(UInt32.self, forKey: .added) ?? 0
        removed = try c.decodeIfPresent(UInt32.self, forKey: .removed) ?? 0
        tasks = try c.decodeIfPresent([RunningTask].self, forKey: .tasks) ?? []
        finished = try c.decodeIfPresent([RunningTask].self, forKey: .finished) ?? []
        stopsTasks = try c.decodeIfPresent(Bool.self, forKey: .stopsTasks) ?? false
        home = try c.decodeIfPresent(String.self, forKey: .home)
        userHome = try c.decodeIfPresent(String.self, forKey: .userHome)
        profile = try c.decodeIfPresent(String.self, forKey: .profile)
        billing = try c.decodeIfPresent(String.self, forKey: .billing)
        let zone = try c.decodeIfPresent(Zone.self, forKey: .footerZone)
        commandLines = zone?.lines
        commandReserve = zone?.reserve ?? 0
        pluginItems = try c.decodeIfPresent(String.self, forKey: .pluginItems)
    }

    /// The directory with the agent's home folder written `~`, as the status line shows it. The
    /// home is the one wheeld reports: the phone's own is another folder.
    public var shownDirectory: String {
        let mine = home ?? NSHomeDirectory()
        return directory == mine || directory.hasPrefix(mine + "/") ? "~" + directory.dropFirst(mine.count) : directory
    }

    /// The running background tasks as the status line reads them, `1 shell · 2 agents`; nil when
    /// none run, so the line draws nothing at zero.
    public var backgroundText: String? {
        let shells = tasks.filter { $0.kind == .shell }.count
        let agents = tasks.count - shells
        var parts: [String] = []
        if shells > 0 { parts.append(shells == 1 ? "1 shell" : "\(shells) shells") }
        if agents > 0 { parts.append(agents == 1 ? "1 agent" : "\(agents) agents") }
        return parts.isEmpty ? nil : parts.joined(separator: " · ")
    }
}

/// One background task an agent has running, with only what the agent's own events say about it.
/// `BackgroundTask` in `proto/src/lib.rs` is its twin.
public struct RunningTask: Decodable, Equatable, Sendable, Identifiable {
    public enum Kind: String, Decodable, Sendable { case shell, agent }

    /// How a task ended. `TaskEnd` in `proto/src/lib.rs` is its twin.
    public struct End: Decodable, Equatable, Sendable {
        public enum Status: String, Decodable, Sendable { case completed, failed, stopped, ended }
        public let status: Status
        public let exitCode: Int32?
        public let endedMs: UInt64

        public init(status: Status, exitCode: Int32? = nil, endedMs: UInt64) {
            self.status = status; self.exitCode = exitCode; self.endedMs = endedMs
        }

        private enum CodingKeys: String, CodingKey { case status, exitCode = "exit_code", endedMs = "ended_ms" }

        public init(from decoder: Decoder) throws {
            let c = try decoder.container(keyedBy: CodingKeys.self)
            status = (try? c.decode(Status.self, forKey: .status)) ?? .ended
            exitCode = try c.decodeIfPresent(Int32.self, forKey: .exitCode)
            endedMs = try c.decodeIfPresent(UInt64.self, forKey: .endedMs) ?? 0
        }

        /// What a finished row says: `Completed`, `Failed · exit 2`, `Stopped`, `Ended`.
        public var label: String {
            let word = switch status {
            case .completed: "Completed"
            case .failed: "Failed"
            case .stopped: "Stopped"
            case .ended: "Ended"
            }
            guard let exitCode, status != .completed else { return word }
            return "\(word) · exit \(exitCode)"
        }
    }

    public let id: String
    public let kind: Kind
    /// The agent's one-line description; for Codex, the command.
    public let name: String
    /// The command a shell runs, or the brief an agent was given.
    public let command: String?
    /// The transcript tool call that started it.
    public let call: String?
    /// When the daemon first heard of it, unix ms.
    public let startedMs: UInt64
    public let outputPath: String?
    /// The last lines of output, at most eight, oldest first.
    public let tail: [String]
    public let outputBytes: UInt64
    /// Why the output could not be read, or that the agent named no file.
    public let outputError: String?
    /// When output last grew, unix ms.
    public let lastOutputMs: UInt64?
    public let toolUses: UInt32?
    public let lastTool: String?
    public let tokens: UInt64?
    /// The percentage the task last reported through a progress code in its output, 0 to 100.
    public let percent: UInt8?
    /// A workflow, not a subagent: it has phases, or agents of its own.
    public let isWorkflow: Bool
    /// How it ended; nil while it runs.
    public let end: End?

    public init(id: String, kind: Kind, name: String, command: String? = nil, call: String? = nil, startedMs: UInt64, outputPath: String? = nil, tail: [String] = [], outputBytes: UInt64 = 0, outputError: String? = nil, lastOutputMs: UInt64? = nil, toolUses: UInt32? = nil, lastTool: String? = nil, tokens: UInt64? = nil, percent: UInt8? = nil, isWorkflow: Bool = false, end: End? = nil) {
        self.id = id; self.kind = kind; self.name = name; self.command = command; self.call = call
        self.startedMs = startedMs; self.outputPath = outputPath; self.tail = tail; self.outputBytes = outputBytes
        self.outputError = outputError; self.lastOutputMs = lastOutputMs; self.toolUses = toolUses
        self.lastTool = lastTool; self.tokens = tokens; self.percent = percent; self.isWorkflow = isWorkflow; self.end = end
    }

    private enum CodingKeys: String, CodingKey {
        case id, kind, name, command, call, tail
        case startedMs = "started_ms", outputPath = "output_path", outputBytes = "output_bytes"
        case outputError = "output_error", lastOutputMs = "last_output_ms", toolUses = "tool_uses"
        case lastTool = "last_tool", tokens, percent, phases, steps, end
    }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        kind = (try? c.decode(Kind.self, forKey: .kind)) ?? .shell
        name = try c.decodeIfPresent(String.self, forKey: .name) ?? ""
        command = try c.decodeIfPresent(String.self, forKey: .command)
        call = try c.decodeIfPresent(String.self, forKey: .call)
        startedMs = try c.decodeIfPresent(UInt64.self, forKey: .startedMs) ?? 0
        outputPath = try c.decodeIfPresent(String.self, forKey: .outputPath)
        tail = try c.decodeIfPresent([String].self, forKey: .tail) ?? []
        outputBytes = try c.decodeIfPresent(UInt64.self, forKey: .outputBytes) ?? 0
        outputError = try c.decodeIfPresent(String.self, forKey: .outputError)
        lastOutputMs = try c.decodeIfPresent(UInt64.self, forKey: .lastOutputMs)
        toolUses = try c.decodeIfPresent(UInt32.self, forKey: .toolUses)
        lastTool = try c.decodeIfPresent(String.self, forKey: .lastTool)
        tokens = try c.decodeIfPresent(UInt64.self, forKey: .tokens)
        percent = try c.decodeIfPresent(UInt8.self, forKey: .percent)
        isWorkflow = c.contains(.steps) || c.contains(.phases)
        end = try c.decodeIfPresent(End.self, forKey: .end)
    }

    public var isSubagent: Bool { kind == .agent && !isWorkflow }

    /// The subagents of an agent whose tasks are `running` and `finished`, and whose person last asked
    /// something at `askedMs`, on wheeld's clock, as both apps list them.
    public static func subagents(running: [RunningTask], finished: [RunningTask], askedMs: UInt64?, at now: Date) -> Subagents? {
        WheelChat.subagents(tasks: (running + finished).filter(\.isSubagent).map {
            SubagentTask(id: $0.id, name: $0.name, startedMs: $0.startedMs, endedMs: $0.end?.endedMs,
                         failed: $0.end.map { $0.status == .failed || $0.status == .stopped } ?? false)
        }, askedMs: askedMs, nowMs: UInt64(max(0, now.timeIntervalSince1970 * 1000)))
    }

    /// Output older than this with the task still running reads as quiet.
    public static let quietAfter: TimeInterval = 5 * 60

    /// Seconds the task has run at `now`.
    public func elapsed(at now: Date) -> TimeInterval {
        max(0, now.timeIntervalSince1970 - Double(startedMs) / 1000)
    }

    /// Seconds since the output last grew (since the start when there is none yet), when that is
    /// over `quietAfter`; nil while output is recent. Subagents write no output file, so they are
    /// never quiet.
    public func quiet(at now: Date) -> TimeInterval? {
        guard kind == .shell else { return nil }
        let since = now.timeIntervalSince1970 - Double(lastOutputMs ?? startedMs) / 1000
        return since >= Self.quietAfter ? since : nil
    }

    /// The line the strip shows beside the name: the latest output line, a subagent's progress, or
    /// why there is none.
    public var latest: String {
        switch kind {
        case .agent:
            var parts: [String] = []
            if let toolUses { parts.append(toolUses == 1 ? "1 tool call" : "\(toolUses) tool calls") }
            if let lastTool { parts.append("last: \(lastTool)") }
            if let tokens { parts.append(String(format: "%.1fk tokens", Double(tokens) / 1000)) }
            return parts.isEmpty ? "started" : parts.joined(separator: " · ")
        case .shell:
            if let outputError { return outputError }
            return tail.last ?? "no output yet"
        }
    }

    /// `m:ss`, or `h:mm:ss` from an hour, as the strip and the transcript show a running time.
    public static func clock(_ seconds: TimeInterval) -> String {
        let s = Int(seconds)
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }
}
