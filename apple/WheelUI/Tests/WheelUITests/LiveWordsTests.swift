import Testing
@testable import WheelUI

@Suite struct LiveWordsTests {
    @Test func wordsFollowTheDraftAndTheOpenOnesAreSetApart() {
        var live = LiveWords()
        live.settled = "check the build"
        live.open = "on the"
        #expect(live.shown(after: "Then") == ("Then check the build", " on the"))
        #expect(live.shown(after: "Then\n").settled == "Then\ncheck the build")
        #expect(LiveWords().shown(after: "Then") == ("Then", ""))
    }

    @Test func aCutLosesNoSample() {
        var audio = PhraseAudio()
        audio.append([1, 2, 3, 4])
        #expect(audio.cut(keeping: 1) == [1, 2, 3])
        audio.append([5])
        #expect(audio.cut() == [4, 5] && audio.samples.isEmpty)
    }

    @Test func levelsStopGrowing() {
        var live = LiveWords()
        for i in 0..<(LiveWords.kept + 5) { live.heard(level: Float(i), seconds: Double(i)) }
        #expect(live.levels.count == LiveWords.kept && live.levels.first == 5)
    }
}
