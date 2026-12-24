import Charts
import SwiftUI
import Textual
import WheelKit
#if canImport(AppKit)
import AppKit
#elseif canImport(UIKit)
import UIKit
#endif

private struct InsideQuoteKey: EnvironmentKey { static let defaultValue = false }

extension EnvironmentValues {
    /// A block quote encloses this view, so a nested quote draws its bar but no fill.
    fileprivate var insideQuote: Bool {
        get { self[InsideQuoteKey.self] }
        set { self[InsideQuoteKey.self] = newValue }
    }
}

/// A block quote as the `chat.quote.style` setting draws it. Each level of nesting is one more
/// 2 point bar, never a second panel.
struct ChatBlockQuoteStyle: StructuredText.BlockQuoteStyle {
    let style: ChatAppearance.QuoteStyle
    @Environment(\.insideQuote) private var inside

    @ViewBuilder func makeBody(configuration: Configuration) -> some View {
        let content = configuration.label
            .frame(maxWidth: .infinity, alignment: .leading)
            .environment(\.insideQuote, true)
        switch style {
        case .bar, .fill:
            let filled = style == .fill && !inside
            HStack(alignment: .top, spacing: 8) {
                Rectangle().fill(Color.secondary.opacity(0.5)).frame(width: 2)
                content.foregroundStyle(Color.secondary)
            }
            .fixedSize(horizontal: false, vertical: true)
            .padding(.vertical, filled ? 6 : 0)
            .padding(.trailing, filled ? 8 : 0)
            .background {
                if filled {
                    RoundedRectangle(cornerRadius: 4, style: .continuous).fill(Color.primary.opacity(0.04))
                }
            }
        case .italic:
            HStack(alignment: .top, spacing: 4) {
                Text("\u{201C}").customAttribute(ChatNonProse()).foregroundStyle(.secondary)
                content.italic()
            }
        }
    }
}

/// The code blocks on screen, for the debug server's state and its copy route.
@MainActor
public final class CodeBlockRegistry {
    public static let shared = CodeBlockRegistry()

    public struct Entry {
        public let agent: String
        public let language: String?
        public let text: String
        /// False when Textual's proxy gave no code, so `text` is empty because the read failed.
        public let readable: Bool
        /// How the block draws: `code`, `diff`, `svg` (the image) / `svg-source` (the SVG did not
        /// parse as an image, so its source shows), `chart` / `chart-source` (the chart fence did
        /// not parse, so its source shows with the reason), or `mermaid` / `mermaid-source` (the
        /// diagram did not lay out, so its source shows with the error).
        public let drawn: String
        /// Presses the block's copy button.
        public let press: () -> Void
        fileprivate let id: UUID
    }

    private var entries: [UUID: Entry] = [:]
    /// Each block's top edge in window coordinates; document order is top to bottom. Kept apart
    /// from the entries because the first position can arrive before the block registers.
    private var tops: [UUID: CGFloat] = [:]

    func set(_ id: UUID, agent: String, language: String?, text: String, readable: Bool, drawn: String,
             press: @escaping () -> Void) {
        entries[id] = Entry(agent: agent, language: language, text: text, readable: readable,
                            drawn: drawn, press: press, id: id)
    }

    func move(_ id: UUID, top: CGFloat) { tops[id] = top }

    func remove(_ id: UUID) {
        entries[id] = nil
        tops[id] = nil
    }

    /// The blocks on screen for `agent`, in document order (top of the transcript first).
    public func blocks(agent: String) -> [Entry] {
        entries.values.filter { $0.agent == agent }.sorted { (tops[$0.id] ?? 0) < (tops[$1.id] ?? 0) }
    }
}

/// A code block: the theme's ground, a header with the language and a copy button drawn at all
/// times, and the code scrolling or wrapping as `code.wrap` says.
struct ChatCodeBlockStyle: StructuredText.CodeBlockStyle {
    let look: ChatAppearance
    let agent: String
    /// False while the reply can still grow, so a fence in it may be half received.
    let settled: Bool

    @ViewBuilder func makeBody(configuration: Configuration) -> some View {
        if let kind = configuration.languageHint.flatMap(AlertBox.Kind.init(fence:)), let text = CodeBlockView.read(configuration) {
            AlertBox(kind: kind, markdown: text, look: look, agent: agent, settled: settled)
        } else if configuration.languageHint == replyTagsFence(), let text = CodeBlockView.read(configuration) {
            ReplyTags(source: text, look: look, agent: agent, settled: settled)
        } else if AgentsFence.handles(configuration.languageHint), let text = CodeBlockView.read(configuration) {
            AgentRowsView(lines: AgentsFence.parse(text))
        } else {
            CodeBlockView(look: look, agent: agent, settled: settled, configuration: configuration)
        }
    }
}

extension EnvironmentValues {
    /// The transcript row a reply's blocks sit in, which a web image's release is kept under.
    @Entry var replyRowID: Int = -1
}

/// A GitHub alert, which `wheel-chat` writes as a `wheel-alert-<kind>` fence: a bar and a label in the kind's colour.
private struct AlertBox: View {
    enum Kind: String {
        case note, tip, important, warning, caution

        init?(fence: String) {
            guard fence.hasPrefix("wheel-alert-") else { return nil }
            self.init(rawValue: String(fence.dropFirst("wheel-alert-".count)))
        }

        var tone: Racks.Tone {
            switch self {
            case .note: .accent
            case .tip: .done
            case .important: .syntaxProperty
            case .warning: .needsYou
            case .caution: .stopped
            }
        }
    }

    let kind: Kind
    let markdown: String
    let look: ChatAppearance
    let agent: String
    let settled: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(kind.rawValue.capitalized).customAttribute(ChatNonProse())
                .font(look.body.weight(.bold))
                .foregroundStyle(kind.tone.color)
            FencedProse(markdown: markdown, look: look, agent: agent, settled: settled)
                .foregroundStyle(look.textShade)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.leading, 13)
        .overlay(alignment: .leading) { Capsule().fill(kind.tone.color).frame(width: 3) }
        .textual.blockSpacing(StructuredText.BlockSpacing(top: look.blockGap(look.paragraphSpacing), bottom: 0))
    }
}

/// Markdown a fence holds, drawn as the reply around it is: the reply's own passes skip a fence, so
/// without these a web image would load unasked, and a path or a chip would be plain text.
struct FencedProse: View {
    let markdown: String
    let look: ChatAppearance
    let agent: String
    let settled: Bool
    /// The colour of its bold words, when a coloured box gives them one.
    var bold: Color?

    @Environment(\.chatLinks) private var links
    @Environment(\.replyRowID) private var row

    var body: some View {
        let pictured = ChatImages.rewritten(markdown, inline: look.imagesInline) {
            ChatImageRegistry.shared.isLoaded($0, agent: agent, row: row)
        }.markdown
        let rich = ChatRich.prepare(links?.linkedReading(pictured, look: look, agent: agent, settled: settled).markdown ?? pictured)
        StructuredText(rich.markdown, syntax: rich.syntax, look: look, bold: bold)
            .font(look.body)
            .chatMarkdownStyle(look, agent: agent, settled: settled, bold: bold)
    }
}

private struct CodeBlockView: View {
    let look: ChatAppearance
    let agent: String
    let settled: Bool
    let configuration: StructuredText.CodeBlockStyleConfiguration
    @State private var id = UUID()
    @Environment(\.drawnTextSink) private var sink
    @Environment(\.chatLinks) private var links
    @Environment(\.colorScheme) private var scheme
    @Environment(\.displayScale) private var displayScale
    /// wheeld's drawing of the block's Mermaid source and its decoded picture; nil until it
    /// answers, or when it cannot.
    @State private var mermaid: (drawing: DiagramDrawing, image: PlatformImage?)?
    /// wheeld's drawing of the block's SVG and its decoded picture, on a platform with no SVG
    /// decoder (iOS); nil until it answers, or when it cannot.
    @State private var svgDrawn: (drawing: DiagramDrawing, image: PlatformImage?)?
    @State private var copied = false
    /// A drawn diagram showing its fence's text in the picture's place.
    @State private var showsSource = false
    /// The wrap button was pressed: the block draws the other way from `code.wrap`.
    @State private var flipped = false
    private var wraps: Bool { (look.codeWrap == .wrap) != flipped }
    @State private var labelWidth: CGFloat = 0
    @State private var heights: [Int: CGFloat] = [:]

    /// The block's code, or nil when the read failed. Textual keeps it inside the configuration's
    /// proxy and offers no way to read it, only a copy that goes through its own formatter.
    private var read: String? { Self.read(configuration) }

    static func read(_ configuration: StructuredText.CodeBlockStyleConfiguration) -> String? {
        for child in Mirror(reflecting: configuration.codeBlock).children {
            if let content = child.value as? AttributedSubstring { return String(content.characters) }
        }
        return nil
    }

    /// What the copy button puts on the pasteboard: the code with the final newline of the fenced
    /// block, which Textual strips from what it renders.
    private var code: String {
        guard let read, !read.isEmpty else { return "" }
        return read.hasSuffix("\n") ? read : read + "\n"
    }

    private var language: String? {
        configuration.languageHint.flatMap { $0.isEmpty ? nil : $0 }
    }

    /// The fence's lines as a diff, when its language says diff or patch.
    private var diff: [DiffFenceLine]? {
        guard let read else { return nil }
        return diffFence(language: language, code: read)
    }

    /// The fence's SVG drawn as an image after scripts, handlers and external references are
    /// removed; nil when the language is not svg or the cleaned text does not load as an image.
    /// iOS has no SVG decoder, so there wheeld draws it once the reply settles. With its natural
    /// size in points.
    private var svgImage: (image: Image, width: CGFloat, height: CGFloat)? {
        #if canImport(AppKit)
        guard SVGFence.handles(language), let read, let clean = svgSanitize(source: read),
              let data = clean.data(using: .utf8) else { return nil }
        guard let image = NSImage(data: data), image.isValid, image.size.width > 0 else { return nil }
        return (Image(nsImage: image), image.size.width, image.size.height)
        #else
        guard svgSource != nil, let drawn = svgDrawn, let image = drawn.image else { return nil }
        return (Image(uiImage: image), drawn.drawing.width, drawn.drawing.height)
        #endif
    }

    /// The sanitized SVG wheeld is asked to draw: iOS only, once the reply has settled.
    private var svgSource: String? {
        #if canImport(AppKit)
        return nil
        #else
        guard SVGFence.handles(language), settled, let read else { return nil }
        return svgSanitize(source: read)
        #endif
    }

    /// The fence's chart, or why it cannot be drawn; nil when the language is not chart, or when
    /// the reply is still streaming and the chart does not parse yet, so it shows as code with no reason.
    private var chart: Result<ChartFence.Chart, ChartFenceError>? {
        guard ChartFence.handles(language), let read else { return nil }
        let parsed = ChartFence.parse(read)
        if case .failure = parsed, !settled { return nil }
        return parsed
    }

    /// The block's Mermaid source once the reply has settled, so a fence still streaming stays code.
    private var mermaidSource: String? {
        guard MermaidFence.handles(language), settled, let read, !read.isEmpty else { return nil }
        return read
    }

    /// The diagram wheeld drew, with its natural size in points; nil before wheeld answers or when
    /// it gave an error.
    private var mermaidImage: (image: Image, width: CGFloat, height: CGFloat)? {
        guard mermaidSource != nil, let mermaid, let image = mermaid.image else { return nil }
        return (Image(platform: image), mermaid.drawing.width, mermaid.drawing.height)
    }

    /// Why wheeld's answer draws no diagram.
    private var mermaidError: String? {
        guard mermaidSource != nil, let mermaid else { return nil }
        if let error = mermaid.drawing.error { return error }
        return mermaidImage == nil ? "The diagram's PNG did not load" : nil
    }

    /// `code`, `diff`, `svg`, `chart`, `mermaid`, or `svg-source` / `chart-source` / `mermaid-source`
    /// when the fence could not be drawn.
    private var drawn: String {
        if diff != nil { return "diff" }
        if showsSource, mermaidImage != nil { return "mermaid-source" }
        if showsSource, svgImage != nil { return "svg-source" }
        if mermaidImage != nil { return "mermaid" }
        if mermaidError != nil { return "mermaid-source" }
        if let chart { return (try? chart.get()) == nil ? "chart-source" : "chart" }
        if SVGFence.handles(language) { return svgImage == nil ? "svg-source" : "svg" }
        return "code"
    }

    var body: some View {
        let code = code
        let theme = look.codeTheme
        let lineTexts = (read ?? "").split(separator: "\n", omittingEmptySubsequences: false).map(String.init)
        let lines = lineTexts.count
        let spacing = look.codeSize * 0.3
        VStack(alignment: .leading, spacing: 0) {
            HStack {
                HStack(spacing: 8) {
                    LucideIcon(name: "code-xml", size: 14)
                    Text(language ?? "Plain text").customAttribute(ChatNonProse())
                        .font(look.meta)
                }
                Spacer()
                if drawn == "code" || drawn.hasSuffix("-source") {
                    let title = wraps ? "Stop wrapping lines" : "Wrap lines"
                    Button {
                        flipped.toggle()
                    } label: {
                        LucideIcon(name: "wrap-text", size: 16).frame(width: 44, height: 44)
                    }
                    .buttonStyle(.chat("code-wrap", title))
                    .foregroundStyle(wraps ? AnyShapeStyle(Racks.Tone.accent.color) : AnyShapeStyle(theme.dim))
                    .accessibilityLabel(title)
                }
                if mermaidImage != nil || svgImage != nil {
                    let title = showsSource ? "Show the diagram" : "Show the source"
                    Button {
                        showsSource.toggle()
                    } label: {
                        Image(systemName: showsSource ? "photo" : "chevron.left.forwardslash.chevron.right")
                            .font(look.meta)
                            .frame(width: 44, height: 44)
                    }
                    .buttonStyle(.chat("code-source", title))
                    .foregroundStyle(theme.dim)
                    .accessibilityLabel(title)
                    .help(title)
                }
                Button {
                    press(code)
                } label: {
                    LucideIcon(name: copied ? "check" : "copy", size: 16)
                        .frame(width: 44, height: 44)
                }
                .buttonStyle(.chat("code-copy", "Copy this code block"))
                .foregroundStyle(theme.dim)
                .accessibilityLabel("Copy code")
                .help("Copy this code block")
            }
            .padding(.leading, 14)
            // A diagram scales down to the block's width, so it sits outside the code's horizontal scroller.
            if !showsSource, let mermaidImage {
                picture(mermaidImage, tallest: 420, kind: "mermaid")
            } else if !showsSource, let svgImage {
                picture(svgImage, tallest: 320, kind: "svg")
            } else {
                Overflow {
                    HStack(alignment: .top, spacing: 12) {
                        if look.lineNumbers && lines > 3 && drawn == "code" {
                            if wraps {
                                // A wrapped line is taller than one row, so each number takes the
                                // height its line measures at the label's width (see `measuring`).
                                VStack(alignment: .trailing, spacing: 0) {
                                    ForEach(0..<lines, id: \.self) { index in
                                        Text(String(index + 1)).customAttribute(ChatNonProse())
                                            .font(look.codeFont(look.codeSize))
                                            .foregroundStyle(theme.dim)
                                            .frame(height: (heights[index] ?? 0) + spacing, alignment: .top)
                                    }
                                }
                            } else {
                                Text((1...lines).map(String.init).joined(separator: "\n")).customAttribute(ChatNonProse())
                                    .font(look.codeFont(look.codeSize))
                                    .lineSpacing(spacing)
                                    .multilineTextAlignment(.trailing)
                                    .foregroundStyle(theme.dim)
                            }
                        }
                        if let diff {
                            DiffFenceView(lines: diff, look: look)
                        } else if case .success(let chart) = chart {
                            ChartFenceView(chart: chart).frame(height: 200)
                        } else {
                            configuration.label
                                .font(look.codeFont(look.codeSize))
                                .textual.lineSpacing(.fontScaled(0.3))
                                .fixedSize(horizontal: false, vertical: true)
                                .onGeometryChange(for: CGFloat.self, of: \.size.width) { labelWidth = $0 }
                                .modifier(DrawnBlock(id: id, sink: !wraps ? sink : nil))
                                .background(alignment: .topLeading) {
                                    if look.lineNumbers && lines > 3 && wraps {
                                        measuring(lineTexts, spacing: spacing)
                                    }
                                }
                        }
                    }
                    .padding(.horizontal, 12)
                    .padding(.top, 4)
                    .padding(.bottom, 10)
                }
            }
            if let mermaidError {
                Text("Mermaid could not draw this: \(mermaidError)").customAttribute(ChatNonProse())
                    .font(look.meta)
                    .foregroundStyle(.red)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 8)
            }
            if case .failure(let error) = chart {
                Text("The chart could not draw: \(error.reason)").customAttribute(ChatNonProse())
                    .font(look.meta)
                    .foregroundStyle(.red)
                    .padding(.horizontal, 12)
                    .padding(.bottom, 8)
            }
        }
        .textual.overflowMode(wraps ? .wrap : .scroll)
        .background(theme.background)
        .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
        .overlay {
            if look.codeBlockBorder {
                RoundedRectangle(cornerRadius: 12, style: .continuous).strokeBorder(Color.primary.opacity(0.1), lineWidth: 1)
            }
        }
        .textual.blockSpacing(StructuredText.BlockSpacing(top: look.codeBlockSpacing, bottom: 0))
        .onGeometryChange(for: CGFloat.self, of: { $0.frame(in: .global).minY }) {
            CodeBlockRegistry.shared.move(id, top: $0)
        }
        .onAppear { register(code) }
        .onChange(of: code) { register(code) }
        .onChange(of: settled) { register(code) }
        .onChange(of: showsSource) { register(code) }
        .task(id: mermaidSource.map { "\(scheme == .dark) \(displayScale)\u{0}\($0)" }) {
            guard let source = mermaidSource else { return mermaid = nil }
            let drawing = await links?.diagram(source, palette: look.codeTheme.diagramPalette(dark: scheme == .dark), scale: displayScale)
            mermaid = drawing.map { ($0, $0.png.flatMap(PlatformImage.init(data:))) }
            register(code)
        }
        .task(id: svgSource.map { "\(displayScale)\u{0}\($0)" }) {
            guard let svg = svgSource else { return svgDrawn = nil }
            let drawing = await links?.svgImage(svg, scale: displayScale)
            svgDrawn = drawing.map { ($0, $0.png.flatMap(PlatformImage.init(data:))) }
            if let drawing {
                if svgImage != nil {
                    UILog.info("svg in \(agent): drawn \(Int(drawing.width))x\(Int(drawing.height))")
                } else {
                    UILog.info("svg in \(agent) could not draw: \(drawing.error ?? "the PNG did not load")")
                }
            }
            register(code)
        }
        .onDisappear { CodeBlockRegistry.shared.remove(id) }
    }

    /// A drawn picture at its natural size, scaled down to the block's width and to `tallest`
    /// points; it sits outside the code's horizontal scroller so it never runs past the block.
    private func picture(_ p: (image: Image, width: CGFloat, height: CGFloat), tallest: CGFloat, kind: String) -> some View {
        p.image.resizable().scaledToFit()
            .frame(maxWidth: p.width, maxHeight: min(p.height, tallest))
            .accessibilityIdentifier("chat-\(kind)")
            #if os(iOS)
            .onTapGesture { enlarge(kind) }
            .accessibilityAddTraits(.isButton)
            #endif
            .onGeometryChange(for: CGSize.self, of: \.size) {
                UILog.info("\(kind) in \(agent) shown \(Int($0.width))x\(Int($0.height))")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal, 12)
            .padding(.top, 4)
            .padding(.bottom, 10)
    }

    #if os(iOS)
    /// Open the drawn diagram filling the screen, drawn again at the most pixels wheeld gives, so
    /// it stays sharp zoomed.
    private func enlarge(_ kind: String) {
        let source = kind == "mermaid" ? mermaidSource : svgSource
        guard let source, let links else { return }
        let palette = look.codeTheme.diagramPalette(dark: scheme == .dark)
        Task {
            let drawing = kind == "mermaid"
                ? await links.diagram(source, palette: palette, scale: 4)
                : await links.svgImage(source, scale: 4)
            if let png = drawing?.png { links.openImage(agent: agent, row: -1, path: kind, data: png) }
        }
    }
    #endif

    /// Each line laid out alone at the label's width, invisible, to learn how tall it wraps.
    private func measuring(_ lineTexts: [String], spacing: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lineTexts.enumerated()), id: \.offset) { index, text in
                Text(text.isEmpty ? " " : text).customAttribute(ChatNonProse())
                    .font(look.codeFont(look.codeSize))
                    .lineSpacing(spacing)
                    .frame(width: max(labelWidth, 1), alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    .onGeometryChange(for: CGFloat.self, of: \.size.height) { heights[index] = $0 }
                    .padding(.bottom, spacing)
            }
        }
        .opacity(0)
        .allowsHitTesting(false)
    }

    private func register(_ code: String) {
        let readable = read != nil
        if !readable {
            UILog.info("code block in \(agent): Textual's CodeBlockProxy holds no AttributedSubstring, so its code cannot be read")
        }
        switch chart {
        case .success(let c)?: UILog.info("chart in \(agent): \(c.mark), \(c.rows.count) rows")
        case .failure(let e)?: UILog.info("chart in \(agent) could not draw: \(e.reason)")
        case nil: break
        }
        if SVGFence.handles(language), settled, let read, svgSanitize(source: read) == nil {
            UILog.info("svg in \(agent): shown as source, it did not sanitize")
        }
        if showsSource {
            UILog.info("code block in \(agent): shows its source")
        } else if let mermaidImage {
            UILog.info("mermaid in \(agent): drawn \(Int(mermaidImage.width))x\(Int(mermaidImage.height))")
        } else if let mermaidError {
            UILog.info("mermaid in \(agent) could not draw: \(mermaidError)")
        }
        CodeBlockRegistry.shared.set(id, agent: agent, language: language, text: code, readable: readable, drawn: drawn) {
            press(code)
        }
    }

    private func press(_ code: String) {
        copyToPasteboard(code)
        copied = true
        Task {
            try? await Task.sleep(for: .milliseconds(1500))
            copied = false
        }
    }
}

/// A chart fence drawn with Swift Charts, as the page Chart component draws its rows.
private struct ChartFenceView: View {
    let chart: ChartFence.Chart

    var body: some View {
        Chart(Array(chart.rows.enumerated()), id: \.offset) { _, r in
            let x = PlottableValue.value("x", r.x)
            let y = PlottableValue.value("y", r.y)
            let s = PlottableValue.value("series", r.series)
            switch chart.mark {
            case "line": LineMark(x: x, y: y).foregroundStyle(by: s)
            case "point": PointMark(x: x, y: y).foregroundStyle(by: s)
            case "area": AreaMark(x: x, y: y).foregroundStyle(by: s)
            default: BarMark(x: x, y: y).foregroundStyle(by: s)
            }
        }
        .chartLegend(chart.rows.contains { !$0.series.isEmpty } ? .visible : .hidden)
    }
}

/// A diff fence: added and removed lines on the tints the edits card uses, hunk and file header
/// lines dimmed.
private struct DiffFenceView: View {
    let lines: [DiffFenceLine]
    let look: ChatAppearance

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                Text(line.text.isEmpty ? " " : line.text).customAttribute(ChatNonProse())
                    .font(look.codeFont(look.codeSize))
                    .fontWeight(line.kind == .file ? .semibold : .regular)
                    .foregroundStyle(line.kind == .hunk || line.kind == .file ? AnyShapeStyle(look.codeTheme.dim) : AnyShapeStyle(.primary))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .background(tint(line.kind))
            }
        }
        .textSelection(.enabled)
    }

    private func tint(_ kind: DiffFenceKind) -> Color {
        switch kind {
        case .added: Color.green.opacity(0.14)
        case .removed: Color.red.opacity(0.14)
        default: Color.clear
        }
    }
}
