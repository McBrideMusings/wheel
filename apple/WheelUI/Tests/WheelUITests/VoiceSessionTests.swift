#if os(iOS)
import Foundation
import Testing
@testable import WheelUI

@MainActor private final class FakeEngine: VoiceEngine {
    var log: [String] = []
    func start(for owner: String) { log.append("start \(owner)") }
    func stop(for owner: String) { log.append("stop \(owner)") }
    func sent() { log.append("sent") }
    /// Speech still playing, oldest first: a test ends each with `finish` or `cut`.
    var playing: [(Bool) -> Void] = []
    func speak(_ text: String, done: @escaping @MainActor (Bool) -> Void) {
        log.append("speak \(text)")
        playing.append(done)
    }
    func finish() { playing.removeFirst()(true) }
    func cut() { playing.removeFirst()(false) }
}

@MainActor private final class Wire {
    var log: [String] = []
    var transport: VoiceTransport {
        VoiceTransport(
            claim: { self.log.append("claim") },
            release: { self.log.append("release") },
            name: { self.log.append("name \($0 ?? "-")") },
            send: { self.log.append("send \($0): \($1)") }
        )
    }
}

@MainActor @Suite struct VoiceSessionTests {
    private func opened(streamed: Bool = false) -> (VoiceSession, FakeEngine, Wire) {
        let engine = FakeEngine()
        let wire = Wire()
        let session = VoiceSession(engine: engine)
        session.transport = wire.transport
        session.open(agent: "w5", title: "Claude", subtitle: "wheel · claude", heard: 0, streamed: streamed)
        return (session, engine, wire)
    }

    @Test func voiceModeStaysShutWhileDictationRecords() {
        Dictation.shared.demoRecording(for: "p1")
        defer { Dictation.shared.cancel() }
        let (session, engine, wire) = opened()
        #expect(session.stage == .off && wire.log.isEmpty && engine.log.isEmpty)
    }

    @Test func theClaimComesFirstThenTheAgentIsNamedAndTheMicrophoneStarts() {
        let (session, engine, wire) = opened()
        #expect(session.stage == .claiming && wire.log == ["claim"] && engine.log.isEmpty)
        session.claimed(owner: "c1")
        #expect(session.stage == .on && wire.log == ["claim", "name w5"] && engine.log == ["start w5"])
    }

    @Test func xNamesNoAgentThenReleasesTheLease() {
        let (session, engine, wire) = opened()
        session.claimed(owner: "c1")
        session.close()
        #expect(session.stage == .off && wire.log == ["claim", "name w5", "name -", "release"] && engine.log == ["start w5", "stop w5"])
    }

    @Test func anotherOwnerOfTheLeaseEndsVoiceAtOnceWithoutReleasing() {
        let (session, engine, wire) = opened()
        session.claimed(owner: "c1")
        session.lease(key: "voice", owner: "c1")
        #expect(session.stage == .on, "our own claim announced back changes nothing")
        session.lease(key: "other", owner: "c9")
        #expect(session.stage == .on, "another lease is not ours")
        session.lease(key: "voice", owner: "c9")
        #expect(session.stage == .off && session.notice == "Voice mode moved to another device.")
        #expect(wire.log == ["claim", "name w5"] && engine.log == ["start w5", "stop w5"])
    }

    @Test func aRefusedClaimClosesAndSaysWhy() {
        let (session, engine, _) = opened()
        session.refused("this agent has no voice line")
        #expect(session.stage == .off && session.notice == "this agent has no voice line" && engine.log.isEmpty)
    }

    @Test func aClaimAnsweredAfterTheCloseIsGivenBack() {
        let (session, _, wire) = opened()
        session.close()
        session.claimed(owner: "c1")
        #expect(session.stage == .off && wire.log == ["claim", "release"])
    }

    @Test func aNewTurnOfThisConversationIsSentOnceAndOthersAreNot() {
        let (session, engine, wire) = opened()
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "run the tests", id: 1))
        session.heard(Voice.Said(owner: "w5", text: "run the tests", id: 1))
        session.heard(Voice.Said(owner: "w9", text: "elsewhere", id: 2))
        #expect(wire.log == ["claim", "name w5", "send w5: run the tests"] && engine.log == ["start w5", "sent"])
    }

    @Test func aTurnHeardBeforeOpeningIsNotSentAgain() {
        let engine = FakeEngine()
        let wire = Wire()
        let session = VoiceSession(engine: engine)
        session.transport = wire.transport
        session.open(agent: "w5", title: "", subtitle: "", heard: 3, streamed: false)
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "old", id: 3))
        #expect(!wire.log.contains { $0.hasPrefix("send") })
    }

    @Test func aFinishedReplyIsSpokenOnlyForTheConversationVoiceTalksTo() {
        let (session, engine, _) = opened()
        session.claimed(owner: "c1")
        session.turnEnded(agent: "w9", reply: "not mine")
        session.turnEnded(agent: "w5", reply: "Done.")
        #expect(engine.log == ["start w5", "speak Done."])
    }

    @Test func aDeadVoiceAgentHandsTheOwedReplyAndLaterOnesToTheReader() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "run the tests", id: 1))
        session.turnEnded(agent: "w5", reply: "They pass.")
        session.voiceGone(agent: "w9", reply: "not mine", busy: false)
        session.voiceGone(agent: "w5", reply: "They pass.", busy: false)
        #expect(engine.log == ["start w5", "sent", "speak They pass."])
        #expect(session.word(.listening, phase: .listening) == "Listening · reading full replies")
        session.voiceGone(agent: "w5", reply: "They pass.", busy: false)
        session.turnEnded(agent: "w5", reply: "Next.")
        #expect(engine.log.suffix(2) == ["speak They pass.", "speak Next."])
    }

    @Test func aDeadVoiceAgentRepeatsNothingItAlreadySaid() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "run the tests", id: 1))
        session.turnEnded(agent: "w5", reply: "They pass.")
        session.voiceSaid(agent: "w5", turn: 1, text: "All green.", done: true, reply: true)
        session.voiceGone(agent: "w5", reply: "They pass.", busy: false)
        #expect(engine.log == ["start w5", "sent", "speak All green."])
    }

    @Test func anAcknowledgementThatEndsAfterTheTurnLeavesTheReplyOwed() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "what branch", id: 1))
        session.turnEnded(agent: "w5", reply: "Main.")
        session.voiceSaid(agent: "w5", turn: 1, text: "Checking.", done: true)
        session.voiceGone(agent: "w5", reply: "Main.", busy: false)
        #expect(engine.log.last == "speak Main.")
    }

    @Test func aVoiceAgentThatDiesWhileTheAgentWorksReadsNothingUntilTheTurnEnds() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.heard(Voice.Said(owner: "w5", text: "run the tests", id: 1))
        session.voiceSaid(agent: "w5", turn: 1, text: "On it.", done: true, busy: true)
        session.voiceGone(agent: "w5", reply: "Running them.", busy: true)
        #expect(engine.log == ["start w5", "sent", "speak On it."])
        engine.finish()
        session.turnEnded(agent: "w5", reply: "Running them. They pass.")
        #expect(engine.log.last == "speak Running them. They pass.")
    }

    @Test func streamedWordsAreSpokenASentenceAtATimeInOrder() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.voiceSaid(agent: "w5", turn: 1, text: "On it", done: false)
        #expect(engine.log == ["start w5"], "a sentence may still go on")
        session.voiceSaid(agent: "w5", turn: 1, text: ". Reading the ", done: false)
        #expect(engine.log == ["start w5", "speak On it."], "the first sentence is spoken before the turn ends")
        session.voiceSaid(agent: "w9", turn: 1, text: "Elsewhere. Too.", done: true)
        session.voiceSaid(agent: "w5", turn: 1, text: "tests now. They pass", done: false)
        session.voiceSaid(agent: "w5", turn: 1, text: "", done: true)
        #expect(engine.log == ["start w5", "speak On it."], "the next waits for the first to play")
        engine.finish()
        #expect(engine.log.last == "speak Reading the tests now.")
        engine.finish()
        #expect(engine.log.last == "speak They pass")
        engine.finish()
        session.turnEnded(agent: "w5", reply: "The whole reply.")
        #expect(engine.log.count == 4 && engine.playing.isEmpty, "with streamed words the reply is not spoken again")
    }

    @Test func aCutSentenceDropsTheRestOfItsTurnButNotTheNext() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.voiceSaid(agent: "w5", turn: 2, text: "First. Second. Third.", done: true)
        #expect(engine.log == ["start w5", "speak First."])
        engine.cut()
        session.voiceSaid(agent: "w5", turn: 2, text: "Late words.", done: true)
        #expect(engine.log == ["start w5", "speak First."], "nothing queued or later of the cut turn is spoken")
        session.voiceSaid(agent: "w5", turn: 3, text: "New turn.", done: true)
        #expect(engine.log.last == "speak New turn.")
    }

    @Test func aNewerTurnDropsWhatAnOlderOneHadQueued() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.voiceSaid(agent: "w5", turn: 1, text: "One. Two. Three.", done: true)
        session.voiceSaid(agent: "w5", turn: 2, text: "Fresh.", done: true)
        session.voiceSaid(agent: "w5", turn: 1, text: "Stale.", done: true)
        engine.finish()
        #expect(engine.log == ["start w5", "speak One.", "speak Fresh."])
    }

    @Test func withoutStreamedWordsTheLastReplyIsSpokenAtTurnEnd() {
        let (session, engine, _) = opened(streamed: false)
        session.claimed(owner: "c1")
        session.voiceSaid(agent: "w5", turn: 1, text: "Ignored.", done: true)
        session.turnEnded(agent: "w5", reply: "Done.")
        #expect(engine.log == ["start w5", "speak Done."])
    }

    @Test func speechEndingAfterTheCloseChangesNothing() {
        let (session, engine, _) = opened(streamed: true)
        session.claimed(owner: "c1")
        session.voiceSaid(agent: "w5", turn: 1, text: "One. Two.", done: true)
        session.close()
        engine.finish()
        #expect(engine.log == ["start w5", "speak One.", "stop w5"])
    }

    @Test func streamingIsOfferedByTheVoiceEvent() {
        #expect(VoiceSession.streams(by: ["voice_said"]))
        #expect(!VoiceSession.streams(by: ["agent_voice"]))
    }

    @Test func aCardShownDuringVoiceIsTheChipAndClearsWithTheClose() {
        let (session, _, _) = opened()
        session.claimed(owner: "c1")
        session.cardShown(agent: "w5", title: "Diff")
        #expect(session.card == "Diff")
        session.close()
        #expect(session.card == nil)
    }

    @Test func theAudioStoppingByItselfClosesVoiceWithItsReason() {
        let (session, _, wire) = opened()
        session.claimed(owner: "c1")
        session.audioStopped(phase: .off, problem: "No microphone is available.")
        #expect(session.stage == .off && session.notice == "No microphone is available.")
        #expect(wire.log.suffix(2) == ["name -", "release"])
    }

    @Test func theLayerShrinksToAPillAndComesBack() {
        let (session, _, _) = opened()
        session.claimed(owner: "c1")
        session.shrink()
        #expect(session.layout == .pill)
        session.restore()
        #expect(session.layout == .layer)
    }

    @Test func voiceIsOfferedOnlyWithBothOps() {
        #expect(VoiceSession.offered(by: ["lease_claim", "agent_voice"]))
        #expect(!VoiceSession.offered(by: ["lease_claim"]))
        #expect(!VoiceSession.offered(by: ["agent_voice"]))
    }

    @Test func theActionButtonFollowsTheTurnTheDraftAndThePermission() {
        #expect(ComposerRoundButton.of(busy: true, hasContent: false, voice: true, permission: false) == .stop)
        #expect(ComposerRoundButton.of(busy: true, hasContent: true, voice: true, permission: false) == .send)
        #expect(ComposerRoundButton.of(busy: false, hasContent: true, voice: true, permission: false) == .send)
        #expect(ComposerRoundButton.of(busy: false, hasContent: false, voice: true, permission: false) == .voice)
        #expect(ComposerRoundButton.of(busy: false, hasContent: false, voice: false, permission: false) == .send, "a dimmed Send")
        #expect(ComposerRoundButton.of(busy: true, hasContent: false, voice: true, permission: true) == nil)
        #expect(ComposerRoundButton.of(busy: false, hasContent: true, voice: true, permission: true) == nil)
    }

    @Test func theOrbFollowsTheAudio() {
        #expect(VoiceFace.of(phase: .listening, muted: false) == .listening)
        #expect(VoiceFace.of(phase: .hearing, muted: false) == .listening)
        #expect(VoiceFace.of(phase: .transcribing, muted: false) == .thinking)
        #expect(VoiceFace.of(phase: .thinking, muted: false) == .thinking)
        #expect(VoiceFace.of(phase: .speaking, muted: false) == .speaking)
        #expect(VoiceFace.of(phase: .speaking, muted: true) == .muted)
        #expect(VoiceFace.muted.word(phase: .listening) == "Muted")
    }
}
#endif
