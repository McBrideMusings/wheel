import SwiftUI
import WheelKit
import WheelUI

/// Voice mode away from the voiced agent's composer: orb, caption, mute and end in a capsule. It keeps listening
/// and speaking; the orb goes back to the agent's pane.
struct VoicePill: View {
    let model: PhoneModel
    /// Uncovers the pane the orb goes to: home or the panes list is over it.
    let opened: () -> Void

    private var voice: Voice { Voice.shared }

    var body: some View {
        let face = VoiceFace.of(phase: voice.phase, muted: voice.muted)
        HStack(spacing: 10) {
            Button {
                model.restoreVoice()
                opened()
            } label: {
                VoiceOrb(face: face, level: voice.level, size: 44)
            }
            .accessibilityLabel("Show voice mode")
            .accessibilityIdentifier("voice pill orb")
            VStack(alignment: .leading, spacing: 1) {
                Text(model.voice.title).font(.caption.weight(.semibold)).lineLimit(1)
                Text(voice.phase == .speaking ? (voice.caption ?? model.voice.word(face, phase: voice.phase)) : model.voice.word(face, phase: voice.phase))
                    .font(.caption).foregroundStyle(.secondary).lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            VoiceRoundButton(symbol: voice.muted ? "mic.slash.fill" : "mic.fill", lit: voice.muted, label: voice.muted ? "Unmute" : "Mute", size: 36) {
                voice.setMuted(!voice.muted)
            }
            VoiceRoundButton(symbol: "xmark", lit: false, label: "End voice mode", tint: .red, size: 36) { model.voice.close() }
        }
        .padding(.leading, 8)
        .padding(.trailing, 10)
        .padding(.vertical, 6)
        .background(.regularMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(Color.primary.opacity(0.1)))
        .shadow(color: .black.opacity(0.15), radius: 8, y: 2)
        .padding(.horizontal, 12)
        // Without this the container's identifier replaces the orb's and the buttons'.
        .accessibilityElement(children: .contain)
        .accessibilityIdentifier("voice pill")
    }
}

/// A 44 pt round button of the voice pill; the same size lit or not.
struct VoiceRoundButton: View {
    let symbol: String
    let lit: Bool
    let label: String
    var tint: Color = .primary
    var size: CGFloat = 44
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: symbol)
                .font(.body.weight(.semibold))
                .foregroundStyle(lit ? Color(.systemBackground) : tint)
                .frame(width: size, height: size)
                .background(lit ? AnyShapeStyle(Color.primary) : AnyShapeStyle(Color.primary.opacity(0.08)), in: Circle())
        }
        .accessibilityLabel(label)
        .accessibilityIdentifier("voice \(label.lowercased())")
    }
}
