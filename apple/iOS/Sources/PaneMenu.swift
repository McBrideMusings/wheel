import SwiftUI
import WheelKit
import WheelUI

/// What a pane's items ask before or after they run, held by whatever shows them.
@MainActor @Observable
final class PaneAsk {
    var confirmingClose = false
    var confirmingKind: (() -> Void)?
    var askingForAddress = false
    var showingInfo = false
    /// Set by a popover holding the items: it closes itself first, since nothing can be presented over it.
    var afterClosing: ((@escaping () -> Void) -> Void)?

    /// Runs an item, closing a popover that holds it first.
    func run(_ show: @escaping () -> Void) {
        if let afterClosing { afterClosing(show) } else { show() }
    }
}

/// A pane's menu: what the Mac's pane header offers for the page on screen. Under the pane's name on a page, under ⋯ in the overview.
struct PaneMenu<Label: View, Extra: View>: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    /// Opens Settings, where no space menu carries it.
    var openSettings: (() -> Void)?
    /// The kind's own items, above the ones every pane has.
    @ViewBuilder let extra: () -> Extra
    @ViewBuilder let label: () -> Label
    @State private var ask = PaneAsk()

    var body: some View {
        Menu {
            extra()
            PaneItems(model: model, pane: pane, kind: kind, ask: ask, openSettings: openSettings)
        } label: {
            label()
        }
        .modifier(PaneDialogs(model: model, pane: pane, kind: kind, ask: ask))
    }
}

/// The items every pane has. Each asks the daemon; the layout it broadcasts back is what changes the screen, and a refusal shows as an alert.
struct PaneItems: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    let ask: PaneAsk
    var openSettings: (() -> Void)?

    var body: some View {
        // Everything that asks wheeld is off while it is not answering.
        Group {
            if !mirrored, let view = model.otherView(kind) {
                Button(view == .agent ? "Show as Chat" : "Show in Terminal",
                       systemImage: view == .agent ? "bubble.left.and.text.bubble.right" : "terminal") {
                    ask.run { model.switchView(pane, to: view) }
                }
            }
            Divider()
            Button("Pane info", systemImage: "info.circle") {
                ask.run {
                    model.requestPaneInfo(pane)
                    ask.showingInfo = true
                }
            }
            if case .unknown = kind {} else {
                Button("Split Right", systemImage: "square.split.2x1") { ask.run { model.split(pane, .right) } }
                Button("Split Down", systemImage: "square.split.1x2") { ask.run { model.split(pane, .down) } }
            }
            // A submenu ignores `disabled`, so with no server it gives way to a button that is off.
            if model.isConnected {
                Menu {
                    Button { changeKind { model.setKind(pane, .empty) } } label: { PaneTile(.empty).label("Empty") }
                    Button { changeKind { model.setKind(pane, .terminal) } } label: { PaneTile.terminal.label("Terminal") }
                    ForEach(AgentInfo.pickable(model.agents), id: \.name) { agent in
                        Button {
                            changeKind { model.startPane(pane, .agent, agent: agent.name) }
                        } label: {
                            PaneTile.agent(agent.name).label(agent.name.capitalized)
                        }
                    }
                    Button { ask.run { ask.askingForAddress = true } } label: { PaneTile.browser.label("Browser…") }
                } label: {
                    // A menu draws a submenu's arrow itself; the browser's panel holds these as plain rows.
                    if ask.afterClosing == nil {
                        Label("Change kind", systemImage: "arrow.triangle.2.circlepath")
                    } else {
                        HStack {
                            Label("Change kind", systemImage: "arrow.triangle.2.circlepath")
                            Spacer()
                            Image(systemName: "chevron.right").foregroundStyle(Racks.Tone.textTertiary.color)
                        }
                    }
                }
            } else {
                Button("Change kind", systemImage: "arrow.triangle.2.circlepath") {}
            }
            // A mirror's pushes are its source's, so only the source offers the switch.
            if !mirrored, model.serverOffer.has("pane_push") {
                let quiet = model.isQuiet(pane)
                Button(quiet ? "Turn Notifications On" : "Turn Notifications Off", systemImage: quiet ? "bell" : "bell.slash") {
                    ask.run { model.setPush(pane, on: quiet) }
                }
            }
        }
        .disabled(!model.isConnected)
        // The phone's own: the pane leaves the pages for the sheet over them, and the Mac shows nothing different.
        Button("Pin", systemImage: "pin") { ask.run { model.pin(pane) } }
        if let openSettings {
            Divider()
            Button("Settings", systemImage: "gearshape", action: openSettings)
        }
        Divider()
        Button("Close", systemImage: "xmark", role: .destructive) {
            ask.run { if endsAnAgent { ask.confirmingClose = true } else { model.closePane(pane) } }
        }
        .disabled(!model.isConnected)
    }

    /// Runs `change`, asking first when the pane runs a shell or an agent.
    private func changeKind(_ change: @escaping () -> Void) {
        ask.run { if endsAnAgent { ask.confirmingKind = change } else { change() } }
    }

    /// A mirror draws its source's kind, but closing or changing it leaves the source running.
    private var mirrored: Bool { model.mirror(pane) != nil }
    private var endsAnAgent: Bool { kind.endsAnAgent && !mirrored }
}

/// The confirmations, sheet and alert a pane's items open.
struct PaneDialogs: ViewModifier {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    @Bindable var ask: PaneAsk

    func body(content: Content) -> some View {
        content
            .confirmationDialog("Close this pane?", isPresented: $ask.confirmingClose) {
                Button("Close Pane", role: .destructive) { model.closePane(pane) }
            } message: {
                Text(endsText)
            }
            .confirmationDialog("Change this pane?", isPresented: Binding(get: { ask.confirmingKind != nil }, set: { if !$0 { ask.confirmingKind = nil } })) {
                Button("Change Kind", role: .destructive) { ask.confirmingKind?(); ask.confirmingKind = nil }
            } message: {
                Text(endsText)
            }
            .sheet(isPresented: $ask.showingInfo) {
                ScrollView { PaneInfoView(fields: model.paneInfo[pane]) }
                    .presentationDetents([.medium, .large])
            }
            .addressAlert(isPresented: $ask.askingForAddress) { url in
                if kind.endsAnAgent && model.mirror(pane) == nil { ask.confirmingKind = { model.openBrowser(pane, url) } } else { model.openBrowser(pane, url) }
            }
    }

    /// What closing or changing this pane ends, as the Mac's close button words it.
    private var endsText: String {
        switch kind {
        case .terminal: "The shell in this pane is killed."
        case .agent: "This agent ends."
        default: ""
        }
    }
}

/// A page's ⋯: what acts on the space the page is in.
struct SpaceMenu: View {
    let model: PhoneModel
    let openOverview: () -> Void
    let openSettings: () -> Void
    @State private var renaming: SpaceRename?
    @State private var closing: SpaceClose?

    var body: some View {
        Menu {
            Section(model.pageSubtitle) {
                Button("Overview", systemImage: "square.grid.2x2", action: openOverview)
                if let space = model.activeSpace {
                    SpaceItems(model: model, space: space,
                               rename: { renaming = SpaceRename(server: model, space: space.id, name: space.name) },
                               confirmClose: { closing = SpaceClose(server: model, space: space.id, question: $0) })
                        .disabled(!model.isConnected)
                }
            }
            Divider()
            Button("Settings", systemImage: "gearshape", action: openSettings)
        } label: {
            HeaderPillIcon(symbol: "ellipsis")
        }
        .accessibilityLabel("Space menu")
        .modifier(SpaceDialogs(renaming: $renaming, closing: $closing))
    }
}

struct SpaceRename {
    let server: PhoneModel
    let space: String
    var name: String
}

struct SpaceClose {
    let server: PhoneModel
    let space: String
    let question: String
}

/// What a space's actions ask: its new name, and a close while agents in it work.
struct SpaceDialogs: ViewModifier {
    @Binding var renaming: SpaceRename?
    @Binding var closing: SpaceClose?

    func body(content: Content) -> some View {
        content
            .alert("Rename space", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
                TextField("Name", text: Binding(get: { renaming?.name ?? "" }, set: { renaming?.name = $0 }))
                    .accessibilityIdentifier("rename field")
                Button("Cancel", role: .cancel) {}
                Button("Rename") { if let renaming { renaming.server.renameSpace(renaming.space, to: renaming.name) } }
            }
            // An alert, not a confirmation dialog: iOS 26 draws a dialog with no anchor as a card with no Cancel.
            .alert(closing?.question ?? "", isPresented: Binding(get: { closing != nil }, set: { if !$0 { closing = nil } })) {
                Button("Close space", role: .destructive) { if let closing { closing.server.closeSpace(closing.space) } }
                Button("Cancel", role: .cancel) {}
            }
    }
}

/// A space's actions. The caller holds what renaming and a close with agents working ask.
struct SpaceItems: View {
    let model: PhoneModel
    let space: SpaceInfo
    let rename: () -> Void
    let confirmClose: (String) -> Void

    var body: some View {
        Button("New Pane", systemImage: "plus.square.on.square") { model.newPane(in: space.id) }
        Button("Rename Space", systemImage: "pencil", action: rename)
        let others = model.sessions.filter { $0.id != model.sessions.session(of: space.id)?.id }
        // A submenu ignores `disabled`, so with no server it gives way to a button that is off.
        if model.isConnected {
            Menu("Move to Session", systemImage: "arrow.left.arrow.right") {
                if others.isEmpty { Text("No other session") }
                ForEach(others) { session in
                    Button(session.name) { model.moveSpace(space.id, toSession: session.id) }
                }
            }
        } else {
            Button("Move to Session", systemImage: "arrow.left.arrow.right") {}
        }
        Divider()
        Button("Close Space", systemImage: "xmark", role: .destructive) {
            if let question = SessionCaption.closeQuestion(space) {
                confirmClose(question)
            } else {
                Log.info("close \(space.id): no agent working, closed at once")
                model.closeSpace(space.id)
            }
        }
    }
}

enum PaneMenuDrive {
    /// Runs one menu item without the confirmation a finger would answer, for the debug launch
    /// variable `WHEEL_MENU`: `wait:<seconds>`, `split-right`, `split-down`, `close`, `view-chat`, `view-terminal`,
    /// `kind-empty`, `kind-terminal`, `kind-agent:<name>`, `kind-web:<artifact name>`,
    /// `kind-browser[:<url>]`, `pin`, `push-on`, `push-off`.
    @MainActor static func drive(_ item: String, model: PhoneModel, pane: String, kind: PaneKind) async {
        Log.info("menu item \(item) on \(pane)")
        let parts = item.split(separator: ":", maxSplits: 1).map(String.init)
        let arg = parts.count > 1 ? parts[1] : nil
        switch parts.first ?? "" {
        case "split-right": model.split(pane, .right)
        case "split-down": model.split(pane, .down)
        case "close": model.closePane(pane)
        case "pin": model.pin(pane)
        case "push-on": model.setPush(pane, on: true)
        case "push-off": model.setPush(pane, on: false)
        case "view-chat": model.switchView(pane, to: .agent)
        case "view-terminal": model.switchView(pane, to: .terminal)
        case "kind-empty": model.setKind(pane, .empty)
        case "kind-terminal": model.setKind(pane, .terminal)
        case "kind-agent": model.startPane(pane, .agent, agent: arg)
        case "kind-browser": model.openBrowser(pane, arg ?? "")
        case "wait": try? await Task.sleep(for: .seconds(Double(arg ?? "") ?? 0))
        case "kind-web":
            model.listPicker(forPane: pane)
            for _ in 0 ..< 20 where model.pickerListing(of: pane).artifacts == nil { try? await Task.sleep(for: .milliseconds(250)) }
            if let info = model.pickerListing(of: pane).artifacts?.first(where: { $0.name == arg }) {
                model.setKind(pane, .web, artifact: info)
            } else {
                Log.info("menu: no artifact named \(arg ?? "-")")
            }
        default: Log.info("menu: unknown item \(item)")
        }
    }
}
