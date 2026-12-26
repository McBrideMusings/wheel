import SwiftUI
import WheelKit
import WheelUI

/// The header's panes button: the shown pane's tile in front and one sliver of a tile behind it per other pane of the
/// space (at most `maxSlivers`), the way Rex's sidebar draws a tab that holds several panes. An orange dot marks a
/// pane behind the stack that waits on the person.
struct PaneStackButton: View {
    let kind: PaneKind
    /// How many other panes the space holds.
    let behind: Int
    let needsYou: Bool
    let action: () -> Void

    static let maxSlivers = 3
    private static let tile: CGFloat = 24
    private static let step: CGFloat = 4

    var body: some View {
        let slivers = min(behind, Self.maxSlivers)
        Button(action: action) {
            ZStack {
                ForEach((1...max(slivers, 1)).reversed(), id: \.self) { depth in
                    if depth <= slivers {
                        RoundedRectangle(cornerRadius: 6, style: .continuous)
                            .fill(Racks.Tone.textSecondary.color.opacity(0.5 - 0.1 * Double(depth)))
                            .frame(width: Self.tile - 4 * CGFloat(depth), height: Self.tile)
                            .offset(y: -Self.step * CGFloat(depth) + Self.step * CGFloat(slivers) / 2)
                    }
                }
                PaneTile(kind).image().frame(width: Self.tile)
                    .offset(y: Self.step * CGFloat(slivers) / 2)
            }
            .frame(width: Racks.Chat.headerInnerWidth, height: Racks.Chat.headerInner)
            .overlay(alignment: .topTrailing) {
                if needsYou {
                    Circle().fill(Racks.Tone.needsYou.color).frame(width: 7, height: 7)
                        .padding(.top, 3).padding(.trailing, 3)
                        .accessibilityHidden(true)
                }
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel("Panes")
        .accessibilityValue(needsYou ? "\(behind + 1) panes, one needs you" : "\(behind + 1) panes")
        .accessibilityIdentifier("panes button")
    }
}

/// One of the header pill's two icons.
struct HeaderPillIcon: View {
    let symbol: String

    var body: some View {
        Image(systemName: symbol).font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .frame(width: Racks.Chat.headerInnerWidth, height: Racks.Chat.headerInner)
            .contentShape(Rectangle())
    }
}

/// A page header's right pill: the panes stack, then the page's ⋯.
struct StackPill<More: View>: View {
    let stack: PaneStackButton
    @ViewBuilder let more: () -> More

    var body: some View {
        HStack(spacing: 0) {
            stack
            more()
        }
        .padding(.leading, Racks.Chat.headerPillLeading).padding(.trailing, Racks.Chat.headerPillTrailing)
        .frame(height: Racks.Chat.headerControl)
        .racksControl(Capsule())
    }
}

extension PhoneModel {
    /// A page header's second line: the space, the session it is in and the machine it is on.
    var pageSubtitle: String {
        [activeSpace?.name, shownSession?.name, serverName].compactMap { $0 }.filter { !$0.isEmpty }.joined(separator: " · ")
    }
}
