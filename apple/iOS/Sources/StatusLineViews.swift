import SwiftUI
import UIKit
import WheelKit
import WheelUI

/// The line under an agent's composer: `chat.footer.items`, as many whole items as fit with `…`
/// for the rest, or the lines `chat.footer.command` printed.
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

    /// The longest run of items from the front that fits.
    private func row(_ items: [FooterItem]) -> some View {
        ViewThatFits(in: .horizontal) {
            ForEach(Array(stride(from: items.count, through: 0, by: -1)), id: \.self) { count in
                HStack(spacing: 10) {
                    ForEach(items.prefix(count), id: \.id) { item($0) }
                    if count < items.count {
                        Text("…").accessibilityLabel("More items don't fit in this width")
                    }
                }
                .fixedSize()
            }
        }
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

/// A machine's usage strip on home: `usage ↻ age`, then every shown login with its metered windows.
struct UsageStripView: View {
    let model: PhoneModel

    var body: some View {
        if !model.usageBoard.shown.isEmpty, !model.stripReplaced {
            // Ages and countdowns move a minute at a time.
            TimelineView(.periodic(from: .now, by: 60)) { context in
                card(model.usageBoard.strip(now: context.date))
                    .task(id: Int(context.date.timeIntervalSince1970 / 60)) { model.readUsage(dueOnly: true) }
            }
        }
    }

    private func card(_ strip: Strip) -> some View {
        VStack(alignment: .leading, spacing: 8) {
            Button { model.readUsage(dueOnly: false) } label: {
                HStack(spacing: 4) {
                    Text("usage").foregroundStyle(Racks.Tone.textSecondary.color)
                    Image(systemName: strip.reading ? "arrow.triangle.2.circlepath" : "arrow.clockwise")
                        .foregroundStyle(Racks.Tone.textSecondary.color)
                    Text(strip.age).foregroundStyle((strip.stale ? Racks.Tone.needsYou : Racks.Tone.textSecondary).color)
                }
                .frame(minHeight: 28)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!model.isConnected)
            .accessibilityLabel("Read every login now")
            .accessibilityValue(strip.age)
            .accessibilityIdentifier("usage refresh")
            ForEach(Array(strip.entries.enumerated()), id: \.element.id) { index, entry in
                if index > 0 { Divider().overlay(Racks.Tone.lineDivider.color) }
                row(entry)
            }
        }
        .font(.system(size: 12).monospacedDigit())
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Racks.Tone.surfaceCard.color, in: RoundedRectangle(cornerRadius: 14))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("usage strip")
    }

    private func row(_ entry: StripEntry) -> some View {
        HStack(alignment: .center, spacing: 10) {
            VStack(alignment: .leading, spacing: 1) {
                Text(entry.top).foregroundStyle((entry.note ? Racks.Tone.textSecondary : Racks.Tone.textPrimary).color)
                if let bottom = entry.bottom {
                    Text(bottom).font(.system(size: 11)).foregroundStyle(Racks.Tone.textSecondary.color)
                }
            }
            .lineLimit(1)
            .truncationMode(.middle)
            Spacer(minLength: 0)
            if let warn = entry.warn {
                Text(warn).foregroundStyle(Racks.Tone.needsYou.color)
            } else if !entry.lines.isEmpty {
                Grid(horizontalSpacing: 4, verticalSpacing: 2) {
                    ForEach(entry.lines, id: \.label) { line($0) }
                }
                .fixedSize()
            }
        }
    }

    private func line(_ line: StripLine) -> some View {
        GridRow {
            Text(line.label).foregroundStyle(Racks.Tone.textSecondary.color).gridColumnAlignment(.leading)
            bar(line)
            Text(line.pct).foregroundStyle(Racks.Tone.textPrimary.color).gridColumnAlignment(.trailing)
            Text(line.pace).foregroundStyle((line.hot ? Racks.Tone.needsYou : Racks.Tone.textSecondary).color)
                .gridColumnAlignment(.trailing)
            Text(line.countdown).foregroundStyle(Racks.Tone.textSecondary.color).gridColumnAlignment(.leading)
        }
    }

    private func bar(_ line: StripLine) -> some View {
        ZStack(alignment: .leading) {
            Capsule().fill(rgbColor(0x2c3d34))
            Capsule().fill(rgbColor(line.color)).frame(width: max(line.fill * 36, 4))
        }
        .frame(width: 36, height: 4)
        .overlay(alignment: .leading) {
            if let tick = line.tick {
                Rectangle().fill(.white).frame(width: 1, height: 8).offset(x: tick * 35)
            }
        }
    }

}

private func rgbColor(_ hex: UInt32) -> Color {
    Color(.sRGB, red: Double((hex >> 16) & 0xff) / 255, green: Double((hex >> 8) & 0xff) / 255, blue: Double(hex & 0xff) / 255)
}
