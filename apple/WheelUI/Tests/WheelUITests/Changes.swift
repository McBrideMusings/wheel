/// What a test waits on: whatever it watches signals each change, and `until` looks again at each one. It has no
/// deadline, so a main actor busy with other suites only delays it; the suite's `.timeLimit` ends a wait whose change
/// never comes.
final class Changes: Sendable {
    private let stream: AsyncStream<Void>
    private let continuation: AsyncStream<Void>.Continuation

    init() { (stream, continuation) = AsyncStream.makeStream() }

    func signal() { continuation.yield() }

    @MainActor func until(_ done: () -> Bool) async -> Bool {
        if done() { return true }
        for await _ in stream where done() { return true }
        return done()
    }
}
