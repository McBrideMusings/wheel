import AVKit
import SwiftUI
import WheelKit

// The 18 basic components, drawn as SwiftUI draws them. Each view draws one `ViewNode` and observes only that
// node. A control that holds a value shows the node's `value` and writes through `ViewTree.change`; one that raises an action
// names the key path of the table the script put there (`ViewTree.raise`).

/// Builds the view for a node: a basic component, one of Wheel's own, or a SwiftUI control (PaneSystemControls).
struct PaneNodeView: View {
    let node: ViewNode
    let tree: ViewTree
    var body: some View {
        ViewPerf.bodies += 1
        return modified.paneHover(node)
    }

    /// A borderless Button applies its modifiers inside its label itself (`PaneButton.holdsModifiers`).
    @ViewBuilder
    private var modified: some View {
        if PaneButton.holdsModifiers(node) { view } else { view.paneModified(node, tree: tree) }
    }

    @ViewBuilder
    private var view: some View {
        switch node.component {
        case "Text": PaneText(node: node)
        case "Image": PaneImage(node: node)
        case "Icon": PaneIcon(node: node)
        case "Video": PaneVideo(node: node, tree: tree)
        case "AudioPlayer": PaneUnsupportedView(name: "AudioPlayer")
        case "Row": PaneStack(node: node, tree: tree, horizontal: true)
        case "Column": PaneStack(node: node, tree: tree, horizontal: false)
        case "List": PaneList(node: node, tree: tree)
        case "Card": GroupBox { if let c = node.parts.first { PaneNodeView(node: c, tree: tree) } }
        case "Tabs": PaneTabs(node: node, tree: tree)
        case "Spacer": Spacer(minLength: 0)
        case "Divider": if node.props["axis"]?.stringValue == "vertical" { Divider().frame(height: 18) } else { Divider() }
        case "Modal": PaneModal(node: node, tree: tree)
        case "Button": PaneButton(node: node, tree: tree)
        case "CheckBox": PaneCheckBox(node: node, tree: tree)
        case "TextField": PaneTextField(node: node, tree: tree)
        case "DateTimeInput": PaneDateTimeInput(node: node, tree: tree)
        case "ChoicePicker": PaneChoicePicker(node: node, tree: tree)
        case "Slider": PaneSlider(node: node, tree: tree)
        default: PaneCatalog().build(typeName: node.component, node: node, tree: tree)
        }
    }
}

/// Counts the component bodies SwiftUI evaluated, one per node drawn, for a check that compares two renders.
@MainActor
public enum ViewPerf {
    public static var bodies = 0
    /// Table cell bodies, counted apart: one per cell of a row drawn.
    public static var cells = 0
}

/// The page: the root component resolved, scrolled by the pane that holds it.
struct PaneTreeView: View {
    let tree: ViewTree
    var body: some View {
        // A page with no `font` modifier reads in SwiftUI's own body font.
        // Every text on a page can be selected and copied; `textSelection = false` turns it off.
        if let root = tree.root { PaneNodeView(node: root, tree: tree).textSelection(.enabled) }
    }
}

// MARK: Text — `text`, `markdown`. It sets no font, so a page's `font` modifiers decide its size and weight.
struct PaneText: View {
    let node: ViewNode
    var body: some View {
        // `markdown: true` reads the text as inline Markdown (bold, italic, code, links), as SwiftUI's own Text does.
        let raw = node.props["text"]?.text ?? ""
        if node.props["markdown"]?.boolValue == true {
            Text((try? AttributedString(markdown: raw, options: .init(interpretedSyntax: .inlineOnlyPreservingWhitespace))) ?? AttributedString(raw))
        } else {
            Text(raw)
        }
    }
}

// MARK: Image — `url`. SwiftUI's Image: its own pixel size, or with a `resizable` modifier the size it is offered, which the
// page's `aspectRatio`, `scaledToFit`, `scaledToFill`, `frame` and `clipShape` shape. A web address loads from the web;
// a file (`file://` or a path) is read through wheeld, so a phone draws a file that lives on the Mac.
struct PaneImage: View {
    let node: ViewNode
    @Environment(\.chatLinks) private var links
    @State private var loaded: Loaded?

    /// One source as read: its bytes and how many frames they hold, or why there is no picture.
    struct Loaded {
        let source: String
        var data: Data?
        var image: PlatformImage?
        var frames = 0
        var failure: String?
    }

    var body: some View {
        let raw = node.props["url"]?.stringValue ?? ""
        // `resizable` is Image's own method, so the Image applies it; the mapper passes the entry by.
        let resizable = (node.props["modifiers"]?.arrayValue ?? []).contains { $0.dictionaryValue?["resizable"]?.boolValue == true }
        Group {
            if let l = loaded, l.source == raw, let image = l.image, let data = l.data {
                #if canImport(UIKit)
                if l.frames > 1 {
                    // A UIImageView that stretches to its frame, its first frame's size its ideal; unresized, its pixels'.
                    if resizable {
                        AnimatedImage(source: raw, data: data).frame(idealWidth: image.size.width, idealHeight: image.size.height)
                    } else {
                        AnimatedImage(source: raw, data: data).frame(width: image.size.width, height: image.size.height)
                    }
                } else if resizable {
                    Image(platform: image).resizable()
                } else {
                    Image(platform: image)
                }
                #else
                if resizable { Image(platform: image).resizable() } else { Image(platform: image) }
                #endif
            } else if let l = loaded, l.source == raw, let failure = l.failure {
                Text(failure).font(.caption).foregroundStyle(.secondary)
            } else {
                ProgressView().controlSize(.small)
            }
        }
        .task(id: raw) { loaded = await Self.load(raw, links: links) }
    }

    /// A web image from its server; any other address is a file on wheeld's machine, whose bytes wheeld sends.
    @MainActor static func load(_ raw: String, links: ChatLinkResolver?) async -> Loaded {
        let url = URL(string: raw)
        var data: Data?
        var failure: String?
        if let url, url.scheme == "http" || url.scheme == "https" {
            do { data = try await URLSession.shared.data(from: url).0 } catch { failure = error.localizedDescription }
        } else {
            let path = url?.scheme == "file" ? url!.path : raw
            // `file://<server>/<path>` is a file on another server the app is connected to.
            let server = url?.scheme == "file" ? url?.host(percentEncoded: false).flatMap { $0.isEmpty ? nil : $0 } : nil
            let links = server.map { ChatLinkResolver.ofServer($0) } ?? links
            if server != nil, links == nil { failure = "Not connected to the server that holds \(path)" }
            if let links {
                let got = await links.fetchImage(path: path, agent: "")
                data = got.data
                failure = got.error
            }
            failure = data == nil ? (failure ?? "No image at \(path)") : nil
        }
        let image = data.flatMap(PlatformImage.init(data:))
        if data != nil, image == nil { failure = "Cannot read the image at \(raw)" }
        return Loaded(source: raw, data: data, image: image, frames: data.map(imageFrameCount) ?? 0, failure: image == nil ? failure : nil)
    }
}

// MARK: Icon — `name`, an SF Symbol or one of the material names
struct PaneIcon: View {
    let node: ViewNode
    private static let material = ["check": "checkmark", "close": "xmark", "add": "plus", "delete": "trash", "edit": "pencil", "home": "house",
                                   "search": "magnifyingglass", "settings": "gearshape", "star": "star", "info": "info.circle", "warning": "exclamationmark.triangle",
                                   "play": "play.fill", "pause": "pause.fill", "refresh": "arrow.clockwise", "send": "paperplane", "share": "square.and.arrow.up"]
    var body: some View {
        let name = node.props["name"]?.stringValue ?? ""
        let symbol = Self.material[name] ?? name
        if Self.exists(symbol) { Image(systemName: symbol) } else { PaneWarningMark(name: name) }
    }

    private static func exists(_ symbol: String) -> Bool {
        #if os(macOS)
        NSImage(systemSymbolName: symbol, accessibilityDescription: nil) != nil
        #else
        UIImage(systemName: symbol) != nil
        #endif
    }
}

// MARK: Video — `url`, `controls` (default true: the player's own over the picture), `playing` (applied when it differs from
// what the player last did), `seek` (applied when it changes), `volume` and `muted` (as a VideoStream's), `playbackAction` (raised with `time`, `duration`, `playing`)
struct PaneVideo: View {
    let node: ViewNode
    let tree: ViewTree
    @Environment(\.chatLinks) private var links
    @State private var playback: VideoPlayback?
    @State private var loader: VideoLoader?
    var body: some View {
        let player = playback?.player
        Group {
            if node.props["controls"]?.boolValue ?? true {
                VideoPlayer(player: player)
            } else {
                VideoPicture(player: player)
            }
        }
        .frame(height: node.props["height"]?.numberValue.map { CGFloat($0) })
        .task(id: node.props["url"]?.stringValue) { load() }
        .onChange(of: node.props["playing"]?.boolValue) { _, on in playback?.play(on) }
        .onChange(of: node.props["seek"]?.numberValue) { _, s in playback?.seek(s) }
        .onChange(of: gain) { _, g in playback?.player.volume = g }
    }

    private var gain: Float { PaneVideoStreamView.gain(volume: node.props["volume"]?.numberValue, muted: node.props["muted"]?.boolValue) }

    /// A web video from its server; a `file://` one is on wheeld's machine, read over HTTP in ranges.
    private func load() {
        playback = nil
        loader = nil
        guard let url = node.props["url"]?.stringValue.flatMap(URL.init(string:)) else { return }
        let player: AVPlayer
        if url.scheme == "file" {
            guard let files = links?.daemonFiles() else { return }
            let loader = VideoLoader(files: files, path: url.path)
            self.loader = loader
            player = AVPlayer(playerItem: loader.item())
        } else {
            player = AVPlayer(url: url)
        }
        player.volume = gain
        let playback = VideoPlayback(player: player)
        let (node, tree) = (node, tree)
        playback.report = { facts in
            let action = node.action("playbackAction")
            if !action.isEmpty { tree.raise(node, action, facts) }
        }
        playback.seek(node.props["seek"]?.numberValue)
        playback.play(node.props["playing"]?.boolValue)
        self.playback = playback
    }
}

// MARK: Row and Column — `spacing` (VStack and HStack's own), `justify` (start, center, end, spaceBetween, spaceEvenly, spaceAround), `align` (start, center, end, stretch)
struct PaneStack: View {
    let node: ViewNode
    let tree: ViewTree
    let horizontal: Bool

    var body: some View {
        let justify = node.props["justify"]?.stringValue ?? "start"
        let kids = Array(node.parts.enumerated())
        let spacing = node.props["spacing"]?.numberValue.map { CGFloat($0) } ?? 8
        Group {
            if horizontal {
                HStack(alignment: vertical(node.props["align"]?.stringValue), spacing: spacing) { content(kids, justify) }
            } else {
                VStack(alignment: horizontalAlign(node.props["align"]?.stringValue), spacing: spacing) { content(kids, justify) }
            }
        }
    }

    @ViewBuilder
    private func content(_ kids: [(offset: Int, element: ViewNode)], _ justify: String) -> some View {
        if justify == "end" || justify == "center" || justify == "spaceEvenly" || justify == "spaceAround" { Spacer(minLength: 0) }
        ForEach(kids, id: \.element.id) { i, k in
            if i > 0 && justify == "spaceBetween" || i > 0 && justify == "spaceEvenly" || i > 0 && justify == "spaceAround" { Spacer(minLength: 0) }
            PaneNodeView(node: k, tree: tree)
        }
        // The spacer that keeps a start-aligned stack at the top gives way to a Table, which takes the height left over.
        // A column gets none: in a card or a box a spacer made the stack take height and stretched it.
        if horizontal && (justify == "start" || justify == "center" || justify == "spaceEvenly" || justify == "spaceAround") { Spacer(minLength: 0).layoutPriority(-1) }
    }

    private func vertical(_ a: String?) -> VerticalAlignment { a == "start" ? .top : a == "end" ? .bottom : .center }
    private func horizontalAlign(_ a: String?) -> HorizontalAlignment { a == "center" ? .center : a == "end" ? .trailing : .leading }
}

// MARK: List — `direction` (vertical, horizontal); a vertical one takes LazyVStack's `pinnedViews` (["sectionHeaders",
// "sectionFooters"]: a Section child's header stays at the top while its rows scroll) and ScrollViewReader's `scrollTo` (a child's
// `key`, or its place counted from 1: the list scrolls it to the top whenever the value changes)
struct PaneList: View {
    let node: ViewNode
    let tree: ViewTree
    var body: some View {
        let horizontal = node.props["direction"]?.stringValue == "horizontal"
        let spacing = node.props["spacing"]?.numberValue.map { CGFloat($0) } ?? 8
        let names = (node.props["pinnedViews"]?.arrayValue ?? []).compactMap(\.stringValue)
        let pinned: PinnedScrollableViews = [names.contains("sectionHeaders") ? .sectionHeaders : [], names.contains("sectionFooters") ? .sectionFooters : []]
        let target: String? = switch node.props["scrollTo"] {
        case let .string(key)?: ViewTree.childID(node.id, key: key)
        case let .number(n)?: node.parts.indices.contains(Int(n) - 1) ? node.parts[Int(n) - 1].id : nil
        default: nil
        }
        ScrollViewReader { proxy in
            ScrollView(horizontal ? .horizontal : .vertical) {
                if horizontal {
                    HStack(spacing: spacing) { items }
                } else {
                    LazyVStack(alignment: .leading, spacing: spacing, pinnedViews: pinned) { items }
                }
            }
            .onChange(of: target, initial: true) { _, id in if let id { proxy.scrollTo(id, anchor: .top) } }
        }
        .fixedSize(horizontal: false, vertical: horizontal)
    }
    private var items: some View {
        ForEach(node.parts) { k in PaneNodeView(node: k, tree: tree).id(k.id) }
    }
}

// MARK: Tabs — `tabs` [{title, child}]
struct PaneTabs: View {
    let node: ViewNode
    let tree: ViewTree
    @State private var held = 0

    private var tabs: [[String: JSONValue]] { (node.props["tabs"]?.arrayValue ?? []).map { $0.dictionaryValue ?? [:] } }
    private func key(_ i: Int) -> String { tabs[i]["key"]?.stringValue ?? tabs[i]["title"]?.stringValue ?? "\(i)" }
    /// The tab's content: its own `child`, else the node at the same place among the parts.
    private func content(_ i: Int) -> ViewNode? { node.embedded["tabs.\(i).child"] ?? (i < node.parts.count ? node.parts[i] : nil) }

    var body: some View {
        let chosen = Binding<Int>(
            get: {
                guard let sel = node.props["selection"]?.stringValue else { return held }
                return tabs.indices.first { key($0) == sel } ?? 0
            },
            set: { i in
                held = i
                guard tabs.indices.contains(i) else { return }
                tree.raise(node, "on_change", ["value": .string(key(i))])
            })
        TabView(selection: chosen) {
            ForEach(tabs.indices, id: \.self) { i in
                Group { if let c = content(i) { PaneNodeView(node: c, tree: tree) } }
                    .tabItem {
                        if let image = tabs[i]["systemImage"]?.stringValue { Label(tabs[i]["title"]?.stringValue ?? "", systemImage: image) }
                        else { Text(tabs[i]["title"]?.stringValue ?? "") }
                    }
                    .tag(i)
            }
        }
    }
}

// MARK: Modal — `trigger` opens a sheet holding `content`. With `presented` the server opens it: it dims and covers its own pane
// (PanePresentedModals, drawn by the pane over the page), `dismissAction` is raised when it closes, and `actions` (component ids) sit in the footer beside Close.
struct PaneModal: View {
    let node: ViewNode
    let tree: ViewTree
    @State private var open = false
    var body: some View {
        if node.props["presented"] == nil, node.parts.count >= 2 {
            PaneNodeView(node: node.parts[0], tree: tree)
                .simultaneousGesture(TapGesture().onEnded { open = true })
                .sheet(isPresented: $open) {
                    // The system's sheet: a title bar with Done, a grabber and medium and large heights on a phone.
                    NavigationStack {
                        PaneNodeView(node: node.parts[1], tree: tree)
                            .navigationTitle(node.props["title"]?.text ?? "")
                            #if os(iOS)
                            .navigationBarTitleDisplayMode(.inline)
                            #endif
                            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { open = false } } }
                    }
                    #if os(iOS)
                    .presentationDetents([.medium, .large])
                    #endif
                }
        }
    }
}

/// The presented Modals of a surface, drawn over the pane that shows it: a dimmed scrim and a card that takes the pane's width inside a margin, so only that pane is covered.
struct PanePresentedModals: View {
    let tree: ViewTree
    var body: some View {
        ForEach(tree.modals) { node in card(node) }
    }

    private func card(_ node: ViewNode) -> some View {
        let dismiss: String? = node.action("dismissAction").isEmpty ? nil : "dismissAction"
        let close = { if let dismiss { tree.raise(node, dismiss) } }
        return ZStack {
            Color.black.opacity(0.4).onTapGesture(perform: close)
            VStack(spacing: 0) {
                ScrollView {
                    VStack(alignment: .leading, spacing: 8) {
                        ForEach(node.parts) { k in PaneNodeView(node: k, tree: tree) }
                    }
                    .font(.system(size: 13))
                    .frame(maxWidth: .infinity, alignment: .leading)
                    .padding(.trailing, dismiss != nil ? 22 : 0)
                }
                // `actions` names components of the surface (buttons, a status line) drawn in the footer, left of Close.
                // One that names no component is left out; a long row scrolls sideways so Close stays in view.
                let actions = (node.props["actions"]?.arrayValue ?? []).indices.compactMap { node.embedded["actions.\($0)"] }
                if !actions.isEmpty {
                    Divider()
                    HStack(spacing: 8) {
                        ScrollView(.horizontal, showsIndicators: false) {
                            HStack(spacing: 8) {
                                ForEach(actions) { action in PaneNodeView(node: action, tree: tree) }
                            }
                            .font(.system(size: 13))
                            .frame(maxWidth: .infinity, alignment: .trailing)
                        }
                        .defaultScrollAnchor(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                    }
                    .padding(10)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(paneColor("controlBackground") ?? Color.gray.opacity(0.2), in: RoundedRectangle(cornerRadius: 12))
            .overlay(RoundedRectangle(cornerRadius: 12).strokeBorder(.separator))
            .overlay(alignment: .topTrailing) {
                // Close is an icon in the corner, apart from the footer's buttons; a click on the dimmed pane and Esc close too.
                if dismiss != nil {
                    Button(action: close) { Image(systemName: "xmark").font(.system(size: 12, weight: .semibold)).padding(8).contentShape(Rectangle()) }
                        .buttonStyle(.borderless).keyboardShortcut(.cancelAction).help("Close")
                        .accessibilityLabel("Close").padding(6)
                }
            }
            .shadow(radius: 18)
            .padding(24)
        }
        .accessibilityIdentifier("pane.modal")
    }
}

// MARK: Button — `child`, `variant` (default, primary, borderless), `action` {event: {name, context}} calls the page's tool;
// `action` {copy: {text}} puts the text on the pasteboard in the client and calls no tool, and {copy: {image}} the picture at that url (a button holding both copies
// only). After a copy a tick is drawn over the label for 1.5 s; the label keeps its width, so nothing beside it moves.
struct PaneButton: View {
    let node: ViewNode
    let tree: ViewTree
    @Environment(\.chatLinks) private var links
    /// How many copies this button made; each one restarts the tick.
    @State private var copies = 0
    @State private var copied = false
    var body: some View {
        // Show in Finder is the Mac's: the iPhone draws no button for it.
        if node.props["action"]?.dictionaryValue?["reveal"] == nil { pressable }
    }

    @ViewBuilder private var pressable: some View {
        let button = Button {
            if tree.activate(node, links: links) { copies += 1 }
        } label: {
            if PaneButton.holdsModifiers(node) {
                label.paneModified(node, tree: tree).contentShape(Rectangle())
            } else {
                label
            }
        }
        .task(id: copies) {
            guard copies > 0 else { return }
            copied = true
            try? await Task.sleep(nanoseconds: 1_500_000_000)
            if !Task.isCancelled { copied = false }
        }
        switch node.props["variant"]?.stringValue {
        case "primary": button.buttonStyle(.borderedProminent)
        case "borderless": button.buttonStyle(.borderless)
            // `disabled` inside the label leaves the Button itself pressable.
            .disabled((node.props["modifiers"]?.arrayValue ?? []).contains { $0.dictionaryValue?["disabled"]?.boolValue == true })
        default: button
        }
    }

    @ViewBuilder private var label: some View {
        if let c = node.parts.first {
            PaneNodeView(node: c, tree: tree)
                .opacity(copied ? 0 : 1)
                .overlay { if copied { Image(systemName: "checkmark").accessibilityLabel("Copied") } }
        }
    }

    /// A borderless Button takes a tap only on its label, so its frame and padding go inside the label,
    /// under a rectangular hit shape: it takes a tap anywhere its hover fill lights.
    static func holdsModifiers(_ node: ViewNode) -> Bool {
        node.component == "Button" && node.props["variant"]?.stringValue == "borderless"
    }
}

// MARK: CheckBox — `label`, `value`
private struct PaneInFormKey: EnvironmentKey { static let defaultValue = false }
extension EnvironmentValues {
    /// Whether a component is a row of a Form, where a choice draws as its own rows.
    var paneInForm: Bool {
        get { self[PaneInFormKey.self] }
        set { self[PaneInFormKey.self] = newValue }
    }
}

private struct PaneInMenuKey: EnvironmentKey { static let defaultValue = false }
extension EnvironmentValues {
    /// Whether a component is an item of a Menu, where a Toggle draws as a tick row.
    var paneInMenu: Bool {
        get { self[PaneInMenuKey.self] }
        set { self[PaneInMenuKey.self] = newValue }
    }
}

struct PaneCheckBox: View {
    let node: ViewNode
    let tree: ViewTree
    @Environment(\.paneInMenu) private var inMenu
    var body: some View {
        let binding = Binding<Bool>(get: { node.value?.boolValue ?? false }, set: { tree.change(node, .bool($0)) })
        let toggle = Toggle(node.props["label"]?.text ?? "", isOn: binding)
        #if os(macOS)
        if inMenu { toggle } else { toggle.toggleStyle(.checkbox) }
        #else
        toggle
        #endif
    }
}

// MARK: TextField — `label`, `value`, `variant` (shortText, longText, number, obscured)
struct PaneTextField: View {
    let node: ViewNode
    let tree: ViewTree
    var body: some View {
        let label = node.props["label"]?.text ?? ""
        let binding = Binding<String>(get: { node.value?.text ?? "" }, set: { tree.change(node, .string($0)) })
        switch node.props["variant"]?.stringValue {
        case "longText": TextEditor(text: binding).overlay(alignment: .topLeading) { if binding.wrappedValue.isEmpty { Text(label).foregroundStyle(.tertiary).padding(6) } }
        case "obscured": SecureField(label, text: binding)
        default: TextField(label, text: binding).autocorrectionDisabled()
        }
    }
}

// MARK: DateTimeInput — `label`, `value` (ISO 8601), `enableDate`, `enableTime`
struct PaneDateTimeInput: View {
    let node: ViewNode
    let tree: ViewTree
    private static let formats = ["yyyy-MM-dd'T'HH:mm:ss", "yyyy-MM-dd", "'T'HH:mm:ss", "HH:mm:ss"]
    var body: some View {
        let date = node.props["enableDate"]?.boolValue ?? true, time = node.props["enableTime"]?.boolValue ?? false
        let components: DatePickerComponents = date && time ? [.date, .hourAndMinute] : time ? [.hourAndMinute] : [.date]
        let binding = Binding<Date>(
            get: { Self.parse(node.value?.stringValue) },
            set: { tree.change(node, .string(Self.format($0, date: date, time: time))) })
        DatePicker(node.props["label"]?.text ?? "", selection: binding, displayedComponents: components)
    }
    private static func parse(_ s: String?) -> Date {
        guard let s else { return Date() }
        for f in formats { let d = DateFormatter(); d.dateFormat = f; d.locale = Locale(identifier: "en_US_POSIX"); if let v = d.date(from: s) { return v } }
        return Date()
    }
    private static func format(_ d: Date, date: Bool, time: Bool) -> String {
        let f = DateFormatter(); f.locale = Locale(identifier: "en_US_POSIX")
        f.dateFormat = date && time ? "yyyy-MM-dd'T'HH:mm:ss" : time ? "'T'HH:mm:ss" : "yyyy-MM-dd"
        return f.string(from: d)
    }
}

// MARK: ChoicePicker — `label`, `options` [{label, value}], `value` [selected], `variant` (mutuallyExclusive, multipleSelection), `displayStyle` (checkbox, chips, menu), `filterable`
struct PaneChoicePicker: View {
    let node: ViewNode
    let tree: ViewTree
    @State private var filter = ""
    @Environment(\.paneInForm) private var inForm
    var body: some View {
        let all = (node.props["options"]?.arrayValue ?? []).compactMap { $0.dictionaryValue }.map { (label: $0["label"]?.text ?? "", value: $0["value"]?.text ?? "") }
        let options = filter.isEmpty ? all : all.filter { $0.label.localizedCaseInsensitiveContains(filter) }
        let selected = (node.value?.arrayValue ?? []).map(\.text)
        let multiple = node.props["variant"]?.stringValue == "multipleSelection"
        let single = Binding<String>(get: { selected.first ?? "" }, set: { tree.change(node, .array([.string($0)])) })
        let title = node.props["label"]?.text ?? ""
        if inForm {
            // In a Form each option is its own row: a tick for one of several, and a labelled menu row for a single choice.
            if multiple {
                ForEach(options, id: \.value) { o in
                    let on = selected.contains(o.value)
                    Button {
                        var next = selected.filter { $0 != o.value }
                        if !on { next.append(o.value) }
                        tree.change(node, .array(next.map { .string($0) }))
                    } label: {
                        HStack { Text(o.label); Spacer(); if on { Image(systemName: "checkmark").foregroundStyle(.tint).fontWeight(.semibold) } }
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            } else {
                Picker(title, selection: single) { ForEach(options, id: \.value) { Text($0.label).tag($0.value) } }.pickerStyle(.menu)
            }
        } else {
        VStack(alignment: .leading, spacing: 6) {
            if node.props["filterable"]?.boolValue == true { TextField("Filter", text: $filter) }
            if multiple {
                if node.props["displayStyle"]?.stringValue == "chips" {
                    HStack { ForEach(options, id: \.value) { o in toggle(o, selected, chip: true) } }
                } else {
                    VStack(alignment: .leading) { ForEach(options, id: \.value) { o in toggle(o, selected, chip: false) } }
                }
            } else if node.props["displayStyle"]?.stringValue == "chips" {
                // A segmented control, at every width: a page that wants a menu when it does not fit sends a `ViewThatFits` of both.
                Picker(title, selection: single) { ForEach(options, id: \.value) { Text($0.label).tag($0.value) } }.pickerStyle(.segmented).labelsHidden()
            } else {
                // Any other style draws the menu. Its width is the page's: a `frame` or `fixedSize` modifier.
                Picker(title, selection: single) { ForEach(options, id: \.value) { Text($0.label).tag($0.value) } }.pickerStyle(.menu).labelsHidden()
            }
        }
        }
    }

    @ViewBuilder
    private func toggle(_ o: (label: String, value: String), _ selected: [String], chip: Bool) -> some View {
        let on = selected.contains(o.value)
        let binding = Binding<Bool>(get: { on }, set: { new in
            var next = selected.filter { $0 != o.value }
            if new { next.append(o.value) }
            tree.change(node, .array(next.map { .string($0) }))
        })
        if chip { Toggle(o.label, isOn: binding).toggleStyle(.button) } else {
            Toggle(o.label, isOn: binding)
                #if os(macOS)
                .toggleStyle(.checkbox)
                #endif
        }
    }
}

// MARK: Slider — `label`, `value`, `min`, `max`, `step`, `onEditingChanged` (raised with `editing` and `value`)
struct PaneSlider: View {
    let node: ViewNode
    let tree: ViewTree
    var body: some View {
        let lo = node.props["min"]?.numberValue ?? 0, hi = node.props["max"]?.numberValue ?? 100
        let binding = Binding<Double>(get: { node.value?.numberValue ?? lo }, set: { tree.change(node, .number($0)) })
        let label = node.props["label"]?.text ?? ""
        let editing: (Bool) -> Void = { on in
            tree.raise(node, "onEditingChanged", ["editing": .bool(on), "value": .number(node.value?.numberValue ?? lo)])
        }
        if let step = node.props["step"]?.numberValue, step > 0 {
            Slider(value: binding, in: lo...hi, step: step, onEditingChanged: editing) { if !label.isEmpty { Text(label) } }
        } else {
            Slider(value: binding, in: lo...hi, onEditingChanged: editing) { if !label.isEmpty { Text(label) } }
        }
    }
}
