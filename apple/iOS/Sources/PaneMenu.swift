import SwiftUI
import WheelKit
import WheelUI

/// The ⋯ in a page's header: what the Mac's pane header offers for the page on screen. Each item asks
/// the daemon; the layout it broadcasts back is what changes the screen, and a refusal shows as an alert.
struct PaneMenu<Label: View, Extra: View>: View {
    let model: PhoneModel
    let pane: String
    let kind: PaneKind
    /// Opens Settings: the menu carries it so the header has one ⋯.
    let openSettings: () -> Void
    /// The header's own items, above the pane's.
    @ViewBuilder let extra: () -> Extra
    @ViewBuilder let label: () -> Label
    @State private var confirmingClose = false
    @State private var confirmingKind: (() -> Void)?
    @State private var pickingArtifact = false
    @State private var askingForAddress = false
    @State private var showingInfo = false
    @State private var address = ""

    var body: some View {
        Menu {
            extra()
            // Everything that asks wheeld is off while it is not answering.
            Group {
                Button("Pane info", systemImage: "info.circle") {
                    model.requestPaneInfo(pane)
                    showingInfo = true
                }
                if case .unknown = kind {} else {
                    Button("Split Right", systemImage: "square.split.2x1") { model.split(pane, .right) }
                    Button("Split Down", systemImage: "square.split.1x2") { model.split(pane, .down) }
                }
                if !mirrored, let view = model.otherView(kind) {
                    Button(view == .agent ? "Show as Chat" : "Show in Terminal",
                           systemImage: view == .agent ? "bubble.left.and.text.bubble.right" : "terminal") {
                        model.switchView(pane, to: view)
                    }
                }
                // A submenu ignores `disabled`, so with no server it gives way to a button that is off.
                if model.isConnected {
                    Menu("Change kind", systemImage: "arrow.triangle.2.circlepath") {
                        Button { changeKind { model.setKind(pane, .empty) } } label: { PaneTile(.empty).label("Empty") }
                        Button { changeKind { model.setKind(pane, .terminal) } } label: { PaneTile.terminal.label("Terminal") }
                        ForEach(AgentInfo.pickable(model.agents), id: \.name) { agent in
                            Button {
                                changeKind { model.startPane(pane, .agent, agent: agent.name) }
                            } label: {
                                PaneTile.agent(agent.name).label(agent.name.capitalized)
                            }
                        }
                        Button {
                            model.listArtifacts(for: pane)
                            pickingArtifact = true
                        } label: { PaneTile.artifact.label("Artifact…") }
                        Button { askingForAddress = true } label: { PaneTile.browser.label("Browser…") }
                    }
                } else {
                    Button("Change kind", systemImage: "arrow.triangle.2.circlepath") {}
                }
                // A mirror's pushes are its source's, so only the source offers the switch.
                if !mirrored, model.serverOffer.has("pane_push") {
                    let quiet = model.isQuiet(pane)
                    Button(quiet ? "Turn Notifications On" : "Turn Notifications Off", systemImage: quiet ? "bell" : "bell.slash") {
                        model.setPush(pane, on: quiet)
                    }
                }
            }
            .disabled(!model.isConnected)
            // The phone's own: the pane leaves the pages for the sheet over them, and the Mac shows nothing different.
            Button("Pin", systemImage: "pin") { model.pin(pane) }
            Divider()
            Button("Settings", systemImage: "gearshape", action: openSettings)
            Divider()
            Button("Close", systemImage: "xmark", role: .destructive) {
                if endsAnAgent { confirmingClose = true } else { model.closePane(pane) }
            }
            .disabled(!model.isConnected)
        } label: {
            label()
        }
        .accessibilityLabel("Pane menu")
        .confirmationDialog("Close this pane?", isPresented: $confirmingClose) {
            Button("Close Pane", role: .destructive) { model.closePane(pane) }
        } message: {
            Text(endsText)
        }
        .confirmationDialog("Change this pane?", isPresented: Binding(get: { confirmingKind != nil }, set: { if !$0 { confirmingKind = nil } })) {
            Button("Change Kind", role: .destructive) { confirmingKind?(); confirmingKind = nil }
        } message: {
            Text(endsText)
        }
        .sheet(isPresented: $showingInfo) {
            ScrollView { PaneInfoView(fields: model.paneInfo[pane]) }
                .presentationDetents([.medium, .large])
        }
        .sheet(isPresented: $pickingArtifact) {
            ArtifactPicker(model: model) { info in
                pickingArtifact = false
                changeKind { model.setKind(pane, .web, artifact: info) }
            }
        }
        .alert("Open a page", isPresented: $askingForAddress) {
            TextField("Address", text: $address)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
            Button("Open") {
                let url = address.trimmingCharacters(in: .whitespaces)
                address = ""
                changeKind { model.openBrowser(pane, url) }
            }
            Button("Cancel", role: .cancel) { address = "" }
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

    /// Runs `change`, asking first when the pane runs a shell or an agent.
    private func changeKind(_ change: @escaping () -> Void) {
        if endsAnAgent { confirmingKind = change } else { change() }
    }

    /// A mirror draws its source's kind, but closing or changing it leaves the source running.
    private var mirrored: Bool { model.mirror(pane) != nil }
    private var endsAnAgent: Bool { kind.endsAnAgent && !mirrored }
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
            model.listArtifacts(for: pane)
            for _ in 0 ..< 20 where model.artifacts == nil { try? await Task.sleep(for: .milliseconds(250)) }
            if let info = model.artifacts?.first(where: { $0.name == arg }) {
                model.setKind(pane, .web, artifact: info)
            } else {
                Log.info("menu: no artifact named \(arg ?? "-")")
            }
        default: Log.info("menu: unknown item \(item)")
        }
    }
}

/// The artifacts a pane in this space may show, project first then machine.
struct ArtifactPicker: View {
    let model: PhoneModel
    let pick: (ArtifactInfo) -> Void
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        NavigationStack {
            Group {
                if let list = model.artifacts {
                    if list.isEmpty {
                        ContentUnavailableView("No artifacts for this space", systemImage: "doc.text",
                                               description: Text("\(ArtifactPalette.emptyAsk) \(ArtifactPalette.emptyCommand)"))
                    } else {
                        List(list) { info in
                            Button { pick(info) } label: {
                                VStack(alignment: .leading) {
                                    Text(info.title)
                                    Text("\(info.scope.rawValue) · \(info.name)").font(.caption).foregroundStyle(.secondary)
                                    if let description = info.description {
                                        Text(description).font(.caption).foregroundStyle(.secondary)
                                    }
                                }
                            }
                        }
                    }
                } else {
                    ProgressView()
                }
            }
            .navigationTitle("Artifact")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
    }
}
