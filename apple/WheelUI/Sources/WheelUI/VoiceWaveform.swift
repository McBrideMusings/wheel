import SwiftUI

/// A voice's level over time as bars, newest at the right. It draws what the caller hands it, in
/// the caller's colour: dictation's recording and voice mode in the composer's button row.
struct VoiceWaveform: View {
    let levels: [Float]
    let color: Color
    /// Bars that travel on their own in place of the levels: the agent is thinking.
    var ripple = false

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    private static let bar: CGFloat = 3
    private static let gap: CGFloat = 2
    static let height: CGFloat = 24

    /// A bar's height for audio `level` loud (RMS): speech sits low in that range, so its root is drawn.
    static func barHeight(_ level: Float) -> CGFloat {
        min(height, max(bar, CGFloat(max(0, level).squareRoot()) * 2.2 * height))
    }

    var body: some View {
        TimelineView(.animation(minimumInterval: 1.0 / 30, paused: !ripple || reduceMotion)) { timeline in
            let time = reduceMotion ? 0 : timeline.date.timeIntervalSinceReferenceDate
            Canvas { context, size in
                var x = size.width - Self.bar
                // The room not yet recorded shows as silent dots.
                var levels = levels.reversed().makeIterator()
                var index = 0
                while x >= 0 {
                    let level = ripple
                        ? Self.bar + Self.height * 0.3 * CGFloat(max(0, sin(Double(index) * 0.35 + time * 6)))
                        : Self.barHeight(levels.next() ?? 0)
                    let rect = CGRect(x: x, y: (size.height - level) / 2, width: Self.bar, height: level)
                    context.fill(Path(roundedRect: rect, cornerRadius: Self.bar / 2),
                                 with: .color(level > Self.bar ? color : Racks.Tone.textTertiary.color))
                    x -= Self.bar + Self.gap
                    index += 1
                }
            }
        }
        .frame(height: Self.height)
        .accessibilityHidden(true)
    }
}
