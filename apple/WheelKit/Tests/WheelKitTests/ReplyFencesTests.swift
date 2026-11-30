import Testing
@testable import WheelKit

struct ReplyFencesTests {
    @Test func aSuggestionsFenceLeavesTheProseAndGivesItsReplies() {
        let text = "Restart it with the token?\n\n```suggestions\nRestart it\n- Leave it\n\nOpen decision doc\n```\n"
        let split = SuggestionsFence.split(text)
        #expect(split.prose == "Restart it with the token?")
        #expect(split.replies == ["Restart it", "Leave it", "Open decision doc"])
    }

    @Test func aStreamingSuggestionsFenceIsHiddenWithNoReplies() {
        let split = SuggestionsFence.split("Done.\n```suggestions\nRestart")
        #expect(split.prose == "Done.")
        #expect(split.replies.isEmpty)
    }

    @Test func aReplyWithNoFenceIsUnchanged() {
        let text = "Use ```suggestions inline``` here\n```swift\nlet a = 1\n```"
        #expect(SuggestionsFence.split(text).prose == text)
        #expect(SuggestionsFence.split(text).replies.isEmpty)
    }

    @Test func textAfterTheFenceStaysInTheProse() {
        let split = SuggestionsFence.split("A\n```suggestions\nYes\n```\nB")
        #expect(split.prose == "A\n\nB")
        #expect(split.replies == ["Yes"])
    }

    @Test func repeatedSuggestionsShowOnceAndAtMostSix() {
        let split = SuggestionsFence.split("Go?\n```suggestions\nYes\nNo\nYes\n3\n4\n5\n6\n7\n```")
        #expect(split.replies == ["Yes", "No", "3", "4", "5", "6"])
    }

    @Test func anAgentsLineNamesItsPaneAndText() {
        let lines = AgentsFence.parse("`p12` wants to run git push\np7 — asked which branch\nall quiet\n")
        #expect(lines == [
            .init(pane: "p12", text: "wants to run git push"),
            .init(pane: "p7", text: "asked which branch"),
            .init(pane: "", text: "all quiet"),
        ])
        #expect(AgentsFence.handles("Agents") && !AgentsFence.handles("swift") && !AgentsFence.handles(nil))
    }
}
