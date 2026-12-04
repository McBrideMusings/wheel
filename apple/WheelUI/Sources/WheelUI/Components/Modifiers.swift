import WheelKit
import SwiftUI

// A component's optional `modifiers` property is a list of SwiftUI modifiers applied in order, each named as SwiftUI names it
// and taking SwiftUI's own arguments:
//   [{"font": {"size": 12, "weight": "semibold", "design": "monospaced"}}, {"foregroundStyle": "green"}, {"padding": 12}]
// font: a text style name ("caption") or {size, weight, design}; fontWeight; monospacedDigit; foregroundStyle and background: a
// colour name; padding: n | [v, h] | [top, right, bottom, left] | {horizontal|vertical|top|bottom|leading|trailing: n};
// frame: {width, height, minWidth, idealWidth, maxWidth, minHeight, idealHeight, maxHeight ("infinity" or n), alignment};
// fixedSize: true | {horizontal, vertical}; overlay: {stroke: colour,
// cornerRadius}; clipShape: {cornerRadius}; textFieldStyle: automatic, plain or roundedBorder; opacity; lineLimit; truncationMode (head, middle, tail); multilineTextAlignment; textSelection; textCase; tracking; help;
// disabled, accessibilityLabel; hoverEffect: "highlight" (a rounded fill while the pointer is over an enabled control: SwiftUI's own
// effect on iOS, drawn here on macOS, where SwiftUI has none) or "none" (no hover feedback, the default one included: see
// `paneHover`); pointerStyle: "link" (the pointing-hand cursor, macOS); onHover: a table raised with `hovering` each time the
// pointer enters or leaves the view; animation: {curve (linear, easeIn, easeOut, easeInOut), duration, delay, value} animates
// what the modifiers before it change when `value` changes, as SwiftUI's `animation(_:value:)`.
// A name this does not map draws a visible marker, never nothing.

/// The colour a modifier's colour name means.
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
    default: return nil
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

private func alignment(_ name: String?) -> Alignment {
    switch name {
    case "leading": return .leading
    case "trailing": return .trailing
    case "top": return .top
    case "bottom": return .bottom
    case "center": return .center
    default: return .leading
    }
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
            if name == "dragGesture" {
                view = AnyView(view.modifier(PaneDragMove(node: node, tree: tree, keyPath: "modifiers.\(i).dragGesture", moved: list)))
                continue
            }
            if name == "magnifyGesture" {
                view = AnyView(view.modifier(PaneMagnify(node: node, tree: tree, keyPath: "modifiers.\(i).magnifyGesture", list: list)))
                continue
            }
            if name == "onHover" {
                let keyPath = "modifiers.\(i).onHover"
                view = AnyView(view.onHover { over in tree.raise(node, keyPath, ["hovering": .bool(over)]) })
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
                                       alignment: alignment(d["alignment"]?.stringValue))
                    .frame(width: length(d["width"]), height: length(d["height"]), alignment: alignment(d["alignment"]?.stringValue)))
            }
        case "overlay":
            if let d = arg.dictionaryValue, let c = paneColor(d["stroke"]?.stringValue) {
                let r = d["cornerRadius"]?.numberValue ?? 0
                return AnyView(v.overlay(RoundedRectangle(cornerRadius: r, style: .continuous).strokeBorder(c)))
            }
        case "clipShape":
            if let r = arg.dictionaryValue?["cornerRadius"]?.numberValue { return AnyView(v.clipShape(RoundedRectangle(cornerRadius: r, style: .continuous))) }
        case "disabled": if arg.boolValue == true { return AnyView(v.disabled(true)) } else { return v }
        case "opacity": if let n = arg.numberValue { return AnyView(v.opacity(n)) }
        case "animation":
            if let a = paneAnimation(arg) { return AnyView(v.animation(a, value: arg.dictionaryValue?["value"] ?? .null)) }
        case "scaleEffect":
            if let (scale, anchor) = paneScaleEffect(arg) { return AnyView(v.scaleEffect(scale, anchor: anchor)) }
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
        case "fixedSize":
            if let d = arg.dictionaryValue {
                return AnyView(v.fixedSize(horizontal: d["horizontal"]?.boolValue ?? false, vertical: d["vertical"]?.boolValue ?? false))
            }
            if arg.boolValue == true { return AnyView(v.fixedSize()) } else { return v }
        case "multilineTextAlignment":
            return AnyView(v.multilineTextAlignment(arg.stringValue == "trailing" ? .trailing : arg.stringValue == "center" ? .center : .leading))
        case "textSelection": if arg.boolValue == true { return AnyView(v.textSelection(.enabled)) } else { return v }
        case "textCase": return AnyView(v.textCase(arg.stringValue == "uppercase" ? .uppercase : arg.stringValue == "lowercase" ? .lowercase : nil))
        case "tracking": if let n = arg.numberValue { return AnyView(v.tracking(n)) }
        case "help": if let s = arg.stringValue { return AnyView(v.help(s)) }
        case "accessibilityLabel": if let s = arg.stringValue { return AnyView(v.accessibilityLabel(s)) }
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
            if arg.stringValue == "link" {
                #if os(macOS)
                return AnyView(v.pointerStyle(.link))
                #else
                return v
                #endif
            }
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


/// `{dragGesture = <table>}`: a drag on the view moves it with the pointer, and on release raises the table with `x` and `y`,
/// the points it moved, for the script to add to the view's `offset`. The view keeps its moved place until the script's
/// modifiers change, so it does not jump back while the script's answer is on its way.
struct PaneDragMove: ViewModifier {
    let node: ViewNode
    let tree: ViewTree
    let keyPath: String
    /// The modifiers the drag ended under; a new list means the script answered.
    let moved: [JSONValue]
    @State private var translation: CGSize = .zero
    @State private var answered: [JSONValue] = []

    func body(content: Content) -> some View {
        content
            .offset(translation)
            .gesture(
                DragGesture()
                    .onChanged { translation = $0.translation }
                    .onEnded { drag in
                        answered = moved
                        tree.raise(node, keyPath, ["x": .number(drag.translation.width), "y": .number(drag.translation.height)])
                    }
            )
            .onChange(of: moved) { if moved != answered { translation = .zero } }
    }
}

/// `scaleEffect`'s argument: a scale about the centre, or `{scale, anchor}` with a `UnitPoint` name; nil for anything else.
func paneScaleEffect(_ arg: JSONValue) -> (CGFloat, UnitPoint)? {
    let scale: Double
    var anchor = "center"
    if let n = arg.numberValue {
        scale = n
    } else if let d = arg.dictionaryValue, let n = d["scale"]?.numberValue {
        scale = n
        if let a = d["anchor"] {
            guard let name = a.stringValue else { return nil }
            anchor = name
        }
    } else {
        return nil
    }
    let points: [String: UnitPoint] = [
        "center": .center, "top": .top, "bottom": .bottom, "leading": .leading, "trailing": .trailing, "zero": .zero,
        "topLeading": .topLeading, "topTrailing": .topTrailing, "bottomLeading": .bottomLeading, "bottomTrailing": .bottomTrailing,
    ]
    guard scale.isFinite, scale > 0, let point = points[anchor] else { return nil }
    return (CGFloat(scale), point)
}

/// One `magnifyGesture`'s pinch: how far it has magnified since it began and how much of that the script's view already
/// shows. While a raise is unanswered no other change is raised, so the view shows the pinch beyond the script's answer and
/// never twice. The Mac client keeps the same state (`Magnify` in `clients/gpui/src/view/plugin_draw.rs`).
struct PaneMagnifyState: Equatable {
    var now: Double = 1
    var raised: Double = 1
    var answered: Double = 1
    var under: [JSONValue] = []
    var pending = false
    var ended = false
    var active = false

    /// The scale drawn over the script's view, its modifiers now being `list`.
    func shown(_ list: [JSONValue]) -> Double {
        guard active else { return 1 }
        let answered = pending && list != under ? raised : self.answered
        return ended && list != under ? 1 : now / answered
    }

    /// The pinch is at `magnification` since it began (`ended` at its end): what to raise, if anything.
    mutating func event(_ magnification: Double, ended: Bool, list: [JSONValue]) -> (Double, Bool)? {
        if !active || self.ended {
            self = PaneMagnifyState(under: list, active: true)
        }
        if pending && list != under {
            answered = raised
            pending = false
        }
        now = magnification
        if pending && !ended { return nil }
        self.ended = ended
        raised = now
        under = list
        pending = true
        return (now, ended)
    }
}

/// `{magnifyGesture = <table>}`: a pinch on the view raises the table with `magnification` (since the pinch began, as
/// `MagnifyGesture.Value.magnification`) and `ended`, as it changes and when it ends; the view follows the pinch until the
/// script's modifiers answer.
struct PaneMagnify: ViewModifier {
    let node: ViewNode
    let tree: ViewTree
    let keyPath: String
    let list: [JSONValue]
    @State private var state = PaneMagnifyState()

    func body(content: Content) -> some View {
        content
            .scaleEffect(state.shown(list))
            .gesture(
                MagnifyGesture()
                    .onChanged { value in raise(state.event(value.magnification, ended: false, list: list)) }
                    .onEnded { value in raise(state.event(value.magnification, ended: true, list: list)) }
            )
    }

    private func raise(_ r: (Double, Bool)?) {
        guard let (magnification, ended) = r else { return }
        tree.raise(node, keyPath, ["magnification": .number(magnification), "ended": .bool(ended)])
    }
}
