import SwiftUI
import UIKit
import WheelChat
import WheelKit
import WheelUI

/// The line under an agent's composer: its items (a plugin's or `chat.footer.items`), scrolling
/// sideways, or the lines `chat.footer.command` printed.
struct AgentFooterRow: View {
    let model: PhoneModel
    let pane: String
    let harness: String
    @ObservedObject var chat: AgentChat

    var body: some View {
        let look = model.appearance(forAgent: chat.name)
        if let footer = chat.footer {
            if let lines = footer.commandLines {
                VStack(alignment: .leading, spacing: 0) {
                    // The command's place keeps its height while it has printed fewer lines.
                    ForEach(0 ..< max(footer.commandReserve, lines.count), id: \.self) { index in
                        Text(line(index < lines.count ? lines[index] : "")).lineLimit(1)
                    }
                }
                .modifier(Look())
            } else {
                row(footer.items(look.footerItems, harness: harness, plugin: look.footerArtifact))
            }
        }
    }

    /// Every item; a phone has no hover to show what a `…` stands for, so the line scrolls sideways.
    private func row(_ items: [Item]) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 10) {
                ForEach(Array(items.enumerated()), id: \.offset) { ItemView(item: $0.element, press: press) }
            }
        }
        .scrollIndicators(.hidden)
        .modifier(Look())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent footer")
    }

    /// A phone has no Finder, so a folder's press copies its path.
    private func press(_ press: ItemPress) {
        switch press {
        case let .open(url): if let url = URL(string: url) { UIApplication.shared.open(url) }
        case let .copy(text): UIPasteboard.general.string = text
        case let .reveal(path): UIPasteboard.general.string = path
        case .refreshUsage: model.refreshUsage()
        case let .action(action, args):
            let parts = model.appearance(forAgent: chat.name).footerArtifact.split(separator: ":").map(String.init)
            guard parts.count == 2 else { return }
            model.itemAction(address: "footer:\(pane)/\(parts[0])/\(parts[1])", action: action, args: args)
        }
        // Never the pressed item's words: a plugin's copy text may be anything.
        Log.info("footer: item pressed")
    }

    /// A command's line in its colours, an empty one still a line high.
    private func line(_ text: String) -> AttributedString {
        // The phone draws dark, whatever the Mac's terminal theme.
        let palette = TerminalPalette.of(.github, dark: true)?.ansi ?? []
        var line = AttributedString()
        for run in ansiRuns(line: text) {
            var part = AttributedString(run.text)
            if let index = run.index, Int(index) < palette.count, let hex = UInt32(palette[Int(index)].dropFirst(), radix: 16) { part.foregroundColor = rgbColor(hex) }
            if let rgb = run.rgb { part.foregroundColor = rgbColor(rgb) }
            if run.faint { part.foregroundColor = Racks.Tone.textTertiary.color }
            if run.bold { part.inlinePresentationIntent = .stronglyEmphasized }
            line += part
        }
        return line.characters.isEmpty ? AttributedString(" ") : line
    }

    private struct Look: ViewModifier {
        func body(content: Content) -> some View {
            content
                .font(.caption)
                .foregroundStyle(Racks.Tone.textSecondary.color)
                .lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, Racks.Space.chatSide)
                .padding(.vertical, 4)
        }
    }
}

/// One footer item and all it holds (`wheel-chat`'s `Item`).
private struct ItemView: View {
    let item: Item
    let press: (ItemPress) -> Void

    var body: some View {
        if let action = item.press {
            Button { press(action) } label: { spaced }
                .buttonStyle(.plain)
                .accessibilityHint(hint(action))
        } else {
            spaced.accessibilityHint(item.tooltip ?? "")
        }
    }

    /// A folder's press copies its path here, whatever the Mac's tooltip says.
    private func hint(_ press: ItemPress) -> String {
        if case .reveal = press { "Copies the folder's path" } else { item.tooltip ?? "" }
    }

    private var spaced: some View {
        content
            .frame(minWidth: item.width.map { CGFloat($0) }, alignment: trailing ? .trailing : .leading)
            .padding(.horizontal, CGFloat(item.pad ?? 0))
    }

    private var trailing: Bool {
        if case .text(_, _, _, _, .trailing) = item.body { true } else { false }
    }

    @ViewBuilder private var content: some View {
        switch item.body {
        case let .text(text, icon, color, size, align):
            HStack(spacing: 4) {
                if let icon { Image(systemName: icon) }
                if !text.isEmpty { Text(text) }
            }
            .transformEnvironment(\.font) { font in
                if let size { font = .system(size: CGFloat(size)) }
            }
            .foregroundStyle(colour(color))
            .gridColumnAlignment(align == .trailing ? .trailing : .leading)
        case let .row(items, gap):
            HStack(spacing: gap.map { CGFloat($0) } ?? 4) { each(items) }
        case let .column(items, gap):
            VStack(alignment: .leading, spacing: gap.map { CGFloat($0) } ?? 0) { each(items) }
        case let .grid(rows, gap):
            Grid(alignment: .leading, horizontalSpacing: gap.map { CGFloat($0) } ?? 4, verticalSpacing: 0) {
                ForEach(Array(rows.enumerated()), id: \.offset) { row in
                    GridRow { each(row.element) }
                }
            }
        case let .bar(fill, color, tick):
            ZStack(alignment: .leading) {
                Capsule().fill(Color.secondary.opacity(0.25))
                Capsule().fill(colour(color)).frame(width: 36 * min(max(fill, 0), 1))
                if let tick { Rectangle().fill(Color.primary).frame(width: 1, height: 8).offset(x: 35 * min(max(tick, 0), 1)) }
            }
            .frame(width: 36, height: 4)
            .accessibilityValue("\(Int(fill * 100)) percent")
        case .divider:
            Rectangle().fill(Color.secondary.opacity(0.4)).frame(width: 1, height: 14)
        }
    }

    private func each(_ items: [Item]) -> some View {
        ForEach(Array(items.enumerated()), id: \.offset) { ItemView(item: $0.element, press: press) }
    }

    private func colour(_ name: String?) -> Color {
        switch name {
        case "primary": .primary
        case "green": .green
        case "orange": .orange
        case "red": .red
        case "blue": .blue
        case let hex? where hex.hasPrefix("#"): UInt32(hex.dropFirst(), radix: 16).map(rgbColor) ?? Racks.Tone.textSecondary.color
        default: Racks.Tone.textSecondary.color
        }
    }
}

private func rgbColor(_ hex: UInt32) -> Color {
    Color(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255, blue: Double(hex & 0xff) / 255)
}
