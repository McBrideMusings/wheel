import WheelKit
import SwiftUI
#if os(iOS)
import GameController
#endif

// A component's optional `modifiers` property is a list of SwiftUI modifiers applied in order, each named as SwiftUI names it
// and taking SwiftUI's own arguments:
//   [{"font": {"size": 12, "weight": "semibold", "design": "monospaced"}}, {"foregroundStyle": "green"}, {"padding": 12}]
// font: a text style name ("caption") or {size, weight, design}; fontWeight; monospacedDigit; foregroundStyle and background: a
// colour name; padding: n | [v, h] | [top, right, bottom, left] | {horizontal|vertical|top|bottom|leading|trailing: n};
// frame: {width, height, minWidth, idealWidth, maxWidth, minHeight, idealHeight, maxHeight ("infinity" or n), alignment};
// resizable (an Image's), scaledToFit, scaledToFill: true; aspectRatio: {ratio?, contentMode: fit | fill};
// fixedSize: true | {horizontal, vertical}; overlay: {stroke: colour,
// cornerRadius}; clipShape: {cornerRadius} or {topLeadingRadius, topTrailingRadius, bottomLeadingRadius, bottomTrailingRadius} (each absent one 0); textFieldStyle: automatic, plain or roundedBorder; opacity; lineLimit; truncationMode (head, middle, tail); multilineTextAlignment; textSelection; textCase; tracking; help;
// disabled, accessibilityLabel; accessibilityAddTraits: one trait name or a list, SwiftUI's; hoverEffect: "highlight" (a rounded fill while the pointer is over an enabled control: SwiftUI's own
// effect on iOS, drawn here on macOS, where SwiftUI has none) or "none" (no hover feedback, the default one included: see
// `paneHover`); pointerStyle: "link", "grabIdle", "grabActive", "zoomIn", "zoomOut", "columnResize", "rowResize" or "frameResize" (the cursor SwiftUI's PointerStyle names, macOS); onHover: a table raised with `hovering` each time the
// pointer enters or leaves the view; animation: {curve (linear, easeIn, easeOut, easeInOut), duration, delay, value} animates
// what the modifiers before it change when `value` changes, as SwiftUI's `animation(_:value:)`; safeAreaInset: {edge (top, bottom,
// leading, trailing), spacing?, content: a component} pins the component to that edge and the page's content ends beside it;
// ignoresSafeArea: {edges: one name or a list, as SwiftUI's Edge.Set} lets the view run under the device's safe area.
// A name this does not map draws a visible marker, never nothing.

/// The colour a modifier's colour name means, or a CSS colour (`#rgb`, `#rrggbbaa`, `rgb()`, `rgba()`) as a Canvas takes it.
func paneColor(_ name: String?) -> Color? {
    switch name {
    case "primary": return .primary
    #if os(macOS)
    case "secondary": return Color(nsColor: .secondaryLabelColor)
    #else
    case "secondary": return Color(uiColor: .secondaryLabel)
    #endif
    case "red": return .red
    case "orange": return .orange
    case "yellow": return .yellow
    case "green": return .green
    case "mint": return .mint
    case "teal": return .teal
    case "cyan": return .cyan
    case "blue": return .blue
    case "indigo": return .indigo
    case "purple": return .purple
    case "pink": return .pink
    case "brown": return .brown
    case "gray": return .gray
    case "black": return .black
    case "white": return .white
    case "tint", "accentColor": return .accentColor
    #if os(macOS)
    case "separator": return Color(nsColor: .separatorColor)
    case "windowBackground": return Color(nsColor: .windowBackgroundColor)
    case "controlBackground": return Color(nsColor: .controlBackgroundColor)
    case "textBackground": return Color(nsColor: .textBackgroundColor)
    case "tertiary": return Color(nsColor: .tertiaryLabelColor)
    #else
    case "separator": return Color(uiColor: .separator)
    case "windowBackground": return Color(uiColor: .systemBackground)
    case "controlBackground": return Color(uiColor: .secondarySystemBackground)
    case "textBackground": return Color(uiColor: .systemBackground)
    case "tertiary": return Color(uiColor: .tertiaryLabel)
    #endif
    default:
        guard let name, let c = canvasRGBA(name) else { return nil }
        return Color(.sRGB, red: c.0, green: c.1, blue: c.2, opacity: c.3)
    }
}

func fontWeight(_ name: String?) -> Font.Weight {
    switch name {
    case "ultraLight": return .ultraLight
    case "thin": return .thin
    case "light": return .light
    case "medium": return .medium
    case "semibold": return .semibold
    case "bold": return .bold
    case "heavy": return .heavy
    case "black": return .black
    default: return .regular
    }
}

private func textStyle(_ name: String) -> Font? {
    switch name {
    case "largeTitle": return .largeTitle
    case "title": return .title
    case "title2": return .title2
    case "title3": return .title3
    case "headline": return .headline
    case "subheadline": return .subheadline
    case "body": return .body
    case "callout": return .callout
    case "footnote": return .footnote
    case "caption": return .caption
    case "caption2": return .caption2
    default: return nil
    }
}

func paneFont(_ v: JSONValue) -> Font? {
    if let s = v.stringValue { return textStyle(s) }
    guard let d = v.dictionaryValue else { return nil }
    let design: Font.Design = d["design"]?.stringValue == "monospaced" ? .monospaced : d["design"]?.stringValue == "serif" ? .serif : d["design"]?.stringValue == "rounded" ? .rounded : .default
    if let size = d["size"]?.numberValue { return .system(size: size, weight: fontWeight(d["weight"]?.stringValue), design: design) }
    if let style = d["style"]?.stringValue, let f = textStyle(style) { return f.weight(fontWeight(d["weight"]?.stringValue)) }
    return nil
}

func panePadding(_ v: JSONValue) -> EdgeInsets? {
    if let n = v.numberValue { return EdgeInsets(top: n, leading: n, bottom: n, trailing: n) }
    if let a = v.arrayValue?.compactMap({ $0.numberValue }) {
        if a.count == 2 { return EdgeInsets(top: a[0], leading: a[1], bottom: a[0], trailing: a[1]) }
        if a.count == 4 { return EdgeInsets(top: a[0], leading: a[3], bottom: a[2], trailing: a[1]) }
        return nil
    }
    guard let d = v.dictionaryValue else { return nil }
    let h = d["horizontal"]?.numberValue ?? 0, vv = d["vertical"]?.numberValue ?? 0
    return EdgeInsets(top: d["top"]?.numberValue ?? vv, leading: d["leading"]?.numberValue ?? h,
                      bottom: d["bottom"]?.numberValue ?? vv, trailing: d["trailing"]?.numberValue ?? h)
}

private func length(_ v: JSONValue?) -> CGFloat? {
    if v?.stringValue == "infinity" { return .infinity }
    return v?.numberValue.map { CGFloat($0) }
}

/// The animation an `animation` modifier names: a curve (easeInOut when absent) over `duration` seconds (SwiftUI's 0.35 when
/// absent), started `delay` seconds after the change; nil for a curve SwiftUI does not name.
func paneAnimation(_ arg: JSONValue) -> Animation? {
    guard let d = arg.dictionaryValue else { return nil }
    let duration = d["duration"]?.numberValue ?? 0.35
    var a: Animation
    switch d["curve"]?.stringValue ?? "easeInOut" {
    case "linear": a = .linear(duration: duration)
    case "easeIn": a = .easeIn(duration: duration)
    case "easeOut": a = .easeOut(duration: duration)
    case "easeInOut": a = .easeInOut(duration: duration)
    default: return nil
    }
    if let delay = d["delay"]?.numberValue, delay > 0 { a = a.delay(delay) }
    return a
}

/// `containerRelativeFrame`'s argument, `{axes, count?, span?, spacing?, alignment?}`, as SwiftUI's
/// `containerRelativeFrame(_:count:span:spacing:alignment:)`: nil without an axis, or with a `count` or `span` that is not
/// a whole number from 1 (a `span` above `count` is `count`). The alignment is SwiftUI's centre when absent.
struct PaneRelativeFrame {
    let axes: SwiftUI.Axis.Set
    let count: Int?
    let span: Int
    let spacing: CGFloat
    let alignment: Alignment

    init?(_ arg: JSONValue) {
        guard let d = arg.dictionaryValue, let axes = paneAxes(d["axes"]) else { return nil }
        func whole(_ k: String) -> Int?? {
            guard let v = d[k] else { return .some(nil) }
            guard let n = v.numberValue, n >= 1, n.rounded() == n else { return nil }
            return .some(Int(n))
        }
        guard let count = whole("count"), let span = whole("span") else { return nil }
        let spacing: Double
        if let s = d["spacing"] {
            guard let n = s.numberValue else { return nil }
            spacing = n
        } else {
            spacing = 0
        }
        self.axes = axes
        self.count = count
        self.span = min(span ?? 1, count ?? 1)
        self.spacing = spacing
        self.alignment = paneAlignment(d["alignment"]?.stringValue ?? "center")
    }
}

/// A `safeAreaInset` modifier's argument: `{edge, spacing?, content}`; the content is the embedded node.
struct PaneSafeAreaInset {
    enum Edge { case vertical(VerticalEdge), horizontal(HorizontalEdge) }
    let edge: Edge
    let spacing: CGFloat?

    init?(_ arg: JSONValue) {
        guard let d = arg.dictionaryValue else { return nil }
        switch d["edge"]?.stringValue {
        case "top": edge = .vertical(.top)
        case "bottom": edge = .vertical(.bottom)
        case "leading": edge = .horizontal(.leading)
        case "trailing": edge = .horizontal(.trailing)
        default: return nil
        }
        spacing = d["spacing"]?.numberValue.map { CGFloat($0) }
    }
}

/// An `edges` value, one of `"top"`, `"bottom"`, `"leading"`, `"trailing"`, `"horizontal"`, `"vertical"`, `"all"` or a list of
/// them, as SwiftUI's `Edge.Set`; nil when it names none or another word.
func paneEdges(_ v: JSONValue?) -> SwiftUI.Edge.Set? {
    var names: [String] = []
    if let one = v?.stringValue {
        names = [one]
    } else if let list = v?.arrayValue {
        names = list.compactMap(\.stringValue)
        if names.count != list.count { return nil }
    }
    if names.isEmpty { return nil }
    var set: SwiftUI.Edge.Set = []
    for n in names {
        switch n {
        case "top": set.insert(.top)
        case "bottom": set.insert(.bottom)
        case "leading": set.insert(.leading)
        case "trailing": set.insert(.trailing)
        case "horizontal": set.insert(.horizontal)
        case "vertical": set.insert(.vertical)
        case "all": set.insert(.all)
        default: return nil
        }
    }
    return set
}

/// An `axes` value, `"horizontal"`, `"vertical"` or a list of them, as SwiftUI's `Axis.Set`; nil when it names no axis or
/// another word.
func paneAxes(_ v: JSONValue?) -> SwiftUI.Axis.Set? {
    let names: [String]
    if let s = v?.stringValue {
        names = [s]
    } else if let a = v?.arrayValue {
        let strings = a.compactMap(\.stringValue)
        guard strings.count == a.count else { return nil }
        names = strings
    } else {
        return nil
    }
    var set: SwiftUI.Axis.Set = []
    for n in names {
        switch n {
        case "horizontal": set.insert(.horizontal)
        case "vertical": set.insert(.vertical)
        default: return nil
        }
    }
    return set.isEmpty ? nil : set
}

/// A `contextMenu` modifier's items, as the Mac draws them (`context_entries`): `{label, action, checked?}`,
/// `{label, menu}` or `{divider}`. `reveal` (show in Finder) is the Mac's alone, so its items are left out here.
struct PaneContextItems: View {
    let items: [JSONValue]
    let base: String
    let node: ViewNode
    let tree: ViewTree
    @Environment(\.chatLinks) private var links

    var body: some View {
        ForEach(Array(items.enumerated()), id: \.offset) { i, value in
            let item = value.dictionaryValue ?? [:]
            let label = item["label"]?.stringValue ?? ""
            if item["divider"]?.boolValue == true {
                Divider()
            } else if let menu = item["menu"]?.arrayValue {
                Menu(label) { PaneContextItems(items: menu, base: "\(base).\(i).menu", node: node, tree: tree) }
            } else if let action = item["action"]?.dictionaryValue, action["reveal"] == nil, !label.isEmpty {
                Button {
                    _ = tree.activate(node, keyPath: "\(base).\(i).action", links: links)
                } label: {
                    if item["checked"]?.boolValue == true { Label(label, systemImage: "checkmark") } else { Text(label) }
                }
            }
        }
    }
}

/// Applies a component's `modifiers` list, in order.
struct PaneModifiers: ViewModifier {
    let list: [JSONValue]
    let id: String
    let node: ViewNode
    let tree: ViewTree

    func body(content: Content) -> some View {
        var view = AnyView(content)
        for (i, entry) in list.enumerated() {
            guard let d = entry.dictionaryValue, let (name, arg) = d.first else { continue }
            if name == "draggable", let d = arg.dictionaryValue {
                let payload = PanePayload(value: d["payload"] ?? .null)
                if let preview = node.embedded["modifiers.\(i).draggable.preview"] {
                    view = AnyView(view.draggable(payload) { PaneNodeView(node: preview, tree: tree) })
                } else {
                    view = AnyView(view.draggable(payload))
                }
                continue
            }
            if name == "dropDestination", let d = arg.dictionaryValue, d["for"]?.stringValue == "payload" {
                view = AnyView(view.modifier(PanePayloadDrop(node: node, tree: tree, index: i)))
                continue
            }
            if name == "dropDestination", let d = arg.dictionaryValue, d["for"]?.stringValue == "files" {
                view = AnyView(view.modifier(PaneDropDestination(node: node, tree: tree, index: i)))
                continue
            }
            if name == "fileImporter", let d = arg.dictionaryValue {
                view = AnyView(view.modifier(PaneFileImporter(
                    presented: d["presented"]?.boolValue ?? false,
                    types: paneContentTypes(d["allowedContentTypes"]?.arrayValue?.compactMap(\.stringValue) ?? []),
                    multiple: d["allowsMultipleSelection"]?.boolValue ?? false,
                    node: node, tree: tree, keyPath: "modifiers.\(i).fileImporter.action")))
                continue
            }
            if name == "onHover" {
                let keyPath = "modifiers.\(i).onHover"
                view = AnyView(view.onHover { over in tree.raise(node, keyPath, ["hovering": .bool(over)]) })
                continue
            }
            if name == "onGeometryChange", arg.dictionaryValue != nil {
                let keyPath = "modifiers.\(i).onGeometryChange"
                // To the quarter point, as the Mac reports it, so float noise in a settled size raises nothing.
                view = AnyView(view.onGeometryChange(for: CGSize.self) { proxy in
                    CGSize(width: (proxy.size.width * 4).rounded() / 4, height: (proxy.size.height * 4).rounded() / 4)
                } action: { size in
                    tree.raise(node, keyPath, ["width": .number(size.width), "height": .number(size.height)])
                })
                continue
            }
            if name == "onKeyPress", let press = PaneKeyPress(arg) {
                let keyPath = "modifiers.\(i).onKeyPress.action"
                let raise: (KeyPress) -> KeyPress.Result = { key in
                    tree.raise(node, keyPath, PaneKeyPress.fields(key))
                    return .handled
                }
                switch press.keys {
                case .all: view = AnyView(view.onKeyPress(phases: press.phases, action: raise))
                case let .these(keys): view = AnyView(view.onKeyPress(keys: keys, phases: press.phases, action: raise))
                case let .characters(set): view = AnyView(view.onKeyPress(characters: set, phases: press.phases, action: raise))
                }
                continue
            }
            if name == "onTapGesture", let count = paneTapCount(arg, closure: "action") {
                let keyPath = "modifiers.\(i).onTapGesture.action"
                view = AnyView(view.onTapGesture(count: count) { tree.raise(node, keyPath) })
                continue
            }
            if ["gesture", "simultaneousGesture", "highPriorityGesture"].contains(name), let (kind, spec) = paneGesture(arg) {
                let base = "modifiers.\(i).\(name).\(kind)"
                func attach<G: Gesture>(_ g: G) -> AnyView {
                    switch name {
                    case "simultaneousGesture": AnyView(view.simultaneousGesture(g))
                    case "highPriorityGesture": AnyView(view.highPriorityGesture(g))
                    default: AnyView(view.gesture(g))
                    }
                }
                let has = { (c: String) in spec.dictionaryValue?[c]?.dictionaryValue != nil }
                switch kind {
                case "SpatialTapGesture":
                    if let count = paneTapCount(spec, closure: "onEnded") {
                        view = attach(SpatialTapGesture(count: count).onEnded { tap in
                            tree.raise(node, "\(base).onEnded", ["x": .number(tap.location.x), "y": .number(tap.location.y)])
                        })
                    }
                case "DragGesture" where paneHasClosure(spec, ["onChanged", "onEnded"]):
                    let distance = spec.dictionaryValue?["minimumDistance"]?.numberValue.flatMap { $0 >= 0 ? $0 : nil } ?? 10
                    // The window's space, not the view's own: a script moves the view by `offset` as the drag goes, and in the view's own
                    // space that shifts the pointer by the same amount, so the translation would shrink as the view follows it and the view shakes.
                    view = attach(DragGesture(minimumDistance: distance, coordinateSpace: .global)
                        .onChanged { drag in if has("onChanged") { tree.raise(node, "\(base).onChanged", paneDragValue(drag)) } }
                        .onEnded { drag in if has("onEnded") { tree.raise(node, "\(base).onEnded", paneDragValue(drag)) } })
                    view = AnyView(view.holdsPageSwipes())
                case "LongPressGesture" where paneHasClosure(spec, ["onEnded"]):
                    let seconds = spec.dictionaryValue?["minimumDuration"]?.numberValue.flatMap { $0 >= 0 ? $0 : nil } ?? 0.5
                    let reach = spec.dictionaryValue?["maximumDistance"]?.numberValue.flatMap { $0 >= 0 ? $0 : nil } ?? 10
                    view = attach(LongPressGesture(minimumDuration: seconds, maximumDistance: reach).onEnded { _ in tree.raise(node, "\(base).onEnded") })
                case "MagnifyGesture" where paneHasClosure(spec, ["onChanged", "onEnded"]):
                    let value = { (m: MagnifyGesture.Value) -> [String: JSONValue] in
                        ["magnification": .number(m.magnification), "startLocation": .object(["x": .number(m.startLocation.x), "y": .number(m.startLocation.y)])]
                    }
                    view = attach(MagnifyGesture()
                        .onChanged { m in if has("onChanged") { tree.raise(node, "\(base).onChanged", value(m)) } }
                        .onEnded { m in if has("onEnded") { tree.raise(node, "\(base).onEnded", value(m)) } })
                case "RotateGesture" where paneHasClosure(spec, ["onChanged", "onEnded"]):
                    view = attach(RotateGesture()
                        .onChanged { r in if has("onChanged") { tree.raise(node, "\(base).onChanged", ["rotation": .number(r.rotation.degrees)]) } }
                        .onEnded { r in if has("onEnded") { tree.raise(node, "\(base).onEnded", ["rotation": .number(r.rotation.degrees)]) } })
                default: break
                }
                continue
            }
            if name == "contextMenu", let items = arg.arrayValue {
                view = AnyView(view.contextMenu { PaneContextItems(items: items, base: "modifiers.\(i).contextMenu", node: node, tree: tree) })
                continue
            }
            if name == "onExitCommand", arg.dictionaryValue != nil {
                // SwiftUI has onExitCommand on macOS alone; the iPhone takes Escape through onKeyPress.
                #if os(macOS)
                let keyPath = "modifiers.\(i).onExitCommand"
                view = AnyView(view.onExitCommand { tree.raise(node, keyPath) })
                #endif
                continue
            }
            if name == "safeAreaInset", let inset = PaneSafeAreaInset(arg), let content = node.embedded["modifiers.\(i).safeAreaInset.content"] {
                let bar = PaneNodeView(node: content, tree: tree)
                switch inset.edge {
                case let .vertical(edge): view = AnyView(view.safeAreaInset(edge: edge, spacing: inset.spacing) { bar })
                case let .horizontal(edge): view = AnyView(view.safeAreaInset(edge: edge, spacing: inset.spacing) { bar })
                }
                continue
            }
            if name == "ignoresSafeArea", let edges = paneEdges(arg.dictionaryValue?["edges"]) {
                view = AnyView(view.ignoresSafeArea(.container, edges: edges))
                continue
            }
            if name == "keyboardShortcut", let shortcut = paneShortcut(arg) {
                view = AnyView(view.keyboardShortcut(shortcut))
                continue
            }
            // `focusable` and `focused` are one PaneFocus, placed where the first of them stands.
            if name == "focusable" || name == "focused" {
                if !list[..<i].contains(where: { $0.dictionaryValue?["focusable"] != nil || $0.dictionaryValue?["focused"] != nil }) {
                    view = AnyView(view.modifier(PaneFocus(node: node, tree: tree, list: list)))
                }
                continue
            }
            view = apply(name, arg, to: view)
        }
        return view
    }

    private func apply(_ name: String, _ arg: JSONValue, to v: AnyView) -> AnyView {
        switch name {
        case "font":
            if let f = paneFont(arg) { return AnyView(v.font(f)) }
        case "fontWeight": return AnyView(v.fontWeight(fontWeight(arg.stringValue)))
        case "monospacedDigit": if arg.boolValue != false { return AnyView(v.monospacedDigit()) } else { return v }
        case "controlSize":
            switch arg.stringValue {
            case "mini": return AnyView(v.controlSize(.mini))
            case "small": return AnyView(v.controlSize(.small))
            case "regular": return AnyView(v.controlSize(.regular))
            default: break
            }
        case "tint": if let c = paneColor(arg.stringValue) { return AnyView(v.tint(c)) }
        case "foregroundStyle":
            if let c = paneColor(arg.stringValue) { return AnyView(v.foregroundStyle(c)) }
        case "background":
            if let c = paneColor(arg.stringValue) { return AnyView(v.background(c)) }
        case "padding":
            if let e = panePadding(arg) { return AnyView(v.padding(e)) }
        case "frame":
            if let d = arg.dictionaryValue {
                return AnyView(v.frame(minWidth: length(d["minWidth"]), idealWidth: length(d["idealWidth"]), maxWidth: length(d["maxWidth"]),
                                       minHeight: length(d["minHeight"]), idealHeight: length(d["idealHeight"]), maxHeight: length(d["maxHeight"]),
                                       alignment: paneAlignment(d["alignment"]?.stringValue))
                    .frame(width: length(d["width"]), height: length(d["height"]), alignment: paneAlignment(d["alignment"]?.stringValue)))
            }
        case "containerRelativeFrame":
            if let r = PaneRelativeFrame(arg) {
                if let count = r.count {
                    return AnyView(v.containerRelativeFrame(r.axes, count: count, span: r.span, spacing: r.spacing, alignment: r.alignment))
                }
                return AnyView(v.containerRelativeFrame(r.axes, alignment: r.alignment))
            }
        case "overlay":
            if let d = arg.dictionaryValue, let c = paneColor(d["stroke"]?.stringValue) {
                let r = d["cornerRadius"]?.numberValue ?? 0
                return AnyView(v.overlay(RoundedRectangle(cornerRadius: r, style: .continuous).strokeBorder(c, lineWidth: max(0.5, d["lineWidth"]?.numberValue ?? 1))))
            }
        case "clipShape":
            // SwiftUI clips drawing only: the same shape bounds touches, so a clipped-off part takes none.
            if let r = arg.dictionaryValue?["cornerRadius"]?.numberValue {
                let shape = RoundedRectangle(cornerRadius: r, style: .continuous)
                return AnyView(v.clipShape(shape).contentShape(shape))
            }
            let corners = ["topLeadingRadius", "bottomLeadingRadius", "bottomTrailingRadius", "topTrailingRadius"].map { arg.dictionaryValue?[$0]?.numberValue }
            if corners.contains(where: { $0 != nil }) {
                let r = corners.map { $0 ?? 0 }
                let shape = UnevenRoundedRectangle(topLeadingRadius: r[0], bottomLeadingRadius: r[1], bottomTrailingRadius: r[2], topTrailingRadius: r[3], style: .continuous)
                return AnyView(v.clipShape(shape).contentShape(shape))
            }
        case "disabled": if arg.boolValue == true { return AnyView(v.disabled(true)) } else { return v }
        case "opacity": if let n = arg.numberValue { return AnyView(v.opacity(n)) }
        case "animation":
            if let a = paneAnimation(arg) { return AnyView(v.animation(a, value: arg.dictionaryValue?["value"] ?? .null)) }
        case "offset":
            if let o = arg.dictionaryValue {
                return AnyView(v.offset(x: o["x"]?.numberValue ?? 0, y: o["y"]?.numberValue ?? 0))
            }
        case "textFieldStyle":
            switch arg.stringValue {
            case "plain": return AnyView(v.textFieldStyle(.plain))
            case "roundedBorder": return AnyView(v.textFieldStyle(.roundedBorder))
            case "automatic": return AnyView(v.textFieldStyle(.automatic))
            default: break
            }
        case "lineLimit": if let n = arg.numberValue { return AnyView(v.lineLimit(Int(n))) }
        case "truncationMode":
            return AnyView(v.truncationMode(arg.stringValue == "head" ? .head : arg.stringValue == "middle" ? .middle : .tail))
        case "layoutPriority": if let n = arg.numberValue { return AnyView(v.layoutPriority(n)) }
        // The Image applied it (`PaneImage`); SwiftUI has it on no other view.
        case "resizable": if arg.boolValue == true, node.component == "Image" { return v }
        case "scaledToFit": if arg.boolValue == true { return AnyView(v.scaledToFit()) }
        case "scaledToFill": if arg.boolValue == true { return AnyView(v.scaledToFill()) }
        case "aspectRatio":
            if let d = arg.dictionaryValue {
                let mode: ContentMode? = switch d["contentMode"].map(\.stringValue) { case .none, .some("fit"): .fit; case .some("fill"): .fill; default: nil }
                let ratio = d["ratio"]?.numberValue
                if let mode, ratio.map({ $0.isFinite && $0 > 0 }) ?? (d["ratio"] == nil) {
                    return AnyView(v.aspectRatio(ratio.map { CGFloat($0) }, contentMode: mode))
                }
            }
        case "fixedSize":
            if let d = arg.dictionaryValue {
                return AnyView(v.fixedSize(horizontal: d["horizontal"]?.boolValue ?? false, vertical: d["vertical"]?.boolValue ?? false))
            }
            if arg.boolValue == true { return AnyView(v.fixedSize()) } else { return v }
        case "multilineTextAlignment":
            return AnyView(v.multilineTextAlignment(arg.stringValue == "trailing" ? .trailing : arg.stringValue == "center" ? .center : .leading))
        case "textSelection": if arg.boolValue == false { return AnyView(v.textSelection(.disabled)) } else { return AnyView(v.textSelection(.enabled)) }
        case "textCase": return AnyView(v.textCase(arg.stringValue == "uppercase" ? .uppercase : arg.stringValue == "lowercase" ? .lowercase : nil))
        case "tracking": if let n = arg.numberValue { return AnyView(v.tracking(n)) }
        case "help": if let s = arg.stringValue { return AnyView(v.help(s)) }
        case "accessibilityLabel": if let s = arg.stringValue { return AnyView(v.accessibilityLabel(s)) }
        case "accessibilityAddTraits": if let traits = paneTraits(arg) { return AnyView(v.accessibilityAddTraits(traits)) }
        case "hoverEffect":
            if arg.stringValue == "highlight" {
                #if os(macOS)
                return AnyView(v.modifier(HoverHighlight(id: id)))
                #else
                return AnyView(v.hoverEffect(.highlight))
                #endif
            }
            if arg.stringValue == "none" {
                #if os(macOS)
                return v
                #else
                return AnyView(v.hoverEffectDisabled())
                #endif
            }
        case "pointerStyle":
            #if os(macOS)
            let style: PointerStyle? = {
                switch arg.stringValue {
                case "link": return .link
                case "grabIdle": return .grabIdle
                case "grabActive": return .grabActive
                case "zoomIn": return .zoomIn
                case "zoomOut": return .zoomOut
                case "columnResize": return .columnResize
                case "rowResize": return .rowResize
                case "frameResize": return .frameResize(position: .bottomTrailing)
                default: return nil
                }
            }()
            if let style { return AnyView(v.pointerStyle(style)) }
            #else
            // The phone has no pointer: a known style is a no-op there.
            if ["link", "grabIdle", "grabActive", "zoomIn", "zoomOut", "columnResize", "rowResize", "frameResize"].contains(arg.stringValue ?? "") { return v }
            #endif
        default: break
        }
        return AnyView(v.overlay(alignment: .topTrailing) { Text("⚠︎ \(name)").font(.caption2).foregroundStyle(.red) })
    }
}

#if os(macOS)
/// `hoverEffect: "highlight"` on macOS: a rounded fill behind the view, at its own bounds, while the pointer is over it.
/// A disabled control never lights. The fill adds no size, so nothing around the view moves. `disabled` is the node's own
/// `disabled` modifier, for a fill drawn outside it, where the environment does not see it.
private struct HoverHighlight: ViewModifier {
    let id: String
    var disabled = false
    @State private var over = false
    @Environment(\.isEnabled) private var enabled
    @Environment(\.paneHoverProbe) private var probe

    func body(content: Content) -> some View {
        let lit = (over || probe?.held == id) && enabled && !disabled
        content
            .background(RoundedRectangle(cornerRadius: 6, style: .continuous).fill(Color.primary.opacity(lit ? 0.16 : 0)))
            .onHover { over = $0 }
            .onChange(of: lit, initial: true) { _, on in
                if on { probe?.lit.insert(id) } else { probe?.lit.remove(id) }
            }
            .onDisappear { probe?.lit.remove(id) }
    }
}
#endif

/// The client's hover state for a check that has no pointer: `held` stands a pointer on the node with that id, as the chat's
/// `ChatControlRegistry.hold(at:)` does, and `lit` lists the nodes whose hover fill is on, by a real pointer or a held one.
@MainActor @Observable
public final class PaneHoverProbe {
    public var held: String?
    @ObservationIgnored public var lit: Set<String> = []
    public init() {}
}

private struct PaneHoverProbeKey: EnvironmentKey { static let defaultValue: PaneHoverProbe? = nil }
extension EnvironmentValues {
    var paneHoverProbe: PaneHoverProbe? {
        get { self[PaneHoverProbeKey.self] }
        set { self[PaneHoverProbeKey.self] = newValue }
    }
}

extension View {
    /// The component's `modifiers` property, applied.
    func paneModified(_ node: ViewNode, tree: ViewTree) -> some View {
        modifier(PaneModifiers(list: node.props["modifiers"]?.arrayValue ?? [], id: node.id, node: node, tree: tree))
    }

    /// The hover feedback a control gets with no word from the script, drawn in the client with no call into it (ADR-0052). Pressed and
    /// focus are SwiftUI's own on every control. Hover is too, except on macOS, where SwiftUI draws none for a borderless Button: that
    /// one gets the `highlight` fill outside all its modifiers, so the fill covers the padding and frame the script gave it. A
    /// `hoverEffect` modifier on the node replaces this: "none" turns it off, "highlight" draws it where the list puts it.
    @ViewBuilder
    func paneHover(_ node: ViewNode) -> some View {
        #if os(macOS)
        if let disabled = paneDefaultHighlight(node.component, node.props) { modifier(HoverHighlight(id: node.id, disabled: disabled)) } else { self }
        #else
        self
        #endif
    }
}

/// Whether a node gets the client's own hover fill on macOS (see `paneHover`): nil when it does not, else whether the node's own
/// modifiers disable it.
func paneDefaultHighlight(_ component: String, _ props: [String: JSONValue]) -> Bool? {
    let mods = (props["modifiers"]?.arrayValue ?? []).compactMap(\.dictionaryValue)
    guard component == "Button", props["variant"]?.stringValue == "borderless", !mods.contains(where: { $0["hoverEffect"] != nil }) else { return nil }
    return mods.contains { $0["disabled"]?.boolValue == true }
}


/// SwiftUI's `KeyEquivalent` names a script writes; any other key is one character.
let paneKeyNames: [(String, KeyEquivalent)] = [
    ("escape", .escape), ("return", .return), ("tab", .tab), ("space", .space), ("delete", .delete), ("deleteForward", .deleteForward),
    ("upArrow", .upArrow), ("downArrow", .downArrow), ("leftArrow", .leftArrow), ("rightArrow", .rightArrow), ("home", .home), ("end", .end),
    ("pageUp", .pageUp), ("pageDown", .pageDown), ("clear", .clear),
]

/// The key a name stands for: a `KeyEquivalent` name, or one character.
func paneKey(_ name: String?) -> KeyEquivalent? {
    guard let name else { return nil }
    if let (_, key) = paneKeyNames.first(where: { $0.0 == name }) { return key }
    return name.count == 1 ? KeyEquivalent(Character(name.lowercased())) : nil
}

/// A list of `EventModifiers` names; nil for a name SwiftUI does not have.
func paneEventModifiers(_ v: JSONValue) -> EventModifiers? {
    guard let names = v.arrayValue else { return nil }
    var m: EventModifiers = []
    for name in names {
        switch name.stringValue {
        case "command": m.insert(.command)
        case "shift": m.insert(.shift)
        case "option": m.insert(.option)
        case "control": m.insert(.control)
        case "function": m.insert(.function)
        default: return nil
        }
    }
    return m
}

/// `keyboardShortcut`, as SwiftUI's: `"defaultAction"`, `"cancelAction"`, one character with Command, or `{key, modifiers}`
/// (Command when `modifiers` is absent).
func paneShortcut(_ arg: JSONValue) -> KeyboardShortcut? {
    if let s = arg.stringValue {
        switch s {
        case "defaultAction": return .defaultAction
        case "cancelAction": return .cancelAction
        default: return s.count == 1 ? paneKey(s).map { KeyboardShortcut($0, modifiers: .command) } : nil
        }
    }
    guard let d = arg.dictionaryValue, let key = paneKey(d["key"]?.stringValue) else { return nil }
    guard let mods = d["modifiers"] else { return KeyboardShortcut(key, modifiers: .command) }
    return paneEventModifiers(mods).map { KeyboardShortcut(key, modifiers: $0) }
}

/// `accessibilityAddTraits`' argument, one SwiftUI trait name or a list; nil when any name is not SwiftUI's.
func paneTraits(_ arg: JSONValue) -> AccessibilityTraits? {
    let known: [String: AccessibilityTraits] = [
        "allowsDirectInteraction": .allowsDirectInteraction, "causesPageTurn": .causesPageTurn, "isButton": .isButton, "isHeader": .isHeader,
        "isImage": .isImage, "isKeyboardKey": .isKeyboardKey, "isLink": .isLink, "isModal": .isModal, "isSearchField": .isSearchField,
        "isSelected": .isSelected, "isStaticText": .isStaticText, "isSummaryElement": .isSummaryElement, "isTabBar": .isTabBar,
        "isToggle": .isToggle, "playsSound": .playsSound, "startsMediaSession": .startsMediaSession, "updatesFrequently": .updatesFrequently,
    ]
    let names: [String]
    if let one = arg.stringValue { names = [one] } else if case let .array(list) = arg { names = list.compactMap(\.stringValue); if names.count != list.count { return nil } } else { return nil }
    var set: AccessibilityTraits = []
    for name in names {
        guard let t = known[name] else { return nil }
        set.formUnion(t)
    }
    return set
}

/// A gesture modifier's `{<Gesture> = {...}}`: the gesture's name and its table; nil unless it holds exactly one.
func paneGesture(_ arg: JSONValue) -> (String, JSONValue)? {
    guard let d = arg.dictionaryValue, d.count == 1, let (kind, spec) = d.first else { return nil }
    return (kind, spec)
}

/// Whether gesture table `spec` has at least one of `closures`, each an action table when present.
func paneHasClosure(_ spec: JSONValue, _ closures: [String]) -> Bool {
    let d = spec.dictionaryValue ?? [:]
    return closures.contains { d[$0]?.dictionaryValue != nil } && closures.allSatisfy { d[$0] == nil || d[$0]?.dictionaryValue != nil }
}

/// A DragGesture's value as the script reads it, in window points.
func paneDragValue(_ drag: DragGesture.Value) -> [String: JSONValue] {
    [
        "location": .object(["x": .number(drag.location.x), "y": .number(drag.location.y)]),
        "startLocation": .object(["x": .number(drag.startLocation.x), "y": .number(drag.startLocation.y)]),
        "translation": .object(["width": .number(drag.translation.width), "height": .number(drag.translation.height)]),
        "velocity": .object(["width": .number(drag.velocity.width), "height": .number(drag.velocity.height)]),
    ]
}

/// A tap gesture's `{count?, <closure>}`, `closure` an action table: SwiftUI's `count`, 1 when absent. Nil with no
/// closure, or a count that is not a whole number of at least 1.
func paneTapCount(_ arg: JSONValue, closure: String) -> Int? {
    guard let d = arg.dictionaryValue, d[closure]?.dictionaryValue != nil else { return nil }
    guard let c = d["count"] else { return 1 }
    guard let n = c.numberValue, n >= 1, n == n.rounded() else { return nil }
    return Int(n)
}

/// `onKeyPress = {keys?, characters?, phases?, action}`, as SwiftUI's `onKeyPress(keys:phases:action:)`,
/// `onKeyPress(characters:phases:action:)` and `onKeyPress(phases:action:)`: `keys` is one key name or a list, `characters` a
/// `CharacterSet` name, `phases` `down`, `repeat`, `up`, `all` or a list (`[.down, .repeat]` when absent). Nil for an
/// argument SwiftUI has no overload for, or with no action.
struct PaneKeyPress {
    enum Keys { case all, these(Set<KeyEquivalent>), characters(CharacterSet) }
    let keys: Keys
    let phases: KeyPress.Phases

    static let sets: [String: CharacterSet] = [
        "letters": .letters, "lowercaseLetters": .lowercaseLetters, "uppercaseLetters": .uppercaseLetters, "decimalDigits": .decimalDigits,
        "alphanumerics": .alphanumerics, "whitespaces": .whitespaces, "whitespacesAndNewlines": .whitespacesAndNewlines,
        "punctuationCharacters": .punctuationCharacters, "symbols": .symbols,
    ]

    init?(_ arg: JSONValue) {
        guard let d = arg.dictionaryValue, d["action"]?.dictionaryValue != nil else { return nil }
        switch (d["keys"], d["characters"]) {
        case (.some, .some): return nil
        case let (.some(k), nil):
            let names = k.stringValue.map { [$0] } ?? k.arrayValue?.map(\.stringValue) ?? []
            let keys = names.map(paneKey)
            guard !keys.isEmpty, keys.allSatisfy({ $0 != nil }) else { return nil }
            self.keys = .these(Set(keys.compactMap { $0 }))
        case let (nil, .some(c)):
            guard let set = c.stringValue.flatMap({ Self.sets[$0] }) else { return nil }
            self.keys = .characters(set)
        case (nil, nil): self.keys = .all
        }
        func phase(_ v: JSONValue) -> KeyPress.Phases? {
            switch v.stringValue { case "down": .down; case "repeat": .repeat; case "up": .up; default: nil }
        }
        switch d["phases"] {
        case nil: phases = [.down, .repeat]
        case let p? where p.stringValue == "all": phases = .all
        case let p? where p.stringValue != nil:
            guard let one = phase(p) else { return nil }
            phases = one
        case let p?:
            guard let list = p.arrayValue, !list.isEmpty else { return nil }
            var all: KeyPress.Phases = []
            for v in list {
                guard let one = phase(v) else { return nil }
                all.formUnion(one)
            }
            phases = all
        }
    }

    /// What the action is raised with: the key's name, its characters, the modifiers held and the phase.
    static func fields(_ press: KeyPress) -> [String: JSONValue] {
        let name = paneKeyNames.first(where: { $0.1 == press.key })?.0 ?? String(press.key.character)
        let mods: [(EventModifiers, String)] = [(.command, "command"), (.shift, "shift"), (.option, "option"), (.control, "control"), (.function, "function")]
        let phase = press.phase == .up ? "up" : press.phase == .repeat ? "repeat" : "down"
        return [
            "key": .string(name), "characters": .string(press.characters),
            "modifiers": .array(mods.filter { press.modifiers.contains($0.0) }.map { .string($0.1) }), "phase": .string(phase),
        ]
    }
}

/// `{focusable = true}` and `{focused = {value, action}}`, as SwiftUI's `focusable()` and `focused($binding)`: a
/// focusable view takes the keyboard when tapped or clicked; `action` is raised with `focused` whenever the view
/// gains or loses it, and a new `value` sets the FocusState, which SwiftUI sets back when it cannot grant it.
struct PaneFocus: ViewModifier {
    let node: ViewNode
    let tree: ViewTree
    let list: [JSONValue]
    @FocusState private var isFocused: Bool

    /// Keys come from a hardware keyboard only, and an iPhone view that takes focus without one raises the on-screen
    /// keyboard over a long-press menu.
    private var hasHardwareKeyboard: Bool {
        #if os(iOS)
        GCKeyboard.coalesced != nil
        #else
        true
        #endif
    }

    private var focusable: Bool {
        list.contains { $0.dictionaryValue?["focusable"]?.boolValue == true }
    }

    /// The `focused` entry's value and its action's key path, when the list has one.
    private var binding: (value: Bool?, keyPath: String?) {
        for (i, entry) in list.enumerated() {
            guard let f = entry.dictionaryValue?["focused"]?.dictionaryValue else { continue }
            return (f["value"]?.boolValue, f["action"]?.dictionaryValue == nil ? nil : "modifiers.\(i).focused.action")
        }
        return (nil, nil)
    }

    func body(content: Content) -> some View {
        let (value, keyPath) = binding
        let on = focusable && hasHardwareKeyboard
        Group {
            if on { content.focusable() } else { content }
        }
        .focused($isFocused)
        .simultaneousGesture(TapGesture().onEnded { if on { isFocused = true } })
        .onChange(of: isFocused) { _, now in
            if let keyPath { tree.raise(node, keyPath, ["focused": .bool(now)]) }
        }
        .onChange(of: value, initial: true) { _, v in
            guard let v, v != isFocused else { return }
            // A view SwiftUI cannot focus never takes it, so the request goes back as false, as the Mac answers it.
            if v, !on, node.component != "TextField" {
                if let keyPath { tree.raise(node, keyPath, ["focused": .bool(false)]) }
                return
            }
            isFocused = v
        }
    }
}


import UniformTypeIdentifiers

/// What `fileImporter`'s `allowedContentTypes` names: `movie`, `audio`, `image`, `text`, `pdf`, `data` or `item`, else a type identifier
/// (`public.mpeg-4`) or a file extension (`wav`); everything (`item`) when none is given or none is known.
func paneContentTypes(_ names: [String]) -> [UTType] {
    let known: [String: UTType] = ["movie": .movie, "audio": .audio, "image": .image, "text": .text, "pdf": .pdf, "data": .data, "item": .item]
    let types = names.compactMap { known[$0] ?? UTType($0) ?? UTType(filenameExtension: $0) }
    return types.isEmpty ? [.item] : types
}

/// SwiftUI's `fileImporter`: the document picker opens when the script's `presented` turns true, the picks go to wheeld through
/// `paneUploadFile` (the host's upload to the machine wheeld runs on), and the action is raised with their `paths`, empty when the
/// picker was cancelled, plus `error` when an upload failed.
struct PaneFileImporter: ViewModifier {
    let presented: Bool
    let types: [UTType]
    let multiple: Bool
    let node: ViewNode
    let tree: ViewTree
    let keyPath: String
    @Environment(\.paneUploadFile) private var upload
    @State private var shown = false

    func body(content: Content) -> some View {
        content
            .onChange(of: presented, initial: true) { _, now in shown = now }
            .fileImporter(isPresented: $shown, allowedContentTypes: types, allowsMultipleSelection: multiple) { result in
                switch result {
                case .success(let urls): Task { await send(urls) }
                case .failure(let e): tree.raise(node, keyPath, ["paths": .array([]), "error": .string(e.localizedDescription)])
                }
            } onCancellation: {
                tree.raise(node, keyPath, ["paths": .array([])])
            }
    }

    @MainActor private func send(_ urls: [URL]) async {
        var stored: [JSONValue] = []
        var failure: String?
        for url in urls {
            do {
                guard let upload else { throw NSError(domain: "wheel", code: 1, userInfo: [NSLocalizedDescriptionKey: "this client cannot send files to wheeld"]) }
                stored.append(.string(try await upload(url)))
            } catch {
                failure = "\(url.lastPathComponent): \(error.localizedDescription)"
                break
            }
        }
        var fields: [String: JSONValue] = ["paths": .array(stored)]
        if let failure { fields["error"] = .string(failure) }
        tree.raise(node, keyPath, fields)
    }
}

/// What a `draggable` node carries: the script's `payload`, as JSON.
struct PanePayload: Transferable {
    var value: JSONValue
    static var transferRepresentation: some TransferRepresentation {
        DataRepresentation(contentType: .json) { try JSONSerialization.data(withJSONObject: $0.value.foundation, options: [.fragmentsAllowed]) }
            importing: { PanePayload(value: try JSONDecoder().decode(JSONValue.self, from: $0)) }
    }
}

/// SwiftUI's `dropDestination(for:)` for a `draggable`'s payload: a drag over raises `isTargeted` with `targeted`; a drop raises `action` with
/// `payload` and `x`, `y` in the view's points.
struct PanePayloadDrop: ViewModifier {
    let node: ViewNode
    let tree: ViewTree
    let index: Int

    func body(content: Content) -> some View {
        content.dropDestination(for: PanePayload.self) { items, location in
            guard let item = items.first else { return false }
            tree.raise(node, "modifiers.\(index).dropDestination.action", ["payload": item.value, "x": .number(location.x), "y": .number(location.y)])
            return true
        } isTargeted: { over in
            tree.raise(node, "modifiers.\(index).dropDestination.isTargeted", ["targeted": .bool(over)])
        }
    }
}

/// SwiftUI's `dropDestination(for: URL.self)` for files: a drag over it raises the `isTargeted` table with `targeted`; a drop sends each
/// file through `paneUploadFile` and raises `action` with `paths` (and `error`) and the drop's `x`, `y` in the view's points.
struct PaneDropDestination: ViewModifier {
    let node: ViewNode
    let tree: ViewTree
    let index: Int
    @Environment(\.paneUploadFile) private var upload

    func body(content: Content) -> some View {
        content.dropDestination(for: URL.self) { urls, location in
            Task { await send(urls, at: location) }
            return !urls.isEmpty
        } isTargeted: { over in
            tree.raise(node, "modifiers.\(index).dropDestination.isTargeted", ["targeted": .bool(over)])
        }
    }

    @MainActor private func send(_ urls: [URL], at: CGPoint) async {
        var stored: [JSONValue] = []
        var failure: String?
        for url in urls {
            do {
                guard let upload else { throw NSError(domain: "wheel", code: 1, userInfo: [NSLocalizedDescriptionKey: "this client cannot send files to wheeld"]) }
                stored.append(.string(try await upload(url)))
            } catch {
                failure = "\(url.lastPathComponent): \(error.localizedDescription)"
                break
            }
        }
        var fields: [String: JSONValue] = ["paths": .array(stored), "x": .number(at.x), "y": .number(at.y)]
        if let failure { fields["error"] = .string(failure) }
        tree.raise(node, "modifiers.\(index).dropDestination.action", fields)
    }
}

public extension EnvironmentValues {
    /// The hosting client's upload of one picked file to the machine wheeld runs on; it answers the path there. nil: this client sends none.
    @Entry var paneUploadFile: (@Sendable (URL) async throws -> String)? = nil
}
