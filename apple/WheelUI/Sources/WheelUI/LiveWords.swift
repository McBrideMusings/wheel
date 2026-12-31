import Foundation

/// A recording as it is heard: what a composer shows before the words are its draft's.
public struct LiveWords: Equatable, Sendable {
    /// The words of the phrases a pause has ended; they no longer change.
    public var settled = ""
    /// The words so far of the phrase still being said.
    public var open = ""
    /// How loud each chunk of audio was, oldest first.
    public var levels: [Float] = []
    public var seconds = 0.0

    public init() {}

    /// The most levels kept for the waveform: more bars than the widest composer draws.
    static let kept = 240

    mutating func heard(level: Float, seconds: Double) {
        levels.append(level)
        levels.removeFirst(max(0, levels.count - Self.kept))
        self.seconds = seconds
    }

    /// `draft` with the words after it, as two pieces: what is settled and what may still change.
    public func shown(after draft: String) -> (settled: String, open: String) {
        let done = settled.isEmpty ? draft : Self.joined(draft, settled)
        let all = open.isEmpty ? done : Self.joined(done, open)
        return (done, String(all.dropFirst(done.count)))
    }

    /// `text` after `draft`, with a space between unless the draft is empty or ends in whitespace.
    static func joined(_ draft: String, _ text: String) -> String {
        draft.isEmpty || draft.last?.isWhitespace == true ? draft + text : draft + " " + text
    }
}

/// The audio of one recording since its last cut. Nothing is dropped: a phrase is everything since
/// the cut before it, and what is left at the end is the tail.
struct PhraseAudio {
    static let rate = 16_000
    /// The most silence kept before it is cut off as a phrase of its own.
    static let silentCut = rate * 20
    /// Kept back from a silent cut, so a word just starting is not split.
    static let preroll = rate * 4 / 10

    private(set) var samples: [Float] = []

    mutating func append(_ more: [Float]) { samples += more }

    /// Everything kept, which starts the next phrase empty.
    mutating func cut(keeping: Int = 0) -> [Float] {
        let count = max(0, samples.count - keeping)
        let phrase = Array(samples.prefix(count))
        samples.removeFirst(count)
        return phrase
    }
}
