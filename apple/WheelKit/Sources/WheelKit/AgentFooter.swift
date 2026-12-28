import Foundation
import WheelChat

/// Where an agent works and what it has running, held by the daemon so every client shows the same.
/// It holds the fields of `AgentFooter` in `proto/src/lib.rs` that the iPhone reads.
public struct AgentFooter: Decodable, Equatable, Sendable {
    /// The directory the agent works in.
    public let directory: String
    /// The background tasks running, oldest first.
    public let tasks: [RunningTask]
    /// The background tasks that ended, newest first, each with its `end`.
    public let finished: [RunningTask]
    /// The steps the agent lists for its work, in order; empty when it lists none.
    public let steps: [PlanEntry]
    /// Whether the agent stops one running task on request (`task_stop`).
    public let stopsTasks: Bool
    /// The config directory the agent runs with (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`,
    /// `PI_CODING_AGENT_DIR`); nil when it runs with the agent's own default.
    public let home: String?
    /// The home folder on wheeld's machine.
    public let userHome: String?
    /// The name of the login the agent runs under, sent while its harness has two or more.
    public let profile: String?

    public init(directory: String, tasks: [RunningTask] = [], finished: [RunningTask] = [], steps: [PlanEntry] = [], stopsTasks: Bool = false, home: String? = nil, userHome: String? = nil, profile: String? = nil) {
        self.directory = directory
        self.tasks = tasks
        self.finished = finished
        self.steps = steps
        self.stopsTasks = stopsTasks
        self.home = home
        self.userHome = userHome
        self.profile = profile
    }

    private enum CodingKeys: String, CodingKey { case directory, tasks, finished, steps, home, profile
        case stopsTasks = "stops_tasks"
        case userHome = "user_home" }

    public init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        directory = try c.decode(String.self, forKey: .directory)
        tasks = try c.decodeIfPresent([RunningTask].self, forKey: .tasks) ?? []
        finished = try c.decodeIfPresent([RunningTask].self, forKey: .finished) ?? []
        steps = try c.decodeIfPresent([PlanEntry].self, forKey: .steps) ?? []
        stopsTasks = try c.decodeIfPresent(Bool.self, forKey: .stopsTasks) ?? false
        home = try c.decodeIfPresent(String.self, forKey: .home)
        userHome = try c.decodeIfPresent(String.self, forKey: .userHome)
        profile = try c.decodeIfPresent(String.self, forKey: .profile)
    }

    /// The directory with the agent's home folder written `~`, as the background sheet shows it. The
    /// home is the one wheeld reports: the phone's own is another folder.
    public var shownDirectory: String {
        let mine = home ?? NSHomeDirectory()
        return directory == mine || directory.hasPrefix(mine + "/") ? "~" + directory.dropFirst(mine.count) : directory
    }

    /// The steps as both apps draw them, whose turn runs while the agent is `busy`; nil when it lists none.
    public func stepList(busy: Bool) -> StepList? {
        WheelChat.stepList(entries: steps.map { StepEntry(text: $0.content, status: $0.status) }, turnRunning: busy)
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
