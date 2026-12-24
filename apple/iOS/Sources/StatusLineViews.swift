import SwiftUI
import UIKit
import WheelKit
import WheelUI

/// The line under an agent's composer: `chat.footer.items`, scrolling sideways, or the lines
/// `chat.footer.command` printed.
struct AgentFooterRow: View {
    let model: PhoneModel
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
            } else if look.footerArtifact.isEmpty {
                row(items(footer, look))
            }
        }
    }

    private func items(_ footer: AgentFooter, _ look: ChatAppearance) -> [FooterItem] {
        footer.items(look.footerItems, harness: harness)
    }

    /// Every item; a phone has no hover to show what a `…` stands for, so the line scrolls sideways.
    private func row(_ items: [FooterItem]) -> some View {
        ScrollView(.horizontal) {
            HStack(spacing: 10) {
                ForEach(items, id: \.id) { item($0) }
            }
        }
        .scrollIndicators(.hidden)
        .modifier(Look())
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("agent footer")
    }

    @ViewBuilder private func item(_ item: FooterItem) -> some View {
        let label = HStack(spacing: 4) {
            if let icon = item.icon { Image(systemName: icon) }
            Text(item.text)
        }
        if let press = item.press {
            // A phone has no Finder, so the folder's press copies its path, as the branch's copies it.
            Button {
                switch press {
                case let .copy(text): UIPasteboard.general.string = text
                case let .reveal(path): UIPasteboard.general.string = path
                }
                Log.info("footer \(item.id): copied")
            } label: { label }
                .buttonStyle(.plain)
                .accessibilityHint(item.id == "directory" ? "Copies the folder's path" : item.help)
        } else {
            label.accessibilityHint(item.help)
        }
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

private func rgbColor(_ hex: UInt32) -> Color {
    Color(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255, blue: Double(hex & 0xff) / 255)
}
