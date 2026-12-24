import Foundation

/// How a chat draws, as the daemon resolved the `chat.*` settings for one space: the type, the
/// spacing and the reading width. A key the daemon does not list, or a value this build does not
/// know, leaves the built-in default for that field, so an older daemon draws a chat as before.
public struct ChatAppearance: Sendable, Equatable {
    public enum Family: String, Sendable, CaseIterable { case system, serif, rounded, mono }
    public enum Density: String, Sendable, CaseIterable { case compact, comfortable, spacious }
    public enum QuoteStyle: String, Sendable, CaseIterable { case bar, fill, italic }
    public enum CodeTheme: String, Sendable, CaseIterable {
        case wheelMuted = "wheel-muted", xcode, github, mono, solarized
    }
    public enum CodeFont: String, Sendable, CaseIterable {
        case sfMono = "sf-mono", menlo, monaco, courierNew = "courier-new"
    }
    public enum CodeWrap: String, Sendable, CaseIterable { case scroll, wrap }
    /// How code inside a sentence is set apart: a rounded box, a flat tint, or nothing.
    public enum InlineCode: String, Sendable, CaseIterable { case box, tint, plain }
    /// Where a list's bullet sits: just inside the text's edge, or right against the item's text.
    public enum ListBullet: String, Sendable, CaseIterable { case inset, hanging }

    public var family: Family = .system
    /// Points. Tool lines and times are drawn a step or two under it.
    public var size = ChatAppearance.metrics.size
    /// A multiple of the size.
    public var lineHeight = ChatAppearance.metrics.lineHeight
    /// Points between the paragraphs and blocks of a reply.
    public var paragraphSpacing = ChatAppearance.metrics.paragraphSpacing
    /// The weight of bold, headings and table headers: 600 or 700.
    public var boldWeight = 700
    public enum BoldColor: String, Sendable, CaseIterable { case strong, accent }
    public enum TextColor: String, Sendable, CaseIterable { case muted, strong }
    public var boldColor: BoldColor = .strong
    public var textColor: TextColor = .muted
    /// The widest a reply and a message may be, in points; nil is the whole pane.
    public var maxWidth: Double?
    public var density: Density = .comfortable
    public enum MessageStyle: String, Sendable, CaseIterable { case wash, bubble, accent, plain }
    public enum MessageAlign: String, Sendable, CaseIterable { case right, left }
    public var messageStyle: MessageStyle = .wash
    public var messageAlign: MessageAlign = .right
    /// Show the send time under each message.
    public var timestamps = false
    /// Draw a reply's ```suggestions block as chips above the composer: `chat.suggestions`.
    public var suggestions = true
    /// What the transcript folds into lines and cards.
    public var layout = standardLayout()
    public var quoteStyle: QuoteStyle = .bar
    /// Points between the items of a list.
    public var listSpacing = ChatAppearance.metrics.listSpacing
    public var listBullet: ListBullet = .inset
    public var codeTheme: CodeTheme = .wheelMuted
    public var codeFont: CodeFont = .sfMono
    /// Points.
    public var codeSize = ChatAppearance.metrics.codeSize
    public var codeWrap: CodeWrap = .scroll
    public var inlineCode: InlineCode = .box
    /// A hairline border around a code block.
    public var codeBlockBorder = true
    /// Points above a code block.
    public var codeBlockSpacing = ChatAppearance.metrics.codeBlockSpacing
    /// Number the lines of a code block over three lines.
    public var lineNumbers = false
    /// What a file path, a pane id and a web link in a reply do.
    public var links = ChatLinkSettings()
    /// What the line under the composer shows, in order: `chat.footer.items`.
    public var footerItems: [String] = ChatAppearance.defaultFooterItems
    public static let defaultFooterItems = ["context", "background", "directory", "branch", "changes", "profile", "billing"]
    /// The plugin pane that fills that line: `chat.footer.artifact`, empty for the built-in items.
    public var footerArtifact = ""
    /// Whether `strip.command` or `strip.artifact` puts something else where the usage strip goes.
    public var stripReplaced = false
    /// Draw an image a reply shows in the transcript; false leaves it a link.
    public var imagesInline = true
    /// The tallest an inline image may be, in points.
    public var imageMaxHeight = ChatAppearance.metrics.imageMaxHeight

    public static let standard = ChatAppearance()

    public init() {}

    /// The appearance in force for the space `settings` was resolved for.
    public init(settings: [SettingInfo]) {
        func value(_ key: String) -> String? { settings.first { $0.key == key }?.value }
        if let v = value("chat.font.family").flatMap(Family.init(rawValue:)) { family = v }
        if let v = value("chat.font.size").flatMap(Double.init) { size = v }
        if let v = value("chat.line_height").flatMap(Double.init) { lineHeight = v }
        if let v = value("chat.paragraph_spacing").flatMap(Double.init) { paragraphSpacing = v }
        if let v = value("chat.bold.weight").flatMap(Int.init) { boldWeight = v }
        if let v = value("chat.bold.color").flatMap(BoldColor.init(rawValue:)) { boldColor = v }
        if let v = value("chat.text.color").flatMap(TextColor.init(rawValue:)) { textColor = v }
        maxWidth = value("chat.max_width").flatMap(Double.init)
        if let v = value("chat.density").flatMap(Density.init(rawValue:)) { density = v }
        if let v = value("chat.message.style").flatMap(MessageStyle.init(rawValue:)) { messageStyle = v }
        if let v = value("chat.message.align").flatMap(MessageAlign.init(rawValue:)) { messageAlign = v }
        if let v = value("chat.timestamps") { timestamps = v == "true" }
        if let v = value("chat.suggestions") { suggestions = v == "true" }
        layout = layoutFromSettings(settings: Dictionary(settings.map { ($0.key, $0.value) }, uniquingKeysWith: { first, _ in first }))
        if let v = value("chat.quote.style").flatMap(QuoteStyle.init(rawValue:)) { quoteStyle = v }
        if let v = value("chat.list.spacing").flatMap(Double.init) { listSpacing = v }
        if let v = value("chat.list.bullet").flatMap(ListBullet.init(rawValue:)) { listBullet = v }
        if let v = value("code.theme").flatMap(CodeTheme.init(rawValue:)) { codeTheme = v }
        if let v = value("code.font").flatMap(CodeFont.init(rawValue:)) { codeFont = v }
        if let v = value("code.size").flatMap(Double.init) { codeSize = v }
        if let v = value("code.wrap").flatMap(CodeWrap.init(rawValue:)) { codeWrap = v }
        if let v = value("code.inline").flatMap(InlineCode.init(rawValue:)) { inlineCode = v }
        if let v = value("code.block.border") { codeBlockBorder = v == "true" }
        if let v = value("code.block.spacing").flatMap(Double.init) { codeBlockSpacing = v }
        if let v = value("code.line_numbers") { lineNumbers = v == "true" }
        if let v = value("chat.links.files").flatMap(ChatLinkSettings.Files.init(rawValue:)) { links.files = v }
        if let v = value("chat.links.file_label").flatMap(ChatLinkSettings.FileLabel.init(rawValue:)) { links.fileLabel = v }
        if let v = value("chat.links.panes") { links.panes = v == "true" }
        if let v = value("links.open").flatMap(ChatLinkSettings.Open.init(rawValue:)) { links.open = v }
        if let v = value("chat.links.underline") { links.underline = v == "true" }
        if let v = value("chat.links.color").flatMap(ChatLinkSettings.LinkColor.init(rawValue:)) { links.color = v }
        if let v = value("chat.links.patterns") { links.patterns = ChatLinkPattern.parse(v) }
        if let v = value("chat.images.inline") { imagesInline = v == "true" }
        if let v = value("chat.images.max_height").flatMap(Double.init) { imageMaxHeight = v }
        if let v = value("chat.footer.artifact") { footerArtifact = v }
        stripReplaced = ["strip.command", "strip.artifact"].contains { value($0)?.isEmpty == false }
        if let v = value("chat.footer.items") { footerItems = v.split(separator: ",").map { String($0).trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty } }
    }

    /// The sizes and gaps both apps read, from the shared library.
    public static let metrics = chatMetrics()

    /// Size of tool, reasoning and permission lines.
    public var lineSize: Double { size - Self.metrics.lineStep }
    /// Size of times, counts and settings.
    public var metaSize: Double { size - Self.metrics.metaStep }

    /// Extra points between the lines of text of `size`, over the font's own line height (about
    /// 1.2 times its size).
    public func lineSpacing(for size: Double) -> Double { WheelChat.lineSpacing(size: size, lineHeight: lineHeight) }

    /// Points between two blocks of body text set `points` apart, as a stylesheet draws them: the
    /// gap plus the whole line spacing, half from the line box below the upper block's last line and
    /// half from the box above the lower block's first, since SwiftUI adds line spacing only between
    /// the lines inside one block.
    public func blockGap(_ points: Double) -> Double { WheelChat.blockGap(points: points, size: size, lineHeight: lineHeight) }

    private static let compact = chatGaps(density: WheelChat.Density.compact)
    private static let comfortable = chatGaps(density: WheelChat.Density.comfortable)
    private static let spacious = chatGaps(density: WheelChat.Density.spacious)
    /// The gaps at this density, from the shared library.
    private var gaps: ChatGaps {
        switch density {
        case .compact: Self.compact
        case .comfortable: Self.comfortable
        case .spacious: Self.spacious
        }
    }
    /// Space above a message that starts a turn.
    public var turnGap: Double { gaps.turn }
    /// Space between a message and the reply under it.
    public var replyGap: Double { gaps.reply }
    /// Space between the parts of one reply.
    public var partGap: Double { gaps.part }
}

/// The appearance in force for each space, kept by a client from the settings lists the daemon
/// answers with. A chat draws from its own space's entry, so a project that sets `chat.font.size`
/// changes its chats and no other space's.
public struct ChatAppearances: Equatable, Sendable {
    public private(set) var bySpace: [String: ChatAppearance] = [:]

    public init() {}

    /// A settings list resolved for `space`; a list with no space is the machine view, which no
    /// chat draws from.
    public mutating func store(_ list: [SettingInfo], for space: String?) {
        guard let space else { return }
        bySpace[space] = ChatAppearance(settings: list)
    }

    /// Forget the spaces that are gone, and every entry when `reset`.
    public mutating func keep(only spaces: [SpaceInfo], reset: Bool = false) {
        let ids = Set(spaces.map(\.id))
        bySpace = reset ? [:] : bySpace.filter { ids.contains($0.key) }
    }

    /// The spaces in `spaces` with no entry yet.
    public func missing(in spaces: [SpaceInfo]) -> [String] {
        spaces.map(\.id).filter { bySpace[$0] == nil }
    }

    /// The appearance of the chat showing `agent`: its space's, else the defaults.
    public func appearance(forAgent agent: String, in spaces: [SpaceInfo]) -> ChatAppearance {
        for space in spaces {
            for pane in space.ownedPanes {
                if case let .agent(name, _, _) = pane.kind, name == agent { return bySpace[space.id] ?? .standard }
            }
        }
        return .standard
    }
}
