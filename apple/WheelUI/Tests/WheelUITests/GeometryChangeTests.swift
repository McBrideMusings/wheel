#if os(macOS)
import AppKit
import Foundation
import SwiftUI
import Testing
@testable import WheelUI

/// `onGeometryChange` as the page's mapper applies it, in a hosted window: the script hears the view's size on its first
/// layout, and again when the page narrows.
@MainActor
struct GeometryChangeTests {
    @Test func raisesTheSizeOnFirstLayoutAndOnAChange() async throws {
        let pane = PluginPane()
        pane.load(source: """
        return {
            init = function(p) return p or { heard = {} } end,
            update = function(state, msg) table.insert(state.heard, msg.width .. "x" .. msg.height) end,
            view = function()
                return ui.Column{ ui.Text("box"), modifiers = { { frame = { maxWidth = "infinity", height = 32 } }, { onGeometryChange = { type = "g" } } } }
            end,
        }
        """, chunk: "geometry.luau")
        #expect(pane.error == nil)
        let window = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 300, height: 200), styleMask: [.titled], backing: .buffered, defer: false)
        let host = NSHostingView(rootView: PaneTreeView(tree: pane.tree).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .top))
        window.contentView = host
        func settle(_ width: CGFloat) async throws {
            host.frame = NSRect(x: 0, y: 0, width: width, height: 200)
            for _ in 0..<20 {
                host.layoutSubtreeIfNeeded()
                try await Task.sleep(nanoseconds: 20_000_000)
            }
        }
        try await settle(300)
        #expect(pane.stateJSON == #"{"heard":["300x32"]}"#)
        try await settle(250)
        #expect(pane.stateJSON == #"{"heard":["300x32","250x32"]}"#)
    }
}
#endif
