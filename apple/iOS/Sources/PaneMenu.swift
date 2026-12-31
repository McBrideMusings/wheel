import SwiftUI
import WheelKit
import WheelUI

/// What a pane's items ask before or after they run, held by whatever shows them.
@MainActor @Observable
final class PaneAsk {
    var confirmingKind: (() -> Void)?
    var askingForAddress = false
    var showingInfo = false
    var choosingFolder = false
    /// The folder picked in the sheet, acted on once the sheet has gone.
    var folder: String?
    /// Set by a popover holding the items: it closes itself first, since nothing can be presented over it.
    var afterClosing: ((@escaping () -> Void) -> Void)?

    /// Runs an item, closing a popover that holds it first.
    func run(_ show: @escaping () -> Void) {
        if let afterClosing { afterClosing(show) } else { show() }
    }
}

/// A page's one ⋯: the pane's items, then its space's.
struct HeaderMenu: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    @State private var ask = PaneAsk()
    @State private var renaming: SpaceRename?

    var body: some View {
        Menu {
            PaneItems(model: model, pane: pane, kind: kind, ask: ask)
            if let space = model.activeSpace {
                Divider()
                SpaceItems(model: model, space: space,
                           rename: { renaming = SpaceRename(server: model, space: space.id, name: space.name) })
                    .disabled(!model.isConnected)
            }
        } label: {
            HeaderPillIcon(symbol: "ellipsis")
        }
        .accessibilityLabel("Pane menu")
        .modifier(PaneDialogs(model: model, pane: pane, kind: kind, ask: ask))
        .modifier(SpaceDialogs(renaming: $renaming))
    }
}

/// The floating button over an agent's chat or terminal that shows the conversation the other way. Nothing where
/// the pane has one view only, or mirrors another pane.
struct ViewSwitchButton: View {
    let model: PhoneModel
    let pane: String

    var body: some View {
        if model.mirror(pane) == nil, let kind = model.kind(ofPane: pane), let view = model.otherView(kind) {
            Button {
                Log.info("view switch \(pane): to \(view)")
                model.switchView(pane, to: view)
            } label: {
                Image(systemName: view == .agent ? "bubble.left.and.text.bubble.right" : "terminal")
                    .font(.system(size: Racks.Chat.moreIcon, weight: .semibold))
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .frame(width: Racks.Chat.headerControl, height: Racks.Chat.headerControl)
                    .floating(Circle())
                    .contentShape(Circle())
            }
            .buttonStyle(.plain)
            .disabled(!model.isConnected)
            .opacity(model.isConnected ? 1 : 0.4)
            .accessibilityLabel(view == .agent ? "Show as Chat" : "Show in Terminal")
            .accessibilityIdentifier("view switch")
            .environment(\.colorScheme, .dark)
            .padding(Racks.Space.gap)
        }
    }
}

/// The items every pane has. Each asks the daemon; the layout it broadcasts back is what changes the screen, and a refusal shows as an alert.
struct PaneItems: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    let ask: PaneAsk

    var body: some View {
        // Everything that asks wheeld is off while it is not answering.
        Group {
            // A mirror's folder is its source's, and wheeld refuses a settings pane's.
            if !mirrored, ["empty", "terminal", "web", "browser", "agent", "plugin", "files"].contains(kind.name) {
                Button { ask.run { ask.choosingFolder = true } } label: {
                    Label("Folder", systemImage: "folder")
                    let dir = model.dir(ofPane: pane)
                    if !dir.isEmpty { Text(CommandPalette.lastComponent(of: dir)).foregroundStyle(.secondary) }
                }
                .disabled(!model.serverOffer.has(kind == .empty ? "pane_set_dir" : "pane_change_dir"))
            }
            Button("Pane info", systemImage: "info.circle") {
                ask.run {
                    model.requestPaneInfo(pane)
                    ask.showingInfo = true
                }
            }
            if kind.offersReload {
                Button("Reload", systemImage: "arrow.clockwise") { ask.run { model.askReloadPane(pane) } }
                    .disabled(!model.serverOffer.has("pane_reload"))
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
        }
        .disabled(!model.isConnected)
        Button("Close Pane", systemImage: "xmark", role: .destructive) {
            ask.run { model.askClosePane(pane) }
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
            .confirmationDialog("Change this pane?", isPresented: Binding(get: { ask.confirmingKind != nil }, set: { if !$0 { ask.confirmingKind = nil } })) {
                Button("Change Kind", role: .destructive) { ask.confirmingKind?(); ask.confirmingKind = nil }
            } message: {
                Text(endsText)
            }
            .sheet(isPresented: $ask.choosingFolder, onDismiss: {
                if let folder = ask.folder { model.askChangeDir(pane, to: folder) }
                ask.folder = nil
            }) {
                FolderSheet(model: model, current: model.dir(ofPane: pane)) { ask.folder = $0 }
            }
            .paneInfoSheet(isPresented: $ask.showingInfo, model: model, pane: pane)
            .addressAlert(isPresented: $ask.askingForAddress) { url in
                if kind.endsAnAgent && model.mirror(pane) == nil { ask.confirmingKind = { model.openBrowser(pane, url) } } else { model.openBrowser(pane, url) }
            }
    }

    /// What changing this pane ends.
    private var endsText: String {
        if model.holdsEdits(pane) { return "Unsaved edits are lost." }
        return switch kind {
        case .terminal: "The shell in this pane is killed."
        case .agent: "This agent ends."
        default: ""
        }
    }
}

extension View {
    /// The pane's info, opened from its ⋯ and from the name in its page header.
    func paneInfoSheet(isPresented: Binding<Bool>, model: PhoneModel, pane: String) -> some View {
        sheet(isPresented: isPresented) {
            ScrollView {
                PaneInfoView(title: model.headerTitle(pane), kind: model.kind(ofPane: pane), fields: model.paneInfo[pane])
            }
            // Opens at half height; a swipe up takes the rest.
            .presentationDetents([.medium, .large])
            // Solid at half height too: the glass there dims the grey text.
            .presentationBackground(Color(uiColor: .systemBackground))
        }
    }
}

struct SpaceRename {
    let server: PhoneModel
    let space: String
    var name: String
}

/// What renaming a space asks.
struct SpaceDialogs: ViewModifier {
    @Binding var renaming: SpaceRename?

    func body(content: Content) -> some View {
        content
            .alert("Rename space", isPresented: Binding(get: { renaming != nil }, set: { if !$0 { renaming = nil } })) {
                TextField("Name", text: Binding(get: { renaming?.name ?? "" }, set: { renaming?.name = $0 }))
                    .accessibilityIdentifier("rename field")
                Button("Cancel", role: .cancel) {}
                Button("Rename") { if let renaming { renaming.server.renameSpace(renaming.space, to: renaming.name) } }
            }
    }
}

/// A space's actions. The caller holds what renaming asks; `run` closes a popover holding them first.
struct SpaceItems: View {
    let model: PhoneModel
    let space: SpaceInfo
    let rename: () -> Void
    var run: (@escaping () -> Void) -> Void = { $0() }
    /// A menu of the space alone sets Close Space apart; the pane menu's one line is between pane and space.
    var separatesClose = false
    /// The panes overview has a + of its own.
    var offersNewPane = true

    var body: some View {
        if offersNewPane {
            Button("New Pane", systemImage: "plus.square.on.square") { run { model.newPane(in: space.id) } }
        }
        Button("Rename Space", systemImage: "pencil") { run(rename) }
        let others = model.sessions.filter { $0.id != model.sessions.session(of: space.id)?.id }
        // A submenu ignores `disabled`, so with no server it gives way to a button that is off.
        if model.isConnected {
            Menu("Move to Session", systemImage: "arrow.left.arrow.right") {
                if others.isEmpty { Text("No other session") }
                ForEach(others) { session in
                    Button(session.name) { run { model.moveSpace(space.id, toSession: session.id) } }
                }
            }
        } else {
            Button("Move to Session", systemImage: "arrow.left.arrow.right") {}
        }
        if separatesClose { Divider() }
        Button("Close Space", systemImage: "xmark", role: .destructive) {
            run { model.askCloseSpace(space) }
        }
    }
}

enum PaneMenuDrive {
    /// Runs one menu item without the confirmation a finger would answer, for the debug launch
    /// variable `WHEEL_MENU`: `wait:<seconds>`, `split-right`, `close`, `reload`, `view-chat`, `view-terminal`,
    /// `kind-empty`, `kind-terminal`, `kind-agent:<name>`, `kind-web:<artifact name>`,
    /// `kind-browser[:<url>]`.
    @MainActor static func drive(_ item: String, model: PhoneModel, pane: String, kind: PaneKind) async {
        Log.info("menu item \(item) on \(pane)")
        let parts = item.split(separator: ":", maxSplits: 1).map(String.init)
        let arg = parts.count > 1 ? parts[1] : nil
        switch parts.first ?? "" {
        case "split-right": model.split(pane, .right)
        case "close": model.closePane(pane)
        // Asks first, as the menu does, for a terminal running a command.
        case "reload": model.askReloadPane(pane)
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
