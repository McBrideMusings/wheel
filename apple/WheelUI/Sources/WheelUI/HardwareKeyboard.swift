import Foundation
import Observation
#if os(iOS)
import GameController
#endif

/// Keys reach a focusable view from a hardware keyboard only, and on an iPhone without one a view that takes focus
/// raises the on-screen keyboard, over a long-press menu or against the composer. So a view is focusable only with one.
/// Observable, so a view on screen follows a keyboard that connects or leaves. A Mac always has one.
@MainActor @Observable final class HardwareKeyboard {
    static let shared = HardwareKeyboard()

    #if os(iOS)
    private(set) var connected = GCKeyboard.coalesced != nil

    private init() {
        for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect] {
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
                MainActor.assumeIsolated { HardwareKeyboard.shared.connected = GCKeyboard.coalesced != nil }
            }
        }
    }
    #else
    let connected = true
    #endif
}
