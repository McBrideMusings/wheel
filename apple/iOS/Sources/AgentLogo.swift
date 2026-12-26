import SwiftUI
import WheelKit
import WheelUI

/// The desktop pane tiles, used for both pane identities and actions that create a pane.
enum PaneTile: Equatable {
    case asset(String)
    case letters(String)
    case browser
    /// A Files pane (ADR-0068).
    case files
    /// A pane showing Wheel's settings.
    case settings
    /// A pane with nothing in it.
    case empty

    private static let agentAssets: Set<String> = ["claude", "codex", "pi"]

    static let terminal = Self.asset("terminal")
    static let artifact = Self.letters("≡")
    static let plugin = Self.letters("◇")

    static func agent(_ harness: String, fallback: Self = .letters("AI")) -> Self {
        agentAssets.contains(harness) ? .asset(harness) : fallback
    }

    init(_ kind: PaneKind) {
        switch kind {
        case .empty: self = .empty
        case let .terminal(_, agent): self = agent.map { Self.agent($0.name, fallback: .terminal) } ?? .terminal
        case let .agent(_, harness, _): self = Self.agent(harness)
        case .web: self = .artifact
        case .browser: self = .browser
        case .unknown("settings", _): self = .settings
        case .unknown: self = kind.files != nil ? .files : kind.plugin == nil ? .terminal : .plugin
        }
    }

    @ViewBuilder func image(size: CGFloat = 20) -> some View {
        switch self {
        case let .asset(name):
            Image("PaneTile-\(name)").renderingMode(.original).resizable().scaledToFit()
                .frame(width: size, height: size)
        case let .letters(mark):
            tile(size: size, background: Racks.Tone.surfaceRaised.color) {
                Text(mark).font(.system(size: size * 0.5, weight: .bold))
                    .foregroundStyle(Racks.Tone.textPrimary.color)
            }
        case .browser:
            tile(size: size, background: Color(red: 47.0 / 255, green: 116.0 / 255, blue: 224.0 / 255)) {
                Image(systemName: "globe").font(.system(size: size * 0.62)).foregroundStyle(.white)
            }
        case .settings:
            tile(size: size, background: Racks.Tone.surfaceRaised.color) {
                Image(systemName: "gearshape").font(.system(size: size * 0.58)).foregroundStyle(Racks.Tone.textPrimary.color)
            }
        case .empty:
            tile(size: size, background: Racks.Tone.surfaceRaised.color) {
                Image(systemName: "rectangle.dashed").font(.system(size: size * 0.55)).foregroundStyle(Racks.Tone.textPrimary.color)
            }
        case .files:
            tile(size: size, background: Racks.Tone.surfaceRaised.color) {
                Image(systemName: "folder").font(.system(size: size * 0.55)).foregroundStyle(Racks.Tone.textPrimary.color)
            }
        }
    }

    @MainActor func label(_ title: String) -> some View {
        // Native menus consume an Image at its intrinsic size rather than the SwiftUI tile layout.
        let renderer = ImageRenderer(content: image(size: 18))
        renderer.scale = 3
        let icon = renderer.uiImage?.withRenderingMode(.alwaysOriginal)
        return Label {
            Text(title)
        } icon: {
            if let icon {
                Image(uiImage: icon).renderingMode(.original)
            }
        }
    }

    private func tile<Mark: View>(size: CGFloat, background: Color, @ViewBuilder mark: () -> Mark) -> some View {
        mark().frame(width: size, height: size)
            .background(background, in: RoundedRectangle(cornerRadius: size / 4))
    }
}

struct PaneIcon: View {
    let kind: PaneKind

    var body: some View {
        PaneTile(kind).image().frame(width: 24).accessibilityHidden(true)
    }
}
