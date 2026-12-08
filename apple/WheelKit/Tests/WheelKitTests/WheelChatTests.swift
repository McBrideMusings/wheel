import Testing
import WheelChat

/// The shared chat library (ADR-0066) links and answers through its generated Swift.
struct WheelChatTests {
    @Test func anEventReadsAsItsKindAndOtherTextAsNothing() {
        #expect(eventKind(json: #"{"kind":"text","text":"hi"}"#) == "text")
        #expect(eventKind(json: "not json") == nil)
    }
}
