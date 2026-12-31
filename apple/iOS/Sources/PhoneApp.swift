import SwiftUI
import WheelKit
import WheelUI

@main
struct PhoneApp: App {
    @UIApplicationDelegateAdaptor(PhoneAppDelegate.self) private var delegate
    /// Shared with the app delegate, which starts it at launch: a launch in the background (a Live
    /// Activity's Allow) connects no scene, and still reaches the servers.
    private let servers = ServerList.shared

    init() {
        Log.start()
        UILog.sink = { Log.info($0) }
        #if DEBUG
        // Only a UI test asks: the phone's own install is a debug build too, and any app can post to these.
        if ProcessInfo.processInfo.environment["WHEEL_TEST_HOOKS"] != nil {
            FirstResponderLog.watch()
            TestPasteboard.watch()
        }
        #endif
    }

    /// How far right a swipe from a space's first page has it.
    @State private var homeDrag: CGFloat = 0

    var body: some Scene {
        WindowGroup {
            Group {
                if let model = servers.shown, model.refusedHost {
                    // A host that refuses this phone is paired again in place.
                    // Its own identity per host: a typed address never carries over to another's screen.
                    AddHostView(model: model, servers: servers)
                        .id(ObjectIdentifier(model))
                } else {
                    // Home stays in the window under a space, so its scroll position and folded sessions are there when back returns.
                    let open = servers.shown.flatMap { servers.home ? nil : $0 }
                    ZStack {
                        HomeView(model: servers.shown ?? servers.adding, servers: servers)
                            .accessibilityHidden(open != nil)
                            .allowsHitTesting(open == nil)
                            // Voice mode keeps listening on home, so its mute and end stay in reach.
                            .overlay(alignment: .top) {
                                if open == nil, let model = servers.shown, model.voice.isOn { VoicePill(model: model) { servers.leaveHome("voice pill") }.padding(.top, 6) }
                            }
                        if let model = open {
                            // A server's own pages: pane ids repeat between servers, so no page state carries over.
                            SpaceCarousel(model: model, servers: servers, homeDrag: $homeDrag)
                                .id(ObjectIdentifier(model))
                                .background(Racks.Tone.bgPane.color.ignoresSafeArea())
                                .offset(x: homeDrag)
                                .pageTransition(.trailing)
                        }
                    }
                    .animation(PageMotion.arrive, value: open == nil)
                }
            }
            .modifier(CloseAlert())
            .modifier(ReduceMotionLog())
            .modifier(InterfaceFont(type: servers.shown?.interfaceType ?? InterfaceType()))
            // Voice mode's turns and its audio's own stops reach the shown server's session wherever the pane is.
            .onChange(of: Voice.shared.said) { _, said in servers.shown?.voice.heard(said) }
            .onChange(of: Voice.shared.phase) { _, phase in servers.shown?.voice.audioStopped(phase: phase, problem: Voice.shared.problem) }
            .onDisappear { servers.shown?.voice.end() }
            .task {
                PushCenter.shared.listen(onOpen: { servers.focus($0) })
                PushCenter.shared.onToken = { servers.pushToken($0) }
                // Debug builds launched with `WHEEL_NOTIFICATIONS=off` never ask, so a check's
                // screenshots carry no permission alert.
                #if DEBUG
                let ask = ProcessInfo.processInfo.environment["WHEEL_NOTIFICATIONS"] != "off"
                #else
                let ask = true
                #endif
                if ask { PushCenter.shared.start() }
            }
        }
    }
}

/// This machine's `interface.font.*` over the app: its family as the font design, its size as that
/// many Dynamic Type steps from the phone's own setting. Chat and terminal text have their own.
private struct InterfaceFont: ViewModifier {
    let type: InterfaceType
    @Environment(\.dynamicTypeSize) private var system

    private var size: DynamicTypeSize {
        let all = DynamicTypeSize.allCases
        let index = (all.firstIndex(of: system) ?? 0) + type.typeSteps
        return all[min(max(index, 0), all.count - 1)]
    }

    private var design: Font.Design? {
        switch type.family {
        case "serif": .serif
        case "rounded": .rounded
        case "mono": .monospaced
        default: nil
        }
    }

    func body(content: Content) -> some View {
        content.fontDesign(design).dynamicTypeSize(size).environment(\.phoneTypeSize, system)
    }
}

private struct PhoneTypeSizeKey: EnvironmentKey {
    static let defaultValue: DynamicTypeSize? = nil
}

extension EnvironmentValues {
    /// The phone's own text setting, under the interface's steps.
    var phoneTypeSize: DynamicTypeSize? {
        get { self[PhoneTypeSizeKey.self] }
        set { self[PhoneTypeSizeKey.self] = newValue }
    }
}

/// A chat pane's text is its own: the interface's face and steps come off again.
struct ChatPaneType: ViewModifier {
    @Environment(\.phoneTypeSize) private var phone
    @Environment(\.dynamicTypeSize) private var current

    func body(content: Content) -> some View {
        content.fontDesign(nil).dynamicTypeSize(phone ?? current)
    }
}
