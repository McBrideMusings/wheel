import SwiftUI
import WheelKit
import WheelUI

/// One page of the carousel as the pane pill shows it.
struct PillItem: Identifiable, Equatable {
    enum Glyph: Equatable {
        /// A harness lettermark ("CC", "CX"); mono for Codex, as the handoff draws it.
        case letters(String, mono: Bool)
        case terminal
        case symbol(String)
    }

    let id: String
    let glyph: Glyph
    let label: String
    let needsYou: Bool

    /// The glyph a pane of `kind` wears in the pill (HANDOFF.md §4.1).
    static func glyph(_ kind: PaneKind, plugin: Bool) -> Glyph {
        if plugin { return .symbol("point.3.connected.trianglepath.dotted") }
        switch kind {
        case let .agent(_, harness, _):
            switch harness.lowercased() {
            case "claude": return .letters("CC", mono: false)
            case "codex": return .letters("CX", mono: true)
            default: return .letters(String(harness.prefix(2)).uppercased(), mono: false)
            }
        case .terminal: return .terminal
        case .browser: return .symbol("globe")
        case .web: return .symbol("doc.text")
        case .empty: return .symbol("square.dashed")
        case .unknown: return .symbol("questionmark.square.dashed")
        }
    }
}

/// The pane pill (HANDOFF.md §4.1): one item per page of the shown space, the shown one filled, an orange dot on a
/// pane that needs you, and a round + to its right that opens `menu`. Its parent places it at one fixed spot on
/// every pane screen; nothing inside it changes its size but the number of pages.
struct PanePill<NewPaneMenu: View>: View {
    let items: [PillItem]
    let selected: String?
    /// Translucent with a shadow, over a full-screen page (R8, R9).
    var floating = false
    /// Whether the + can make a pane: not while the server is not answering.
    var canAdd = true
    let select: (String) -> Void
    @ViewBuilder let menu: () -> NewPaneMenu

    var body: some View {
        HStack(spacing: Racks.Pill.plusGap) {
            HStack(spacing: Racks.Pill.itemGap) {
                ForEach(items) { item in itemButton(item) }
            }
            .padding(.horizontal, Racks.Pill.inset)
            .frame(height: Racks.Pill.height)
            .background { shell(Capsule()) }
            .accessibilityElement(children: .contain)
            .accessibilityIdentifier("pane pill")
            Menu(content: menu) {
                Image(systemName: "plus")
                    .font(.system(size: Racks.Pill.plus, weight: .semibold))
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .frame(width: Racks.Pill.height, height: Racks.Pill.height)
                    .background { shell(Circle()) }
                    .contentShape(Circle().inset(by: (Racks.Pill.height - Racks.Space.hitTarget) / 2))
            }
            .disabled(!canAdd)
            .opacity(canAdd ? 1 : 0.4)
            .accessibilityLabel("New pane")
            .accessibilityIdentifier("new pane")
        }
        .environment(\.colorScheme, .dark)
    }

    private func itemButton(_ item: PillItem) -> some View {
        let shown = item.id == selected
        return Button { select(item.id) } label: {
            glyph(item.glyph)
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .frame(width: Racks.Pill.itemWidth, height: Racks.Pill.itemHeight)
                .background { Capsule().fill(shown ? Racks.Tone.surfaceSelected.color : .clear) }
                .overlay(alignment: .topTrailing) {
                    if item.needsYou, !shown {
                        Circle().fill(Racks.Tone.needsYou.color)
                            .frame(width: Racks.Pill.dot, height: Racks.Pill.dot)
                            .padding(.top, Racks.Pill.dotTop)
                            .padding(.trailing, Racks.Pill.dotRight)
                            .accessibilityHidden(true)
                    }
                }
                // The item is 40×28; its hit area is 44×44 around it, so neighbours' areas meet only in the gap between them.
                .contentShape(Path(CGRect(x: -(Racks.Space.hitTarget - Racks.Pill.itemWidth) / 2,
                                          y: -(Racks.Space.hitTarget - Racks.Pill.itemHeight) / 2,
                                          width: Racks.Space.hitTarget, height: Racks.Space.hitTarget)))
        }
        .buttonStyle(.plain)
        .accessibilityLabel(item.label)
        .accessibilityValue(item.needsYou && !shown ? "needs you" : "")
        .accessibilityAddTraits(shown ? .isSelected : [])
        .accessibilityIdentifier("pill item \(item.id)")
    }

    @ViewBuilder private func glyph(_ glyph: PillItem.Glyph) -> some View {
        switch glyph {
        case let .letters(text, mono):
            Text(text).font(.system(size: Racks.Pill.letters, weight: mono ? .regular : .bold, design: mono ? .monospaced : .default))
        case .terminal:
            Text(">_").font(.system(size: Racks.Pill.terminal, design: .monospaced))
        case let .symbol(name):
            Image(systemName: name).font(.system(size: Racks.Pill.symbol))
        }
    }

    private func shell(_ shape: some Shape) -> some View {
        shape
            .fill(floating ? Racks.floatingControl : Racks.Tone.surfaceControl.color)
            .overlay { shape.stroke(floating ? Racks.Tone.surfaceRaised.color : Racks.Tone.lineHairline.color, lineWidth: 1) }
            .shadow(color: .black.opacity(floating ? Racks.Pill.shadowOpacity : 0), radius: Racks.Pill.shadowRadius, y: Racks.Pill.shadowY)
    }
}
