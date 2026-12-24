import Foundation
import SwiftUI
import Textual
import WheelKit

/// What a reply draws beyond plain Markdown: typeset maths, a swatch beside a hex colour in
/// inline code, and a local-time popover on an ISO 8601 timestamp. `ChatRich.prepare` rewrites a
/// reply's Markdown into what Textual draws and reports what it found, so the debug `/state`
/// reads back the same facts the screen shows.
enum ChatRich {
    struct Math: Equatable { let latex: String; let display: Bool }
    struct Time: Equatable { let iso: String; let local: String }

    struct Prepared {
        var markdown: String
        /// The swatch pseudo-emoji the rewrite added; Textual's `.emoji` extension turns each into a swatch.
        var emoji: Set<Emoji> = []
        var syntax: [AttributedStringMarkdownParser.SyntaxExtension] = []
        var math: [Math] = []
        var swatches: [String] = []
        var times: [Time] = []
        /// The Markdown with each drawn mark as the one character it takes in the layout, linked to
        /// the mark's address so a copy finds its words (`copied(mark:)`).
        var prose: String {
            emoji.reduce(markdown) { text, mark in
                let address = mark.url.absoluteString
                return text
                    .replacingOccurrences(of: " :\(mark.shortcode):", with: address.hasPrefix(swatchScheme) ? "[ \u{FFFC}](<\(address)>)" : " [\u{FFFC}](<\(address)>)")
                    .replacingOccurrences(of: ":\(mark.shortcode):", with: "[\u{FFFC}](<\(address)>)")
            }
        }
    }

    /// What a drawn mark copies as: a chip its words, a swatch nothing. Nil for any other address.
    static func copied(mark url: URL) -> String? {
        if url.scheme == swatchScheme { return "" }
        guard url.scheme == badgeScheme else { return nil }
        return URLComponents(url: url, resolvingAgainstBaseURL: false)?.path.split(separator: "/", maxSplits: 1).last.map(String.init) ?? ""
    }

    /// The drawn characters of `text` that the agent never wrote, in order, and what each copies as:
    /// a web link's arrow and the room beside inline code nothing, a price's fullwidth `＄` a `$`.
    /// Ranges are in UTF-16 units.
    static func written(_ text: String, page: Bool) -> [(range: Range<Int>, text: String)] {
        var found = text.utf16.enumerated().filter { $0.element == 0xFF04 }.map { ($0.offset..<($0.offset + 1), "$") }
        if page, text.hasSuffix(arrow) {
            let end = text.utf16.count
            found.append(((end - arrow.utf16.count)..<end, ""))
        }
        for part in text.ranges(of: room) {
            found.append((part.lowerBound.utf16Offset(in: text)..<part.upperBound.utf16Offset(in: text), ""))
        }
        return found.sorted { $0.0.lowerBound < $1.0.lowerBound }.map { (range: $0.0, text: $0.1) }
    }

    /// The scheme of a chip's address: `wheel-badge:<colour>/<label>`.
    static let badgeScheme = "wheel-badge"
    nonisolated(unsafe) private static let link = /\[([^\]\n]*)\]\(([^)\n]*)\)/
    /// The arrow after a web link, on the line of the link's last word.
    static let arrow = "\u{2060}\u{202F}\u{2197}\u{FE0E}"
    /// What the ends of the box behind inline code sit on. The joiners keep it on the code's line,
    /// and keep a `**` beside it from meeting a space.
    static let room = "\u{2060}\u{202F}\u{202F}\u{2060}"

    /// The URL scheme of a timestamp link, and the prefix of a swatch's shortcode and URL.
    static let timeScheme = "wheel-time"
    static let swatchScheme = "wheel-swatch"
    private static let swatchPrefix = "swatch_"

    nonisolated(unsafe) private static let isoStamp = /\d{4}-\d{2}-\d{2}T\d{2}:\d{2}(?::\d{2}(?:\.\d+)?)?(?:Z|[+-]\d{2}:?\d{2})/
    nonisolated(unsafe) private static let codeSpan = /`+[^`\n]+`+/
    nonisolated(unsafe) private static let linkDestination = /\[[^\]\n]*\]\([^)\n]*\)|<[a-z]+:[^>\s]*>|https?:\/\/[^\s)>]+/
    /// Pandoc's rule for `$…$`: no space just inside either `$`, and no digit right after the
    /// closing one, so "costs $5 and $10" stays money.
    nonisolated(unsafe) private static let inlineMath = /\$(?!\$)(?!\s)((?:\\\$|[^$\n])*?[^$\s\n\\])\$(?![0-9$])/
    nonisolated(unsafe) private static let blockMath = /(?s)\$\$(.+?)\$\$/
    nonisolated(unsafe) private static let mathFence = /\$\$/

    /// Whether `line` closes the fence `open` started: as many of its marks or more, and nothing after.
    private static func closes(_ line: Substring, _ open: Substring) -> Bool {
        let marks = line.prefix { $0 == open.first }
        return marks.count >= open.count && line[marks.endIndex...].allSatisfy(\.isWhitespace)
    }

    static func prepare(_ markdown: String, now: Date = .now, zone: TimeZone = .current) -> Prepared {
        var out: [String] = []
        var prepared = Prepared(markdown: "")
        prepared.math = maths(in: markdown)
        var fence: Substring?
        var inBlockMath = false
        for line in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop(while: { $0 == " " })
            if let open = fence {
                if closes(trimmed, open) { fence = nil }
                out.append(String(line))
                continue
            }
            // A `$$` block that spans lines is LaTeX to the last line; nothing in it is prose.
            let fences = line.matches(of: mathFence).count
            if inBlockMath || fences % 2 == 1 {
                if fences % 2 == 1 { inBlockMath.toggle() }
                out.append(String(line))
                continue
            }
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                fence = trimmed.prefix { $0 == trimmed.first }
                out.append(String(line))
                continue
            }
            out.append(rewrite(String(line), into: &prepared, now: now, zone: zone))
        }
        prepared.markdown = out.joined(separator: "\n")
        if !prepared.math.isEmpty { prepared.syntax.append(.math) }
        if !prepared.emoji.isEmpty { prepared.syntax.append(.emoji(prepared.emoji)) }
        return prepared
    }

    /// One prose line: hex-colour code spans get a swatch, timestamps outside code and link
    /// destinations become links.
    private static func rewrite(_ line: String, into prepared: inout Prepared, now: Date, zone: TimeZone) -> String {
        var result = ""
        var rest = line[...]
        while !rest.isEmpty {
            let code = rest.firstMatch(of: codeSpan)
            let destination = rest.firstMatch(of: linkDestination)
            let next = [code?.range, destination?.range].compactMap { $0 }.min { $0.lowerBound < $1.lowerBound }
            guard let next else {
                result += stamped(String(rest), into: &prepared, now: now, zone: zone)
                break
            }
            result += stamped(String(rest[..<next.lowerBound]), into: &prepared, now: now, zone: zone)
            let protected = String(rest[next])
            result += code?.range == next ? room + protected : marked(protected, image: result.hasSuffix("!"), into: &prepared)
            if let code, code.range == next {
                let body = protected.trimmingCharacters(in: CharacterSet(charactersIn: "`"))
                if let name = hexSwatch(code: body) {
                    prepared.swatches.append("#" + name)
                    prepared.emoji.insert(Emoji(shortcode: swatchPrefix + name, url: URL(string: "\(swatchScheme):\(name)")!))
                    result += " :\(swatchPrefix)\(name):"
                } else {
                    result += room
                }
            }
            rest = rest[next.upperBound...]
        }
        return result
    }

    /// A link as it draws: a chip for a badge's, a web page's with an arrow after its label.
    private static func marked(_ written: String, image: Bool, into prepared: inout Prepared) -> String {
        guard !image, let parts = written.wholeMatch(of: link), !parts.1.contains("![") else { return written }
        let (label, address) = (String(parts.1), String(parts.2))
        if let color = badgeColor(url: address) {
            var url = URLComponents()
            url.scheme = badgeScheme
            url.path = "\(tagColorName(color: color))/\(label)"
            guard let url = url.url else { return label }
            // One shortcode per address, so the same chip twice is one emoji.
            let known = prepared.emoji.first { $0.url == url }
            let emoji = known ?? Emoji(shortcode: "badge_\(prepared.emoji.count)", url: url)
            prepared.emoji.insert(emoji)
            return ":\(emoji.shortcode):"
        }
        let roomy = label.replacing(codeSpan) { room + $0.output + room }
        guard address.hasPrefix("http://") || address.hasPrefix("https://") else { return "[\(roomy)](\(address))" }
        return "[\(roomy)\(arrow)](\(address))"
    }

    /// Prose with its timestamps linked. When the reply holds maths, a `$` outside a maths span
    /// (a price) becomes a fullwidth `＄`, because Textual's own maths pattern would pair it with
    /// the next `$` and typeset what lies between.
    private static func stamped(_ text: String, into prepared: inout Prepared, now: Date, zone: TimeZone) -> String {
        guard !prepared.math.isEmpty, text.contains("$") else {
            return linkedTimes(text, into: &prepared, now: now, zone: zone)
        }
        var result = ""
        var rest = text[...]
        while let m = [rest.firstMatch(of: blockMath)?.range, rest.firstMatch(of: inlineMath)?.range]
            .compactMap({ $0 }).min(by: { $0.lowerBound < $1.lowerBound }) {
            result += linkedTimes(String(rest[..<m.lowerBound]), into: &prepared, now: now, zone: zone)
                .replacingOccurrences(of: "$", with: "\u{FF04}")
            result += rest[m]
            rest = rest[m.upperBound...]
        }
        return result + linkedTimes(String(rest), into: &prepared, now: now, zone: zone).replacingOccurrences(of: "$", with: "\u{FF04}")
    }

    private static func linkedTimes(_ text: String, into prepared: inout Prepared, now: Date, zone: TimeZone) -> String {
        var result = ""
        var rest = text[...]
        while let match = rest.firstMatch(of: isoStamp) {
            let iso = String(rest[match.range])
            result += rest[..<match.range.lowerBound]
            if let local = localTime(iso, now: now, zone: zone) {
                prepared.times.append(Time(iso: iso, local: local))
                result += "[\(iso)](\(timeScheme):\(iso.replacingOccurrences(of: "+", with: "%2B")))"
            } else {
                result += iso
            }
            rest = rest[match.range.upperBound...]
        }
        return result + rest
    }

    /// Every `$$…$$` and `$…$` in the prose of `markdown`, in order.
    static func maths(in markdown: String) -> [Math] {
        var found: [Math] = []
        var fence: Substring?
        var prose: [String] = []
        for line in markdown.split(separator: "\n", omittingEmptySubsequences: false) {
            let trimmed = line.drop(while: { $0 == " " })
            if let open = fence {
                if closes(trimmed, open) { fence = nil }
                continue
            }
            if trimmed.hasPrefix("```") || trimmed.hasPrefix("~~~") {
                fence = trimmed.prefix { $0 == trimmed.first }
                continue
            }
            prose.append(String(line).replacing(codeSpan, with: ""))
        }
        var text = prose.joined(separator: "\n")
        for match in text.matches(of: blockMath) { found.append(Math(latex: String(match.1), display: true)) }
        text = text.replacing(blockMath, with: "")
        for match in text.matches(of: inlineMath) { found.append(Math(latex: String(match.1), display: false)) }
        return found
    }

    /// `12:04pm EDT` for 16:04:58Z in New York; the date goes first when it is not today.
    static func localTime(_ iso: String, now: Date = .now, zone: TimeZone = .current) -> String? {
        // The formatter wants seconds and a `+hh:mm` zone; ISO 8601 allows both to be shorter.
        guard let parts = iso.wholeMatch(of: /(\d{4}-\d{2}-\d{2}T\d{2}:\d{2})(:\d{2})?(\.\d+)?(Z|[+-]\d{2}(?::?\d{2})?)/) else { return nil }
        var offset = String(parts.4)
        if offset != "Z" {
            let digits = offset.dropFirst().filter(\.isNumber)
            offset = String(offset.first!) + digits.prefix(2) + ":" + (digits.count > 2 ? digits.suffix(2) : "00")
        }
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = parts.3 == nil ? [.withInternetDateTime] : [.withInternetDateTime, .withFractionalSeconds]
        let date = formatter.date(from: "\(parts.1)\(parts.2 ?? ":00")\(parts.3 ?? "")\(offset)")
        guard let date else { return nil }
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let clock = DateFormatter()
        clock.locale = Locale(identifier: "en_US_POSIX")
        clock.timeZone = zone
        clock.amSymbol = "am"
        clock.pmSymbol = "pm"
        clock.dateFormat = calendar.isDate(date, inSameDayAs: now) ? "h:mma zzz" : "MMM d, h:mma zzz"
        return clock.string(from: date)
    }

    /// The ISO text a timestamp link carries.
    static func timestamp(of url: URL) -> String? {
        guard url.scheme == timeScheme else { return nil }
        return url.absoluteString.dropFirst(timeScheme.count + 1).removingPercentEncoding
    }
}

/// What the replies of a chat draw, for the debug `/state`.
public enum ChatRichReport {
    public static func report(of replies: [String]) -> [String: Any] {
        let prepared = replies.map { ChatRich.prepare($0) }
        return [
            "math": prepared.flatMap(\.math).map { ["latex": $0.latex, "display": $0.display] as [String: Any] },
            "swatches": prepared.flatMap(\.swatches),
            "times": prepared.flatMap(\.times).map { ["iso": $0.iso, "local": $0.local] },
        ]
    }
}

/// A small rounded square in a hex colour, drawn in the line of text beside the code that names it.
struct SwatchAttachment: Textual.Attachment {
    let hex: String
    let side: CGFloat

    var description: String { "" }
    var selectionStyle: AttachmentSelectionStyle { .text }

    var body: some View {
        RoundedRectangle(cornerRadius: 2.5, style: .continuous)
            .fill(Color(hex: hex) ?? .clear)
            .overlay(RoundedRectangle(cornerRadius: 2.5, style: .continuous).strokeBorder(Color.primary.opacity(0.25), lineWidth: 0.5))
            .frame(width: side, height: side)
    }

    func baselineOffset(in _: TextEnvironmentValues) -> CGFloat { -side * 0.12 }
    func sizeThatFits(_: ProposedViewSize, in _: TextEnvironmentValues) -> CGSize { CGSize(width: side, height: side) }
}

/// A chip in a line of text or a table cell: its words on its colour's wash.
struct BadgeAttachment: Textual.Attachment {
    let label: String
    let color: TagColor

    var description: String { label }
    var selectionStyle: AttachmentSelectionStyle { .text }
    var body: some View { ReplyBadge(label: label, color: color) }

    func baselineOffset(in _: TextEnvironmentValues) -> CGFloat { -5.5 }
    func sizeThatFits(_: ProposedViewSize, in _: TextEnvironmentValues) -> CGSize { ReplyBadge.size(of: label) }
}

/// A mark `ChatRich` writes into a line of text: a swatch or a chip.
enum ReplyMark: Textual.Attachment {
    case swatch(SwatchAttachment)
    case badge(BadgeAttachment)

    var description: String {
        switch self {
        case let .swatch(mark): mark.description
        case let .badge(mark): mark.description
        }
    }
    var selectionStyle: AttachmentSelectionStyle { .text }

    @ViewBuilder var body: some View {
        switch self {
        case let .swatch(mark): mark.body
        case let .badge(mark): mark.body
        }
    }

    func baselineOffset(in environment: TextEnvironmentValues) -> CGFloat {
        switch self {
        case let .swatch(mark): mark.baselineOffset(in: environment)
        case let .badge(mark): mark.baselineOffset(in: environment)
        }
    }

    func sizeThatFits(_ proposal: ProposedViewSize, in environment: TextEnvironmentValues) -> CGSize {
        switch self {
        case let .swatch(mark): mark.sizeThatFits(proposal, in: environment)
        case let .badge(mark): mark.sizeThatFits(proposal, in: environment)
        }
    }
}

/// Resolves the `wheel-swatch:` and `wheel-badge:` addresses `ChatRich` writes into a reply.
struct ReplyMarkLoader: AttachmentLoader {
    let side: CGFloat

    func attachment(for url: URL, text _: String, environment _: ColorEnvironmentValues) async throws -> ReplyMark {
        if url.scheme == ChatRich.badgeScheme, let parts = URLComponents(url: url, resolvingAgainstBaseURL: false)?.path.split(separator: "/", maxSplits: 1), parts.count == 2 {
            return .badge(BadgeAttachment(label: String(parts[1]), color: tagColor(name: String(parts[0])) ?? .slate))
        }
        return .swatch(SwatchAttachment(hex: url.absoluteString.dropFirst(ChatRich.swatchScheme.count + 1).description, side: side))
    }
}

extension Color {
    /// `rgb`, `rrggbb` or `rrggbbaa` hex digits, no `#`.
    init?(hex: String) {
        var digits = hex.hasPrefix("#") ? String(hex.dropFirst()) : hex
        if digits.count == 3 { digits = digits.map { "\($0)\($0)" }.joined() }
        guard digits.count == 6 || digits.count == 8, let value = UInt64(digits, radix: 16) else { return nil }
        let shift: UInt64 = digits.count == 8 ? 8 : 0
        let alpha = digits.count == 8 ? Double(value & 0xFF) / 255 : 1
        self.init(.sRGB,
                  red: Double((value >> (16 + shift)) & 0xFF) / 255,
                  green: Double((value >> (8 + shift)) & 0xFF) / 255,
                  blue: Double((value >> shift) & 0xFF) / 255,
                  opacity: alpha)
    }
}
