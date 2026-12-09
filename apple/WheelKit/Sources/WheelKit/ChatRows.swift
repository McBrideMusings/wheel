import Foundation
// What a chat folds its rows into and the words on each line come from the shared library
// (ADR-0067); every client of WheelKit sees its types.
@_exported import WheelChat

extension TranscriptRow {
    /// The row as the shared chat library reads it: what it is and when it ran. A message's, a
    /// reply's and a thought's text stay here; the layout never reads them.
    public var chatRow: ChatRow {
        ChatRow(
            id: Int64(id), kind: kind.chatKind,
            started: started?.timeIntervalSince1970, ended: ended?.timeIntervalSince1970, open: open,
            turnDone: turnDone, turnEnded: turnEnded?.timeIntervalSince1970, turnStopped: turnStopped
        )
    }
}

extension TranscriptRow.Kind {
    var chatKind: RowKind {
        switch self {
        case let .user(_, queued): .user(queued: queued)
        case .agent: .agent
        case .thought: .thought
        case let .tool(title, kind, status, content, detail):
            .tool(title: title, kind: kind, status: status, content: content.map(\.part), detail: detail)
        case .plan: .plan
        case .mode: .mode
        case .notice: .notice
        case .error: .error
        case .card: .card
        }
    }
}

extension ToolContent {
    /// The part as the shared chat library reads it.
    public var part: ToolPart {
        switch self {
        case let .text(text): .text(text: text)
        case let .diff(path, old, new): .diff(path: path, oldText: old, newText: new)
        case .other: .other
        }
    }
}

extension TurnActivity {
    /// The activity as the shared chat library reads it.
    public var chatActivity: Activity {
        switch self {
        case .waitingForModel: .waitingForModel
        case .thinking: .thinking
        case .writing: .writing
        case .waitingForPermission: .waitingForPermission
        case let .tool(title, kind, content, detail): .tool(title: title, kind: kind, content: content.map(\.part), detail: detail)
        }
    }
}

extension Date {
    /// The time as the shared chat library takes it: seconds since 1970.
    public var chatTime: Double { timeIntervalSince1970 }
}
