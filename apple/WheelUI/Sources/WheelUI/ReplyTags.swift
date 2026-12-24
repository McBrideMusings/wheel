import SwiftUI
import Textual
import WheelKit
#if canImport(AppKit)
import AppKit
#else
import UIKit
#endif

/// A block of layout tags in a reply (`wheel_chat::tags`): cards, rows, grids, icon tiles and
/// chips, their Markdown drawn as the reply around them is.
struct ReplyTags: View {
    let source: String
    let look: ChatAppearance
    let agent: String
    let settled: Bool
    @State private var width: CGFloat = 0

    var body: some View {
        TagStack(nodes: replyTags(source: source, narrow: narrow(width: width)), gap: 8, align: .start, look: look, agent: agent, settled: settled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .onGeometryChange(for: CGFloat.self, of: \.size.width) { width = $0 }
            .textual.blockSpacing(StructuredText.BlockSpacing(top: look.blockGap(look.paragraphSpacing), bottom: look.paragraphSpacing))
    }
}

/// `nodes` one under another.
private struct TagStack: View {
    let nodes: [TagNode]
    let gap: Double
    let align: TagAlign
    let look: ChatAppearance
    let agent: String
    let settled: Bool

    var body: some View {
        VStack(alignment: align.across, spacing: gap) {
            ForEach(Array(nodes.enumerated()), id: \.offset) { _, node in
                TagView(node: node, align: align, look: look, agent: agent, settled: settled)
            }
        }
    }
}

private struct TagView: View {
    let node: TagNode
    let align: TagAlign
    let look: ChatAppearance
    let agent: String
    let settled: Bool
    @Environment(\.colorScheme) private var scheme

    private func shades(_ color: TagColor) -> TagShades { tagShades(color: color, dark: scheme == .dark) }
    private func text(_ color: TagColor?) -> Color? {
        guard let color, color != .surface else { return nil }
        return Color(tag: shades(color).text)
    }

    var body: some View {
        switch node {
        case let .box(style, nodes):
            box(style, nodes)
        case let .row(gap, across, justify, nodes):
            HStack(alignment: across.along, spacing: gap) {
                if justify == .center || justify == .end { Spacer(minLength: 0) }
                ForEach(Array(nodes.enumerated()), id: \.offset) { index, node in
                    if justify == .between, index > 0 { Spacer(minLength: 0) }
                    part(node)
                }
                if justify == .center { Spacer(minLength: 0) }
            }
        case let .grid(columns, gap, nodes):
            let columns = Int(columns)
            Grid(alignment: .topLeading, horizontalSpacing: gap, verticalSpacing: gap) {
                ForEach(Array(stride(from: 0, to: nodes.count, by: columns)), id: \.self) { first in
                    GridRow {
                        ForEach(first..<(first + columns), id: \.self) { index in
                            if index < nodes.count {
                                part(nodes[index]).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topLeading)
                            } else {
                                Color.clear.frame(height: 0)
                            }
                        }
                    }
                }
            }
            .fixedSize(horizontal: false, vertical: true)
        case .divider:
            Rectangle().fill(Color.primary.opacity(0.1)).frame(height: 1)
        case let .icon(name, color, size):
            LucideIcon(name: name, size: size).foregroundStyle(text(color) ?? .secondary)
        case let .badge(label, color):
            ReplyBadge(label: label, color: color)
        case let .text(markdown, style):
            let side = style.align ?? align
            FencedProse(markdown: markdown, look: sized(style), agent: agent, settled: settled, bold: text(style.boldColor) ?? text(style.color))
                .fontWeight(style.strong ? look.boldFontWeight : nil)
                .foregroundStyle(text(style.color) ?? (style.role == .caption ? .secondary : style.strong ? look.boldShade : look.textShade))
                .multilineTextAlignment(side == .center ? .center : side == .end ? .trailing : .leading)
        }
    }

    private func part(_ node: TagNode) -> TagView {
        TagView(node: node, align: align, look: look, agent: agent, settled: settled)
    }

    /// The reply's look at the size and line height of a text in a card.
    private func sized(_ style: TagText) -> ChatAppearance {
        var out = look
        out.lineHeight = 1.5
        if style.role == .caption { out.size = look.size * 0.93 }
        return out
    }

    @ViewBuilder private func box(_ style: BoxStyle, _ nodes: [TagNode]) -> some View {
        let shape = RoundedRectangle(cornerRadius: min(style.radius, (style.side ?? .infinity) / 2), style: .continuous)
        if let side = style.side {
            ZStack {
                if let fill = style.fill { shape.fill(Color(tag: shades(fill).tile)) }
                if style.border { shape.strokeBorder(Color.primary.opacity(0.16), lineWidth: 1) }
                ForEach(Array(nodes.enumerated()), id: \.offset) { _, node in
                    if case let .icon(name, _, size) = node {
                        LucideIcon(name: name, size: size).foregroundStyle(style.fill.map { Color(tag: shades($0).onTile) } ?? .primary)
                    } else {
                        part(node)
                    }
                }
            }
            .frame(width: side, height: side)
        } else {
            let panel = style.border || style.fill != nil
            TagStack(nodes: nodes, gap: style.gap, align: style.align, look: look, agent: agent, settled: settled)
                .padding(.horizontal, style.padX)
                .padding(.vertical, style.padY)
                .frame(maxWidth: style.grow || panel ? .infinity : nil, maxHeight: panel ? .infinity : nil, alignment: Alignment(horizontal: style.align.across, vertical: .top))
                .background { if let fill = style.fill { shape.fill(Color(tag: shades(fill).wash)) } }
                .overlay { if style.border { shape.strokeBorder(Color.primary.opacity(0.16), lineWidth: 1) } }
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// A chip: its words on its colour's wash.
struct ReplyBadge: View {
    let label: String
    let color: TagColor
    @Environment(\.colorScheme) private var scheme

    nonisolated private static let height: CGFloat = 20
    nonisolated private static let side: CGFloat = 8

    nonisolated static func size(of label: String) -> CGSize {
        #if canImport(AppKit)
        let font = NSFont.systemFont(ofSize: 12, weight: .semibold)
        #else
        let font = UIFont.systemFont(ofSize: 12, weight: .semibold)
        #endif
        return CGSize(width: (label as NSString).size(withAttributes: [.font: font]).width.rounded(.up) + 2 * side, height: height)
    }

    var body: some View {
        let shades = tagShades(color: color, dark: scheme == .dark)
        let size = Self.size(of: label)
        Text(label).customAttribute(ChatNonProse())
            .font(.system(size: 12))
            // Set on its own, so a table cell's weight does not replace it.
            .fontWeight(.semibold)
            .foregroundStyle(Color(tag: shades.text))
            .lineLimit(1)
            .frame(width: size.width, height: size.height)
            .background(Capsule().fill(Color(tag: shades.wash)))
    }
}

/// A Lucide icon, stroked as the Mac draws it.
struct LucideIcon: View {
    let name: String
    let size: CGFloat

    var body: some View {
        LucideShape(name: name)
            .stroke(style: StrokeStyle(lineWidth: 1.75 * size / 24, lineCap: .round, lineJoin: .round))
            .frame(width: size, height: size)
            .accessibilityHidden(true)
    }
}

private struct LucideShape: Shape {
    let name: String

    func path(in rect: CGRect) -> Path {
        let scale = rect.width / 24
        func at(_ x: Double, _ y: Double) -> CGPoint { CGPoint(x: rect.minX + x * scale, y: rect.minY + y * scale) }
        return Path { path in
            for stroke in iconStrokes(name: name) {
                switch stroke {
                case let .move(x, y): path.move(to: at(x, y))
                case let .line(x, y): path.addLine(to: at(x, y))
                case let .curve(x1, y1, x2, y2, x, y): path.addCurve(to: at(x, y), control1: at(x1, y1), control2: at(x2, y2))
                case .close: path.closeSubpath()
                }
            }
        }
    }
}

extension TagAlign {
    fileprivate var across: HorizontalAlignment {
        switch self {
        case .center: .center
        case .end: .trailing
        default: .leading
        }
    }
    fileprivate var along: VerticalAlignment {
        switch self {
        case .center: .center
        case .end: .bottom
        default: .top
        }
    }
}

extension Color {
    fileprivate init(tag hex: UInt32) {
        self.init(.sRGB, red: Double(hex >> 16 & 0xFF) / 255, green: Double(hex >> 8 & 0xFF) / 255, blue: Double(hex & 0xFF) / 255)
    }
}
