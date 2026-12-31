import SwiftUI

/// A voice's level over time as bars, newest at the right. It draws what the caller hands it, in
/// the caller's colour: dictation's recording in the composer's button row.
struct VoiceWaveform: View {
    let levels: [Float]
    let color: Color

    private static let bar: CGFloat = 3
    private static let gap: CGFloat = 2
    static let height: CGFloat = 24

    /// A bar's height for audio `level` loud (RMS): speech sits low in that range, so its root is drawn.
    static func barHeight(_ level: Float) -> CGFloat {
        min(height, max(bar, CGFloat(max(0, level).squareRoot()) * 2.2 * height))
    }

    var body: some View {
        Canvas { context, size in
            var x = size.width - Self.bar
            // The room not yet recorded shows as silent dots.
            var levels = levels.reversed().makeIterator()
            while x >= 0 {
                let height = Self.barHeight(levels.next() ?? 0)
                let rect = CGRect(x: x, y: (size.height - height) / 2, width: Self.bar, height: height)
                context.fill(Path(roundedRect: rect, cornerRadius: Self.bar / 2),
                             with: .color(height > Self.bar ? color : Racks.Tone.textTertiary.color))
                x -= Self.bar + Self.gap
            }
        }
        .frame(height: Self.height)
        .accessibilityHidden(true)
    }
}
