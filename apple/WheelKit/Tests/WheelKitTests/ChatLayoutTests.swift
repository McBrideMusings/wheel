import Foundation
import Testing
@testable import WheelKit

/// The shared chat cases (`clients/shared/chat-layout.json`), run through the iPhone's own rows:
/// each case's rows become `TranscriptRow`s, cross to the library as the app sends them, and must
/// lay out into exactly the lines the Rust tests expect.
struct ChatLayoutTests {
    private struct Cases: Decodable {
        let layouts: [LayoutCase]
        let tool_rows: [ToolRowCase]
        let work_entries: [EntriesCase]
        let edits_folds: [FoldCase]
        let elapsed: [[Elapsed]]
        let clock: [[Elapsed]]
    }

    /// A `[seconds, "words"]` pair's halves.
    private enum Elapsed: Decodable {
        case seconds(Double), words(String)
        init(from decoder: Decoder) throws {
            let c = try decoder.singleValueContainer()
            if let n = try? c.decode(Double.self) { self = .seconds(n) } else { self = .words(try c.decode(String.self)) }
        }
        var seconds: Double { if case let .seconds(n) = self { n } else { .nan } }
        var words: String { if case let .words(w) = self { w } else { "" } }
    }

    private struct Part: Decodable {
        let type: String
        let text: String?
        let path: String?
        let old_text: String?
        let new_text: String?
        var content: ToolContent {
            type == "text" ? .text(text ?? "") : type == "diff" ? .diff(path: path ?? "", oldText: old_text, newText: new_text ?? "") : .other(type)
        }
    }

    private struct Row: Decodable {
        let id: Int
        let row: String
        let queued: Bool?
        let title: String?
        let kind: String?
        let status: String?
        let content: [Part]?
        let detail: String?
        let started: Double?
        let ended: Double?
        let open: Bool?
        let turn_done: Bool?
        let turn_ended: Double?
        let turn_stopped: Bool?

        var transcriptRow: TranscriptRow {
            let kind: TranscriptRow.Kind = switch row {
            case "user": .user("", queued: queued ?? false)
            case "agent": .agent("")
            case "thought": .thought("")
            case "tool": .tool(title: title ?? "", kind: self.kind ?? "", status: status ?? "", content: (content ?? []).map(\.content), detail: detail)
            case "plan": .plan([])
            case "mode": .mode("")
            case "notice": .notice("")
            case "error": .error("")
            default: .notice("")
            }
            var out = TranscriptRow(id: id, kind: kind)
            out.started = started.map(Date.init(timeIntervalSince1970:))
            out.ended = ended.map(Date.init(timeIntervalSince1970:))
            out.open = open ?? false
            out.turnDone = turn_done ?? false
            out.turnEnded = turn_ended.map(Date.init(timeIntervalSince1970:))
            out.turnStopped = turn_stopped ?? false
            return out
        }
    }

    private struct Line: Decodable, Equatable {
        let item: String
        let rows: [UInt32]
        let words: String
    }

    private struct LayoutCase: Decodable {
        let name: String
        let settings: [String: String]
        let busy: Bool?
        let now: Double?
        let rows: [Row]
        let lines: [Line]
    }

    private struct ToolRowExpect: Decodable, Equatable {
        let symbol: String
        let label: String
        let added: UInt32?
        let removed: UInt32?
        let reason: String?
    }

    private struct ToolRowCase: Decodable {
        let title: String
        let kind: String
        let status: String
        let content: [Part]
        let detail: String?
        let expect: ToolRowExpect
    }

    private struct EntryExpect: Decodable, Equatable {
        let kind: String?
        let rows: [UInt32]
        let words: String
    }

    private struct EntriesCase: Decodable {
        let kinds: [String?]
        let expect: [EntryExpect]
    }

    private struct RestExpect: Decodable, Equatable {
        let count: UInt32
        let added: UInt32
        let removed: UInt32
        let words: String
    }

    private struct FoldExpect: Decodable, Equatable {
        let title: String
        let listed: UInt32
        let rest: RestExpect?
        let show_fewer: Bool
    }

    private struct FoldCase: Decodable {
        let files: Int
        let shown: UInt32
        let all: Bool
        let expect: FoldExpect
    }

    private static let cases: Cases = {
        let repo = URL(filePath: #filePath).deletingLastPathComponent().appending(path: "../../../..").standardized
        return try! JSONDecoder().decode(Cases.self, from: Data(contentsOf: repo.appending(path: "clients/shared/chat-layout.json")))
    }()

    private static func item(_ kind: ItemKind) -> String {
        switch kind {
        case .row: "row"
        case .tools: "tools"
        case .work: "work"
        case .edits: "edits"
        }
    }

    @Test func everyLayoutCaseGivesItsLines() {
        for c in Self.cases.layouts {
            let settings = c.settings.map { SettingInfo(key: $0.key, value: $0.value, origin: .machine, default: "", help: "") }
            let layout = ChatAppearance(settings: settings).layout
            let rows = c.rows.map(\.transcriptRow).map(\.chatRow)
            let got = chatLines(rows: rows, layout: layout, busy: c.busy ?? false, now: c.now ?? 200)
                .map { Line(item: Self.item($0.item), rows: $0.rows, words: $0.words) }
            #expect(got == c.lines, "\(c.name)")
        }
    }

    @Test func everyToolRowReadsAsItsCase() {
        for c in Self.cases.tool_rows {
            let w = toolRowWords(title: c.title, kind: c.kind, status: c.status, content: c.content.map(\.content.part), detail: c.detail)
            let got = ToolRowExpect(symbol: w.symbol, label: w.label, added: w.counts?.added, removed: w.counts?.removed, reason: w.reason)
            #expect(got == c.expect, "\(c.title)")
        }
    }

    @Test func workEntriesFoldRunsOfOneKind() {
        for c in Self.cases.work_entries {
            let rows = c.kinds.enumerated().map { i, kind in
                TranscriptRow(id: i, kind: kind.map { .tool(title: "t", kind: $0, status: "completed", content: []) } ?? .thought("x")).chatRow
            }
            let got = workEntries(rows: rows).map { EntryExpect(kind: $0.kind, rows: $0.rows, words: $0.words) }
            #expect(got == c.expect)
        }
    }

    @Test func theEditsCardFoldsPastTheShownFiles() {
        for c in Self.cases.edits_folds {
            // Each file adds two lines and removes one, as the cases say.
            let rows = (1...c.files).map { i in
                TranscriptRow(id: i, kind: .tool(title: "Edit f\(i).go", kind: "edit", status: "completed",
                                                 content: [.diff(path: "f\(i).go", oldText: "a\n", newText: "b\nc\n")])).chatRow
            }
            let card = editsSummary(rows: rows, shown: c.shown, all: c.all)
            let got = FoldExpect(title: card.title, listed: card.listed,
                                 rest: card.rest.map { RestExpect(count: $0.count, added: $0.added, removed: $0.removed, words: $0.words) },
                                 show_fewer: card.showFewer)
            #expect(got == c.expect, "\(c.files) files, \(c.shown) shown")
        }
    }

    @Test func durationsReadAsTheirCases() {
        for pair in Self.cases.elapsed { #expect(formatElapsed(seconds: pair[0].seconds) == pair[1].words) }
        for pair in Self.cases.clock { #expect(formatClock(seconds: pair[0].seconds) == pair[1].words) }
    }

    /// project-perf's iPhone layout measure: the chat relays out on every new call, so a long
    /// transcript's rows, diffs included, cross to the library and fold within the limit.
    @Test func aLongTranscriptLaysOutWithinTheLimit() {
        let file = (1...80).map { "let line\($0) = \($0)" }.joined(separator: "\n")
        var rows: [TranscriptRow] = []
        for turn in 0..<150 {
            var user = TranscriptRow(id: rows.count, kind: .user("go", queued: false))
            user.turnDone = true
            rows.append(user)
            rows.append(TranscriptRow(id: rows.count, kind: .thought("hm")))
            for call in 0..<10 {
                let content: [ToolContent] = call % 2 == 0
                    ? [.diff(path: "f\(turn)-\(call).swift", oldText: file, newText: file + "\nlet more = \(call)")] : []
                rows.append(TranscriptRow(id: rows.count, kind: .tool(title: "Edit f.swift", kind: call % 2 == 0 ? "edit" : "read", status: "completed", content: content)))
            }
            rows.append(TranscriptRow(id: rows.count, kind: .agent(String(repeating: "done ", count: 200))))
        }
        let clock = ContinuousClock()
        var items: [LayoutItem] = []
        let took = clock.measure { items = layoutItems(rows: rows.map(\.chatRow), layout: standardLayout(), busy: false) }
        print("chat layout: \(rows.count) rows, \(items.count) items in \(took)")
        #expect(items.count == 150 * 4)
        #expect(took < .milliseconds(Self.layoutLimitMs))
    }

    /// The most one relayout of `aLongTranscriptLaysOutWithinTheLimit`'s transcript may take.
    static let layoutLimitMs = 40

    @Test func theLayoutSettingsReachTheAppearance() {
        #expect(ChatAppearance.standard.layout == standardLayout())
        let set = SettingInfo(key: "chat.work.summary", value: "both", origin: .machine, default: "time", help: "")
        #expect(ChatAppearance(settings: [set]).layout.workSummary == .both)
        #expect(ChatAppearance.standard.turnGap == 24 && ChatAppearance.standard.size == 14)
    }
}
