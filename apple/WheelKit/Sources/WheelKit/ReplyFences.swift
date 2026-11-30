import Foundation

/// The ```suggestions fence an orchestrator ends a reply with: one short reply per line, which the
/// chat draws as chips above the composer (`chat.suggestions`); the reply's prose never shows it.
public enum SuggestionsFence {
    /// The most chips a reply offers; lines past it are dropped.
    public static let most = 6

    /// `text` with its last ```suggestions fence taken out, and that fence's replies. A fence
    /// still streaming (no closing ```) is taken out too, so it never flashes as code; its
    /// replies stay empty until it closes.
    public static func split(_ text: String) -> (prose: String, replies: [String]) {
        guard let open = opening(in: text) else { return (text, []) }
        let bodyStart = text[open.upperBound...].firstIndex(of: "\n").map { text.index(after: $0) } ?? text.endIndex
        let prose = String(text[..<open.lowerBound]).trimmingTrailingWhitespace()
        guard let close = closing(in: text, from: bodyStart) else { return (prose, []) }
        let replies = text[bodyStart..<close.lowerBound]
            .split(separator: "\n")
            .map { line -> String in
                var s = line.trimmingCharacters(in: .whitespaces)
                if s.hasPrefix("- ") || s.hasPrefix("* ") { s.removeFirst(2) }
                return s.trimmingCharacters(in: .whitespaces)
            }
            .filter { !$0.isEmpty }
            .reduce(into: [String]()) { if !$0.contains($1) { $0.append($1) } }
        let after = String(text[close.upperBound...]).trimmingCharacters(in: .whitespacesAndNewlines)
        return (after.isEmpty ? prose : prose + "\n\n" + after, Array(replies.prefix(most)))
    }

    /// The last line opening a ```suggestions fence, from its backticks to the end of the hint.
    private static func opening(in text: String) -> Range<String.Index>? {
        var found: Range<String.Index>?
        var from = text.startIndex
        while let r = text.range(of: "```suggestions", range: from..<text.endIndex) {
            let atLineStart = r.lowerBound == text.startIndex || text[text.index(before: r.lowerBound)] == "\n"
            let rest = text[r.upperBound...].prefix { $0 != "\n" }
            if atLineStart, rest.allSatisfy(\.isWhitespace) { found = r }
            from = r.upperBound
        }
        return found
    }

    /// The ``` line closing the fence whose body starts at `from`.
    private static func closing(in text: String, from: String.Index) -> Range<String.Index>? {
        var lineStart = from
        while lineStart < text.endIndex {
            let lineEnd = text[lineStart...].firstIndex(of: "\n") ?? text.endIndex
            if text[lineStart..<lineEnd].trimmingCharacters(in: .whitespaces) == "```" {
                return lineStart..<lineEnd
            }
            lineStart = lineEnd < text.endIndex ? text.index(after: lineEnd) : text.endIndex
        }
        return nil
    }
}

/// The ```agents fence an orchestrator writes for the state of agents it reports on: one line per
/// agent, the agent's pane id first, then what it is doing (`p12 wants to run git push`). The chat
/// draws each line as a tool row whose icon follows the pane's live state.
public enum AgentsFence {
    public struct Line: Equatable, Sendable {
        /// The pane the line is about; empty when the line names none.
        public var pane: String
        public var text: String
    }

    public static func handles(_ language: String?) -> Bool {
        language?.trimmingCharacters(in: .whitespaces).lowercased() == "agents"
    }

    /// The fence's lines; a first word that is not a pane id (`p` and digits, in backticks or not)
    /// leaves the whole line as text with no pane.
    public static func parse(_ text: String) -> [Line] {
        text.split(separator: "\n").compactMap { raw in
            let line = raw.trimmingCharacters(in: .whitespaces)
            guard !line.isEmpty else { return nil }
            let first = line.prefix { !$0.isWhitespace }
            let id = first.trimmingCharacters(in: CharacterSet(charactersIn: "`"))
            guard isPane(id) else { return Line(pane: "", text: line) }
            var rest = line.dropFirst(first.count).trimmingCharacters(in: .whitespaces)
            if rest.hasPrefix("—") || rest.hasPrefix("-") || rest.hasPrefix(":") {
                rest = String(rest.dropFirst()).trimmingCharacters(in: .whitespaces)
            }
            return Line(pane: id, text: rest)
        }
    }

    private static func isPane(_ s: String) -> Bool {
        s.count > 1 && s.first == "p" && s.dropFirst().allSatisfy(\.isASCII) && s.dropFirst().allSatisfy(\.isNumber)
    }
}

private extension String {
    func trimmingTrailingWhitespace() -> String {
        guard let last = lastIndex(where: { !$0.isWhitespace }) else { return "" }
        return String(self[...last])
    }
}
