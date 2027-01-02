import SwiftUI
import WheelKit

/// The question a close asks before it stops something. One for the app: Home closes spaces on any server, so the
/// alert hangs on the app's root rather than on one server's screen.
@MainActor @Observable
final class CloseAsk {
    static let shared = CloseAsk()

    struct Question {
        let title: String
        let message: String
        let button: String
        let run: () -> Void
    }

    var question: Question?
}

/// An alert, not a confirmation dialog: iOS 26 draws a dialog with no anchor as a card with no Cancel.
struct CloseAlert: ViewModifier {
    @Bindable private var ask = CloseAsk.shared

    func body(content: Content) -> some View {
        content.alert(ask.question?.title ?? "", isPresented: Binding(get: { ask.question != nil }, set: { if !$0 { ask.question = nil } }),
                      presenting: ask.question) { question in
            Button(question.button, role: .destructive, action: question.run)
            Button("Cancel", role: .cancel) {}
        } message: { question in
            Text(question.message)
        }
    }
}

/// A close waiting on wheeld's answer about what it would stop.
struct PendingClose {
    let title: String
    let button: String
    /// Lines for the unsaved edits the close would drop.
    let unsaved: [String]
    /// `asked` is whether the person said yes to it.
    let run: (_ asked: Bool) -> Void
}

extension PhoneModel {
    func askClosePane(_ pane: String) {
        askEnding([pane], title: "Close this pane?", button: "Close Pane") { [weak self] _ in self?.closePane(pane) }
    }

    func askCloseSpace(_ space: SpaceInfo) {
        askEnding(space.allPanes.map(\.id), title: "Close \(space.name)?", button: "Close Space") { [weak self] _ in self?.closeSpace(space.id) }
    }

    func askCloseSession(_ session: SessionInfo) {
        let panes = spaces.filter { session.spaces.contains($0.id) }.flatMap(\.allPanes).map(\.id)
        askEnding(panes, title: "Close \(session.name)?", button: "Close Session") { [weak self] _ in self?.closeSession(session.id) }
    }

    /// Reload what `pane` shows (ADR-0065): a mirror reloads its source, and a terminal running a command asks first.
    func askReloadPane(_ pane: String) {
        guard isConnected, serverOffer.has("pane_reload"), let kind = kind(ofPane: pane) else {
            return Log.info("reload \(pane): not available")
        }
        let source = mirror(pane)?.source ?? pane
        Log.info("reload \(pane): \(kind.name) \(source)")
        guard case .terminal = kind else { return reload(source) }
        askEnding([source], title: "Reload this pane?", button: "Reload Pane") { [weak self] _ in self?.reload(source) }
    }

    /// Move `pane` to `dir`, asking first when that ends what it runs.
    func askChangeDir(_ pane: String, to dir: String) {
        let empty = kind(ofPane: pane) == .empty
        if empty { return setDir(ofPane: pane, to: dir) }
        askEnding([pane], title: "Move this pane?", button: "Move Pane") { [weak self] asked in self?.changeDir(ofPane: pane, to: dir, force: asked) }
    }

    /// Run `run`, which stops whatever `panes` run: at once when wheeld says nothing is running and no edits are
    /// unsaved, else after the person's yes (the Mac's rule, `closing.rs`).
    private func askEnding(_ panes: [String], title: String, button: String, run: @escaping (Bool) -> Void) {
        let held = spaces.flatMap(\.allPanes)
        let unsaved = panes.filter(holdsEdits).map { "\(paneTitle($0)) has unsaved changes" }
        // A mirror's process is its source's, and closing the mirror leaves it running.
        let atRisk = panes.filter { pane in
            guard mirror(pane) == nil else { return false }
            return held.first { $0.id == pane }?.kind.endsAnAgent ?? true
        }
        let pending = PendingClose(title: title, button: button, unsaved: unsaved, run: run)
        if atRisk.isEmpty { return finishClose(pending, running: []) }
        guard serverOffer.has("pane_running"), sendPaneRunning(atRisk, for: pending) else {
            return finishClose(pending, running: [], blind: true)
        }
    }

    /// Ask with what is running and unsaved, or close at once when there is neither. `blind` is a close wheeld
    /// cannot answer about, which is always asked.
    func finishClose(_ pending: PendingClose, running: [RunningPane], blind: Bool = false) {
        var lines = pending.unsaved + running.map(\.line)
        if blind { lines.append("Whatever its terminals and agents are running stops.") }
        Log.info("close: \(running.count) running, \(pending.unsaved.count) unsaved\(blind ? ", wheeld cannot say" : "")")
        if lines.isEmpty { return pending.run(false) }
        CloseAsk.shared.question = .init(title: pending.title, message: lines.joined(separator: "\n"), button: pending.button) { pending.run(true) }
    }
}
