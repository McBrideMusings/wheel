import SwiftUI
import WheelChat
import WheelKit
import WheelUI

/// An MCP call inside a permission card: the server's logo beside the action and where the server
/// is, then a row per argument.
struct McpRequestView: View {
    let card: McpCard
    /// The logo's bytes, asked for once; nil while there are none.
    let logo: (String) async -> UIImage?

    @State private var image: UIImage?

    var body: some View {
        VStack(alignment: .leading, spacing: Racks.Space.gapLarge) {
            HStack(spacing: Racks.Space.gapLarge) {
                tile
                VStack(alignment: .leading, spacing: 2) {
                    Text(card.action).font(.system(size: 17, weight: .semibold)).foregroundStyle(Racks.Tone.textPrimary.color)
                    if !card.subtitle.isEmpty {
                        Text(card.subtitle).racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                    }
                }
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
                if card.readOnly {
                    Text("Read only").racksFont(.caption).foregroundStyle(Racks.Tone.done.color)
                        .padding(.horizontal, 10).frame(height: 22)
                        .background(Racks.Tone.done.color.opacity(0.18), in: Capsule())
                        .fixedSize()
                }
            }
            if !card.rows.isEmpty {
                Divider()
                Grid(alignment: .topLeading, horizontalSpacing: Racks.Space.gapLarge, verticalSpacing: Racks.Space.gap) {
                    ForEach(Array(card.rows.enumerated()), id: \.offset) { _, row in
                        GridRow {
                            Text(row.name).racksFont(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                                .frame(width: 92, alignment: .leading)
                                .fixedSize(horizontal: false, vertical: true)
                            VStack(alignment: .leading, spacing: 2) {
                                Text(verbatim: row.value).racksFont(.monoInline).foregroundStyle(Racks.Tone.textCode.color)
                                    .fixedSize(horizontal: false, vertical: true)
                                    .textSelection(.enabled)
                                if let note = row.note {
                                    Text(note).racksFont(.caption).foregroundStyle(Racks.Tone.needsYou.color)
                                }
                            }
                            .frame(maxWidth: .infinity, alignment: .leading)
                        }
                    }
                }
            }
            if let more = card.more {
                Text(more).racksFont(.caption).foregroundStyle(Racks.Tone.needsYou.color)
            }
        }
        .padding(Racks.Space.gapLarge)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Racks.Tone.bgPane.color, in: RoundedRectangle(cornerRadius: Racks.Chat.commandRadius, style: .continuous))
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("permission mcp")
        .task(id: card.icon) {
            image = nil
            if let icon = card.icon { image = await logo(icon) }
        }
    }

    /// The logo, or the service's first letter; the same size either way.
    private var tile: some View {
        Group {
            if let image {
                // White, as the logos are drawn for: a dark one would vanish into the card.
                Image(uiImage: image).resizable().scaledToFit().padding(5)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(.white)
            } else {
                Text(card.letter).font(.system(size: 18, weight: .semibold)).foregroundStyle(Racks.Tone.textPrimary.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Racks.Tone.surfaceRaised.color)
            }
        }
        .frame(width: 40, height: 40)
        .clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
        .accessibilityLabel(image == nil ? "Letter \(card.letter)" : "Logo")
    }
}

/// Its content at its own height until that passes `cap`, then scrolling.
struct CappedScroll<Content: View>: View {
    let cap: CGFloat
    @ViewBuilder let content: Content

    @State private var height: CGFloat = 0

    var body: some View {
        ScrollView {
            content.onGeometryChange(for: CGFloat.self, of: { $0.size.height }) { height = $0 }
        }
        .scrollBounceBehavior(.basedOnSize)
        .frame(height: min(height, cap))
    }
}
