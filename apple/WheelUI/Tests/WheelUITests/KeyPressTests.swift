import SwiftUI
import Testing
import WheelKit
@testable import WheelUI

/// `onKeyPress` and `keyboardShortcut` read SwiftUI's arguments, and refuse what SwiftUI has no overload for.
struct KeyPressTests {
    private func json(_ s: String) -> JSONValue {
        try! JSONDecoder().decode(JSONValue.self, from: Data(s.utf8))
    }

    @Test func onKeyPressReadsSwiftUIArguments() {
        let all = PaneKeyPress(json(#"{"action": {"type": "k"}}"#))
        guard case .all = all?.keys else { Issue.record("no keys takes every key"); return }
        #expect(all?.phases == [.down, .repeat])
        let arrows = PaneKeyPress(json(#"{"keys": ["leftArrow", "x"], "phases": "up", "action": {}}"#))
        guard case let .these(keys) = arrows?.keys else { Issue.record("keys is a set of KeyEquivalents"); return }
        #expect(keys == [.leftArrow, KeyEquivalent("x")] && arrows?.phases == .up)
        #expect(PaneKeyPress(json(#"{"keys": "escape", "phases": "all", "action": {}}"#))?.phases == .all)
        guard case .characters = PaneKeyPress(json(#"{"characters": "letters", "phases": ["down", "up"], "action": {}}"#))?.keys else {
            Issue.record("characters names a CharacterSet"); return
        }
        #expect(PaneKeyPress(json(#"{"keys": ["leftArrow"]}"#)) == nil, "an onKeyPress with no action is refused")
        #expect(PaneKeyPress(json(#"{"keys": "nope", "action": {}}"#)) == nil)
        #expect(PaneKeyPress(json(#"{"keys": "x", "characters": "letters", "action": {}}"#)) == nil)
        #expect(PaneKeyPress(json(#"{"characters": "glyphs", "action": {}}"#)) == nil)
        #expect(PaneKeyPress(json(#"{"phases": "sideways", "action": {}}"#)) == nil)
    }

    @Test func aShortcutReadsSwiftUIForms() {
        #expect(paneShortcut(json(#""defaultAction""#)) == .defaultAction)
        #expect(paneShortcut(json(#""cancelAction""#)) == .cancelAction)
        #expect(paneShortcut(json(#""k""#)) == KeyboardShortcut("k", modifiers: .command))
        #expect(paneShortcut(json(#"{"key": "k", "modifiers": ["command", "shift"]}"#)) == KeyboardShortcut("k", modifiers: [.command, .shift]))
        #expect(paneShortcut(json(#"{"key": "return", "modifiers": []}"#)) == KeyboardShortcut(.return, modifiers: []))
        #expect(paneShortcut(json(#"{"key": "k", "modifiers": ["hyper"]}"#)) == nil)
        #expect(paneShortcut(json(#""kk""#)) == nil)
    }
}
