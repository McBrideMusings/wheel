import SwiftUI
import WheelKit
import WheelUI

/// An empty pane's page: one list of the folder's bookmarks and the space's plugin panes and artifacts stacking up from the
/// quick buttons, and the search field on the bottom edge. Nothing under the list moves with it.
struct PanePickerView: View {
    let model: PhoneModel
    let pane: String
    /// This pane is the one on screen, so its field takes the keyboard.
    let shown: Bool
    @State private var picker = PanePicker()
    @State private var askingForAddress = false
    @State private var choosingFolder = false
    @FocusState private var focused: Bool

    private static let side = Racks.Space.listSide
    private static let gap = Racks.Space.gapLarge
    private static let buttonsHeight: CGFloat = 88
    private static let folderHeight: CGFloat = 56
    private static let fieldHeight: CGFloat = 52
    private static let rowHeight: CGFloat = 60
    private static let rowTile: CGFloat = 32
    private static let radius: CGFloat = 14
    private static let end = "picker end"

    /// ↩ drawn as a character, not the emoji iOS picks for it.
    private static func asText(_ s: String) -> String { s.replacingOccurrences(of: "↩", with: "↩\u{FE0E}") }

    private struct Listed: Equatable {
        var agents: [AgentInfo]
        var listing: PhoneModel.PickerListing
        var bookmarks: [BookmarkInfo]
        var bookmarkFailure: String?
    }

    var body: some View {
        let listed = Listed(agents: model.agents, listing: model.pickerListing(of: pane),
                            bookmarks: model.bookmarks[pane] ?? [], bookmarkFailure: model.bookmarkFailures[pane])
        VStack(spacing: Self.gap) {
            list(listing: listed.listing, bookmarkFailure: listed.bookmarkFailure)
            buttons
            folderLine
            field
        }
        .padding(.horizontal, Self.side)
        .padding(.bottom, Self.gap)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(Racks.Tone.bgPane.color)
        .disabled(!model.isConnected)
        .onChange(of: listed, initial: true) { _, new in
            picker.list(agents: new.agents, plugins: new.listing.plugins, artifacts: new.listing.artifacts ?? [], bookmarks: new.bookmarks)
        }
        .onChange(of: shown ? logged : "", initial: true) { _, line in
            if !line.isEmpty { Log.info(line) }
        }
        .task(id: shown) {
            guard shown else { return }
            model.listPicker(forPane: pane)
            focused = true
            #if DEBUG
            await drive()
            #endif
        }
        .addressAlert(isPresented: $askingForAddress) {
            picker.query = ""
            model.openBrowser(pane, $0)
        }
        .sheet(isPresented: $choosingFolder) { FolderSheet(model: model, current: model.dir(ofPane: pane)) { model.setDir(ofPane: pane, to: $0) } }
    }

    /// The folder the pane opens in, its name over its parent; a tap chooses another.
    private var folderLine: some View {
        Button { choosingFolder = true } label: {
            let path = Self.tilde(model.dir(ofPane: pane)) as NSString
            HStack(spacing: Racks.Space.gapLarge) {
                Image(systemName: "folder").foregroundStyle(Racks.Tone.textSecondary.color).frame(width: 24)
                VStack(alignment: .leading, spacing: 2) {
                    Text(path.lastPathComponent).fontWeight(.medium).lineLimit(1)
                    if !path.deletingLastPathComponent.isEmpty {
                        Text(path.deletingLastPathComponent).font(.caption).foregroundStyle(Racks.Tone.textSecondary.color)
                            .lineLimit(1).truncationMode(.middle)
                    }
                }
                Spacer(minLength: Racks.Space.gapSmall)
                Image(systemName: "chevron.up.chevron.down").font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color)
            }
            .foregroundStyle(Racks.Tone.textPrimary.color)
            .padding(.horizontal, Racks.Space.cardPadding)
            .frame(maxWidth: .infinity, minHeight: Self.folderHeight)
            .background(Racks.Tone.surfaceControl.color, in: RoundedRectangle(cornerRadius: Self.radius))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .disabled(!model.serverOffer.has("pane_set_dir"))
        .accessibilityLabel("Folder")
        .accessibilityIdentifier("picker folder")
    }

    private static func tilde(_ path: String) -> String { path.isEmpty ? "~" : path }

    /// The state a check reads from the log.
    private var logged: String {
        "picker \(pane): query=\"\(picker.query)\" rows=\(picker.typing ? picker.hits.count : 1 + picker.bookmarks.count + picker.plugins.count + picker.artifacts.count) " +
            "count=\"\(picker.count)\" plugins=\(picker.plugins.count) artifacts=\(picker.artifacts.count) bookmarks=\(picker.bookmarks.count) " +
            "off=\(picker.buttons.filter { !$0.found }.map(\.id).joined(separator: ",")) first=\(picker.returnOpens?.id ?? "none")"
    }

    // MARK: List

    @ViewBuilder private func list(listing: PhoneModel.PickerListing, bookmarkFailure: String?) -> some View {
        if picker.typing, picker.hits.isEmpty {
            VStack(spacing: 4) {
                Text(picker.noMatch).foregroundStyle(Racks.Tone.textPrimary.color)
                Text(PanePicker.escapeHint).font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color)
            }
            .multilineTextAlignment(.center)
            .padding(.bottom, 24)
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
            .accessibilityElement(children: .combine)
            .accessibilityIdentifier("picker no match")
        } else {
            ScrollViewReader { scroll in
                ScrollView {
                    LazyVStack(spacing: 0) {
                        if picker.typing {
                            rows(Array(picker.hits.reversed()), best: picker.hits.first?.id)
                        } else {
                            // The first group and the first item of each sit nearest the thumb.
                            group("Artifacts", picker.artifacts)
                            group("Plugin panes", picker.plugins)
                            group("Bookmarks", picker.bookmarks)
                            group("Wheel", [.settings])
                            if let bookmarkFailure {
                                failure("bookmarks", bookmarkFailure)
                            }
                            if let error = listing.error {
                                failure("artifacts", error)
                            } else if listing.artifacts == nil {
                                ProgressView().padding()
                            }
                        }
                        Color.clear.frame(height: 0).id(Self.end)
                    }
                    // A lazy stack keeps a row it built for an id, so each query builds its rows again: the
                    // matched letters and the ↩ row follow what is typed.
                    .id(picker.query)
                }
                .defaultScrollAnchor(.bottom)
                .scrollDismissesKeyboard(.immediately)
                .onChange(of: [picker.query, "\(picker.plugins.count) \(picker.artifacts.count) \(picker.bookmarks.count)"]) { _, _ in
                    // Once the new rows are laid out.
                    Task { @MainActor in scroll.scrollTo(Self.end, anchor: .bottom) }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
    }

    @ViewBuilder private func group(_ title: String, _ items: [PickerItem]) -> some View {
        if !items.isEmpty {
            HStack(spacing: 8) {
                Text(title)
                Spacer()
            }
            .font(.subheadline.weight(.semibold))
            .foregroundStyle(Racks.Tone.textSecondary.color)
            .padding(.horizontal, 14)
            .padding(.top, 28)
            .padding(.bottom, 10)
            .accessibilityElement(children: .combine)
            rows(items.reversed().map { PanePicker.Hit(item: $0) }, best: nil)
        }
    }

    /// One card of rows; `best` is the row Return opens.
    @ViewBuilder private func rows(_ hits: [PanePicker.Hit], best: String?) -> some View {
        ForEach(hits) { hit in
            let shape = UnevenRoundedRectangle(
                topLeadingRadius: hit.id == hits.first?.id ? Self.radius : 0,
                bottomLeadingRadius: hit.id == hits.last?.id ? Self.radius : 0,
                bottomTrailingRadius: hit.id == hits.last?.id ? Self.radius : 0,
                topTrailingRadius: hit.id == hits.first?.id ? Self.radius : 0)
            Button { open(hit.item) } label: {
                HStack(spacing: 14) {
                    tile(hit.item).image(size: Self.rowTile).accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(lit(hit.item.name, hit.nameMatch)).lineLimit(1)
                        if hit.item.hasTitle {
                            Text(lit(hit.item.title, hit.titleMatch, base: .textSecondary)).font(.footnote).lineLimit(1)
                        }
                    }
                    Spacer(minLength: 8)
                    // At rest the group header says the kind; a ranked list has no headers.
                    Text(picker.typing ? word(hit.item.kind) : "").font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color)
                    Text(hit.id == best ? Self.asText("↩") : "").font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color)
                        .frame(width: 14)
                }
                .padding(.horizontal, 14)
                .padding(.vertical, 4)
                .frame(minHeight: Self.rowHeight)
                .background(Racks.Tone.surfaceCard.color, in: shape)
                .overlay(alignment: .top) {
                    if hit.id != hits.first?.id {
                        // Starts under the name, past the tile.
                        Racks.Tone.lineHairline.color.frame(height: 1).padding(.leading, 14 + Self.rowTile + 14)
                    }
                }
                .overlay { if hit.id == best { shape.strokeBorder(Racks.Tone.accent.color) } }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityIdentifier("picker row \(hit.id)")
        }
    }

    /// The word a row shows at its right; a bookmark's address under its name already says what it is.
    private func word(_ kind: PickerItem.Kind) -> String {
        switch kind {
        case .settings: "wheel"
        case .bookmark: ""
        default: kind.rawValue
        }
    }

    private func failure(_ what: String, _ message: String) -> some View {
        VStack(spacing: 8) {
            Text("Couldn’t list \(what): \(message)").font(.footnote).foregroundStyle(Racks.Tone.stopped.color)
            Button("Try Again") {
                Log.info("picker \(pane): try again")
                model.listPicker(forPane: pane)
            }
            .accessibilityIdentifier("picker retry")
        }
        .padding()
    }

    private func lit(_ text: String, _ offsets: [Int], base: Racks.Tone = .textPrimary) -> AttributedString {
        let matched = Set(offsets)
        var out = AttributedString()
        for (i, scalar) in text.unicodeScalars.enumerated() {
            var part = AttributedString(String(scalar))
            part.foregroundColor = (matched.contains(i) ? Racks.Tone.accent : base).color
            out += part
        }
        return out
    }

    private func tile(_ item: PickerItem) -> PaneTile {
        switch item.kind {
        case .terminal: .terminal
        case .browser, .bookmark: .browser
        case .agent: .agent(String(item.id.dropFirst("agent:".count)))
        case .plugin: .plugin
        case .artifact: .artifact
        case .settings: .settings
        }
    }

    // MARK: Buttons and field

    private var buttons: some View {
        HStack(spacing: Self.gap) {
            ForEach(picker.buttons) { button in
                Button { open(button.item) } label: {
                    VStack(spacing: 8) {
                        tile(button.item).image(size: 26)
                        Text(button.item.name).font(.caption).lineLimit(1).minimumScaleFactor(0.7)
                    }
                    .foregroundStyle(Racks.Tone.textPrimary.color)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
                    .background(Racks.Tone.surfaceControl.color, in: RoundedRectangle(cornerRadius: Self.radius))
                    .overlay(RoundedRectangle(cornerRadius: Self.radius).strokeBorder(Racks.Tone.lineHairline.color))
                }
                .buttonStyle(.plain)
                .disabled(!button.found)
                .opacity(button.found ? 1 : 0.4)
                .accessibilityIdentifier("picker button \(button.id)")
            }
        }
        .frame(height: Self.buttonsHeight)
        .modifier(PickerRect(pane: pane, part: "buttons", log: shown))
    }

    private var field: some View {
        HStack(spacing: 8) {
            TextField(picker.placeholder, text: Binding(get: { picker.query }, set: { picker.query = $0 }))
                .focused($focused)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .submitLabel(.go)
                .onSubmit {
                    if let item = picker.returnOpens {
                        open(item)
                    } else {
                        // Return with no match does nothing, so the keyboard stays.
                        Task { @MainActor in focused = true }
                    }
                }
                .onKeyPress(.escape) {
                    picker.query = ""
                    return .handled
                }
                .foregroundStyle(Racks.Tone.textPrimary.color)
                .accessibilityIdentifier("picker field")
            Text(Self.asText(picker.count)).font(.footnote).foregroundStyle(Racks.Tone.textSecondary.color)
                .accessibilityIdentifier("picker count")
        }
        .padding(.horizontal, 14)
        .frame(height: Self.fieldHeight)
        .background(Racks.Tone.surfaceControl.color, in: RoundedRectangle(cornerRadius: Self.radius))
        .overlay(RoundedRectangle(cornerRadius: Self.radius)
            .strokeBorder((focused ? Racks.Tone.accent : Racks.Tone.lineDivider).color))
        .modifier(PickerRect(pane: pane, part: "field", log: shown))
    }

    private func open(_ item: PickerItem) {
        Log.info("picker \(pane): open \(item.id)")
        // The browser button only asks for an address; every other row opens now, which ends the search: this view
        // keeps its state through a browser pane that is emptied again.
        if item.kind == .browser {
            askingForAddress = true
        } else {
            picker.query = ""
            model.open(item, in: pane)
        }
    }

    #if DEBUG
    /// `WHEEL_PICKER=<query>` types the query once the listing is in; `WHEEL_PICKER_OPEN=return|<item id>`
    /// then opens as Return or a tap would. For screenshots; `PanePickerUITests` types and taps for real.
    private func drive() async {
        let env = ProcessInfo.processInfo.environment
        if env["WHEEL_NEW_SPACE"] != nil {
            Log.info("picker \(pane): open the folder sheet")
            choosingFolder = true
        }
        guard env["WHEEL_PICKER"] != nil || env["WHEEL_PICKER_OPEN"] != nil else { return }
        for _ in 0 ..< 40 where model.pickerListing(of: pane).artifacts == nil { try? await Task.sleep(for: .milliseconds(250)) }
        try? await Task.sleep(for: .seconds(1))
        if let query = env["WHEEL_PICKER"] { picker.query = query }
        guard let what = env["WHEEL_PICKER_OPEN"] else { return }
        try? await Task.sleep(for: .seconds(1))
        if let item = what == "return" ? picker.returnOpens : picker.items.first(where: { $0.id == what }) {
            open(item)
        } else {
            Log.info("picker \(pane): nothing to open for \(what)")
        }
    }
    #endif
}

/// Logs where the quick buttons and the field sit, which no state of the picker may move.
private struct PickerRect: ViewModifier {
    let pane: String
    let part: String
    let log: Bool

    func body(content: Content) -> some View {
        content.onGeometryChange(for: CGRect.self, of: { $0.frame(in: .global) }) { rect in
            guard log else { return }
            Log.info("picker \(pane) \(part) at \(Int(rect.minX.rounded())),\(Int(rect.minY.rounded())) \(Int(rect.width.rounded()))x\(Int(rect.height.rounded()))")
        }
    }
}

extension View {
    /// The "Open a page" alert a browser pane is made through; `open` gets the typed address.
    func addressAlert(isPresented: Binding<Bool>, open: @escaping (String) -> Void) -> some View {
        modifier(AddressAlert(isPresented: isPresented, open: open))
    }
}

private struct AddressAlert: ViewModifier {
    @Binding var isPresented: Bool
    let open: (String) -> Void
    @State private var address = ""

    func body(content: Content) -> some View {
        content.alert("Open a page", isPresented: $isPresented) {
            TextField("Address", text: $address)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled()
                .keyboardType(.URL)
            Button("Open") {
                let url = address.trimmingCharacters(in: .whitespaces)
                address = ""
                open(url)
            }
            Button("Cancel", role: .cancel) { address = "" }
        }
    }
}
