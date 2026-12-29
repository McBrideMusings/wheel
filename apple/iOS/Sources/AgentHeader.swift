import SwiftUI
import WheelKit
import WheelUI

/// The agent chat's header: the shared page header (a round ✕ button, the pane's tile and name over
/// `space · session · machine`) with the panes stack and the pane's ••• at the right.
struct AgentHeader: View {
    let model: PhoneModel
    let pane: String
    let agent: String
    let harness: String
    @ObservedObject var chat: AgentChat
    /// Closes the page, back to where it was opened from; nil where the chat is embedded in another pane, which draws the button disabled.
    let back: (() -> Void)?
    /// The panes stack; nil where the chat is embedded in another pane, which draws neither it nor the •••.
    let stack: PaneStackButton?

    var body: some View {
        PageHeader(title: model.headerTitle(pane), subtitle: model.pageSubtitle,
                   kind: model.kind(ofPane: pane), back: back, closes: stack != nil, info: (model, pane)) {
            if let stack, let kind = model.kind(ofPane: pane) {
                StackPill(stack: stack) { HeaderMenu(model: model, pane: pane, kind: kind) }
            }
        }
    }

    static func leaf(_ path: String) -> String {
        path.split(separator: "/").last.map(String.init) ?? path
    }
}

extension View {
    /// A Racks control's fill and hairline edge (HANDOFF.md §4.2): `surface.control` inside `shape`.
    func racksControl<S: InsettableShape>(_ shape: S) -> some View {
        background(Racks.Tone.surfaceControl.color, in: shape)
            .overlay { shape.strokeBorder(Racks.Tone.lineHairline.color, lineWidth: Racks.Chat.hairline) }
            .foregroundStyle(Racks.Tone.textPrimary.color)
    }
}
