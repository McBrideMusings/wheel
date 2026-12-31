import SwiftUI

/// Voice mode as a composer draws it: what is heard, how loud whoever is talking is, and its controls.
@MainActor
public struct ComposerVoice {
    let words: LiveWords
    let color: Color
    /// The waveform travels on its own: the agent is thinking and nobody is talking.
    let ripple: Bool
    let state: String
    let muted: Bool
    let interrupt: () -> Void
    let mute: () -> Void
    let end: () -> Void

    public init(words: LiveWords, color: Color, ripple: Bool, state: String, muted: Bool,
                interrupt: @escaping () -> Void, mute: @escaping () -> Void, end: @escaping () -> Void) {
        self.words = words
        self.color = color
        self.ripple = ripple
        self.state = state
        self.muted = muted
        self.interrupt = interrupt
        self.mute = mute
        self.end = end
    }

    var heard: Bool { !words.settled.isEmpty || !words.open.isEmpty }

    /// The waveform and the state's word; a press on either stops the speech.
    var row: some View {
        Button(action: interrupt) {
            HStack(spacing: Racks.Space.gapSmall) {
                VoiceWaveform(levels: words.levels, color: color, ripple: ripple)
                Text(state).font(ChatFont.meta).foregroundStyle(Racks.Tone.textSecondary.color).lineLimit(1)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(state)
        .accessibilityIdentifier("voice state")
    }

    var muteButton: some View {
        Button(action: mute) {
            Image(systemName: muted ? "mic.slash.fill" : "mic.fill").composerRound(fill: muted ? Racks.Tone.accent : Racks.Tone.surfaceRaised)
        }
        .buttonStyle(.chat("composer", muted ? "Unmute" : "Mute"))
        .accessibilityLabel(muted ? "Unmute" : "Mute")
        .accessibilityIdentifier("voice mute")
    }

    var endButton: some View {
        Button(action: end) { Image(systemName: "xmark").composerRound() }
            .buttonStyle(.chat("composer", "End voice mode"))
            .accessibilityLabel("End voice mode")
            .accessibilityIdentifier("voice end")
    }
}
