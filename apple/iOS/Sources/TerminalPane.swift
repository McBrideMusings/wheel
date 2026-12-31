import GhosttyTerminal
import SwiftUI
import WheelKit

/// One terminal pane's Ghostty surface on the phone, and the in-memory session the daemon's bytes
/// are fed to. The same arrangement as the Mac's `PaneTerminal`.
@MainActor
final class PhoneTerminal: ObservableObject {
    let term: String
    /// The plugin pane (`Terminal{pane}`, ADR-0042) or mirror pane whose page draws this surface; nil for the terminal's
    /// own page.
    let host: String?
    let view: TerminalViewState
    let session: InMemoryTerminalSession
    /// This surface's stream has said `attached`: its replay is on the screen or coming.
    @Published var attached = false
    /// This surface's own stream of the terminal (`GET /term/<id>`).
    var stream: TermStream?
    /// Counts the streams opened for this surface, so an answer for one replaced since is dropped.
    var streamGen = 0
    /// Where the output this surface drew ends, kept when its stream is lost: the next resumes there.
    var position: TermPosition?
    /// The grid size last sent to the daemon; cleared on every attach so the phone's size goes again.
    var size: (cols: Int, rows: Int)?
    /// The page's laid-out size in points and the display scale, from SwiftUI.
    var layout: (size: CGSize, scale: CGFloat)?
    /// The surface's latest grid, held until `layout` says the surface has its final frame.
    var reported: InMemoryTerminalViewport?
    /// The surface took its last replay before its grid fitted its page. The replay draws the screen at the grid the
    /// surface had then, so the surface asks again once it sizes the shell.
    var replayBeforeLayout = false
    /// The most a page exceeds its surface by on one axis, besides the cell remainder: the
    /// surface's padding (20 pt wide, 16 pt tall), rounded up to one value for both axes.
    static let paddingPoints: CGFloat = 24

    init(term: String, host: String? = nil, controller: TerminalController, model: PhoneModel) {
        self.term = term
        self.host = host
        view = TerminalViewState(controller: controller)
        view.makePlatformView = { [weak view] in
            let surface = PagingTerminalView(frame: .zero)
            surface.mouseCaptured = { view?.isMouseCaptured == true }
            return surface
        }
        // The session's callbacks name the surface, so the model tells a page's surface from an embed's of one term.
        let back = SurfaceRef()
        session = InMemoryTerminalSession(
            write: { [weak model] data in
                Task { @MainActor in if let surface = back.surface { model?.typed(surface, data) } }
            },
            resize: { [weak model] vp in
                Task { @MainActor in if let surface = back.surface { model?.resized(surface, vp) } }
            },
            suppressesPixelOnlyResizes: true
        )
        view.configuration = TerminalSurfaceOptions(backend: .inMemory(session))
        back.surface = self
    }
}

/// The surface as a page of the pane pager: it refuses its own sideways pans, so the pager takes the drag
/// and changes pane, unless the program captures the mouse (it is sent the scroll) or text is selected (the
/// drag extends it).
private final class PagingTerminalView: TerminalView {
    var mouseCaptured: () -> Bool = { false }

    override func gestureRecognizerShouldBegin(_ gestureRecognizer: UIGestureRecognizer) -> Bool {
        // Also asked about the pager's pan when the touch is here, so only the surface's own are refused.
        if gestureRecognizer.view === self, let pan = gestureRecognizer as? UIPanGestureRecognizer {
            let way = pan.velocity(in: self)
            // `copy` is offered exactly when there is a selection, by touch or by the engine.
            if abs(way.x) > abs(way.y), !mouseCaptured(),
               !canPerformAction(#selector(UIResponderStandardEditActions.copy(_:)), withSender: nil) { return false }
        }
        return super.gestureRecognizerShouldBegin(gestureRecognizer)
    }
}

/// The surface a session's callbacks report for, set once the surface exists.
@MainActor private final class SurfaceRef {
    weak var surface: PhoneTerminal?
}

/// A terminal pane's page: the shell's screen, with the keyboard's key bar (esc, tab, ctrl, arrows)
/// above the on-screen keyboard.
struct TerminalPage: View {
    let model: PhoneModel
    @ObservedObject var terminal: PhoneTerminal
    @ObservedObject var termState: TerminalViewState
    @Environment(\.displayScale) private var scale
    @State private var ctrlArmed = false

    private func laidOut(_ size: CGSize) {
        terminal.layout = (size, scale)
        model.settle(terminal)
    }

    var body: some View {
        TerminalSurfaceView(context: termState)
            .background(GeometryReader { geo in
                Color.clear
                    .onChange(of: geo.size, initial: true) { _, _ in laidOut(geo.size) }
                    .onChange(of: scale) { _, _ in laidOut(geo.size) }
            })
            // The bar is SwiftUI's own, above the keyboard, so the page's size already leaves it room:
            // the library's accessory bar sits outside the layout and covered the last rows in landscape.
            .safeAreaInset(edge: .bottom, spacing: 0) {
                KeyBar(termState: termState, ctrlArmed: $ctrlArmed)
            }
            .onAppear { termState.inputAccessoryItems = [] }
            .overlay(alignment: .center) {
                ZStack {
                    if !terminal.attached {
                        ProgressView(model.connection == .connected ? "Attaching…" : "Connecting…")
                            .padding()
                            .background(.regularMaterial, in: RoundedRectangle(cornerRadius: 8))
                            .transition(PageMotion.lateNotice)
                    }
                }
                .animation(.default, value: terminal.attached)
            }
    }
}

/// esc, tab, ctrl and the arrows: what the on-screen keyboard lacks. Ctrl is sticky for the next key,
/// as the library's own bar has it.
private struct KeyBar: View {
    @ObservedObject var termState: TerminalViewState
    @Binding var ctrlArmed: Bool

    var body: some View {
        // A column narrower than the keys (a terminal inside a plugin page) scrolls them sideways instead of
        // widening the page past the screen.
        ViewThatFits(in: .horizontal) {
            keys(spacer: true)
            ScrollView(.horizontal, showsIndicators: false) { keys(spacer: false) }
        }
        .background(.bar)
    }

    private func keys(spacer: Bool) -> some View {
        HStack(spacing: 6) {
            key("esc") { _ = termState.sendKey(.escape) }
            key("tab") { _ = termState.sendKey(.tab) }
            key("ctrl", on: ctrlArmed) { toggleCtrl() }
            if spacer { Spacer(minLength: 0) }
            key("←") { _ = termState.sendKey(.arrowLeft) }
            key("↓") { _ = termState.sendKey(.arrowDown) }
            key("↑") { _ = termState.sendKey(.arrowUp) }
            key("→") { _ = termState.sendKey(.arrowRight) }
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 6)
    }

    private func key(_ label: String, on: Bool = false, action: @escaping () -> Void) -> some View {
        Button(action: action) {
            Text(label)
                .font(.system(.body, design: .monospaced))
                .frame(minWidth: 40, minHeight: 32)
                .background(on ? Color.accentColor.opacity(0.35) : Color.secondary.opacity(0.18), in: RoundedRectangle(cornerRadius: 6))
        }
        .buttonStyle(.plain)
    }

    private func toggleCtrl() {
        guard let view = termState.attachedPlatformView else { return }
        view.setStickyModifierChangeHandler { [weak view] in
            ctrlArmed = view?.stickyActivation(for: .ctrl) != .inactive
        }
        view.toggleStickyModifier(.ctrl)
        Log.info("ctrl \(view.stickyActivation(for: .ctrl))")
    }
}
