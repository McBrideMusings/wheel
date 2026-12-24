import Foundation
import WheelKit

/// The text a reply shows, with the Markdown syntax taken out: the characters a person sees and
/// selects, in the order they see them. Selection offsets, the highlight and a copy all count in
/// these characters, so a `**` or a `#` in the source moves nothing and never reaches the
/// pasteboard.
public struct RenderedProse: Equatable, Sendable {
    public enum Face: Equatable, Sendable {
        case plain, strong, emphasis, strongEmphasis, code
        /// A line of a fenced or indented code block; `code` is code inside a sentence.
        case codeBlock
        /// A heading of this level (1 to 6).
        case heading(Int)
    }

    /// A stretch of the text drawn in one face, in UTF-16 units.
    public struct Run: Equatable, Sendable {
        public var range: Range<Int>
        public var face: Face
    }

    /// A link's visible text, in UTF-16 units, and where it goes.
    public struct Link: Equatable, Sendable {
        public var range: Range<Int>
        public var url: String
    }

    /// A stretch of the text that copies as other text than it shows: a file link as its full
    /// path, an image as its Markdown source.
    public struct Copy: Equatable, Sendable {
        public var range: Range<Int>
        public var text: String
    }

    public let text: String
    public let runs: [Run]
    public let links: [Link]
    public let copies: [Copy]
    public var length: Int { text.utf16.count }

    public init(text: String, runs: [Run] = [], links: [Link] = [], copies: [Copy] = []) {
        self.text = text
        self.runs = runs
        self.links = links
        self.copies = copies
    }

    /// What a selection of `range` puts on the pasteboard: the drawn characters, with each
    /// `copies` stretch the range covers whole written as its own text.
    public func copied(_ range: Range<Int>) -> String {
        let string = text as NSString
        var out = ""
        var at = max(range.lowerBound, 0)
        let end = min(range.upperBound, string.length)
        guard at < end else { return "" }
        for copy in copies where copy.range.lowerBound >= at && copy.range.upperBound <= end {
            out += string.substring(with: NSRange(location: at, length: copy.range.lowerBound - at))
            out += copy.text
            at = copy.range.upperBound
        }
        return out + string.substring(with: NSRange(location: at, length: end - at))
    }

    /// Text shown exactly as written, such as a person's message.
    public static func plain(_ text: String) -> RenderedProse {
        RenderedProse(text: text)
    }

    /// The Markdown source as the reply view renders it: blocks apart by a blank line, list items
    /// by a line break with their marker, code blocks as they are written.
    public static func markdown(_ source: String) -> RenderedProse {
        if let cached = cache.object(forKey: source as NSString) { return cached.value }
        let value = parse(source)
        cache.setObject(Box(value), forKey: source as NSString)
        return value
    }

    private final class Box {
        let value: RenderedProse
        init(_ value: RenderedProse) { self.value = value }
    }

    private nonisolated(unsafe) static let cache: NSCache<NSString, Box> = {
        let cache = NSCache<NSString, Box>()
        cache.countLimit = 200
        return cache
    }()

    private static func parse(_ source: String) -> RenderedProse {
        guard let parsed = try? AttributedString(markdown: source) else { return .plain(source) }
        var text = ""
        var length = 0
        var runs: [Run] = []
        var links: [Link] = []
        var copies: [Copy] = []
        var lastImage: URL?
        var previous: [PresentationIntent.IntentType] = []
        var started = false
        for run in parsed.runs {
            // An image is drawn as one attachment, whatever its alt text says.
            let raw = String(parsed[run.range].characters)
            // An image styled in its alt text arrives as several runs; it is one attachment.
            let continuesImage = run.imageURL != nil && run.imageURL == lastImage
            lastImage = run.imageURL
            let chunk = run.imageURL == nil ? raw : continuesImage ? "" : "\u{FFFC}"
            let components = run.presentationIntent?.components ?? []
            // Outermost first, so the block this run sits in is last.
            let path = Array(components.reversed())
            let block = path.last
            var prefix = ""
            if started, block?.identity != previous.last?.identity {
                prefix = inSameList(path, previous) ? "\n" : "\n\n"
            }
            if block?.identity != previous.last?.identity, let marker = listMarker(path, after: previous) {
                prefix += marker
            }
            if !prefix.isEmpty {
                text += prefix
                length += prefix.utf16.count
            }
            let units = chunk.utf16.count
            if units > 0 {
                let face = face(of: run.inlinePresentationIntent, path: path)
                if face != .plain { runs.append(Run(range: length..<(length + units), face: face)) }
                let mark = run.link.flatMap(ChatRich.copied(mark:))
                if let copy = mark ?? copyText(of: run, shown: raw) {
                    // A link styled inside its label arrives as several runs; they copy as one.
                    if let last = copies.last, last.text == copy, last.range.upperBound == length {
                        copies[copies.count - 1].range = last.range.lowerBound..<(length + units)
                    } else {
                        copies.append(Copy(range: length..<(length + units), text: copy))
                    }
                } else {
                    for part in ChatRich.written(chunk, page: run.link.map(ChatLinkStyle.isPage) ?? false) {
                        copies.append(Copy(range: (length + part.range.lowerBound)..<(length + part.range.upperBound), text: part.text))
                    }
                }
                if mark == nil, let url = run.link?.absoluteString {
                    // Adjacent runs of one link (a bold word inside it) are one link.
                    if let last = links.last, last.url == url, last.range.upperBound == length {
                        links[links.count - 1].range = last.range.lowerBound..<(length + units)
                    } else {
                        links.append(Link(range: length..<(length + units), url: url))
                    }
                }
                text += chunk
                length += units
            }
            previous = path
            started = true
        }
        return RenderedProse(text: text, runs: runs, links: links, copies: copies)
    }

    /// The text a link or image run copies as, when it is not the characters it shows.
    private static func copyText(of run: AttributedString.Runs.Run, shown: String) -> String? {
        if let image = run.imageURL {
            let alt = shown.replacingOccurrences(of: "\u{FFFC}", with: "")
            return "![\(alt)](\(image.absoluteString))"
        }
        if let link = run.link, case let .file(path, line)? = ChatLinkAction(url: link) {
            return line.map { "\(path):\($0)" } ?? path
        }
        return nil
    }

    /// Both blocks sit in one list, so their items follow on consecutive lines.
    private static func inSameList(_ a: [PresentationIntent.IntentType], _ b: [PresentationIntent.IntentType]) -> Bool {
        guard let listA = a.first(where: { if case .unorderedList = $0.kind { true } else if case .orderedList = $0.kind { true } else { false } }),
              let listB = b.first(where: { if case .unorderedList = $0.kind { true } else if case .orderedList = $0.kind { true } else { false } })
        else { return false }
        return listA.identity == listB.identity
    }

    /// The bullet or number a list item starts with, when the path ends in a list item's paragraph.
    private static func listMarker(_ path: [PresentationIntent.IntentType], after previous: [PresentationIntent.IntentType]) -> String? {
        guard let item = path.last(where: { if case .listItem = $0.kind { true } else { false } }),
              case let .listItem(ordinal) = item.kind,
              !previous.contains(where: { $0.identity == item.identity }) else { return nil }
        let ordered = path.contains { if case .orderedList = $0.kind { true } else { false } }
        return ordered ? "\(ordinal). " : "• "
    }

    private static func face(of inline: InlinePresentationIntent?, path: [PresentationIntent.IntentType]) -> Face {
        for intent in path.reversed() {
            if case let .header(level) = intent.kind { return .heading(level) }
            if case .codeBlock = intent.kind { return .codeBlock }
        }
        guard let inline else { return .plain }
        if inline.contains(.code) { return .code }
        switch (inline.contains(.stronglyEmphasized), inline.contains(.emphasized)) {
        case (true, true): return .strongEmphasis
        case (true, false): return .strong
        case (false, true): return .emphasis
        default: return .plain
        }
    }
}

extension RenderedProse {
    /// The word under `offset` (or ending there), for a double-click; nil on a space or a symbol.
    public func wordRange(at offset: Int) -> Range<Int>? {
        let string = text as NSString
        guard string.length > 0 else { return nil }
        let at = min(max(offset, 0), string.length)
        var words: [Range<Int>] = []
        string.enumerateSubstrings(in: NSRange(location: 0, length: string.length), options: [.byWords, .substringNotRequired]) { _, range, _, _ in
            words.append(range.location..<(range.location + range.length))
        }
        return words.first { $0.contains(at) } ?? words.first { $0.upperBound == at }
    }

    /// The block under `offset` up to its line breaks, for a triple-click: a paragraph, a list
    /// item or a line of code.
    public func paragraphRange(at offset: Int) -> Range<Int>? {
        let string = text as NSString
        guard string.length > 0 else { return nil }
        let at = min(max(offset, 0), string.length)
        let before = string.range(of: "\n", options: .backwards, range: NSRange(location: 0, length: at))
        let start = before.location == NSNotFound ? 0 : before.location + 1
        let after = string.range(of: "\n", range: NSRange(location: at, length: string.length - at))
        let end = after.location == NSNotFound ? string.length : after.location
        return start < end ? start..<end : nil
    }
}
